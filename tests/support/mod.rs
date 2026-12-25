mod temp;
pub use temp::TempDir;

use nix::{
    sys::signal::{Signal, killpg},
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
    // SAFETY: setsid is async-signal-safe. Isolate the shell and its descendants.
    unsafe { cmd.pre_exec(|| setsid().map(|_| ()).map_err(Into::into)) };
    cmd
}

pub async fn finish(child: Child, seconds: u64) -> io::Result<Output> {
    let group = Pid::from_raw(child.id().unwrap() as i32);
    let mut output = std::pin::pin!(child.wait_with_output());
    match timeout(Duration::from_secs(seconds), &mut output).await {
        Ok(result) => result,
        Err(_) => {
            let _ = killpg(group, Signal::SIGKILL);
            Err(io::Error::new(io::ErrorKind::TimedOut, "shell timed out"))
        }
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
    finish(child, 5).await
}
