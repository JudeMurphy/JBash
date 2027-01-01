//! Exercise native Darwin processes, signal handling and a real controlling terminal.
mod support;

use nix::{
    errno::Errno,
    fcntl::{FcntlArg, FdFlag, fcntl},
    libc,
    poll::{PollFd, PollFlags, poll},
    pty::openpty,
    sys::{
        resource::{Resource, setrlimit},
        signal::{Signal, kill, killpg},
        termios::{LocalFlags, Termios, tcgetattr},
    },
    unistd::{Pid, getpgrp, tcgetpgrp},
};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::MetadataExt, process::ExitStatusExt},
    },
    path::Path,
    process::ExitStatus,
    time::{Duration, Instant},
};
use support::{TempDir, finish, run, shell};
use tokio::{
    io::AsyncReadExt,
    process::{Child, Command},
    time::{sleep, timeout},
};

fn jbash(home: &Path) -> Command {
    shell(&support::jbash(env!("CARGO_BIN_EXE_jbash")), home)
}

struct Terminal {
    child: Child,
    master: File,
    /// The settings that the shell has found.
    before: Termios,
}

impl Drop for Terminal {
    fn drop(&mut self) {
        if self.child.id().is_some() {
            // The foreground job may be in a separate process group.
            if let Ok(fg) = tcgetpgrp(&self.master)
                && fg.as_raw() > 0
                && fg != getpgrp()
            {
                let _ = killpg(fg, Signal::SIGKILL);
            }
            let _ = self.child.start_kill();
        }
    }
}

impl Terminal {
    fn open(home: &Path) -> io::Result<Self> {
        let mut cmd = jbash(home);
        cmd.arg("-i").env("TERM", "xterm-256color");
        Self::start(cmd)
    }

