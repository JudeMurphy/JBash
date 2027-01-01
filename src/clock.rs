//! Times for `printf '%(format)T'`.

use brush_core::{Shell, extensions::ShellExtensions};
use jiff::{Timestamp, tz::TimeZone};
use nix::libc;
use std::{
    ffi::{CString, c_char},
    fs, ptr,
    sync::{LazyLock, Mutex, OnceLock, PoisonError},
};

/// When the shell started.
static START: OnceLock<i64> = OnceLock::new();

/// The time zone of the last time and its name, as reading it takes longer than the time.
static ZONE: Mutex<Option<(Option<String>, TimeZone)>> = Mutex::new(None);

type Strftime = unsafe extern "C" fn(
    *mut c_char,
    libc::size_t,
    *const c_char,
    *const libc::tm,
    libc::locale_t,
) -> libc::size_t;

/// Looked up when needed: each import makes every start of the shell slower.
static STRFTIME: LazyLock<Option<Strftime>> = LazyLock::new(|| {
    // SAFETY: the name belongs to a function of this type.
    unsafe {
        let found = libc::dlsym(libc::RTLD_DEFAULT, c"strftime_l".as_ptr());
        std::mem::transmute::<*mut libc::c_void, Option<Strftime>>(found)
    }
});

/// Notes that the shell starts now.
pub fn start() {
    START.get_or_init(now);
}

fn now() -> i64 {
    Timestamp::now().as_second()
}

/// Formats a second since 1970 in the time zone and language of the script. As in Bash -1 is now
/// and -2 the start of the shell, and `TZ` counts only if it is exported.
pub fn format(shell: &Shell<impl ShellExtensions>, format: &str, second: i64) -> String {
    let second = match second {
        -1 => now(),
        -2 => START.get().copied().unwrap_or_else(now),
        second => second,
    };
    let zone = shell.env().get("TZ").filter(|(_, zone)| zone.is_exported());
    let zone = zone.map(|(_, zone)| zone.value().to_cow_str(shell).into_owned());
    let language = ["LC_ALL", "LC_TIME", "LANG"]
        .iter()
        .filter_map(|name| shell.env_str(name))
        .find(|language| !language.is_empty());
    let zone = zone_of(zone);
    text(format, second, &zone, &language.unwrap_or("C".into())).unwrap_or_default()
}

/// Writes `%s` and `%z` out, for which the system would take its own time zone.
fn with_numbers(format: &str, second: i64, offset: i64) -> String {
    let mut all = String::with_capacity(format.len());
    let mut rest = format;
    while let Some(at) = rest.find('%') {
        all.push_str(&rest[..at]);
        let field = &rest[at + 1..];
        let length = usize::from(field.starts_with(['-', '_', '0', 'E', 'O']));
        if field[length..].starts_with(['s', 'z']) {
            if field[length..].starts_with('s') {
                all.push_str(&second.to_string());
            } else {
                let sign = if offset < 0 { '-' } else { '+' };
                let minutes = offset.abs() / 60;
                all.push_str(&format!("{sign}{:02}{:02}", minutes / 60, minutes % 60));
            }
            rest = &field[length + 1..];
        } else {
            let end = field.chars().next().map_or(0, char::len_utf8);
            all.push('%');
            all.push_str(&field[..end]);
            rest = &field[end..];
        }
    }
    all.push_str(rest);
    all
}

fn zone_of(name: Option<String>) -> TimeZone {
    let mut last = ZONE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((known, zone)) = &*last
        && *known == name
    {
        return zone.clone();
    }
    let zone = match name.as_deref().map(|name| name.trim_start_matches(':')) {
        Some("") => None,
        name => {
            let path = match name {
                None => "/etc/localtime".to_owned(),
                Some(path) if path.starts_with('/') => path.to_owned(),
                Some(name) => format!("/usr/share/zoneinfo/{name}"),
            };
            let file = fs::read(path).ok();
            file.and_then(|data| TimeZone::tzif("", &data).ok())
                .or_else(|| TimeZone::posix(name?).ok())
        }
    };
    let zone = zone.unwrap_or(TimeZone::UTC);
    *last = Some((name, zone.clone()));
    zone
}

fn text(format: &str, second: i64, zone: &TimeZone, language: &str) -> Option<String> {
    // The offset of a year that is too far away is that of the last one that isn't.
    let limit = if second < 0 {
        Timestamp::MIN
    } else {
        Timestamp::MAX
    };
    let moment = Timestamp::from_second(second).unwrap_or(limit);
    let info = zone.to_offset_info(moment);
    let offset = i64::from(info.offset().seconds());
    let name = CString::new(info.abbreviation()).ok()?;
    let format = CString::new(with_numbers(format, second, offset)).ok()?;
    let language = CString::new(language).ok()?;
    // SAFETY: every field of a `tm` may be zero.
    let mut time: libc::tm = unsafe { std::mem::zeroed() };
    // As in Bash a year that is too large for the system gives the start of 1970.
    for second in [second.saturating_add(offset), offset] {
        // SAFETY: both are valid for the call.
        if !unsafe { libc::gmtime_r(&second, &raw mut time) }.is_null() {
            break;
        }
    }
    time.tm_isdst = info.dst().is_dst().into();
    time.tm_gmtoff = offset;
    time.tm_zone = name.as_ptr().cast_mut();
    let strftime = (*STRFTIME)?;
    let mut text = vec![0_u8; 256 + 64 * format.count_bytes()];
    // SAFETY: the strings and the buffer outlive the calls, and the locale is freed once. Without
    // one, as for an unknown language, the C locale counts.
    let length = unsafe {
        let locale = libc::newlocale(libc::LC_ALL_MASK, language.as_ptr(), ptr::null_mut());
        let length = strftime(
            text.as_mut_ptr().cast(),
            text.len(),
            format.as_ptr(),
            &raw const time,
            locale,
        );
        if !locale.is_null() {
            libc::freelocale(locale);
        }
        length
    };
    text.truncate(length);
    Some(String::from_utf8_lossy(&text).into_owned())
}
