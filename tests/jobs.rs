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

#[tokio::test]
async fn background_jobs_report_their_status() -> io::Result<()> {
    like_bash(&[
        // Whatever the job is, `$!` names it and `wait` gives its status.
        "(sleep 0.1; exit 3) & wait $!; echo $?",
        "{ sleep 0.1; false; } & wait $!; echo $?",
        "f() { return 4; }; f & wait $!; echo $?",
        "sh -c 'exit 5' >/dev/null 2>&1 & wait $!; echo $?",
        "X=1 sh -c 'exit $((X+5))' & wait $!; echo $?",
        "s=/bin/sh; $s -c 'exit 5' & wait $!; echo $?",
        "true && false & wait $!; echo $?",
        "sleep 0.1 | (exit 6) & wait $!; echo $?",
        "set -o pipefail; (exit 3) | cat & wait $!; echo $?",
        "nosuchcommand 2>/dev/null & wait $!; echo $?",
        "/bin/ls >/nonexistent/file 2>/dev/null & wait $!; echo $?",
        "(sh -c 'kill -9 $$') & wait $!; echo $?",
        "(exec sh -c 'exit 8') & wait $!; echo $?",
        "(set -e; false; echo no) & wait $!; echo $?",
        "(exit 3) >log 2>&1 & wait $!; echo $?",
        "exec 3>&1; (echo hi >&3; exit 2) & wait $!; echo $?",
        "trap 'echo bye' EXIT; sh -c 'exit 5' & wait $!; echo $?",
        // Several jobs, ended jobs, and waiting twice.
        "(exit 3) & a=$!; (exit 4) & b=$!; wait $a; echo $?; wait $b; echo $?; wait $a $b; echo $?; [ $a != $b ] && echo two",
        "(exit 3) & p=$!; sleep 0.1; wait $p; echo $?; wait $p; echo $?",
        "for i in 1 2 3; do (exit $i) & P=\"$P $!\"; done; for p in $P; do wait $p; echo $?; done",
        "(exit 3) & wait %1; echo $?; wait %1 2>/dev/null; echo $?",
        "(exit 3) & wait; echo $?; wait $! 2>/dev/null; echo $?",
        "(exit 3) & [ \"$(jobs -p)\" = $! ] && echo same",
        "wait 1 2>/dev/null; echo $?; wait abc 2>/dev/null; echo $?; wait '' 2>/dev/null; echo $?",
        // Where the status counts.
        "set -e; (exit 3) & wait $!; echo no",
        "(exit 3) & if wait $!; then echo ok; else echo \"bad $?\"; fi",
        "x=$( (exit 3) & wait $!; echo $?); echo $x",
        "f() { (exit 3) & wait $!; }; f; echo $?",
        "(exit 3) & (wait $! 2>/dev/null; echo $?)",
        // A program that has ended is gone, also for other programs.
        "sleep 0.1 & while ps -p $! >/dev/null; do sleep 0.02; done; echo gone; wait $!; echo $?",
        "sh -c 'exit 3' & (while ps -p $! >/dev/null; do sleep 0.02; done); echo gone; wait $!; echo $?",
        // Opening a named pipe waits for its other end, and that must not hold up the shell.
        "mkfifo p; cat <p & echo through >p; wait $!; echo $?",
        // A signal with a handler ends a `wait`.
        "trap 'echo got' USR1; sleep 1 & (sleep 0.1; sh -c \"kill -USR1 $$\") & wait; echo $?",
    ])
    .await?;

    // Bash 3.2 has no `wait -n`. The numbers are those of Bash 5.3.
    let tmp = TempDir::new()?;
    let code = "(sleep 0.2; exit 3) & a=$!; (exit 4) & wait -n; echo $?; wait -n -p v; echo $?; \
        [ $v = $a ] && echo same; wait -n; echo $?; wait $a; echo $?";
    let ours = run(jbash(tmp.path()).args(["-c", code]), "").await?;
    assert_eq!(
        String::from_utf8_lossy(&ours.stdout),
        "4\n3\nsame\n127\n3\n"
    );
    Ok(())
}