    fn start(mut cmd: Command) -> io::Result<Self> {
        let pty = openpty(None, None)?;
        for fd in [&pty.slave, &pty.master] {
            fcntl(fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
        }
        let before = tcgetattr(&pty.master)?;
        cmd.stdin(pty.slave.try_clone()?)
            .stdout(pty.slave.try_clone()?)
            .stderr(pty.slave);
        // SAFETY: issue only the controlling terminal ioctl after setsid and descriptor setup.
        unsafe {
            cmd.pre_exec(|| {
                if libc::ioctl(0, libc::TIOCSCTTY.into(), 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        Ok(Self {
            child: cmd.spawn()?,
            master: pty.master.into(),
            before,
        })
    }

    /// Whether there is something new on the screen within this time, unless a shell of another test
    /// ends meanwhile.
    fn shows_more(&self, ms: u16) -> io::Result<bool> {
        let mut fd = [PollFd::new(self.master.as_fd(), PollFlags::POLLIN)];
        match poll(&mut fd, ms) {
            Err(Errno::EINTR) => Ok(false),
            count => Ok(count? > 0),
        }
    }

    fn until(&mut self, marker: &[u8]) -> io::Result<()> {
        const OFF: &[u8] = b"\x1b[?2004l\r";
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut bytes = Vec::new();
        let mut buf = [0; 16384];
        while Instant::now() < deadline {
            if !self.shows_more(50)? {
                continue;
            }
            let n = self.master.read(&mut buf)?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            // What a command prints comes behind the end of the editor's request to mark pastes.
            if let Some(at) = bytes.windows(OFF.len()).position(|s| s == OFF) {
                bytes.drain(at..at + OFF.len());
            }
            if bytes.windows(marker.len()).any(|s| s == marker) {
                return Ok(());
            }
            if bytes.len() > 1024 {
                bytes.drain(..bytes.len() - 1024);
            }
        }
        panic!("missing {marker:?} in {}", String::from_utf8_lossy(&bytes));
    }

    /// Waits until a job has the terminal.
    async fn job_runs(&self) -> io::Result<()> {
        let shell = self.child.id().map(|id| id as i32);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Some(tcgetpgrp(&self.master)?.as_raw()) == shell {
            assert!(Instant::now() < deadline, "no job has the terminal");
            sleep(Duration::from_millis(2)).await;
        }
        Ok(())
    }

    fn command(&mut self, keys: &[u8], expected: &str) -> io::Result<()> {
        self.master.write_all(keys)?;
        self.master.write_all(b"\r")?;
        self.until(format!("\r\n{expected}\r\n").as_bytes())
    }
}

#[tokio::test]
async fn default_prompt_tracks_directory() -> io::Result<()> {
    let tmp = TempDir::new()?;
    fs::create_dir(tmp.path().join("my project"))?;
    let mut t = Terminal::open(tmp.path())?;
    t.until(tmp.path().as_os_str().as_bytes())?;
    t.master.write_all(b"cd 'my project'\r")?;
    t.until(tmp.path().join("my project").as_os_str().as_bytes())
}

#[tokio::test]
async fn terminal() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let home = tmp.path();
    File::create(home.join("unique-file"))?;
    fs::write(home.join(".bashrc"), "PS1='READY> '\nalias show='echo'\n")?;
    let mut t = Terminal::open(home)?;
    t.until(b"READY> ")?;
    t.command(b"show editedX\x7f", "edited")?;
    t.command(b"\x1b[A", "edited")?;
    t.command(b"echo unique-\t", "unique-file")?;
    t.master.write_all(b"/bin/sleep 6\r")?;
    t.until(b"\r\n")?;
    sleep(Duration::from_millis(100)).await;
    t.master.write_all(b"\x1a")?;
    t.until(b"Stopped")?;
    t.master.write_all(b"fg\r")?;
    sleep(Duration::from_millis(150)).await;
    t.master.write_all(b"\x03")?;
    t.until(b"READY> ")?;
    t.command(b"echo status=$?", "status=130")?;
    t.master.write_all(b"exit 5\r")?;
    assert_eq!(
        timeout(Duration::from_secs(3), t.child.wait())
            .await??
            .code(),
        Some(5)
    );
    let history = home.join(".jbash_history");
    assert!(fs::read_to_string(&history)?.contains("show edited"));
    assert_eq!(history.metadata()?.mode() & 0o077, 0);
    Ok(())
}

/// `fg` gave a background pipeline no terminal: Ctrl-C ended the shell instead, and `kill %1` left the
/// programs running.
#[tokio::test]
async fn a_background_pipeline_comes_to_the_foreground() -> io::Result<()> {
    let tmp = TempDir::new()?;
    fs::write(tmp.path().join(".bashrc"), "PS1='READY> '\n")?;
    let mut t = Terminal::open(tmp.path())?;
    t.until(b"READY> ")?;
    t.master.write_all(b"/bin/sleep 9 | /bin/sleep 9 &\r")?;
    t.until(b"[1]+")?;
    for (key, status) in [(b"\x1a", "status=146"), (b"\x03", "status=130")] {
        t.master.write_all(b"fg\r")?;
        t.until(b"/bin/sleep 9\r\n")?;
        t.job_runs().await?;
        t.master.write_all(key)?;
        t.until(b"/bin/sleep 9\r\n")?;
        t.command(b"echo status=$?", status)?;
    }
    t.master.write_all(b"/bin/sleep 9 | /bin/sleep 9 &\r")?;
    t.until(b"[1]+")?;
    t.command(
        b"p=\"$(jobs -p) $!\"; kill %1; wait; echo status=$?",
        "status=0",
    )?;
    t.command(b"kill -0 $p 2>/dev/null; echo gone=$?", "gone=1")
}

/// Ctrl-Z did nothing to a pipeline with a part that the shell runs itself, such as
/// `ls | while read x; do sleep 2; done`, `printf 'a\n' | less` or `{ sleep 2; } | cat`.
#[tokio::test]
async fn ctrl_z_stops_pipelines_with_shell_code() -> io::Result<()> {
    let tmp = TempDir::new()?;
    fs::write(tmp.path().join(".bashrc"), "PS1='READY> '\n")?;
    let mut t = Terminal::open(tmp.path())?;
    t.until(b"READY> ")?;
    // A key right before a program starts can be lost, in Bash too. So the program itself says go.
    let program = "/bin/sh -c 'echo \"g\"o >&2; while :; do :; done'";
    for line in [
        format!("/bin/echo a | while read x; do {program}; done"),
        format!("echo a | {program}"),
        format!("{{ {program}; }} | /bin/cat"),
        format!("(:; {program})"),
        format!("{program} </dev/null"),
    ] {
        t.master.write_all(line.as_bytes())?;
        t.master.write_all(b"\r")?;
        t.until(b"\ngo\r\n")?;
        t.job_runs().await?;
        t.master.write_all(b"\x1a")?;
        t.until(b"READY> ")?;
        t.command(b"echo $?; jobs | /usr/bin/grep -c Stopped", "146\r\n1")?;
        t.master.write_all(b"fg\r")?;
        t.until(b"while")?;
        t.job_runs().await?;
        t.master.write_all(b"\x03")?;
        t.until(b"READY> ")?;
        t.command(b"echo $? $(jobs -p)", "130")?;
    }
    Ok(())
}

/// `if sleep 5; then …; else echo no; fi` ended with Ctrl-C, where Bash runs the other part.
#[tokio::test]
async fn ctrl_c_makes_the_condition_of_an_if_false() -> io::Result<()> {
    after_ctrl_c("if /bin/sleep 30; then echo yes; else echo 'n'o; fi", "no").await
}

/// Ctrl-C ran no ERR handler.
#[tokio::test]
async fn ctrl_c_runs_the_err_handler() -> io::Result<()> {
    after_ctrl_c("trap 'echo \"e\"rr $?' ERR; /bin/sleep 30", "err 130").await
}

/// Presses Ctrl-C while the program of this line runs, and waits for what it prints then.
async fn after_ctrl_c(line: &str, expected: &str) -> io::Result<()> {
    let tmp = TempDir::new()?;
    fs::write(tmp.path().join(".bashrc"), "PS1='READY> '\n")?;
    let mut t = Terminal::open(tmp.path())?;
    t.until(b"READY> ")?;
    t.master.write_all(line.as_bytes())?;
    t.master.write_all(b"\r")?;
    t.until(b"\r\n")?;
    t.job_runs().await?;
    t.master.write_all(b"\x03")?;
    t.until(format!("{expected}\r\n").as_bytes())
}

/// The lines of a pasted text ran at once, and control characters in it were keys.
#[tokio::test]
async fn pasted_lines_wait_for_return() -> io::Result<()> {
    let tmp = TempDir::new()?;
    fs::write(tmp.path().join(".bashrc"), "PS1='READY> '\n")?;
    let mut t = Terminal::open(tmp.path())?;
    t.until(b"READY> ")?;
    t.master.write_all(
        b"\x1b[200~echo 'o'ne\recho 'x\x03\x04\x15y' | /usr/bin/wc -c\recho\x1b[201~ 'la'st\r",
    )?;
    // Nothing is between the lines, as all of them ran together.
    t.until(b"\r\none\r\n       6\r\nlast\r\n\x1b[?2004h")
}

/// Ctrl-C ended the shell with the line, or only one command of the line.
#[tokio::test]
async fn ctrl_c_ends_the_line_and_not_the_shell() -> io::Result<()> {
    let tmp = TempDir::new()?;
    fs::write(tmp.path().join(".bashrc"), "PS1='READY> '\n")?;
    let mut t = Terminal::open(tmp.path())?;
    t.until(b"READY> ")?;
    t.command(b"mkfifo p; echo made", "made")?;
    // Each says when it is ready. The quotes keep the typed line from looking the same.
    for line in [
        "echo 'g'o; x=$(sleep 30); echo no",
        "echo 'g'o; sleep 30; echo no",
        "echo 'g'o; while :; do :; done; echo no",
        "echo 'g'o; while :; do echo x; done >/dev/null; echo no",
        "echo 'g'o; read x; echo no",
        "echo 'g'o; select x in a b; do echo $x; done; echo no",
        "sleep 30 & echo 'g'o; wait; echo no",
        "echo 'g'o; cat < p; echo no",
        "echo 'g'o; cat < <(sleep 30); echo no",
        "/bin/ls / | { read x; echo 'g'o >&2; sleep 30; } | sort; echo no",
        "{ echo 'g'o >&2; read x; echo no; } | cat; echo no",
        "f() { local PS1=f; echo 'g'o; sleep 30; }; f; echo no",
        "(trap 'echo clean >end' EXIT; echo 'g'o; sleep 30); echo no",
    ] {
        println!("{line}");
        t.master.write_all(line.as_bytes())?;
        t.master.write_all(b"\r")?;
        t.until(b"\ngo\r\n")?;
        t.master.write_all(b"\x03")?;
        t.until(b"READY> ")?;
        t.command(b"echo $? $PIPESTATUS s$SHLVL", "130 130 s1")?;
    }
    t.command(b"kill $!; wait $!; echo ended $?", "ended 143")?;
    t.command(b"cat end", "clean")?;
    // A handler decides itself.
    t.command(b"trap 'echo \"h\"it' INT; echo set", "set")?;
    t.master
        .write_all(b"echo 'g'o; read x; echo \"got $x\"\r")?;
    t.until(b"\ngo\r\n")?;
    t.master.write_all(b"\x03")?;
    t.until(b"hit\r\n")?;
    t.command(b"word", "got word")
}

/// What somebody does at a terminal.
enum Do {
    Type(&'static str),
    Send(Signal),
}

/// What to do each time the screen ends with a text.
type Steps<'a> = &'a [(&'a str, Do)];

/// Runs a script at a terminal. A step follows once the text before it is on the screen and, if that
/// ends with `! `, the script has changed the terminal. Returns the screen, how the shell ended and
/// whether the terminal is as before.
async fn at_terminal(
    exe: &Path,
    script: &str,
    steps: Steps<'_>,
) -> io::Result<(String, ExitStatus, bool)> {
    let tmp = TempDir::new()?;
    let mut cmd = shell(exe, tmp.path());
    cmd.args(["-c", script]);
    let mut t = Terminal::start(cmd)?;
    // The other side is gone once the shell has ended.
    let settings = |now: Termios| {
        // The system sets this one itself.
        let local = now.local_flags - LocalFlags::PENDIN;
        (now.input_flags, now.output_flags, local, now.control_chars)
    };
    let before = settings(t.before.clone());
    let mut steps = steps.iter().peekable();
    let (mut screen, mut seen) = (Vec::new(), 0);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let text = String::from_utf8_lossy(&screen);
        assert!(Instant::now() < deadline, "{script}: {text}");
        if t.shows_more(2)? {
            let mut buf = [0; 4096];
            let n = t.master.read(&mut buf)?;
            if n == 0 {
                break;
            }
            screen.extend_from_slice(&buf[..n]);
        } else if let Some((text, what)) = steps.peek()
            && let new = &screen[seen..]
            && let Some(at) = new.windows(text.len()).position(|s| s == text.as_bytes())
            && (!text.ends_with("! ") || settings(tcgetattr(&t.master)?) != before)
        {
            seen += at + text.len();
            match what {
                Do::Type(keys) => t.master.write_all(keys.as_bytes())?,
                Do::Send(sig) => kill(Pid::from_raw(t.child.id().unwrap() as i32), *sig)?,
            }
            steps.next();
        }
    }
    let status = timeout(Duration::from_secs(3), t.child.wait()).await??;
    let screen = String::from_utf8_lossy(&screen).into_owned();
    Ok((screen, status, settings(tcgetattr(&t.master)?) == before))
}

/// `read` took Ctrl-C as the end of the line and the script went on. A backspace took nothing away,
/// so `n`, backspace, `y` was `ny`, and `y`, backspace, `n` a yes.
#[tokio::test]
async fn a_script_reads_from_a_terminal_as_bash_does() -> io::Result<()> {
    use Do::{Send, Type};
    use Signal::{SIGHUP, SIGINT, SIGTERM};
    let ours = support::jbash(env!("CARGO_BIN_EXE_jbash"));
    #[rustfmt::skip]
    let cases: &[(&str, Steps<'_>)] = &[
        ("read -p 'x? ' x; on", &[("x? ", Type("ab")), ("ab", Type("\x03"))]),
        ("read -p 'x? ' x; on", &[("x? ", Type("ab\x7fc\n"))]),
        ("read -p 'Go on? ' x; case $x in y*) echo yes;; *) echo no;; esac", &[("Go on? ", Type("y\x7fn\n"))]),
        ("while read -p 'x? ' x; do on; done; echo end", &[("x? ", Type("a\n")), ("x? ", Type("\x03"))]),
        ("read -p 'x? ' x; on; read x; on", &[("x? ", Type("ab\x04\x04")), ("on\r\n", Type("c\n"))]),
        ("echo one; read x y; on; read -r x; on", &[("one\r\n", Type(" a  b \nc\\d\n"))]),
        ("read -t 9 -p 'x? ' x </dev/tty; on", &[("x? ", Type("ab\n"))]),
        ("trap 'echo bye' EXIT; read -p 'x? ' x; on", &[("x? ", Type("\x03"))]),
        ("trap 'echo got; exit 7' INT; read -p 'x? ' x; on", &[("x? ", Type("\x03"))]),
        ("trap 'echo got' INT; read -p 'x? ' x; on", &[("x? ", Type("a\x03")), ("got\r\n", Type("b\n"))]),
        ("trap 'echo got' TERM; read -sp 'x! ' x; on", &[("x! ", Send(SIGTERM)), ("got\r\n", Type("b\n"))]),
        // Without what is typed on the screen, or without an end of the line.
        ("read -sp 'x! ' x; on", &[("x! ", Type("ab\x7fc\n"))]),
        ("read -sp 'x! ' x; on", &[("x! ", Type("ab\x03"))]),
        ("read -sp 'x! ' x; on", &[("x! ", Send(SIGTERM))]),
        ("trap 'echo bye' EXIT; read -sp 'x! ' x; on", &[("x! ", Type("ab\x03"))]),
        ("read -n1 -p 'x! ' x; on", &[("x! ", Type("k"))]),
        ("read -n1 -p 'x! ' x; on", &[("x! ", Send(SIGHUP))]),
        ("read -sn1 -p 'x! ' x; on", &[("x! ", Type("\x03"))]),
        ("read -n 3 -p 'x! ' x; on | cat -v", &[("x! ", Type("a\x7f\x04"))]),
        ("read -d x -p 'x! ' x; on", &[("x! ", Type("a\nbx"))]),
        ("for i in 1 2; do read -sn 1 -p 'x! ' x; on; done; read x; on", &[("x! ", Type("k")), ("x! ", Type("l")), ("l] on\r\n", Type("m\n"))]),
        // Whatever the settings are: `min 0` was the end of the input, `min 5` waited for five keys,
        // and Ctrl-C was one.
        ("s=$(stty -g); stty -icanon min 0; read -n1 -p 'x! ' x; on; stty $s", &[("x! ", Type("k"))]),
        ("s=$(stty -g); stty -icanon min 5; read -n1 -p 'x! ' x; on; stty $s", &[("x! ", Type("k"))]),
        ("s=$(stty -g); stty raw; read -n1 -p 'x! ' x; stty $s; on", &[("x! ", Type("\r"))]),
        ("s=$(stty -g); trap 'stty $s' EXIT; stty raw; read -n1 -p 'x! ' x; on", &[("x! ", Type("\x03"))]),
        // The outputs are the same terminal.
        ("read -p 'x? ' x <&2; on; read -p 'y? ' x <&1; on", &[("x? ", Type("ab\n")), ("y? ", Type("c\n"))]),
        ("exec 3<&1; read -u 3 -p 'x? ' x; on; read -u 2 -p 'y? ' x; on", &[("x? ", Type("ab\n")), ("y? ", Type("c\n"))]),
        // A job that asks for the terminal has it.
        ("echo -n 'x? '; cat <&0 & wait; echo end", &[("x? ", Type("ab\n")), ("ab\r\nab\r\n", Type("\x04"))]),
    ];
    for (script, steps) in cases {
        let script = format!("on() {{ echo \"$? [$x] on\"; }}; {script}");
        // The Bash of macOS leaves the terminal without an echo when a signal ends it. 5.3 does not.
        let (screen, status, _) = at_terminal(Path::new("/bin/bash"), &script, steps).await?;
        let ours = at_terminal(&ours, &script, steps).await?;
        assert_eq!(ours, (screen, status, true), "{script}");
    }
    // What the Bash of macOS doesn't have.
    let done = ExitStatus::default();
    let interrupted = ExitStatus::from_raw(SIGINT as i32);
    #[rustfmt::skip]
    let cases: &[(&str, Steps<'_>, &str, ExitStatus)] = &[
        ("read -st .05 -p 'x! ' x; echo $?", &[], "x! 142\r\n", done),
        ("TMOUT=.05; read -p 'x? ' x; echo $?", &[], "x? 142\r\n", done),
        ("echo -n 'x? '; mapfile -t a; echo \"[${a[*]}]\"", &[("x? ", Type("a\x7fb\nc\n\x04"))], "x? a\x08 \x08b\r\nc\r\n^D\x08\x08[b c]\r\n", done),
        ("echo -n 'x? '; mapfile -t a; echo on", &[("x? ", Type("a\n")), ("a\r\n", Type("\x03"))], "x? a\r\n^C", interrupted),
        // Others don't, where in Bash they wait for keys.
        ("cat & cat | cat & { cat & wait; } <&0; echo end", &[], "end\r\n", done),
    ];
    for (script, steps, screen, status) in cases {
        let ours = at_terminal(&ours, script, steps).await?;
        assert_eq!(ours, (screen.to_string(), *status, true), "{script}");
    }
    Ok(())
}

#[tokio::test]
async fn cancel_group() -> io::Result<()> {
    let tmp = TempDir::new()?;
    for sig in [Signal::SIGINT, Signal::SIGTERM] {
        let mut child = jbash(tmp.path())
            .args(["-c", "echo ready; /bin/sleep 6; touch bad"])
            .spawn()?;
        let mut ready = [0; 6];
        timeout(
            Duration::from_secs(3),
            child.stdout.as_mut().unwrap().read_exact(&mut ready),
        )
        .await??;
        assert_eq!(&ready, b"ready\n");
        sleep(Duration::from_millis(80)).await;
        killpg(Pid::from_raw(child.id().unwrap() as i32), sig)?;
        let out = finish(child, 2).await?;
        assert!(out.stdout.is_empty() && out.stderr.is_empty(), "{out:?}");
        assert_eq!(out.status.signal(), Some(sig as i32));
        assert!(!tmp.path().join("bad").exists());
    }
    Ok(())
}

#[tokio::test]
async fn descriptor_budget() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let mut cmd = jbash(tmp.path());
    // SAFETY: change only the child's descriptor limit before exec.
    unsafe {
        cmd.pre_exec(|| setrlimit(Resource::RLIMIT_NOFILE, 64, 64).map_err(Into::into));
    }
    let code = r#"set -e
        for ((i=0; i<150; i++)); do
          printf x > f
          cat < f | cat > g
          test "$( <g )" = x
          exec 8>>h
          printf y >&8
          exec 8>&-
        done
        cat g h"#;
    let out = finish(cmd.args(["-c", code]).spawn()?, 10).await?;
    assert!(out.status.success() && out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, format!("x{}", "y".repeat(150)).as_bytes());
    Ok(())
}

#[tokio::test]
async fn parallel() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let code = r#"echo "$1" > f; cat f | tr -d "\n"; /usr/bin/false & wait "$!""#;
    let sessions = (0..30).map(|i| {
        let home = tmp.path().join(i.to_string());
        async move {
            fs::create_dir(&home)?;
            let out = run(jbash(&home).args(["-c", code, "test", &i.to_string()]), "").await?;
            assert_eq!(out.status.code(), Some(1));
            assert_eq!(out.stdout, i.to_string().as_bytes());
            assert!(out.stderr.is_empty(), "{out:?}");
            Ok::<_, io::Error>(())
        }
    });
    for result in futures::future::join_all(sessions).await {
        result?;
    }
    Ok(())
}

#[tokio::test]
async fn script_and_environment_errors() -> io::Result<()> {
    let tmp = TempDir::new()?;
    for (args, code) in [
        (&["missing.sh"][..], 127),
        (&["."], 126),
        (&["-c", "nosuchcommand"], 127),
        (&["-c", "echo \""], 2),
    ] {
        let out = run(jbash(tmp.path()).args(args), "").await?;
        assert_eq!(out.status.code(), Some(code));
        assert!(out.stdout.is_empty() && !out.stderr.is_empty(), "{out:?}");
    }
    let invalid = OsStr::from_bytes(b"\xff");
    let out = run(jbash(tmp.path()).arg("-c").arg(invalid), "").await?;
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty() && !out.stderr.is_empty());
    let out = run(
        jbash(tmp.path()).args(["-c", "true"]).env("BAD", invalid),
        "",
    )
    .await?;
    assert_eq!(out.status.code(), Some(1));
    Ok(())
}

#[tokio::test]
async fn startup_exit() -> io::Result<()> {
    let tmp = TempDir::new()?;
    for (name, flag) in [(".bashrc", "-i"), (".bash_profile", "-l")] {
        fs::write(tmp.path().join(name), "exit 19\n")?;
        let out = run(jbash(tmp.path()).args([flag, "-c", "echo bad"]), "").await?;
        assert_eq!(out.status.code(), Some(19));
        assert!(out.stdout.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn setup_file_serves_only_the_outer_command() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let file = tmp.path().join("agent.sh");
    let setup = "H=/tmp/h L='a b'; export X=1; go() { echo \"go $1\"; }; list=(1 \"2 3\")\n\
        if [ -e STOP ]; then echo stopped >&2; exit 77; fi\n";
    fs::write(&file, setup)?;
    let with = |args: &[&str]| {
        let mut cmd = jbash(tmp.path());
        cmd.env("JBASH_ENV", &file).args(args);
        cmd
    };

    // The same values, arguments and status as inline.
    let code = "echo \"$H|$L|$X|${list[1]}|$0|$*\"; go now; false";
    let inline = format!("{setup}{code}");
    let ours = run(&mut with(&["-c", code, "name", "a", "b c"]), "").await?;
    let bash = run(
        jbash(tmp.path()).args(["-c", &inline, "name", "a", "b c"]),
        "",
    )
    .await?;
    assert_eq!(ours, bash);
    assert_eq!(ours.stdout, b"/tmp/h|a b|1|2 3|name|a b c\ngo now\n");

    // Nothing the command starts sees the variable or the file.
    let exe = env!("CARGO_BIN_EXE_jbash");
    for child in [
        "/usr/bin/env",
        "/usr/bin/env | /bin/cat",
        "exec /usr/bin/env",
        "/bin/bash -c 'echo \"[$H]\"; env'",
        &format!("{exe} -c 'echo \"[$H]\"; env'"),
    ] {
        let out = run(&mut with(&["-c", child]), "").await?;
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success() && text.contains("X=1"), "{out:?}");
        assert!(
            !text.contains("JBASH_ENV") && !text.contains("/tmp/h"),
            "{out:?}"
        );
    }

    // Only `-c` reads it, and a script it does not reach passes nothing on either.
    fs::write(tmp.path().join("script"), "echo \"[$H]\"; /usr/bin/env\n")?;
    for (args, input) in [
        (&["script"][..], ""),
        (&["-s"], "echo \"[$H]\"; /usr/bin/env\n"),
    ] {
        let out = run(&mut with(args), input).await?;
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            text.starts_with("[]\n") && !text.contains("JBASH_ENV"),
            "{out:?}"
        );
    }

    // An empty value is no file. The simplest commands read the file as well.
    let out = run(
        jbash(tmp.path())
            .env("JBASH_ENV", "")
            .args(["-c", "echo ok"]),
        "",
    )
    .await?;
    assert_eq!(out.stdout, b"ok\n");
    fs::write(tmp.path().join("STOP"), "")?;
    for code in ["touch ran", "true", ":", "echo ran", "printf ran"] {
        let out = run(&mut with(&["-c", code]), "").await?;
        assert_eq!(out.status.code(), Some(77), "{code}");
        assert!(
            out.stdout.is_empty() && out.stderr == b"stopped\n",
            "{out:?}"
        );
    }

    // Without its file the command does not run.
    fs::write(tmp.path().join("bad.sh"), "H=1\nif then\n")?;
    for (path, code) in [("missing.sh", 127), (".", 126), ("bad.sh", 2)] {
        for command in ["touch ran", "true"] {
            let mut cmd = jbash(tmp.path());
            let out = run(cmd.env("JBASH_ENV", path).args(["-c", command]), "").await?;
            assert_eq!(out.status.code(), Some(code), "{path} {command}");
            assert!(out.stdout.is_empty() && !out.stderr.is_empty(), "{out:?}");
        }
    }
    assert!(!tmp.path().join("ran").exists());
    Ok(())
}

#[tokio::test]
async fn startup() -> io::Result<()> {
    let tmp = TempDir::new()?;
    for (name, code) in [
        (".bash_profile", "echo login\n"),
        (".bashrc", "echo rc\n"),
        ("custom", "echo custom\n"),
    ] {
        fs::write(tmp.path().join(name), code)?;
    }
    for (args, prefix) in [
        (&["--login"][..], "login\n"),
        (&["--noprofile", "-l"], ""),
        (&["--norc", "-i"], ""),
        (&["--rcfile", "custom", "-i"], "custom\n"),
    ] {
        let out = run(jbash(tmp.path()).args(args).args(["-c", "echo done"]), "").await?;
        assert!(out.status.success(), "{out:?}");
        assert_eq!(out.stdout, format!("{prefix}done\n").as_bytes());
    }
    Ok(())
}
