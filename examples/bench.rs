//! Interleaved macOS shell benchmarks. Prepare arguments and fixtures before timing.
#[path = "../bench/cases.rs"]
mod cases;
#[path = "../tests/support/seed.rs"]
mod seed;
#[path = "../tests/support/mod.rs"]
#[allow(dead_code)]
mod support;

use nix::{
    errno::Errno,
    libc,
    spawn::{PosixSpawnAttr, PosixSpawnFileActions, PosixSpawnFlags, posix_spawn},
    sys::{
        event::{EvFlags, EventFilter, FilterFlag, KEvent, Kqueue},
        signal::{Signal, killpg},
    },
    unistd::Pid,
};
use seed::Seed;
use std::{
    env,
    ffi::CString,
    fs,
    io::{self, Write},
    os::fd::AsRawFd,
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use winnow_args::Args;

const ROOT: &str = env!("CARGO_MANIFEST_DIR");

#[derive(Args)]
struct Options {
    /// Set SHELL=/bin/zsh for all children, as in a typical macOS login.
    #[arg(long)]
    with_shell: bool,
    /// Report aggregate wall and CPU time across measured batches.
    #[arg(long)]
    resources: bool,
    /// GNU Bash executable (defaults to target/oracle/bash53).
    #[arg(long)]
    bash: Option<PathBuf>,
    /// Additional local control binary, selected with --shells compare.
    #[arg(long)]
    compare: Option<PathBuf>,
    #[arg(long, values=1.., default_fn=default_shells, choices("jbash","fused","mac-bash","gnu-bash","zsh","dash","ksh","compare"))]
    shells: Vec<String>,
    #[arg(long, values=1.., default="1", default="8", default="16", default="30")]
    sessions: Vec<usize>,
    /// Workload names. Defaults to the eleven standard cases.
    #[arg(long, values=1.., default_fn=standard, choices(
        "fresh-home", "warm", "warm-print", "builtins", "parse", "expand", "literals",
        "pipeline", "external", "large", "agent",
        "find-head", "count-loop", "check-loop",
        "print-128", "print-4096", "print-8192", "print-loop",
        "echo-ready", "print-double", "echo-loop", "noop-loop", "test-loop", "cd-loop", "walk-loop",
        "paths-128", "paths-2048", "pairs-128", "pairs-2048", "pairs-8192",
        "names-small", "names", "names-large", "log-small", "log-medium", "log", "log-large",
        "case-128", "case-2048", "case-8192", "file-tests",
        "glob-128", "glob-4096", "glob-all-4096", "glob-class-4096", "glob-files-4096",
        "glob-tree-64", "glob-tree-512",
        "uri-small", "uri", "manifest-small", "manifest", "manifest-large", "read-large",
        "append-indexed-128", "append-indexed-1024", "append-indexed-4096", "append-indexed-8192",
        "append-assoc-128", "append-assoc-1024", "append-assoc-4096", "append-assoc-8192",
        "concat-128", "concat-1024", "concat-4096", "concat-8192", "test-log", "test-log-large",
        "records-128", "records-1024", "records-4096", "records-8192", "records-16384",
        "bounds-1024", "bounds-4096",
        "trim-64", "trim-512", "trim-1024", "trim-2048", "trim-4096",
        "trim-tail-1024", "trim-multi-1024",
        "progress-128", "progress-1024", "progress-4096", "progress-8192", "progress-12288",
        "queue-4096", "distinct-4096", "argc-4096",
        "batch-128", "batch-1024", "batch-4096", "batch-8192", "batch-16384",
        "batch-args-4096", "batch-wide-4096", "batch-join-4096",
        "first-launch", "long-words"
    ))]
    cases: Vec<String>,
    #[arg(long, default = "21")]
    repeats: usize,
    #[arg(long, default = "5")]
    cold: usize,
}

fn default_shells() -> Vec<String> {
    ["jbash", "mac-bash", "gnu-bash", "zsh", "dash", "ksh"]
        .map(String::from)
        .into()
}
fn standard() -> Vec<String> {
    cases::STANDARD.map(String::from).into()
}

