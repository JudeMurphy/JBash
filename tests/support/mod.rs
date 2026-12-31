mod temp;
pub use temp::TempDir;

use nix::{
    sys::{
        resource::{Resource, setrlimit},
        signal::{Signal, killpg},
    },
    unistd::{Pid, setsid},
};
use std::{
    env, io,
    path::{Path, PathBuf},
    process::{Output, Stdio},
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    process::{Child, Command},
    time::timeout,
};

pub fn jbash(default: &str) -> PathBuf {
    PathBuf::from(env::var_os("JBASH").unwrap_or_else(|| default.into()))
        .canonicalize()
        .expect("build JBash or set JBASH")
}

pub fn shell(exe: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(exe);
    cmd.current_dir(home)
        .env_clear()
        .env("HOME", home)
        .env("TMPDIR", home)
        .env("PWD", home)
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("TERM", "dumb")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let isolate = || {
        // Should the tests themselves be killed, then an endless loop ends anyway.
        setrlimit(Resource::RLIMIT_CPU, 60, 60)?;
        setsid()?;
        Ok(())
    };
    // SAFETY: Both are async-signal-safe. Isolate the shell and its descendants.
    unsafe { cmd.pre_exec(isolate) };
    cmd
}

/// Ends a shell and all it started, unless it has ended. A test that fails drops the others it
/// runs at the same time, and an endless loop among them must not go on.
pub struct Group(pub Option<Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = killpg(group, Signal::SIGKILL);
        }
    }
}

pub async fn finish(child: Child, seconds: u64) -> io::Result<Output> {
    let mut group = Group(Some(Pid::from_raw(child.id().unwrap() as i32)));
    match timeout(Duration::from_secs(seconds), child.wait_with_output()).await {
        Ok(result) => {
            group.0 = None;
            result
        }
        Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "shell timed out")),
    }
}

pub async fn run(cmd: &mut Command, input: &str) -> io::Result<Output> {
    let mut child = cmd.spawn()?;
    if !input.is_empty() {
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .await?;
    }
    // Only an end for what hangs. On a busy Mac `git init` alone has taken 5 seconds.
    finish(child, 20).await
}
