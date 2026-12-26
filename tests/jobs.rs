//! Background jobs and subshells against the system's Bash: a job that failed must never read
//! as a success, and nothing may wait for ever.
mod support;
use std::{io, path::Path};
use support::{TempDir, run, shell};
use tokio::process::Command;

fn jbash(home: &Path) -> Command {
    shell(&support::jbash(env!("CARGO_BIN_EXE_jbash")), home)
}

/// Runs each script in both shells, all at the same time, since most of them wait.
async fn like_bash(codes: &[&str]) -> io::Result<()> {
    let checks = codes.iter().map(|code| async move {
        let (here, there) = (TempDir::new()?, TempDir::new()?);
        let bash = Path::new("/bin/bash");
        let named = |err: io::Error| io::Error::new(err.kind(), format!("{err}: {code}"));
        let (mut ours, mut bash) = (jbash(here.path()), shell(bash, there.path()));
        let ours = run(ours.args(["-c", code]), "").await.map_err(named)?;
        let bash = run(bash.args(["-c", code]), "").await.map_err(named)?;
        assert_eq!(
            (String::from_utf8_lossy(&ours.stdout), ours.status),
            (String::from_utf8_lossy(&bash.stdout), bash.status),
            "{code}"
        );
        io::Result::Ok(())
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}

/// The builtin reads on the shell's own thread. The command it reads from needs another one.
#[tokio::test]
async fn builtins_read_from_process_substitutions() -> io::Result<()> {
    like_bash(&[
        "read -r l < <(echo hi); echo \"$l\"",
        "read -r l < <(sleep 0.1; /bin/echo late); echo \"$l\"",
        "while read -r l; do echo \"<$l>\"; done < <(printf 'a\\nb\\n')",
        "while read -r l; do echo \"<$l>\"; done < <(/bin/ls -d / | head -2)",
        "while read -r a; do read -r b < <(echo \"$a\" | tr a-z A-Z); echo \"$b\"; done < <(printf 'x\\ny\\n')",
        "f() { read -r l < <(cat); echo \"$l\"; }; echo in | f",
        "x=$(read -r l < <(echo deep); echo \"$l\"); echo \"$x\"",
        "read -r l < <(read -r m < <(echo two); echo \"$m\"); echo \"$l\"",
        "cat <(echo a) <(echo b); diff <(echo a) <(echo a) && echo same",
    ])
    .await?;

    // Bash 3.2 has no mapfile.
    let tmp = TempDir::new()?;
    let code = "mapfile -t a < <(printf 'a\\nb\\n'); echo ${#a[@]}";
    let ours = run(jbash(tmp.path()).args(["-c", code]), "").await?;
    assert_eq!(ours.stdout, b"2\n");
    Ok(())
}