impl Options {
    fn validate(&self) -> Result<(), &'static str> {
        if !cfg!(target_os = "macos")
            || self.sessions.contains(&0)
            || self.repeats == 0
            || self.cold == 0
        {
            return Err("requires macOS and positive session and sample counts");
        }
        for name in &self.cases {
            if name == "first-launch" && (self.cases.len() != 1 || self.sessions.len() != 1) {
                return Err("first-launch requires a single session count and no other cases");
            }
            for shell in &self.shells {
                if shell == "compare" && self.compare.is_none() {
                    return Err("specify --compare PATH");
                }
                if matches!(shell.as_str(), "jbash" | "fused" | "gnu-bash" | "compare") {
                    continue;
                }
                if name == "distinct-4096" {
                    return Err("distinct path counting needs Bash associative arrays");
                }
                if name.starts_with("append-") {
                    return Err("array assembly requires Bash with associative arrays");
                }
                if name.starts_with("test-log") && shell == "dash" {
                    return Err("conditional log search requires [[ ]]");
                }
                if shell == "mac-bash" {
                    if name == "manifest-large" {
                        return Err(
                            "use manifest or manifest-small with mac-bash to bound runtime",
                        );
                    }
                } else if name.starts_with("manifest")
                    || name.starts_with("progress-")
                    || name.starts_with("batch-")
                    || matches!(name.as_str(), "queue-4096" | "argc-4096")
                    || name.starts_with("uri")
                    || name.starts_with("records-")
                    || name.starts_with("bounds-")
                    || name.starts_with("trim-")
                    || name == "read-large"
                {
                    return Err("file expansion cases require Bash-compatible shells");
                }
            }
        }
        Ok(())
    }

    fn path(&self, shell: &str) -> io::Result<PathBuf> {
        Ok(match shell {
            "jbash" | "fused" => {
                support::jbash(concat!(env!("CARGO_MANIFEST_DIR"), "/target/release/jbash"))
            }
            "mac-bash" => "/bin/bash".into(),
            "gnu-bash" => self
                .bash
                .clone()
                .unwrap_or_else(|| Path::new(ROOT).join("target/oracle/bash53"))
                .canonicalize()?,
            "compare" => self.compare.as_ref().unwrap().canonicalize()?,
            "zsh" | "dash" | "ksh" => Path::new("/bin").join(shell),
            _ => return Err(io::Error::other(format!("unknown shell {shell}"))),
        })
    }
}

struct Task {
    argv: Vec<CString>,
    env: Vec<CString>,
}

async fn prepare(args: &Options, home: &Path) -> io::Result<Vec<Vec<Task>>> {
    cases::fixtures(home)?;
    let shells = args
        .shells
        .iter()
        .map(|s| args.path(s))
        .collect::<io::Result<Vec<_>>>()?;
    let mut tasks = Vec::new();
    for name in &args.cases {
        let mut case = cases::prepare(name, home)?;
        let mut trials = Vec::new();
        for (shell, path) in args.shells.iter().zip(&shells) {
            let mut cmd = support::shell(path, home);
            if shell == "zsh" {
                cmd.arg("-f");
            } else if shell == "jbash" {
                cmd.arg("--no-fuse");
            } else if shell == "fused" {
                cmd.arg("--fuse");
            }
            cmd.args(&case.args).env("ZDOTDIR", home);
            if args.with_shell {
                cmd.env("SHELL", "/bin/zsh");
            }
            if name != "first-launch" {
                let out = support::finish(cmd.spawn()?, 10).await.map_err(|err| {
                    io::Error::new(
                        err.kind(),
                        format!("{shell}/{name} preflight failed: {err}"),
                    )
                })?;
                if !out.status.success()
                    || !out.stderr.is_empty()
                    || case.expected.as_ref().is_some_and(|v| *v != out.stdout)
                {
                    return Err(io::Error::other(format!(
                        "{shell}/{name} preflight failed: {}, stderr {:?}, stdout {:?}",
                        out.status,
                        String::from_utf8_lossy(&out.stderr[..out.stderr.len().min(150)]),
                        String::from_utf8_lossy(&out.stdout[..out.stdout.len().min(100)])
                    )));
                }
                case.expected.get_or_insert(out.stdout);
            }
            if name == "fresh-home" {
                cmd.env("HOME", home.join("fresh"))
                    .env("ZDOTDIR", home.join("fresh"));
            }
            let cmd = cmd.as_std();
            let argv = std::iter::once(cmd.get_program())
                .chain(cmd.get_args())
                .map(|v| CString::new(v.as_encoded_bytes()))
                .collect::<Result<_, _>>()?;
            let env = cmd
                .get_envs()
                .map(|(key, v)| {
                    CString::new(
                        [key.as_encoded_bytes(), b"=", v.unwrap().as_encoded_bytes()].concat(),
                    )
                })
                .collect::<Result<_, _>>()?;
            trials.push(Task { argv, env });
        }
        tasks.push(trials);
    }
    Ok(tasks)
}

struct Sample {
    start: Instant,
    end: Instant,
    cpu_ms: f64,
    rss: f64,
}

