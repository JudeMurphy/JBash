//! Black-box differential checks. Use trusted binaries with the synthetic fixtures below.
#[path = "../tests/support/commands.rs"]
mod commands;
#[path = "../tests/support/seed.rs"]
mod seed;
#[path = "../tests/support/mod.rs"]
mod support;

use futures::{StreamExt, stream};
use seed::Seed;
use std::{
    collections::BTreeMap,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{ExitCode, Output},
    time::{Duration, Instant},
};
use support::{TempDir, run, shell};
use winnow_args::Args;

#[derive(Args)]
struct Options {
    /// Set SHELL=/bin/zsh for all children, as in a typical macOS login.
    #[arg(long)]
    with_shell: bool,
    /// Compare automatic fusion instead of the --no-fuse control.
    #[arg(long)]
    fuse: bool,
    /// Trusted GNU Bash oracle (default target/oracle/bash53).
    #[arg(long)]
    bash: Option<PathBuf>,
    /// Number of deterministic generated cases (default 256).
    #[arg(long)]
    fuzz: Option<usize>,
    /// Number of concurrent pairs, each running one instance of both shells.
    #[arg(long)]
    jobs: Option<usize>,
    /// Time this many shuffled pairs per case in sequence and emit JSON lines.
    #[arg(long)]
    timings: Option<usize>,
}

