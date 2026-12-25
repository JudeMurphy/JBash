//! Measure a round trip at a time, including process launch and protocol overhead.
use nix::libc;
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::Barrier,
    thread,
    time::Instant,
};

const SCRIPT: &str = r#"for path in src/main.rs src/cli.rs src/session.rs Cargo.toml; do [ -f "$path" ] && printf '%s\n' "${path##*/}" || exit 1; done"#;
const EXPECT: &str = "main.rs\ncli.rs\nsession.rs\nCargo.toml\n";
const BIN: &str = "target/universal/jbash";
const COUNT: usize = 16;
const ROUNDS: usize = 5;

#[derive(Default)]
struct Batch {
    started: Option<Instant>,
    ended: Option<Instant>,
    first: Vec<f64>,
    rest: Vec<f64>,
    cpu: f64,
    rss: f64,
    elapsed: f64,
}

fn finish(mut child: Child, batch: &mut Batch) {
    let mut status = 0;
    let mut usage = std::mem::MaybeUninit::uninit();
    let pid = child.id() as i32;
    loop {
        // SAFETY: These are independent children. Each thread waits once for its own PID.
        if unsafe { libc::wait4(pid, &mut status, 0, usage.as_mut_ptr()) } == pid {
            break;
        }
        assert_eq!(
            std::io::Error::last_os_error().kind(),
            std::io::ErrorKind::Interrupted
        );
    }
    assert_eq!(status, 0);
    // SAFETY: Successful wait4 initialized the full rusage structure.
    let usage = unsafe { usage.assume_init() };
    let ms = |t: libc::timeval| t.tv_sec as f64 * 1000.0 + t.tv_usec as f64 / 1000.;
    batch.cpu += ms(usage.ru_utime) + ms(usage.ru_stime);
    batch.rss = batch.rss.max(usage.ru_maxrss as f64 / 1048576.);
    assert_eq!(child.stderr.take().unwrap().read(&mut [0]).unwrap(), 0);
}

fn worker(path: &str, persistent: bool, reads: bool, lib: &str, gate: &Barrier) -> Batch {
    let mut batch = Batch::default();
    let framed = path == BIN && persistent;
    let mut cmd = Command::new(path);
    cmd.env_clear()
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", std::env::current_dir().unwrap())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if reads {
        cmd.stdin(Stdio::piped());
        if framed {
            cmd.args(["--session", "--jcore", lib]);
        }
    } else if persistent {
        cmd.stdin(Stdio::piped())
            .arg(if framed { "--session" } else { "-s" });
    } else {
        cmd.stdin(Stdio::null()).args(["-c", SCRIPT]);
    }
    let request = if reads {
        json!({"id":1,"reads":[["head","-n","1","src/main.rs"]]}).to_string()
    } else if framed {
        json!({"id":1,"script":SCRIPT}).to_string()
    } else {
        SCRIPT.to_string()
    } + "\n";
    gate.wait();
    let started = Instant::now();
    let mut session = None;
    for i in 0..COUNT {
        let t = if i == 0 { started } else { Instant::now() };
        let (child, stdout) = session.get_or_insert_with(|| {
            let mut c = cmd.spawn().unwrap();
            let out = BufReader::new(c.stdout.take().unwrap());
            (c, out)
        });
        if persistent || reads {
            child
                .stdin
                .as_mut()
                .unwrap()
                .write_all(request.as_bytes())
                .unwrap();
        }
        if framed || reads {
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            let row: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(row["id"], 1);
            if reads {
                assert_eq!(
                    row,
                    json!({"id":1,"results":[{"out":"mod cli;\n","status":0}]})
                );
            } else {
                assert_eq!(row["status"], 0);
                assert_eq!(row["stdout"], EXPECT);
                assert_eq!(row["stderr"], "");
            }
        } else {
            let mut result = [0; EXPECT.len()];
            stdout.read_exact(&mut result).unwrap();
            assert_eq!(&result[..], EXPECT.as_bytes());
        }
        if !persistent || i + 1 == COUNT {
            let (mut child, mut out) = session.take().unwrap();
            drop(child.stdin.take());
            assert_eq!(out.read(&mut [0]).unwrap(), 0);
            finish(child, &mut batch);
        }
        let series = if i == 0 {
            &mut batch.first
        } else {
            &mut batch.rest
        };
        series.push(t.elapsed().as_secs_f64() * 1000.);
    }
    batch.started = Some(started);
    batch.ended = Some(Instant::now());
    batch
}

fn main() {
    println!(
        "shell,mode,agents,rounds,requests,seconds,requests_per_sec,first_median_ms,subsequent_p95_ms,cpu_ms_per_request,average_cores,peak_child_mib"
    );
    let mut modes = vec![
        ("jbash", BIN, true),
        ("mac-bash", "/bin/bash", true),
        ("dash", "/bin/dash", true),
        ("jbash", BIN, false),
        ("mac-bash", "/bin/bash", false),
        ("dash", "/bin/dash", false),
    ];
    let dir = std::env::args().nth(1).unwrap_or_default();
    let lib = format!("{dir}/libjcore.dylib");
    let agent = format!("{dir}/jutils-agent");
    if !dir.is_empty() {
        assert!(std::path::Path::new(&dir).is_absolute());
        modes.extend([
            ("jbash-head", BIN, true),
            ("jutils-head", agent.as_str(), true),
            ("jutils-head", agent.as_str(), false),
        ]);
    }
    for agents in [1, 8, 16, 30, 100] {
        let mut batches: Vec<_> = (0..modes.len()).map(|_| Batch::default()).collect();
        for round in 0..=ROUNDS {
            for i in 0..modes.len() {
                let idx = (i + round) % modes.len();
                let (name, path, persistent) = modes[idx];
                let reads = name.ends_with("-head");
                let gate = Barrier::new(agents);
                let mut first = None;
                let mut last = None;
                let batch = &mut batches[idx];
                thread::scope(|scope| {
                    let handles: Vec<_> = (0..agents)
                        .map(|_| scope.spawn(|| worker(path, persistent, reads, &lib, &gate)))
                        .collect();
                    for handle in handles {
                        let data = handle.join().unwrap();
                        if round > 0 {
                            first = Some(
                                first
                                    .unwrap_or(data.started.unwrap())
                                    .min(data.started.unwrap()),
                            );
                            last = last.max(data.ended);
                            batch.cpu += data.cpu;
                            batch.rss = batch.rss.max(data.rss);
                            batch.first.extend(data.first);
                            batch.rest.extend(data.rest);
                        }
                    }
                });
                if round > 0 {
                    batch.elapsed += last.unwrap().duration_since(first.unwrap()).as_secs_f64();
                }
            }
        }
        for ((name, _, persistent), mut batch) in modes.iter().zip(batches) {
            batch.first.sort_by(f64::total_cmp);
            batch.rest.sort_by(f64::total_cmp);
            let n = COUNT * agents * ROUNDS;
            let mode = if *persistent { "persistent" } else { "fresh" };
            println!(
                "{name},{mode},{agents},{ROUNDS},{n},{:.6},{:.1},{:.4},{:.4},{:.4},{:.2},{:.3}",
                batch.elapsed,
                n as f64 / batch.elapsed,
                batch.first[batch.first.len() / 2],
                batch.rest[(batch.rest.len() * 95).div_ceil(100) - 1],
                batch.cpu / n as f64,
                batch.cpu / 1000. / batch.elapsed,
                batch.rss
            );
        }
        modes.rotate_left(1);
    }
}