fn sample(
    task: &Task,
    actions: &PosixSpawnFileActions,
    attr: &PosixSpawnAttr,
    queue: &Kqueue,
) -> io::Result<Sample> {
    let start = Instant::now();
    let pid = posix_spawn(
        task.argv[0].as_c_str(),
        actions,
        attr,
        &task.argv,
        &task.env,
    )?;
    // Wait for exit without polling or risking a timeout signal to a recycled PID.
    let watch = KEvent::new(
        pid.as_raw() as usize,
        EventFilter::EVFILT_PROC,
        EvFlags::EV_ADD | EvFlags::EV_ONESHOT,
        FilterFlag::NOTE_EXIT,
        0,
        0,
    );
    let mut event = [watch];
    // Other workers' SIGCHLD can interrupt kevent. Keep the same deadline.
    let result = loop {
        let left = Duration::from_secs(30).saturating_sub(start.elapsed());
        let timeout = libc::timespec {
            tv_sec: left.as_secs() as _,
            tv_nsec: left.subsec_nanos() as _,
        };
        match queue.kevent(&[watch], &mut event, Some(timeout)) {
            Err(Errno::EINTR) if !left.is_zero() => continue,
            other => break other,
        }
    };
    let ready = match result {
        Ok(0) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "shell exceeded 30 seconds",
        )),
        Ok(_)
            if event[0].flags().contains(EvFlags::EV_ERROR)
                && event[0].data() != libc::ESRCH as isize =>
        {
            Err(io::Error::from_raw_os_error(event[0].data() as i32))
        }
        Err(e) if e != Errno::ESRCH => Err(e.into()),
        _ => Ok(()),
    };
    if ready.is_err() {
        let _ = killpg(pid, Signal::SIGKILL);
    }
    let mut status = 0;
    let mut usage = std::mem::MaybeUninit::uninit();
    // SAFETY: wait4 writes the status and resource usage for this worker's own child.
    loop {
        if unsafe { libc::wait4(pid.as_raw(), &mut status, 0, usage.as_mut_ptr()) } >= 0 {
            break;
        }
        if Errno::last() != Errno::EINTR {
            return Err(io::Error::last_os_error());
        }
    }
    let end = Instant::now();
    ready?;
    if status != 0 {
        return Err(io::Error::other(format!(
            "shell failed with wait status {status}"
        )));
    }
    // SAFETY: wait4 returned the PID with the rusage structure filled.
    let usage = unsafe { usage.assume_init() };
    let ms = |v: libc::timeval| v.tv_sec as f64 * 1000. + v.tv_usec as f64 / 1000.;
    Ok(Sample {
        start,
        end,
        cpu_ms: ms(usage.ru_utime) + ms(usage.ru_stime),
        rss: usage.ru_maxrss as f64 / 1048576.,
    })
}

fn worker(
    requests: mpsc::Receiver<&Task>,
    results: mpsc::Sender<io::Result<Sample>>,
) -> io::Result<()> {
    let queue = Kqueue::new()?;
    let null = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/null")?;
    let mut actions = PosixSpawnFileActions::init()?;
    for fd in 0..3 {
        actions.add_dup2(null.as_raw_fd(), fd)?;
    }
    let mut attr = PosixSpawnAttr::init()?;
    attr.set_pgroup(Pid::from_raw(0))?;
    attr.set_flags(PosixSpawnFlags::POSIX_SPAWN_SETPGROUP)?;
    for task in requests {
        if results.send(sample(task, &actions, &attr, &queue)).is_err() {
            break;
        }
    }
    Ok(())
}

#[derive(Default)]
struct Stats {
    wall: Vec<f64>,
    cpu: Vec<f64>,
    rss: Vec<f64>,
    rates: Vec<f64>,
    elapsed: Duration,
}

fn median_p95(values: &mut [f64]) -> (f64, f64) {
    values.sort_unstable_by(f64::total_cmp);
    let n = values.len();
    (
        (values[(n - 1) / 2] + values[n / 2]) * 0.5,
        values[(n * 95).div_ceil(100) - 1],
    )
}