#[derive(Default)]
struct Case {
    label: String,
    args: Vec<String>,
    stdin: &'static str,
    file: Option<(&'static str, String)>,
    env: Option<(&'static str, &'static str)>,
}

fn case(label: &str, args: &[&str]) -> Case {
    Case {
        label: label.into(),
        args: args.iter().map(|s| s.to_string()).collect(),
        ..Case::default()
    }
}

// Enumerate every short star pattern over two letters, including the empty
// pattern. Keep generated words quoted so the filesystem cannot expand them.
fn trim_combinations() -> Case {
    fn words(alphabet: &str, depth: usize) -> Vec<String> {
        let mut all = vec![String::new()];
        if depth > 0 {
            for word in words(alphabet, depth - 1) {
                all.extend(alphabet.chars().map(|c| format!("{word}{c}")));
            }
        }
        all
    }
    let script = format!(
        r#"for p in '{}'; do for v in '{}'; do
printf '<%s>' "${{v#$p}}" "${{v##$p}}" "${{v%$p}}" "${{v%%$p}}"
done; done"#,
        words("ab*", 4).join("' '"),
        words("ab", 5).join("' '"),
    );
    case("trim-combinations", &["-c", &script])
}

fn fixed() -> Vec<Case> {
    let mut cases: Vec<_> = commands::COMMANDS
        .iter()
        .map(|(name, code)| case(name, &["-c", code, "test", "a b", "", "c"]))
        .collect();
    let formats = [
        "%s",
        r"%s\n",
        r"%s\0",
        r"%s\t",
        r"<%s:%s>\n",
        "%d",
        "%%:%s",
        r"%s\\n",
    ];
    for (i, fmt) in formats.iter().enumerate() {
        let args = if *fmt == "%d" {
            ["7", "8", "9"]
        } else {
            ["a b*", "", "é$(echo nope)"]
        };
        for n in [0, 1, 3] {
            let mut print = case(
                &format!("print-{i}-{n}"),
                &["-c", &format!(" printf '{fmt}' \"$@\" "), "s"],
            );
            print.args.extend(args[..n].iter().map(|s| s.to_string()));
            cases.push(print);
        }
    }
    let mut append = case(
        "append-blocks",
        &[
            "-c",
            r#"declare -A a; for p in "$@"; do a[key]+="$p"; done; printf "%s" "${a[key]}""#,
            "test",
        ],
    );
    append
        .args
        .extend(std::iter::repeat_n("x".repeat(1024), 256));
    cases.extend([
        case("bare-print", &["-c", "printf ready"]),
        Case {
            env: Some(("report", "inherited *")),
            ..case(
                "join-export",
                &["-c", r#"report="$report/bin"; /bin/sh -c 'echo "$report"'"#],
            )
        },
        Case {
            file: Some(("init", "printf(){ echo function; }\n".into())),
            env: Some(("BASH_ENV", "./init")),
            ..case("print-init", &["-c", "printf ready"])
        },
        case("print-redirect", &["-c", "printf ready >log"]),
        case(
            "print-quoted",
            &["-c", r#"printf 'a%s' 'x' '%s' "$@" "#, "t", "ok"],
        ),
        append,
        Case {
            file: Some(("report", "src/é\r\n".repeat(32768))),
            ..case("read-large", &["-c", r#"v=$(<report); printf "%s" "$v""#])
        },
        Case {
            file: Some(("report", "a".repeat(262144))),
            ..case(
                "pipe-large",
                &["-c", r#"v=$(cat <report); printf "%s" "$v""#],
            )
        },
        Case {
            stdin: "echo \"$1\"\nif true; then\n echo yes\nfi\nexit 5\n",
            ..case("stdin", &["-s", "--", "one two"])
        },
        Case {
            file: Some(("test.sh", "#!/bin/bash\necho \"$0:$1\"\nexit 9\n".into())),
            ..case("script", &["test.sh", "one two"])
        },
        case("posix", &["--posix", "-c", r#"f(){ echo "$1"; }; f hi"#]),
        case(
            "options",
            &["-eu", "-o", "pipefail", "-c", "false | true; echo BAD"],
        ),
        case("parse-only", &["-n", "-c", "echo BAD > f"]),
        Case {
            file: Some(("init", "x=read\n".into())),
            env: Some(("BASH_ENV", "$HOME/init")),
            ..case("startup", &["-c", "echo \"$x\""])
        },
        Case {
            file: Some(("init", "exit 17\n".into())),
            env: Some(("BASH_ENV", "./init")),
            ..case("startup-exit", &["-c", "echo bad"])
        },
        Case {
            stdin: "read x\ninput\necho \"$x\"\n",
            ..case("stdin-read", &["-s"])
        },
        Case {
            file: Some(("check.sh", "printf bad > side\n".into())),
            ..case("parse-script", &["-n", "check.sh"])
        },
        case("noexec-loop", &["-n", "-c", "while true; do :; done"]),
        Case {
            env: Some(("BASH_FUNC_true%%", "() { echo overridden; }")),
            ..case("startup-override", &["-c", "true"])
        },
        Case {
            file: Some(("init", "true(){ echo custom; }\n".into())),
            env: Some(("BASH_ENV", "./init")),
            ..case("startup-func", &["-c", "true"])
        },
    ]);
    cases.push(trim_combinations());
    assert_eq!(cases.len(), 274);
    cases
}

fn generated(count: usize) -> impl Iterator<Item = Case> {
    // Only data inside single quotes varies. Never generate executable shell code.
    let chars = b"ab $*?{}\"()<>!;|#~:\\-\t\n";
    let expressions = [
        r#""$v""#,
        r#""${v:-no}""#,
        r#""${#v}""#,
        r#""${v//a/z}""#,
        r#""${v%?}""#,
        "$v",
    ];
    let mut rng = Seed::new(481516);
    (0..count).map(move |i| {
        // The original generator used 53-bit fractions to sample with replacement.
        let value: String = (0..rng.below(75))
            .map(|_| {
                let hi = u64::from(rng.0.next_u32() >> 5);
                let lo = u64::from(rng.0.next_u32() >> 6);
                let x = ((hi << 26) | lo) as f64 / (1u64 << 53) as f64;
                chars[(x * chars.len() as f64) as usize] as char
            })
            .collect();
        let expression = expressions[rng.below(expressions.len())];
        let mut code = format!("v='{value}'; printf '<%s>\\n' {expression}");
        code.push_str(r#"; printf '[%s]' "${v#*:}" "${v##*:}" "${v%:*}" "${v%%:*}" "${v//ab/xy}"; t=${v:0:3}; case "$v" in *"$t"*) printf hit;; esac; printf '<%s:%s>\n' "$v/$t" "$t${v}end" "$v""#);
        code.push_str(r#"; s=$v; s="$s$t:$s"; [[ $s == *"$t"* ]] && printf '<%s>' "$s""#);
        let patterns = ["a*b", "a*b*a", "*a*b", "a*b*", "a**b", "*b*a*", "aa*aa"];
        code.push_str(&format!("; p='{}'", patterns[i % patterns.len()]));
        code.push_str(r#"; u="a${v}b"; printf '<%s>' "${u#$p}" "${u##$p}" "${u%$p}" "${u%%$p}""#);
        code.push_str(r#"; a=("$v" "$t"); a[${#v}]="$s"; printf '<%s:%s>' "${#a[@]}" "${#a[*]}""#);
        code.push_str(r#"; : > "sample-$v.rs"; printf '<%s>' sample-*.rs"#);
        code.push_str(&format!(
            r#"; printf '<%s>' "${{a[@]:{}:{}}}" "${{a[*]:{}:2}}""#,
            i % 7, i % 4, i % 9
        ));
        code.push_str(&format!(
            r#"; i={}; n={}; printf '<%s:%s>' "${{s:i:n}}" "${{#s}}"; [ -n "$v" ]"#,
            i % 95,
            i % 17
        ));
        case(&format!("quoted-{i}"), &["-c", &code])
    })
}

#[test]
fn seeded_quoted_input() {
    let first = generated(1).next().unwrap();
    assert!(first.args[1].starts_with(
        r#"v=' #;:-\|\|
?{:a~-b}";:(:)! {b:;" ~'; printf '<%s>\n' "${v%?}";"#
    ));
}

type Files = BTreeMap<PathBuf, (u32, Vec<u8>)>;

fn snapshot(home: &Path, dir: &Path, files: &mut Files) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        let meta = path.symlink_metadata()?;
        let bytes = if meta.is_file() {
            fs::read(&path)?
        } else if meta.is_symlink() {
            fs::read_link(&path)?.into_os_string().into_encoded_bytes()
        } else {
            if meta.is_dir() {
                snapshot(home, &path, files)?;
            }
            Vec::new()
        };
        files.insert(
            path.strip_prefix(home).unwrap().to_owned(),
            (meta.mode(), bytes),
        );
    }
    Ok(())
}

type Observation = (Output, Files);

async fn check(
    exe: &Path,
    c: &Case,
    disable_fusion: bool,
    with_shell: bool,
) -> io::Result<(Observation, Duration)> {
    let home = TempDir::new()?;
    if let Some((name, data)) = &c.file {
        fs::write(home.path().join(name), data)?;
    }
    let mut cmd = shell(exe, home.path());
    if with_shell {
        cmd.env("SHELL", "/bin/zsh");
    }
    if let Some((key, value)) = c.env {
        cmd.env(key, value);
    }
    if disable_fusion {
        cmd.arg("--no-fuse");
    }
    cmd.args(&c.args);
    let start = Instant::now();
    let output = run(&mut cmd, c.stdin).await?;
    let elapsed = start.elapsed();
    let mut files = Files::new();
    snapshot(home.path(), home.path(), &mut files)?;
    Ok(((output, files), elapsed))
}

async fn timings(
    cases: impl Iterator<Item = Case>,
    bash: &Path,
    jbash: &Path,
    fuse: bool,
    with_shell: bool,
    repeats: usize,
) -> io::Result<ExitCode> {
    let mut rng = Seed::new(42);
    for (index, case) in cases.enumerate() {
        for i in 0..=repeats {
            let oracle = check(bash, &case, false, with_shell);
            let candidate = check(jbash, &case, !fuse, with_shell);
            let bash_first = rng.below(2) == 0;
            let ((expected, a), (actual, b)) = if bash_first {
                (oracle.await?, candidate.await?)
            } else {
                let second = candidate.await?;
                (oracle.await?, second)
            };
            if expected != actual {
                return Err(io::Error::other(format!(
                    "{} differs at pair {i}",
                    case.label
                )));
            }
            // The warmup must agree too. Do not include fixture setup or file checks in either time.
            if i != 0 {
                let row = serde_json::json!({
                    "index": index, "case": case.label, "pair": i, "bash_first": bash_first,
                    "bash_ns": a.as_nanos(), "jbash_ns": b.as_nanos(),
                    "fuse": fuse, "with_shell": with_shell,
                });
                println!("{row}");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[tokio::test]
async fn timing_checks_the_warmup_and_the_shell_environment() {
    let bash = Path::new("/bin/bash");
    let c = case("login", &["-c", "printf '%s' \"$SHELL\""]);
    let ((output, _), _) = check(bash, &c, false, true).await.unwrap();
    assert_eq!(output.stdout, b"/bin/zsh");
    let mismatch = timings(
        [c].into_iter(),
        bash,
        Path::new("/usr/bin/false"),
        true,
        true,
        1,
    )
    .await;
    assert!(
        mismatch
            .unwrap_err()
            .to_string()
            .contains("login differs at pair 0")
    );
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> io::Result<ExitCode> {
    let options = Options::parse();
    let bash = options
        .bash
        .unwrap_or_else(|| PathBuf::from("target/oracle/bash53"))
        .canonicalize()?;
    let jbash = support::jbash("target/release/jbash");
    let cases = fixed();
    let fuzz = options.fuzz.unwrap_or(256);
    let total = cases
        .len()
        .checked_add(fuzz)
        .ok_or_else(|| io::Error::other("too many cases"))?;
    let parallel = options.jobs.unwrap_or_else(|| {
        std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).clamp(1, 4))
    });
    if !(1..=8).contains(&parallel) {
        return Err(io::Error::other(
            "--jobs accepts one to eight concurrent pairs",
        ));
    }
    let cases = cases.into_iter().chain(generated(fuzz));
    if let Some(n) = options.timings {
        if n == 0 || options.jobs.is_some_and(|jobs| jobs != 1) {
            return Err(io::Error::other(
                "--timings needs a positive count and a single pair at a time",
            ));
        }
        return timings(cases, &bash, &jbash, options.fuse, options.with_shell, n).await;
    }
    let mut results = stream::iter(cases)
        .map(|c| {
            let (bash, jbash) = (&bash, &jbash);
            async move {
                let (expected, actual) = tokio::join!(
                    check(bash, &c, false, options.with_shell),
                    check(jbash, &c, !options.fuse, options.with_shell)
                );
                if matches!((&expected, &actual), (Ok((a, _)), Ok((b, _))) if a == b) {
                    true
                } else {
                    eprintln!(
                        "{}: {:.350} != {:.350}",
                        c.label,
                        format!("{expected:?}"),
                        format!("{actual:?}")
                    );
                    false
                }
            }
        })
        .buffer_unordered(parallel);
    let mut passed = 0;
    while let Some(ok) = results.next().await {
        passed += usize::from(ok);
    }
    println!(
        "{passed}/{total} exact matches ({} cases, {fuzz} generated)",
        total - fuzz
    );
    Ok(ExitCode::from(u8::from(passed != total)))
}
