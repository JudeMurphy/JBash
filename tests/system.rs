//! Exercise native Darwin processes, signal handling and a real controlling terminal.
mod support;

use nix::{
    fcntl::{FcntlArg, FdFlag, fcntl},
    libc,
    poll::{PollFd, PollFlags, poll},
    pty::openpty,
    sys::{
        resource::{Resource, setrlimit},
        signal::{Signal, killpg},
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
        let pty = openpty(None, None)?;
        for fd in [&pty.slave, &pty.master] {
            fcntl(fd, FcntlArg::F_SETFD(FdFlag::FD_CLOEXEC))?;
        }
        let mut cmd = jbash(home);
        cmd.arg("-i")
            .env("TERM", "xterm-256color")
            .stdin(pty.slave.try_clone()?)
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
        })
    }

    fn until(&mut self, marker: &[u8]) -> io::Result<()> {
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut bytes = Vec::new();
        let mut buf = [0; 16384];
        while Instant::now() < deadline {
            let mut fd = [PollFd::new(self.master.as_fd(), PollFlags::POLLIN)];
            if poll(&mut fd, 50u16)? == 0 {
                continue;
            }
            let n = self.master.read(&mut buf)?;
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&buf[..n]);
            if bytes.windows(marker.len()).any(|s| s == marker) {
                return Ok(());
            }
            if bytes.len() > 1024 {
                bytes.drain(..bytes.len() - 1024);
            }
        }
        panic!("missing {marker:?} in {}", String::from_utf8_lossy(&bytes));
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