impl Stats {
    fn add(&mut self, rows: &[Sample]) {
        let first = rows.iter().map(|s| s.start).min().unwrap();
        let last = rows.iter().map(|s| s.end).max().unwrap();
        self.elapsed += last - first;
        self.rates
            .push(rows.len() as f64 / (last - first).as_secs_f64());
        for row in rows {
            self.wall.push((row.end - row.start).as_secs_f64() * 1000.);
            self.cpu.push(row.cpu_ms);
            self.rss.push(row.rss);
        }
    }
    fn resources(&self) -> (f64, f64, f64) {
        let seconds = self.elapsed.as_secs_f64();
        let cpu = self.cpu.iter().sum::<f64>() / 1000.;
        (seconds, cpu, cpu / seconds)
    }
    fn report(&mut self, shell: &str, name: &str, n: usize, resources: bool) -> io::Result<()> {
        let mut out = io::stdout().lock();
        write!(
            out,
            "{shell},{name},{n},{},{}",
            self.rates.len(),
            self.wall.len()
        )?;
        if resources {
            let (wall, cpu, cores) = self.resources();
            return writeln!(out, ",{wall:.6},{cpu:.6},{cores:.4}");
        }
        for values in [&mut self.wall, &mut self.cpu, &mut self.rss] {
            let (median, p95) = median_p95(values);
            write!(out, ",{median:.4},{p95:.4}")?;
        }
        writeln!(
            out,
            ",{:.4},{:.2}",
            self.rss.last().unwrap(),
            median_p95(&mut self.rates).0
        )
    }
}

fn shuffle(order: &mut [usize], rng: &mut Seed) {
    for i in (1..order.len()).rev() {
        order.swap(i, rng.below(i + 1));
    }
}

fn measure(args: &Options, tasks: &[Vec<Task>]) -> io::Result<()> {
    let mut rng = Seed::new(42);
    let metrics = if args.resources {
        "wall_seconds,cpu_seconds,busy_cores"
    } else {
        "median_ms,p95_ms,median_cpu_ms,p95_cpu_ms,median_rss_mib,p95_rss_mib,peak_rss_mib,sessions_per_sec"
    };
    writeln!(
        io::stdout(),
        "shell,case,sessions,batches,samples,{metrics}"
    )?;
    thread::scope(|scope| {
        let (send, recv) = mpsc::channel();
        let mut lanes = Vec::new();
        for _ in 0..*args.sessions.iter().max().unwrap() {
            let (tx, rx) = mpsc::channel();
            let result = send.clone();
            thread::Builder::new().spawn_scoped(scope, move || {
                if let Err(err) = worker(rx, result.clone()) {
                    let _ = result.send(Err(err));
                }
            })?;
            lanes.push(tx);
        }
        for &n in &args.sessions {
            let mut rows = Vec::with_capacity(n);
            for (name, group) in args.cases.iter().zip(tasks) {
                let fresh = name == "fresh-home";
                let first = name == "first-launch";
                let mut stats: Vec<_> = group.iter().map(|_| Stats::default()).collect();
                let rounds = if first {
                    1
                } else if fresh {
                    args.cold
                } else {
                    args.repeats
                };
                for i in usize::from(first || fresh)..=rounds {
                    let mut order: Vec<_> = (0..group.len()).collect();
                    if !first {
                        shuffle(&mut order, &mut rng);
                    }
                    for index in order {
                        if fresh {
                            fs::create_dir("fresh")?;
                        }
                        for tx in &lanes[..n] {
                            tx.send(&group[index])
                                .map_err(|_| io::Error::other("worker stopped"))?;
                        }
                        rows.clear();
                        for _ in 0..n {
                            let row = recv
                                .recv_timeout(Duration::from_secs(31))
                                .map_err(io::Error::other)?
                                .map_err(|e| {
                                    io::Error::other(format!("{}/{name}: {e}", args.shells[index]))
                                })?;
                            rows.push(row);
                        }
                        if fresh {
                            fs::remove_dir("fresh")?;
                        }
                        if i > 0 {
                            stats[index].add(&rows);
                        }
                    }
                }
                for (shell, result) in args.shells.iter().zip(&mut stats) {
                    result.report(shell, name, n, args.resources)?;
                }
            }
        }
        Ok(())
    })
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<()> {
    let args = Options::parse();
    if let Err(message) = args.validate() {
        eprintln!("bench: {message}");
        std::process::exit(2);
    }
    let home = support::TempDir::new()?;
    let tasks = prepare(&args, home.path()).await?;
    let cwd = env::current_dir()?;
    env::set_current_dir(home.path())?;
    let result = measure(&args, &tasks);
    env::set_current_dir(cwd)?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_invalid_combinations() {
        let args = Options::parse_from([] as [&str; 0]).unwrap();
        assert_eq!(args.shells, default_shells());
        assert_eq!(args.cases, cases::STANDARD);
        assert_eq!(args.sessions, [1, 8, 16, 30]);
        assert_eq!((args.repeats, args.cold), (21, 5));
        for input in [
            "--sessions 0",
            "--repeats 0",
            "--cold 0",
            "--shells compare",
            "--cases first-launch",
            "--cases first-launch warm --sessions 1",
            "--cases append-indexed-128 --shells mac-bash",
            "--cases test-log --shells dash",
            "--cases records-128 --shells dash",
            "--cases trim-64 --shells dash",
            "--cases distinct-4096 --shells mac-bash",
            "--cases manifest-large --shells mac-bash",
            "--cases uri --shells dash",
        ] {
            assert!(
                Options::parse_from(input.split_whitespace())
                    .unwrap()
                    .validate()
                    .is_err(),
                "{input}"
            );
        }
        assert!(Options::parse_from(["--cases", "unknown"]).is_err());
    }

    #[tokio::test]
    async fn shell_environment_is_explicit_for_every_competitor() {
        for enabled in [false, true] {
            let mut args =
                Options::parse_from(["--cases", "warm", "--shells", "mac-bash", "dash"]).unwrap();
            args.with_shell = enabled;
            let home = support::TempDir::new().unwrap();
            for task in prepare(&args, home.path())
                .await
                .unwrap()
                .into_iter()
                .flatten()
            {
                let value = task
                    .env
                    .iter()
                    .find(|v| v.as_bytes().starts_with(b"SHELL="));
                assert_eq!(
                    value.map(|s| s.as_bytes()),
                    enabled.then_some(b"SHELL=/bin/zsh".as_slice())
                );
            }
        }
    }

    #[test]
    fn legacy_shuffle_order() {
        let mut rng = Seed::new(42);
        for expected in [[3, 1, 2, 4, 0, 5], [3, 0, 2, 4, 5, 1], [3, 1, 2, 0, 4, 5]] {
            let mut order = [0, 1, 2, 3, 4, 5];
            shuffle(&mut order, &mut rng);
            assert_eq!(order, expected);
        }
    }

    #[test]
    fn nearest_rank_and_batch_rate() {
        let mut values: Vec<_> = (1..=20).rev().map(f64::from).collect();
        assert_eq!(median_p95(&mut values), (10.5, 19.));
        let start = Instant::now();
        let mut stats = Stats::default();
        let sample = |offset, duration| Sample {
            start: start + Duration::from_millis(offset),
            end: start + Duration::from_millis(offset + duration),
            cpu_ms: 1.,
            rss: 3.,
        };
        stats.add(&[sample(2, 3), sample(0, 4)]);
        assert_eq!(stats.rates, [400.]);
        assert_eq!(median_p95(&mut stats.wall), (3.5, 4.));
        assert_eq!(stats.resources(), (0.005, 0.002, 0.4));
        stats.add(&[sample(6, 5), sample(7, 4)]);
        assert_eq!(stats.resources(), (0.01, 0.004, 0.4));
        assert_eq!(median_p95(&mut stats.wall), (4., 5.));
    }

    #[tokio::test]
    async fn portable_builtins_match_generated_output_in_system_shells() {
        let args = Options::parse_from([
            "--cases",
            "echo-ready",
            "print-double",
            "echo-loop",
            "noop-loop",
            "test-loop",
            "cd-loop",
            "walk-loop",
            "print-loop",
            "file-tests",
            "paths-2048",
            "--shells",
            "mac-bash",
            "dash",
            "zsh",
            "ksh",
        ])
        .unwrap();
        let dir = support::TempDir::new().unwrap();
        for name in &args.cases {
            assert!(cases::prepare(name, dir.path()).unwrap().expected.is_some());
        }
        assert_eq!(
            prepare(&args, dir.path()).await.unwrap().len(),
            args.cases.len()
        );
    }

    #[tokio::test]
    async fn preflight_checks_exact_bytes_and_status() {
        let mut args = Options::parse_from([
            "--cases",
            "log-small",
            "test-log",
            "concat-128",
            "records-128",
            "trim-64",
            "progress-128",
            "batch-128",
            "glob-128",
            "names-small",
            "manifest-small",
            "uri-small",
            "--shells",
            "mac-bash",
        ])
        .unwrap();
        let dir = support::TempDir::new().unwrap();
        assert_eq!(prepare(&args, dir.path()).await.unwrap().len(), 11);
        args.shells = vec!["compare".into()];
        for path in ["/usr/bin/true", "/usr/bin/false"] {
            let dir = support::TempDir::new().unwrap();
            args.compare = Some(path.into());
            let Err(err) = prepare(&args, dir.path()).await else {
                panic!("preflight accepted {path}");
            };
            assert!(
                err.to_string()
                    .contains("compare/log-small preflight failed")
            );
        }
    }
}
