//! Background jobs and subshells against the system's Bash: a job that failed must never read
//! as a success, and nothing may wait for ever.
#[path = "support/like.rs"]
mod like;
mod support;
use futures::{StreamExt as _, TryStreamExt as _};
use like::like_bash;
use nix::{
    sys::signal::{Signal, kill, killpg},
    unistd::Pid,
};
use std::{io, os::unix::process::ExitStatusExt, path::Path, process::ExitStatus, time::Duration};
use support::{Group, TempDir, finish, run, shell};
use tokio::{process::Command, time::timeout};

fn jbash(home: &Path) -> Command {
    shell(&support::jbash(env!("CARGO_BIN_EXE_jbash")), home)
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

/// With `lastpipe` the shell runs the last command itself. While that waited for input, nobody saw
/// that a program before it had ended, and both waited for ever.
#[tokio::test]
async fn the_last_command_reads_while_others_run_programs() -> io::Result<()> {
    const LOOP: &str = "while read -r x; do echo \"<$x>\"; done";
    // macOS Bash doesn't know the option, but prints the same.
    let codes = [
        "{ /bin/echo a; echo b; } | @; echo $?",
        "(/bin/echo a; /bin/echo b) | @; echo $?",
        "f() { /bin/echo a; echo b; }; f | @; f | f | @",
        "eval '/bin/echo a; echo b' | @; echo c | @",
        "{ /bin/echo a; echo b; } | cat | @; { /bin/echo a; echo b; } | { cat; /bin/echo c; } | @",
        "{ /bin/echo a; (exit 3); } | @; echo ${PIPESTATUS[*]}; set -o pipefail; { /bin/echo a; (exit 3); } | @; echo $?",
        "x=$({ /bin/echo a; echo b; } | @); echo $x; { { /bin/echo a; echo b; } | @; } & wait",
        "for i in 1 2 3; do { /bin/echo $i; :; } | @; done; { /bin/echo j; echo j; } & wait; (exit 4) & wait $!; echo $?",
        "{ { /bin/echo a; echo b; } | @; /bin/echo c; } | @; { /bin/echo a; echo b; } | (@)",
    ]
    .map(|code| format!("shopt -s lastpipe 2>/dev/null; {}", code.replace('@', LOOP)));
    like_bash(&codes.each_ref().map(String::as_str)).await?;

    let tmp = TempDir::new()?;
    for (code, wanted, status) in [
        ("f | read x; echo $x", "a\n", 0),
        ("f | { read x; read y; }; echo $x $y", "a b\n", 0),
        ("f | mapfile -t x; echo ${#x[@]}", "2\n", 0),
        ("f | while read x; do n=$((n + 1)); done; echo $n", "2\n", 0),
        // The other command needs the shell's process.
        ("f | exec cat; echo no", "a\nb\n", 0),
        ("f | exec sh -c 'cat; exit 3'; echo no", "a\nb\n", 3),
        ("shopt -s execfail; f | exec nosuch; echo $?", "127\n", 0),
        ("f | exec nosuch; echo no", "", 127),
        // These leave their own code.
        ("e | exec cat; echo no", "a\nb\n", 0),
        ("e | { cat; exit 0; }", "a\nb\n", 0),
        ("g() { e | { cat; return 0; }; }; g", "a\nb\n", 0),
    ] {
        let setup = "shopt -s lastpipe; set -o pipefail; f() { /bin/echo a; echo b; }
            e() { f; return 3; }";
        let code = format!("{setup}\n{code}");
        let ours = run(jbash(tmp.path()).args(["-c", &code]), "").await?;
        let ours = (String::from_utf8_lossy(&ours.stdout), ours.status.code());
        assert_eq!(ours, (wanted.into(), Some(status)), "{code}");
    }
    Ok(())
}

/// `export` asks for the user's shell in a thread of its own. When `cat` started at that moment,
/// macOS killed it and its output was missing, in about one of 40 runs.
#[tokio::test]
async fn a_program_starts_while_a_thread_first_asks_for_the_user() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let runs = (0..400).map(|n| {
        let mut ours = jbash(tmp.path());
        let code = format!("cat <(export) {}", "$no ".repeat(n % 20));
        async move { finish(ours.args(["-c", &code]).spawn()?, 20).await }
    });
    let runs = futures::stream::iter(runs).buffer_unordered(8);
    let ended: Vec<_> = runs.try_collect().await?;
    let wrong = ended.iter().filter(|ended| !ended.status.success());
    assert_eq!(wrong.count(), 0, "of {} runs", ended.len());
    Ok(())
}

/// A job had `/dev/null` for its input also when it asked for that of the script. That was lost, and
/// the code was 0.
#[tokio::test]
async fn a_job_reads_the_input_that_it_asks_for() -> io::Result<()> {
    let codes = [
        "wc -l <&0 & wait",
        "wc -l </dev/stdin & wait",
        "X=1 wc -l 3<&0 <&3 & wait",
        "{ wc -l; } <&0 & wait",
        "exec 3<&0; (wc -l) <&3 & wait",
        "f() { wc -l; }; f <&0 & wait",
        "while read -r x; do echo \"<$x>\"; done <&0 & wait",
        "cat <&0 | wc -l & wait",
        "! { cat; } <&0 | wc -l & wait",
        // Others get nothing and take nothing.
        "wc -l & wait; wc -l 3<&0 & wait; wc -l 2>&1 & wait; wc -l",
        "true && wc -l <&0 & wait; time cat <&0 | wc -l & wait; (cat | wc -l) & wait; wc -l",
        "exec <&-; echo a <&0 & wait; (echo b) <&0 & wait",
    ];
    let codes = codes.map(|code| {
        let code = code.replace('\'', "'\\''");
        format!("printf '1\n2\n3\n' >in; \"$BASH\" -c '{code}' <in; echo $?")
    });
    like_bash(&codes.each_ref().map(String::as_str)).await?;

    // In Bash the jobs take these lines from the loop, and the pipeline takes the input.
    let tmp = TempDir::new()?;
    std::fs::write(tmp.path().join("l"), "1\n2\n3\n4\n5\n6\n")?;
    let code = "f() { while read -r x; do cat >o & cat | cat >o & wait; echo $x; done; }
        f <l; cat l | f; { f; } <l; cat | cat >o & wait; f";
    let stdin = std::fs::File::open(tmp.path().join("l"))?;
    let mut child = jbash(tmp.path());
    let ours = child.args(["-c", code]).stdin(stdin).output().await?;
    let all = "1\n2\n3\n4\n5\n6\n".repeat(4);
    assert_eq!(String::from_utf8_lossy(&ours.stdout), all);
    // Nor does one get the rest of the script.
    let script = "cat <&0 & wait\ncat <&0 | cat & wait\nset -m; cat <&0 & wait\necho end\n";
    let ours = run(&mut jbash(tmp.path()), script).await?;
    assert_eq!(String::from_utf8_lossy(&ours.stdout), "end\n");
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
        "(exit 3) & wait; echo $?",
        // The job has to outlive the question. An ended one is no longer listed.
        "sleep 5 & [ \"$(jobs -p)\" = $! ] && echo same; kill $!",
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

/// A copy of the shell ran `a | b &`. `$!` was that copy: a signal to it left both programs running,
/// and one that they handle themselves never came.
#[tokio::test]
async fn a_background_pipeline_is_its_programs() -> io::Result<()> {
    // Bash 3.2 gives up opening a FIFO when a child ends meanwhile, so this one stays open.
    let start = "up() { until [ -s $1 ]; do sleep 0.01; done; }; mkfifo go; exec 3<>go
        gone() { kill -0 $(cat $1) 2>/dev/null && echo lives || echo gone; }\n";
    let codes = [
        // `$!` is the last program, `jobs -p` the first. The last one has the status.
        "sh -c 'exit 3' | sh -c 'echo $$ >b; exit 4' & wait $!; echo $?; [ $! = $(cat b) ] && echo last",
        "sh -c 'echo $$ >a; read x <go; exit 3' | sh -c 'cat; exit 4' & up a; p=$(jobs -p)
            [ $p = $(cat a) ] && echo first; echo >go; wait $p; echo $?; wait $!; echo $?",
        "f() { echo a; read x <go; return 3; }; g() { cat; return 6; }; f | g &
            [ $(jobs -p) = $! ] || echo two; echo >go; wait $!; echo $?",
        "for i in 1 2 3; do true | sh -c \"exit $i\" & P=\"$P $!\"; done; for p in $P; do wait $p; echo $?; done",
        "set -o pipefail; sh -c 'exit 3' | true & wait $!; echo $?; { exit 3; } | sh -c 'exit 4' | { cat; } & wait %1; echo $?",
        "! sh -c 'exit 3' | sh -c 'exit 4' & wait $!; echo $?; ! false & wait $!; echo $?; ! true && false & wait $!; echo $?",
        "echo a | nosuch 2>/dev/null & wait $!; echo $?; nosuch 2>/dev/null | cat & wait $!; echo $?",
        "cat <nofile 2>/dev/null | sh -c 'exit 3' & wait $!; echo $?; echo a | cat 2>/dev/null >no/f & wait $!; echo $?",
        "shopt -s lastpipe 2>/dev/null; sh -c 'exit 2' | { exit 3; } & wait $!; echo $?; echo a | read x & wait; echo $x",
        "f() { return 3; }; { f | f & wait $!; echo $?; x=$(true | f & wait $!; echo $?); echo $x; } | cat",
        "{ echo $BASH_SUBSHELL; (echo $BASH_SUBSHELL); } | cat & wait; (echo $BASH_SUBSHELL) | cat & wait",
        "set -E; trap 'echo err' ERR; sh -c 'exit 2' | sh -c 'exit 3' & wait $!; echo on",
        // Who gets a signal.
        "sh -c 'read x <go' | sh -c 'echo $$ >b; exec sleep 9' & up b; kill $!; echo >go; wait $!; echo $?; gone b",
        "sh -c 'echo $$ >a; exec sleep 9' | sh -c 'echo $$ >b; exec sleep 9' & up a; up b
            kill %1; wait $!; echo $?; gone a; gone b",
        "sh -c 'echo $$ >a; exec sleep 9' | cat & up a; kill $(jobs -p); wait; echo $?; gone a",
        "sleep 9 & x=$(kill %1; echo $?); wait $!; echo $x $?; sleep 9 | sleep 9 & x=$(kill %1; echo $?); wait $!; echo $x $?",
        "sleep 9 & x=$(: $BASHPID; kill %1; echo $?); wait $!; echo $x $?
            sleep 9 | sleep 9 & x=$(: $BASHPID; echo $(: $BASHPID; kill %1; echo $?)); wait $!; echo $x $?",
        "{ read x <go; } | { trap 'echo got; exit 3' TERM; echo >b; while :; do sleep 0.01; done; } &
            up b; kill $!; echo >go; wait $!; echo $?",
        "read x <go | sh -c 'echo $$ >b; cat; echo on' & up b; kill -INT $!; echo >go; wait $!; echo $?",
        // This one is a subshell in Bash, too.
        "(sh -c 'echo $$ >a; read x <go' | cat) & up a; kill $!; wait $!; echo $?; echo >go",
        // The input and the files.
        "echo in >i; cat <i | tr a-z A-Z & wait; cat | wc -c | tr -d ' ' & wait; i=0; echo $((i++)) | cat >f$i & wait; cat f0",
        "a=(x y); i=0; /bin/echo hi >${a[i++]} & wait; cat x; w=pq; /bin/echo hi >${w:i++:1} | cat & wait; cat p",
        "sh -c 'read x <go' | sh -c 'cat; exit 3' & jobs | tr -s ' '; echo >go; wait; f() { echo a | cat; }; type f",
    ];
    let codes = codes.map(|code| format!("{start}{code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

#[tokio::test]
async fn kill_asks_a_job_to_end_unless_told_otherwise() -> io::Result<()> {
    like_bash(&[
        "sleep 5 & kill $!; wait $!; echo $?",
        "sleep 5 & kill %1; wait $!; echo $?",
        "sleep 5 & kill -9 $!; wait $!; echo $?",
        "sleep 5 >/dev/null & kill -s HUP $!; wait $!; echo $?",
        "sleep 5 & kill -n 1 $!; wait $!; echo $?",
        "sleep 5 & a=$!; sleep 5 & kill $a $!; wait $a; echo $?; wait $!; echo $?",
        "sleep 5 & kill 99999 $! 2>/dev/null; echo $?; wait $!; echo $?",
        "sh -c 'trap \"echo clean; exit 5\" TERM; echo >up; while :; do sleep 0.02; done' & \
            while [ ! -e up ]; do sleep 0.02; done; kill $!; wait $!; echo $?",
        // Shell code in the background.
        "(sleep 5 &>/dev/null; echo x) & kill $!; wait $!; echo $?",
        "{ sleep 5 &>/dev/null; echo x; } & kill %1; wait %1; echo $?",
        "f() { sleep 5 &>/dev/null; echo x; }; f & kill -KILL $!; wait $!; echo $?",
        "(while :; do :; done) & kill $!; wait $!; echo $?",
        "(while :; do echo y; done) >/dev/null & sleep 0.05; kill $!; wait $!; echo $?",
        "(for ((;;)); do x=1; done) & sleep 0.05; kill $!; wait $!; echo $?",
        "(trap 'echo t; exit 7' TERM; >up; while :; do sleep 0.02; done) & \
            while [ ! -e up ]; do sleep 0.02; done; kill $!; wait $!; echo $?",
        "(trap 'echo t' TERM; >up; sleep 0.3; echo after) & \
            while [ ! -e up ]; do sleep 0.02; done; kill $!; wait $!; echo $?",
        "(trap '' TERM; >up; sleep 0.2; echo lives) & \
            while [ ! -e up ]; do sleep 0.02; done; kill $!; wait $!; echo $?",
        "(trap 'exit 9' TERM; >up; sleep 3 &>/dev/null & wait) & \
            while [ ! -e up ]; do sleep 0.02; done; sleep 0.1; kill $!; wait $!; echo $?",
        "trap 'echo parent' TERM; (sleep 5 &>/dev/null; echo x) & kill $!; wait $!; echo $?",
        "(>up; sleep 0.1; echo x) & while [ ! -e up ]; do sleep 0.02; done; kill -INT $!; wait $!; echo $?",
        "(sleep 0.2; exit 3) & kill -0 $!; echo $?; wait $!; kill -0 $! 2>/dev/null; echo $?",
        "(sleep 0.1; exit 3) & while kill -0 $! 2>/dev/null; do sleep 0.02; done; wait $!; echo $?",
        "sleep 0.1 & while kill -0 $! 2>/dev/null; do sleep 0.02; done; echo ended",
        // The shell itself, and what is wrong.
        "trap 'echo T' TERM; kill $$; echo x",
        "kill $$; echo no",
        "kill 99999 2>/dev/null; echo $?; kill abc 2>/dev/null; echo $?; kill '' 2>/dev/null; echo $?",
        "kill -FOO $$ 2>/dev/null; echo $?; kill -s 2>/dev/null; echo $?; kill -DEBUG $$ 2>/dev/null; echo $?",
        "kill -TERM -99998 2>/dev/null; echo $?; kill -- -99998 2>/dev/null; echo $?",
        "kill -l 143; kill -l TERM; kill -l 9 15; kill -l FOO 2>/dev/null; echo $?; kill -s 0 $$; echo $?",
    ])
    .await
}

#[tokio::test]
async fn subshells_run_their_own_exit_trap() -> io::Result<()> {
    like_bash(&[
        "(trap 'echo bye' EXIT; echo in; exit 2); echo $?",
        "(trap 'exit 9' EXIT; exit 5); echo $?",
        "(trap 'echo \"bye $?\"' EXIT; false); echo $?",
        "(trap 'echo bye' EXIT; set -e; false; echo no); echo $?",
        "(trap 'echo bye' EXIT; trap - EXIT); echo $?",
        "(trap 'echo one' EXIT; (trap 'echo two' EXIT); echo three)",
        "f() { trap 'echo bye' EXIT; return 3; }; (f; echo \"in $?\"); echo $?",
        "x=$(trap 'echo bye' EXIT; echo in; exit 4); echo \"$? $x\"",
        "(trap 'echo bye' EXIT; echo in) >log; cat log",
        "(trap 'echo bye' EXIT; echo in) | cat; echo ${PIPESTATUS[0]}",
        "{ trap 'echo bye' EXIT; exit 3; } | cat; echo ${PIPESTATUS[0]}",
        "f() { trap 'echo bye' EXIT; exit 3; }; f | cat; echo ${PIPESTATUS[0]}",
        "(trap 'echo bye' EXIT; exit 9) & wait $!; echo $?",
        "(trap 'echo bye' EXIT; >up; sleep 5 &>/dev/null; echo x) & \
            while [ ! -e up ]; do sleep 0.02; done; kill -TERM $!; wait $!; echo $?",
        "(trap 'rm -f held' EXIT; >held; exit 1); [ -e held ] || echo clean",
        // The handler of the shell around it is not the subshell's.
        "trap 'echo outer' EXIT; (true); x=$(true); true | true; true & wait; echo end",
        "trap 'echo outer' EXIT; (trap 'echo inner' EXIT); echo end",
    ])
    .await?;

    // Bash 3.2 forgets the handler here, 5.3 runs it.
    let tmp = TempDir::new()?;
    let code = "cat <(trap 'echo bye' EXIT; echo in)";
    let ours = run(jbash(tmp.path()).args(["-c", code]), "").await?;
    assert_eq!(ours.stdout, b"in\nbye\n");
    Ok(())
}

#[tokio::test]
async fn loops_that_limit_jobs_end() -> io::Result<()> {
    like_bash(&[
        "sleep 0.1 & sleep 0.1 & while [ $(jobs -r | wc -l) -ge 2 ]; do sleep 0.02; done; echo free",
        "sleep 0.1 & while [ \"$(jobs -rp | wc -l)\" -gt 0 ]; do :; done; echo free",
        "sleep 0.1 & while [ -n \"$(jobs)\" ]; do sleep 0.02; done; echo free",
        "sleep 0.1 & while jobs -r | grep -q sleep; do sleep 0.02; done; echo free",
        "sleep 0.1 & while (jobs -r | grep -q sleep); do sleep 0.02; done; echo free",
        "for i in 1 2 3 4 5 6; do (sleep 0.05; exit $((i%2))) & P=\"$P $!\"; \
            while [ $(jobs -pr | wc -l) -ge 3 ]; do sleep 0.01; done; done; \
            for p in $P; do wait $p; echo $?; done",
        "(sleep 0.1; exit 3) & while [ -n \"$(jobs -r)\" ]; do sleep 0.02; done; wait $!; echo $?",
    ])
    .await?;

    // As Bash 5.3: jobs that have ended are still there for `wait -n`, each once.
    let tmp = TempDir::new()?;
    let code = "over() { while [ -n \"$(jobs -r)\" ]; do sleep 0.01; done; }; \
        (exit 4) & over; (exit 5) & over; echo a | cat; jobs; \
        wait -n; echo $?; wait -n; echo $?; wait -n; echo $?";
    let ours = run(jbash(tmp.path()).args(["-c", code]), "").await?;
    assert_eq!(
        String::from_utf8_lossy(&ours.stdout),
        format!(
            "a\n[1]-  {0:27}( exit 4 )\n[2]+  {1:27}( exit 5 )\n4\n5\n127\n",
            "Exit 4", "Exit 5"
        )
    );
    Ok(())
}

/// 256 open files is what macOS gives a terminal. Less shows a shortage sooner.
#[tokio::test]
async fn many_jobs_fit_in_the_usual_file_limit() -> io::Result<()> {
    like_bash(&[
        // Each job has a table of its own in Bash. They share one here.
        "ulimit -n 64; for i in {1..200}; do (sleep 0.3; exit 3) & P=\"$P $!\"; done; \
            for p in $P; do wait $p; [ $? = 3 ] || echo bad; done",
    ])
    .await
}

#[tokio::test]
async fn jobs_ignore_what_their_shell_ignores() -> io::Result<()> {
    like_bash(&[
        "trap '' TERM; (sleep 0.1; echo lives; exit 2) & kill $!; wait $!; echo $?",
        "trap '' TERM; (trap - TERM; >up; sleep 5 &>/dev/null; exit 2) & \
            while [ ! -e up ]; do sleep 0.02; done; kill $!; wait $!; echo $?",
        "trap '' TERM; (trap 'exit 7' TERM; >up; while :; do sleep 0.02; done) & \
            while [ ! -e up ]; do sleep 0.02; done; kill $!; wait $!; echo $?",
    ])
    .await
}

#[tokio::test]
async fn exec_ends_a_subshell() -> io::Result<()> {
    like_bash(&[
        "(exec true; echo no); echo $?",
        "(exec false || echo no); echo $?",
        "x=$(exec echo a; echo no); echo $x",
        "(f() { exec sh -c 'exit 4'; }; f; echo no); echo $?",
        "(exec sh -c 'exit 5'; echo no) & wait $!; echo $?",
        "(exec nosuch 2>/dev/null; echo no); echo $?",
        "(trap 'echo no' EXIT; exec sh -c 'exit 6'); echo $?",
        "(exec 2>/dev/null; echo on); echo $?",
        "exec echo a | cat; echo on",
    ])
    .await
}

/// Signal before closing the writer. EOF must not replace the preceding command's status.
#[tokio::test]
async fn termination_before_eof_preserves_the_exit_status() -> io::Result<()> {
    use tokio::io::AsyncReadExt as _;
    let tmp = TempDir::new()?;
    for signal in [Signal::SIGTERM, Signal::SIGHUP, Signal::SIGINT] {
        for (stop, close, read) in [
            (false, true, "read -r x"),
            (true, true, "read -r x"),
            (true, false, "read -r x"),
            (false, false, "read -t 30 -r x"),
        ] {
            let script = format!("trap 'echo bye $?' EXIT; printf R; {read}");
            let mut child = jbash(tmp.path()).args(["-c", &script]).spawn()?;
            let mut stdout = child.stdout.take().unwrap();
            assert_eq!(
                timeout(Duration::from_secs(3), stdout.read_u8()).await??,
                b'R'
            );
            let pid = Pid::from_raw(child.id().unwrap() as i32);
            if stop {
                use nix::sys::wait::{WaitPidFlag, WaitStatus, waitpid};
                kill(pid, Signal::SIGSTOP)?;
                assert_eq!(
                    waitpid(pid, Some(WaitPidFlag::WUNTRACED))?,
                    WaitStatus::Stopped(pid, Signal::SIGSTOP)
                );
            }
            kill(pid, signal)?;
            let writer = child.stdin.take();
            // Keep the writer open across wait_with_output for the interrupt-only controls.
            let _held = writer.filter(|_| !close);
            if stop {
                kill(pid, Signal::SIGCONT)?;
            }
            let out = finish(child, 3).await?;
            let mut log = Vec::new();
            stdout.read_to_end(&mut log).await?;
            assert_eq!(out.status.signal(), Some(signal as i32), "{signal}");
            assert!(out.stderr.is_empty(), "{out:?}");
            assert_eq!(log, b"bye 0\n", "{signal}");
        }
    }
    Ok(())
}

/// The cleanup of a script has to run when somebody ends the script.
#[tokio::test]
async fn a_signal_runs_the_exit_trap() -> io::Result<()> {
    let codes = [
        "/bin/sleep 5",
        "sleep 5 & wait",
        "while :; do :; done",
        "while :; do sleep 0.01; done",
        "i=0; while ((i<100000000)); do i=$((i+1)); done",
        // Bash 3.2 waits for the program first.
        "x=$(/bin/sleep 2)",
        "(trap 'echo no' EXIT; sleep 5)",
        "sleep 5 | cat",
        "f() { sleep 5; }; f",
        "read -r x",
        "read -r x < <(sleep 5)",
        "(sleep 5) & wait",
        "trap - EXIT; sleep 5",
        "trap 'echo late; exit 5' EXIT; sleep 5",
        // The job must go on, or the handler waits for ever.
        "trap 'wait; echo $?' EXIT; \
            (for i in {1..60}; do /usr/bin/true; done; echo job) & while :; do :; done",
        "trap 'wait; echo $?' EXIT; \
            (while read -r l; do echo $l; done < <(sleep 0.3; echo in)) & while :; do :; done",
    ];
    let checks = codes.iter().flat_map(|code| {
        [Signal::SIGTERM, Signal::SIGHUP].map(|signal| async move {
            let mut results = Vec::new();
            while let Some(bash) = [false, true].get(results.len()) {
                let tmp = TempDir::new()?;
                let mut cmd = if *bash {
                    shell(Path::new("/bin/bash"), tmp.path())
                } else {
                    jbash(tmp.path())
                };
                // Its programs outlive the shell, so they must not hold its output.
                let code = format!(
                    "trap 'echo bye $? >>log' EXIT; exec >/dev/null 2>&1; >up; {}",
                    code.replace("echo ", "echo >>log ")
                );
                let start = std::time::Instant::now();
                let mut child = cmd.args(["-c", &code]).spawn()?;
                while !tmp.path().join("up").exists() {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
                let pid = Pid::from_raw(child.id().unwrap() as i32);
                kill(pid, signal)?;
                let late = start.elapsed() > Duration::from_secs(1);
                let status = timeout(Duration::from_secs(20), child.wait()).await;
                let _ = killpg(pid, Signal::SIGKILL);
                // Another test can hold up this one until the program has ended by itself.
                if late {
                    continue;
                }
                let log = std::fs::read_to_string(tmp.path().join("log")).unwrap_or_default();
                let status = status.ok().transpose()?;
                results.push((status.map(|status| status.to_string()), log));
            }
            assert_eq!(results[0], results[1], "{signal} {code}");
            io::Result::Ok(())
        })
    });
    // All at once would take longer to start than some of the programs run.
    futures::stream::iter(checks)
        .buffer_unordered(6)
        .try_collect()
        .await
}

/// The shell opened a FIFO a second time when the program on its other side was gone already, and
/// waited for ever: `cat < p` looked at it first, and SIGCHLD starts an interrupted `open` again.
#[tokio::test]
async fn a_fifo_is_opened_once() -> io::Result<()> {
    // It takes some rounds until the other side is fast enough.
    let runs = [
        "for i in {1..20}; do { exec 3> p; } & cat < p; done",
        "for i in {1..20}; do echo a > p & x=$(tr a b < p); done",
        // This SIGCHLD comes earlier than that of the end.
        "for i in {1..200}; do { : > p; kill -CHLD $$; } & read x < p; done",
        "for i in {1..200}; do { : < p; kill -CHLD $$; } & : > p; done",
        // With `lastpipe` the program of another part ends while the shell opens it.
        "shopt -s lastpipe; for i in {1..200}; do sh -c 'echo > p' | read x < p; done",
    ]
    .map(|code| async move {
        let tmp = TempDir::new()?;
        let code = format!("mkfifo p; {code}; echo end");
        let ours = run(jbash(tmp.path()).args(["-c", &code]), "").await;
        assert!(ours.expect(&code).stdout.ends_with(b"end\n"), "{code}");
        io::Result::Ok(())
    });
    futures::future::try_join_all(runs).await?;
    Ok(())
}

/// The shell opened the files of a pipeline's parts one after the other. In front of a FIFO it waited
/// for the other side, which was a part that had not started, or one whose program had to end first.
///
/// Here each writer writes: Darwin can lose the end of a FIFO that a writer closes right after it
/// has opened it, and then Bash waits for ever, too.
#[tokio::test]
async fn parts_of_a_pipeline_meet_at_a_fifo() -> io::Result<()> {
    let codes = [
        "echo hi > p | cat p; echo $?; /bin/echo hi >> p | cat < p; f &> p | cat p; echo x >& p | cat p",
        "{ echo a; echo b; } > p | while read x; do echo \"<$x>\"; done < p; while read x; do echo \"<$x>\"; done < p | { echo hi > p; cat; }",
        "echo hi > p | tr h H < p > q | cat q",
        // The names are expanded once.
        "n=p a=(x p) i=0; echo 1 > \"$n\" | cat p; echo 2 > $n | cat p; echo 3 > \"$PWD/p\" | cat p; echo 4 > ${a[++i]} | cat p; echo $i; echo 5 > ${n%x} | cat p",
        "d=. n=p; echo 1 > $d/p | cat p; echo 2 > ${d}/$n | cat p; echo 3 > \"$d\"/p | cat p; HOME=$PWD; echo 4 > ~/p | cat p; n='[p]'; echo 5 > [p] | cat p; echo 6 > $n | cat p",
        "x=$(echo a > p | cat p); echo $x; (echo b > p | cat p); for i in 1 2 3; do echo $i > p | cat p; done; g() { echo g > p | cat p; }; g",
        // A command tells the name, or it is one of several words.
        "n=; echo 1 > $(echo p) | cat p; echo 2 > p$((n)) | cat p0; cat < `echo p` | echo 3 > p; IFS=x; n=px; echo 4 > $n | cat p",
        "(echo; exit 3) > p | cat p; echo ${PIPESTATUS[*]}; ! { echo a; exit 4; } > p | cat p; echo $?; set -o pipefail; { echo a; exit 4; } > p | cat p; echo $?",
        // Its other file can't be opened.
        "echo hi > p | cat < p 2> no/such; echo $?; echo hi > p | { cat; } < p 2> no/such; echo $?",
        "set -E; trap 'echo E' ERR; trap 'echo bye' EXIT; { echo a; false; } > p | cat p; (trap 'echo T' EXIT; echo hi) > p | cat p; cat p | sh -c 'echo b; exit 3' > p; echo $?",
        // Meanwhile a program of another part ends.
        "{ /bin/echo x; echo hi > p; } | cat < p; f | cat < p; { /bin/echo x; echo hi > p; } | { cat; } < p",
        "echo hi > p | cat p & wait $!; echo $?; /bin/cat t >& p & cat p",
        // This part is a process of its own.
        "{ [ $(sh -c 'echo $PPID') = $$ ] || echo own; } > p | cat p",
    ]
    .map(|code| {
        let setup = "mkfifo p p0 q; echo text > t; f() { /bin/echo f; echo g > p; }";
        format!("{setup}; {code}")
    });
    // Darwin now and then loses the end of a FIFO that is closed right after it was written to. Its
    // reader then waits for ever, also without a shell. So one of these may hang, but only once.
    let hung = std::cell::Cell::new(false);
    let checks = codes.iter().map(|code| async {
        match like_bash(&[code]).await {
            Err(e) if e.kind() == io::ErrorKind::TimedOut && !hung.replace(true) => {
                like_bash(&[code]).await
            }
            checked => checked,
        }
    });
    futures::future::try_join_all(checks).await?;

    // The shell opens all other files itself, so that the messages stay in order.
    let tmp = TempDir::new()?;
    let code =
        "for i in 1 2 3; do cat < no1 | { cat; } < no2 | cat < no3; done 2>&1 | grep -o 'no[123]'";
    let ours = run(jbash(tmp.path()).args(["-c", code]), "").await?;
    assert_eq!(ours.stdout, b"no1\nno2\nno3\n".repeat(3));
    Ok(())
}

/// INT to the group of a script ended the programs that it had in the background.
#[tokio::test]
async fn programs_in_the_background_ignore_interrupts() -> io::Result<()> {
    like_bash(&[
        "sh -c 'kill -INT $$; kill -QUIT $$; echo on; exit 3' & wait $!; echo $?",
        "X=1 sh -c 'kill -INT $$; echo $X' >f & wait $!; echo $?; cat f",
        "(sh -c 'kill -INT $$; echo on') & wait $!; echo $?",
        "s=/bin/sh; $s -c 'kill -INT $$; echo on' & wait $!; echo $?",
        "trap 'echo no' INT; sh -c 'kill -INT $$; echo on' & wait $!; echo $?",
        // They take the other signals, and with job control these too.
        "sh -c 'kill -TERM $$; echo no' & wait $!; echo $?",
        "set -m; sh -c 'kill -INT $$; echo no' & wait $!; echo $?",
        // One in the foreground still ends, also after one in the background.
        "sleep 0 & wait; sh -c 'kill -INT $$; echo no'; echo $?",
    ])
    .await
}

/// The shell itself ignores interrupts while such a program starts. One that comes just then still
/// counts, and counts once.
#[tokio::test]
async fn an_interrupt_counts_while_a_job_starts() -> io::Result<()> {
    use tokio::io::{AsyncBufReadExt as _, BufReader};
    let tmp = TempDir::new()?;
    let code = "trap 'n=$((n + 1))' INT; trap 'exit 5' QUIT; n=0; m=
         while :; do
             /usr/bin/true & /usr/bin/true | /usr/bin/true & wait
             [ \"$n\" = \"$m\" ] || { m=$n; echo $m; }
         done";
    let mut child = jbash(tmp.path()).args(["-c", code]).spawn()?;
    let pid = Pid::from_raw(child.id().unwrap() as i32);
    let _group = Group(Some(pid));
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let check = async {
        for n in 0..100 {
            assert_eq!(lines.next_line().await?, Some(n.to_string()));
            if n < 99 {
                kill(pid, Signal::SIGINT)?;
            }
        }
        kill(pid, Signal::SIGQUIT)?;
        assert_eq!(lines.next_line().await?, None);
        assert_eq!(child.wait().await?.code(), Some(5));
        io::Result::Ok(())
    };
    timeout(Duration::from_secs(20), check).await?
}

/// A signal with a handler had to wait for input, in front of a FIFO for ever. With any handler
/// the shell never saw the end of a FIFO.
#[tokio::test]
async fn a_handler_runs_while_the_shell_waits() -> io::Result<()> {
    let done = ExitStatus::default();
    let seven = ExitStatus::from_raw(7 << 8);
    let ended = ExitStatus::from_raw(Signal::SIGTERM as i32);
    // The answers are those of Bash 5.3. Its `$(< p)` is not here: like 3.2 the shell opens `p` first.
    #[rustfmt::skip]
    let checks = [
        ("trap 'echo got; exit 7' TERM; read x < <(kill $$; sleep 9)", "got\n", seven),
        // The substitution goes on without the shell.
        ("trap 'echo got; exit 7' TERM; read x < <(kill $$; sleep 9; echo x)", "got\n", seven),
        ("trap 'echo got; exit 7' TERM; while read -t 9 x; do :; done < <(kill $$; sleep 9)", "got\n", seven),
        ("trap 'echo got; exit 7' TERM; mapfile a < <(echo 1; kill $$; sleep 9)", "got\n", seven),
        ("trap 'echo got; exit 7' TERM; . <(echo echo 1; kill $$; sleep 9)", "got\n", seven),
        ("trap 'echo bye' EXIT; . <(printf 'echo cut'; kill $$; sleep 9)", "bye\n", ended),
        // Nothing gets lost, and no time is won.
        ("trap 'echo got; >f' TERM; read x < <(printf a; w; echo b); echo $x", "got\nab\n", done),
        // A busy computer needs a while to start the substitution.
        ("trap 'echo got; >f' TERM; read -t 1 x < <(printf a; w; sleep 9); echo $? $x", "got\n142 a\n", done),
        ("trap 'echo got; >f' TERM; mapfile -t a < <(echo 1; printf 2; w; echo 3); echo ${a[*]}", "got\n1 23\n", done),
        ("trap 'echo got; >f' TERM; . <(printf 'echo 1; '; w; echo echo 2)", "got\n1\n2\n", done),
        // Nobody opens the other side of the FIFO.
        ("trap 'echo bye' EXIT; (kill $$) & read x < p", "bye\n", ended),
        ("trap 'echo bye' EXIT; (kill $$) & cat f > p", "bye\n", ended),
        ("trap 'echo got; exit 7' TERM; (kill $$) & while read x; do :; done < p", "got\n", seven),
        ("trap 'echo got; exit 7' TERM; (kill $$) & exec 3> p", "got\n", seven),
        ("trap 'echo got; exit 7' TERM; (kill $$) & . ./p", "error: .: failed to source file: ./p: Interrupted system call (os error 4)\ngot\n", seven),
        ("trap 'echo got $?; >f' TERM; (w) & . ./p; echo $?", "error: .: failed to source file: ./p: Interrupted system call (os error 4)\ngot 1\n1\n", done),
        ("f() { trap 'echo got; return 5' TERM; (kill $$) & read x < p; echo no; }; f; echo $?", "got\n5\n", done),
        // Or only after the handler.
        ("trap 'echo got; >f' TERM; (w; echo hi > p) & read x < p; echo $x", "got\nhi\n", done),
        ("trap 'echo got; >f' TERM; (w; cat p) & echo hi > p; wait", "got\nhi\n", done),
        // The end of a FIFO, once and again.
        ("trap 'echo bye' EXIT; (echo a) > p & while read x; do echo $x; done < p", "a\nbye\n", done),
        ("trap 'echo bye' EXIT; (echo a) > p & exec 3< p; cat <&3; read x <&3; echo $?", "a\n1\nbye\n", done),
        ("(echo a) > p & exec 3< p; for i in 1 2 3; do read -t 9 x <&3; echo $?; done", "0\n1\n1\n", done),
    ];
    let checks = checks.iter().map(|(code, output, status)| async move {
        let tmp = TempDir::new()?;
        let log = std::fs::File::create(tmp.path().join("log"))?;
        let code =
            format!("mkfifo p; w() {{ kill $$; until [ -e f ]; do sleep .01; done; }}; {code}");
        let mut child = jbash(tmp.path())
            .args(["-c", &code])
            .stdout(log.try_clone()?)
            .stderr(log)
            .spawn()?;
        // Ends also what goes on without the shell.
        let _group = Group(Some(Pid::from_raw(child.id().unwrap() as i32)));
        let limit = Duration::from_secs(6);
        let ended = timeout(limit, child.wait()).await.expect(&code)?;
        let said = std::fs::read_to_string(tmp.path().join("log"))?;
        assert_eq!((said.as_str(), ended), (*output, *status), "{code}");
        io::Result::Ok(())
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}

/// A signal that came while its own handler ran was lost.
#[tokio::test]
async fn a_handler_runs_again_for_a_signal_that_comes_meanwhile() -> io::Result<()> {
    let count = |kill: &str| {
        format!("n=0; trap 'n=$((n+1)); [ $n -gt 2 ] || {kill}' USR1; {kill}; :; :; :; echo $n")
    };
    let of_a_child = count(r#"sh -c "kill -USR1 \$PPID""#);
    let codes = [
        count("kill -USR1 $$"),
        format!("({of_a_child}); ({of_a_child}) & wait; {{ {of_a_child}; }} | cat; x=$({of_a_child}); echo $x"),
        // It doesn't end what the handler waits for afterwards.
        "n=0; trap 'n=$((n+1)); [ $n = 2 ] || kill -USR1 $$; sleep .1 & wait $!; echo $?' USR1; kill -USR1 $$; :; :; echo $n".into(),
    ];
    like_bash(&codes.each_ref().map(String::as_str)).await?;

    // Some send it to themselves each time, which ends Bash 5.3.
    let tmp = TempDir::new()?;
    let code = "trap 'kill -USR1 $$' USR1; kill -USR1 $$; read x < <(echo a); echo $x";
    let ours = run(jbash(tmp.path()).args(["-c", code]), "").await?;
    assert_eq!(ours.stdout, b"a\n");
    Ok(())
}

/// With a handler for any signal, a read from an output waited for ever.
#[tokio::test]
async fn an_output_has_no_input() -> io::Result<()> {
    like_bash(&[
        "trap : TERM; read x <&1; echo $?; while read x <&2; do echo $x; done; mapfile a <&1; echo end",
        "trap : TERM; mkfifo p; exec 5<>p 6>p; read x <&6; echo $?",
    ])
    .await
}

/// Compares two loops in the same shell version, so that a busy computer slows both. The first
/// start of a new program is slow, and a busy one gets ten rounds. A loop of simple commands
/// never stops for a job, one with `eval` does.
#[tokio::test]
async fn a_background_job_does_not_slow_a_loop() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let mut best = [Duration::MAX; 2];
    for round in 0..10 {
        for (best, job) in best.iter_mut().zip([":", "sleep 20 &>/dev/null &"]) {
            let code =
                format!("{job}\nfor ((i=0;i<4000;i++)); do eval x=$i; done; kill $! 2>/dev/null");
            let mut cmd = jbash(tmp.path());
            let start = std::time::Instant::now();
            finish(cmd.args(["-c", &code]).spawn()?, 20).await?;
            *best = start.elapsed().min(*best);
        }
        if round > 1 && best[1] < best[0] * 3 {
            break;
        }
    }
    assert!(best[1] < best[0] * 3, "alone and with a job: {best:?}");
    Ok(())
}

/// Bash ends by SIGPIPE when nobody reads what a builtin writes.
#[tokio::test]
async fn a_broken_pipe_ends_the_shell_that_writes() -> io::Result<()> {
    like_bash(&[
        "{ while :; do echo y; done; } | head -1; echo ${PIPESTATUS[*]}",
        "while :; do echo y; done | head -1",
        "for ((;;)); do echo y; done | head -1",
        "f() { while :; do echo y; done; }; f | head -1; echo ${PIPESTATUS[*]}",
        "(while :; do printf '%s\\n' y; done) | head -1",
        "{ while echo y; do :; done; echo no >&2; } | head -1; echo ${PIPESTATUS[*]}",
        "set -o pipefail; while :; do echo y; done | head -1; echo $?",
        "x=$(while :; do echo y; done | head -1); echo $x",
        "head -1 < <(while :; do echo y; done)",
        "sh -c 'exec \"$0\" -c \"while :; do echo y; done\"' $BASH | head -1; echo ${PIPESTATUS[*]}",
        "for i in 1 2 3; do echo $i; done | head -1",
    ])
    .await
}

/// These belong to the process, which the subshells share. After `(umask 000; …)` the rest of
/// the script created files that everybody can write.
#[tokio::test]
async fn a_subshell_keeps_its_mask_to_itself() -> io::Result<()> {
    let list = "stat -f '%Lp %N' *";
    like_bash(
        &[
            "(umask 000; >a; mkdir d; echo x >>e; : <>g; echo y &>i; umask); umask; >b; LIST",
            "(umask 077; touch a; mkdir d; echo x >f; umask); umask; >b; LIST",
            "x=$(umask 077; >a; umask); echo $x; umask; >b; LIST",
            "{ umask 000; >a; } | cat; umask 000 | cat; umask; >b; LIST",
            "(umask 000; >up; sleep 0.2; umask; >a) & while [ ! -e up ]; do sleep 0.02; done; \
                umask; umask 077; >b; wait; >c; LIST",
            "umask; (sleep 0.2; umask; >a; touch b) & umask 077; wait; >c; LIST",
            "umask 027; (umask; umask 002; (umask 0; umask; >a); umask; >b); umask; >c; LIST",
            "(umask 000; echo x >a; chmod 600 a; echo y >a; echo z >>a); cat a; LIST",
            "(umask 077; /bin/bash -c umask; exec /bin/bash -c umask); umask",
            "f() { umask 077; }; (f; umask); umask; f; umask",
            "umask -S; umask -p; umask -pS; umask u=rwx,g=,o=; umask; umask g+w; umask 9; umask",
            "umask -x 2>/dev/null; echo $?; umask xyz 2>/dev/null; echo $?; umask 0022 5; echo $?",
        ]
        .map(|code| format!("umask 022; {}", code.replace("LIST", list)))
        .each_ref()
        .map(String::as_str),
    )
    .await
}

#[tokio::test]
async fn a_subshell_keeps_its_builtins_to_itself() -> io::Result<()> {
    like_bash(&[
        "(enable -n echo; type -t echo; enable -n; (enable echo; type -t echo)); type -t echo; enable -n",
        "x=$(enable -n echo; type -t echo); echo $x; type -t echo; enable -n echo | cat; type -t echo",
        "(sleep 0.1; type -t echo) & enable -n echo; wait; type -t echo; (type -t echo; enable echo); enable -n",
    ])
    .await
}

#[tokio::test]
async fn a_subshell_keeps_its_limits_to_itself() -> io::Result<()> {
    like_bash(&[
        "(ulimit -n 100; ulimit -n; ulimit -Hn; sh -c 'ulimit -n'); ulimit -n; sh -c 'ulimit -n'",
        "x=$(ulimit -n 50; ulimit -n); echo $x; ulimit -n 60 | cat; (ulimit -n 70) & wait; ulimit -n",
        "ulimit -n 200; (ulimit -n 100; ulimit -n 150 2>/dev/null; echo $?); ulimit -n",
        "(ulimit -Sn 100; ulimit -Sn 90; ulimit -Sn 95; ulimit -Sn; ulimit -Hn 80 2>/dev/null; echo $?)",
        "(ulimit -Sn 60; exec sh -c 'ulimit -n')",
        "(ulimit -f 1; head -c 5000 /dev/zero >a; echo $?) 2>/dev/null; wc -c <a",
        "(ulimit -c 0; ulimit -c; (ulimit -c)); ulimit -c",
    ])
    .await
}

#[tokio::test]
async fn ulimit_takes_what_bash_takes() -> io::Result<()> {
    like_bash(&[
        "ulimit -a; ulimit -Ha; ulimit -n -c",
        "ulimit -n 100; ulimit -Sn; ulimit -Hn; ulimit -Sn 90 -f 7; ulimit -n; ulimit -f; ulimit",
        "ulimit -n100; ulimit -n; ulimit -SHn 99; ulimit -Hn; ulimit 1000; ulimit -f; ulimit -- 9",
        "ulimit -s 512; ulimit -s; sh -c 'ulimit -s'; ulimit -Hs; (ulimit -s 256; ulimit -s)",
        "ulimit -Ss 1024; ulimit -s; ulimit -s hard; ulimit -s; ulimit -n unlimited; ulimit -Hn",
        "ulimit -x 2>/dev/null; echo $?; ulimit -n -5 2>/dev/null; echo $?; ulimit -bogus 2>/dev/null; echo $?",
        "ulimit -p; ulimit -p 3 2>/dev/null; echo $?; ulimit -n abc 2>/dev/null; echo $?",
        // Nothing of the shell's own takes a descriptor that a program needs to start.
        "ulimit -n 12; /usr/bin/true; echo $?",
        "/usr/bin/true & /usr/bin/true & wait; ulimit -n 13; /usr/bin/true; echo $?",
    ])
    .await
}

/// The translated shell runs on a worker. Darwin validates stack limits on the initial stack.
#[tokio::test]
async fn a_smaller_stack_limit_reaches_spawn_and_exec() -> io::Result<()> {
    like_bash(&[
        "ulimit -Ss 1024 && ulimit -s && sh -c 'ulimit -s' && exec sh -c 'ulimit -s'",
        "ulimit -s 512 && (ulimit -Ss 256 && sh -c 'ulimit -s'); ulimit -s",
        "ulimit -s 1024; { sh -c 'ulimit -s'; echo $?; } & wait $!",
        "ulimit -s 1024 && { sh -c 'ulimit -s'; echo $?; } & p=$!; wait $p",
        "(ulimit -s 1024 && sh -c 'ulimit -s') | cat; echo \"$? ${PIPESTATUS[*]}\"",
        "ulimit -s 1024; (exec sh -c 'ulimit -s') & wait $!",
        "ulimit -s 1024; x=$(sh -c 'ulimit -s'); echo \"$x\"",
    ])
    .await
}

/// A program that starts while another job makes a pipe must not get that pipe. The job would
/// wait for the end of its input until the program ends.
#[tokio::test]
async fn programs_get_no_files_of_other_jobs() -> io::Result<()> {
    let tmp = TempDir::new()?;
    let code = "for j in 1 2 3 4 5 6; do \
            (while :; do x=$(echo a; echo b); { echo c; } | read -r y; done) & P=\"$P $!\"; \
        done; \
        ln -s /usr/bin/true t; for j in 1 2 3; do \
            (while :; do ./t; done) & P=\"$P $!\"; \
        done; \
        for j in 1 2 3 4; do \
            (for i in {1..100}; do /bin/ls /dev/fd >$j.$i </dev/null; done) & L=\"$L $!\"; \
        done; \
        for l in $L; do wait $l; done; kill $P; cat ?.* | sort | uniq -c";
    let ours = finish(jbash(tmp.path()).args(["-c", code]).spawn()?, 60).await?;
    // What only some of them have came from elsewhere.
    let stdout = String::from_utf8_lossy(&ours.stdout);
    assert!(stdout.lines().count() > 3, "{stdout}");
    assert!(stdout.lines().all(|l| l.starts_with(" 400 ")), "{stdout}");
    Ok(())
}

/// They ran in the shell's own process, so a signal for one ended the whole script. What one
/// ignored, its programs didn't. Bash 3.2 has no `BASHPID`, so these are the answers of 5.3.
#[tokio::test]
async fn a_subshell_has_signals_of_its_own() -> io::Result<()> {
    let checks = [
        (
            "(trap 'echo s' USR1; kill -USR1 $BASHPID; echo in) | cat; echo ${PIPESTATUS[*]}",
            "s\nin\n0 0\n",
            0,
        ),
        (
            "(kill -USR1 $BASHPID; echo no) | cat; echo ${PIPESTATUS[*]}",
            "158 0\n",
            0,
        ),
        // Each self-signal must run its handler before the following command.
        (
            "(trap 'printf s' USR2; for i in {1..8}; do kill -USR2 $BASHPID; printf x; done) & wait $!",
            "sxsxsxsxsxsxsxsx",
            0,
        ),
        // A job forked inside a substitution may have inherited the parent's blocked thread.
        (
            "x=$( (echo ready >file) & wait $!; echo $? ); echo $x; cat file",
            "0\nready\n",
            0,
        ),
        (
            "{ trap 'echo s' USR1; kill -USR1 $BASHPID; echo in; } | cat; echo ${PIPESTATUS[*]}",
            "s\nin\n0 0\n",
            0,
        ),
        (
            "f() { trap 'echo s' USR1; kill -USR1 $BASHPID; echo in; }; f | cat; echo ${PIPESTATUS[*]}",
            "s\nin\n0 0\n",
            0,
        ),
        (
            "echo a | (trap 'echo s' USR1; kill -USR1 $BASHPID; cat); echo ${PIPESTATUS[*]}",
            "s\na\n0 0\n",
            0,
        ),
        (
            "echo a | { read x; kill -USR1 $BASHPID; echo no; }; echo ${PIPESTATUS[*]} [$x]",
            "0 158 []\n",
            0,
        ),
        (
            "echo $BASHPID | { read p; [ $p = $$ ] || echo other; }",
            "other\n",
            0,
        ),
        (
            "f() { echo $BASHPID; }; f | { read p; [ $p = $$ ] || echo other; }",
            "other\n",
            0,
        ),
        (
            "{ echo $BASHPID; echo $BASHPID; } | sort -u | wc -l | tr -d ' '",
            "1\n",
            0,
        ),
        (
            "while :; do echo $BASHPID; done | head -1 | grep -c .",
            "1\n",
            0,
        ),
        (
            "(while :; do echo $BASHPID; done) | (read x; echo ok); echo $?",
            "ok\n0\n",
            0,
        ),
        (
            "seq 1 100000 | (trap : USR1; while read l; do n=$l; done; echo $n)",
            "100000\n",
            0,
        ),
        (
            "(trap : USR1; seq 1 100000) | (trap : USR1; tail -1) | (trap : USR1; cat)",
            "100000\n",
            0,
        ),
        (
            ": $BASHPID; echo a | { read x; echo $x; exit 3; } | cat; echo ${PIPESTATUS[*]}",
            "a\n0 3 0\n",
            0,
        ),
        (
            ": $BASHPID; set -o pipefail; (exit 3) | cat; echo $?; { exit 4; } | (exit 5) | true; echo $?",
            "3\n5\n",
            0,
        ),
        (
            ": $BASHPID; shopt -s lastpipe; echo a | read x; echo $x; (echo b) | read y; echo $y",
            "a\nb\n",
            0,
        ),
        (
            ": $BASHPID; (echo e >&2; echo o) 2>&1 | sort; (echo e >&2) 2>f | cat; cat f",
            "e\no\ne\n",
            0,
        ),
        (
            ": $BASHPID; echo in | (cat; cat <<<x) >g; cat g",
            "in\nx\n",
            0,
        ),
        (
            ": $BASHPID; x=1; echo a | { x=2; cat; }; echo $x; (x=3) | :; echo $x",
            "a\n1\n1\n",
            0,
        ),
        (
            ": $BASHPID; set -e; (false; echo no) | cat; echo on; true | (false; echo no); echo no",
            "on\n",
            1,
        ),
        (": $BASHPID; ! (exit 1) | (exit 1); echo $?", "0\n", 0),
        (
            ": $BASHPID; trap 'echo bye' EXIT; (echo a) | cat; echo b | { cat; }",
            "a\nb\nbye\n",
            0,
        ),
        (
            ": $BASHPID; (trap 'echo x' EXIT; echo a) | cat",
            "a\nx\n",
            0,
        ),
        (
            ": $BASHPID; { echo a; sleep 0 & wait; echo $?; } | cat",
            "a\n0\n",
            0,
        ),
        (": $BASHPID; cat <(echo a | { cat; }) | { cat; }", "a\n", 0),
        (
            ": $BASHPID; for i in 1 2 3; do echo $i; done | while read l; do echo $l; done | tail -1",
            "3\n",
            0,
        ),
        (
            ": $BASHPID; echo $((1/0)) | cat; echo ${PIPESTATUS[*]}; (echo $((1/0))) | cat; echo ${PIPESTATUS[*]}",
            "1 0\n1 0\n",
            0,
        ),
        (
            ": $BASHPID; type nope | cat; nope 2>/dev/null | cat; echo ${PIPESTATUS[*]}",
            "127 0\n",
            0,
        ),
        (
            "(trap '' USR1; sh -c 'kill -USR1 $$; echo alive') | cat",
            "alive\n",
            0,
        ),
        (
            "yes $BASHPID | { head -1 | grep -c .; }; echo $?",
            "1\n0\n",
            0,
        ),
        (
            "x=$(echo a | { cat; echo $((BASHPID != $$)); }); echo $x",
            "a 1\n",
            0,
        ),
        (
            "(echo a | (cat; echo $((BASHPID != $$)))) | cat",
            "a\n1\n",
            0,
        ),
        (
            "{ echo a; exec sh -c 'echo b'; echo no; } | cat; : $BASHPID",
            "a\nb\n",
            0,
        ),
        (
            "{ kill -TERM $BASHPID; echo no; } | cat; echo ${PIPESTATUS[*]}",
            "143 0\n",
            0,
        ),
        ("(ulimit -n 100; ulimit -n; : $BASHPID) | cat", "100\n", 0),
        (
            "x=$(\ntrap 'echo s' USR1\nkill -USR1 $BASHPID\necho in\n); echo $x $?",
            "s in 0\n",
            0,
        ),
        (
            "x=$(\nset -e\nfalse\necho $BASHPID\n); echo [$x] $?",
            "[] 1\n",
            0,
        ),
        (
            "x=$(\ntrap '' USR1\nsh -c 'kill -USR1 $$; echo alive'\nexit 3\n); echo $x $?",
            "alive 3\n",
            0,
        ),
        (
            "( { trap '' USR1; }; sh -c 'kill -USR1 $$; echo alive'); echo $?",
            "alive\n0\n",
            0,
        ),
        (
            "(if true; then trap '' USR1; fi; sh -c 'kill -USR1 $$; echo alive'); echo $?",
            "alive\n0\n",
            0,
        ),
        (
            "(trap 'echo sub' USR1; kill -USR1 $BASHPID); echo after $?",
            "sub\nafter 0\n",
            0,
        ),
        (
            "(trap 'echo sub' USR1; kill -USR1 $BASHPID; echo in; true); echo after $?",
            "sub\nin\nafter 0\n",
            0,
        ),
        (
            "trap 'echo out' TERM; (trap 'echo sub' USR1; kill -USR1 $BASHPID; :); echo after",
            "sub\nafter\n",
            0,
        ),
        (
            "trap 'echo bye' EXIT; (trap 'echo sub' USR1; kill -USR1 $BASHPID; :); echo after",
            "sub\nafter\nbye\n",
            0,
        ),
        (
            "(kill -USR1 $BASHPID; echo no); echo after $?",
            "after 158\n",
            0,
        ),
        (
            "trap 'echo out' USR1; (kill -USR1 $BASHPID; echo no); echo after $?",
            "after 158\n",
            0,
        ),
        (
            "trap 'echo o' USR1; (trap 'echo sub' USR1; kill -USR1 $BASHPID; echo in); kill -USR1 $$; echo after",
            "sub\nin\no\nafter\n",
            0,
        ),
        (
            "f() { kill -USR1 $BASHPID; echo no; }; (f); echo $?",
            "158\n",
            0,
        ),
        (
            r#"(eval 'trap "echo s" USR1; kill -USR1 $BASHPID; :'); echo $?"#,
            "s\n0\n",
            0,
        ),
        (
            r#"echo 'trap "echo s" USR1; kill -USR1 $BASHPID; :' >f; (. ./f); echo $?"#,
            "s\n0\n",
            0,
        ),
        (
            "(trap 'echo s' USR1; sh -c 'kill -USR1 $PPID'; echo in); echo $?",
            "s\nin\n0\n",
            0,
        ),
        ("(sh -c 'kill -USR1 $PPID'; echo no); echo $?", "158\n", 0),
        (
            "x=$(trap 'echo s' USR1; kill -USR1 $BASHPID; echo in); echo $x $?",
            "s in 0\n",
            0,
        ),
        ("x=$(kill -USR1 $BASHPID; echo no); echo $x $?", "158\n", 0),
        (
            "(echo $BASHPID) >f; read p <f; [ $p = $$ ] && echo same; x=$(echo $BASHPID); [ $x = $$ ] && echo same; [ $BASHPID = $$ ] && echo $BASH_SUBSHELL; (echo $BASH_SUBSHELL $((BASHPID != $$))); (:; (echo $BASH_SUBSHELL)); echo $(:; echo $BASH_SUBSHELL)",
            "0\n1 1\n2\n1\n",
            0,
        ),
        (
            "(trap '' USR1; sh -c 'kill -USR1 $$; echo alive'); echo $?",
            "alive\n0\n",
            0,
        ),
        (
            "x=$(trap '' USR1; sh -c 'kill -USR1 $$; echo alive'); echo $x $?",
            "alive 0\n",
            0,
        ),
        (
            "(trap '' USR1; (sh -c 'kill -USR1 $$; echo alive')); sh -c 'kill -USR1 $$; echo no'; echo $?",
            "alive\n158\n",
            0,
        ),
        ("(trap 'echo x' EXIT TERM; exit 3); echo $?", "x\n3\n", 0),
        (
            "(trap 'echo x' EXIT; kill -USR1 $BASHPID; :); echo $?",
            "x\n158\n",
            0,
        ),
        (
            "x=1; (trap : USR1; x=2; echo $x; cd /; exit 4); echo $x $?; [ $PWD = / ] || echo here",
            "2\n1 4\nhere\n",
            0,
        ),
        ("set -e; (trap : USR1; false; echo no); echo no", "", 1),
        (
            "set -e; (trap : USR1; false; echo yes) || echo or; echo on",
            "yes\non\n",
            0,
        ),
        (
            "(trap : USR1; echo a; echo b >&2; read z; echo $z) 2>&1 <<<in; echo $?",
            "a\nb\nin\n0\n",
            0,
        ),
        ("(trap : USR1; exec sh -c 'exit 5'); echo $?", "5\n", 0),
        (
            "(trap : USR1; sleep 0 & wait; echo w); echo $?",
            "w\n0\n",
            0,
        ),
        (
            "for i in 1 2 3; do (trap : INT; [ $i = 2 ] && exit $i; echo $i); done; echo $?",
            "1\n3\n0\n",
            0,
        ),
        (
            "(trap 'echo i' INT; kill -INT $BASHPID; echo in); echo $?",
            "i\nin\n0\n",
            0,
        ),
        ("(kill -INT $BASHPID; echo no); echo $?", "130\n", 0),
        (
            "seq 1 5 | while read l; do (trap : USR1; echo $l; cat); done",
            "1\n2\n3\n4\n5\n",
            0,
        ),
        ("(trap : USR1; printf %100000s x) | wc -c", "  100000\n", 0),
        (
            "x=$(trap : USR1; printf %100000s x); echo ${#x}",
            "100000\n",
            0,
        ),
        (
            "set -o pipefail; (trap : USR1; exit 3) | cat; echo $?",
            "3\n",
            0,
        ),
        (
            "(trap '' TERM; kill $BASHPID; echo in); echo $?",
            "in\n0\n",
            0,
        ),
        (
            "(trap 'echo t; exit 6' TERM; kill $BASHPID; sleep 5; echo no); echo $?",
            "t\n6\n",
            0,
        ),
    ];
    let checks = checks.map(|(script, text, status)| async move {
        let home = TempDir::new()?;
        let mut command = jbash(home.path());
        let output = finish(command.args(["-c", script]).spawn()?, 20).await?;
        let result = (
            String::from_utf8_lossy(&output.stdout),
            output.status.code(),
        );
        assert_eq!(result, (text.into(), Some(status)), "{script}");
        io::Result::Ok(())
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}

/// The handler belongs before the next command, although a thread of the subshell only waits and
/// could take the signal, too.
#[test]
fn a_trap_runs_before_the_next_command() -> io::Result<()> {
    use std::io::{BufRead as _, BufReader, Write as _};
    let tmp = TempDir::new()?;
    let code = "(trap 'n=$((n+1))' USR1; echo $BASHPID; while read -r _; do echo $n; done)";
    let mut child = std::process::Command::new(support::jbash(env!("CARGO_BIN_EXE_jbash")))
        .args(["-c", code])
        .env_clear()
        .env("HOME", tmp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut line = || lines.next().unwrap_or_else(|| Ok(String::new()));
    let subshell = Pid::from_raw(line()?.parse().unwrap());
    let mut input = child.stdin.take().unwrap();
    let wrong = (1..=5000).find_map(|i| {
        kill(subshell, Signal::SIGUSR1).unwrap();
        input.write_all(b"\n").unwrap();
        let seen = line().unwrap();
        (seen != i.to_string()).then_some((i, seen))
    });
    drop(input);
    child.wait()?;
    assert_eq!(wrong, None, "the number of signals sent and handled");
    Ok(())
}

/// Runs a script and returns its output, its errors and what it wrote into the file `f`. All it
/// started must have ended by then.
async fn ends(exe: &Path, code: &str, seconds: u64) -> io::Result<[String; 3]> {
    let tmp = TempDir::new()?;
    let child = shell(exe, tmp.path()).args(["-c", code]).spawn()?;
    let group = Pid::from_raw(child.id().unwrap() as i32);
    // Also ends what is left when another check fails while this one waits.
    let mut guard = Group(Some(group));
    let output = finish(child, seconds).await?;
    let left = async {
        while killpg(group, None).is_ok() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    };
    let ended = timeout(Duration::from_secs(5), left).await;
    ended.map_err(|_| io::Error::other("something still runs"))?;
    guard.0 = None;
    let file = std::fs::read(tmp.path().join("f")).unwrap_or_default();
    Ok([output.stdout, output.stderr, file].map(|b| String::from_utf8_lossy(&b).into_owned()))
}

/// The substitution had what it read as its output, so `{ ls no; } 2> >(tee f >&2) &` wrote the
/// same line for ever.
#[tokio::test]
async fn a_job_writes_into_a_process_substitution() -> io::Result<()> {
    const NO: &str = "ls: no: No such file or directory\n";
    let checks = [
        ("ls no 2> >(tee f >&2) & wait", ["", NO, NO]),
        ("{ ls no; } 2> >(tee f >&2) & wait", ["", NO, NO]),
        ("{ echo hi; } > >(tee f) & wait", ["hi\n", "", "hi\n"]),
        ("echo hi > >(cat) & wait", ["hi\n", "", ""]),
        ("echo hi > >(cat; echo end) & wait", ["hi\nend\n", "", ""]),
        ("f() { echo hi; }; f > >(cat) & wait", ["hi\n", "", ""]),
        (
            "(sleep 0.05; echo late) > >(cat) & wait",
            ["late\n", "", ""],
        ),
        ("echo hi > >(sleep 0.05; cat) & wait", ["hi\n", "", ""]),
        ("echo hi > >(cat > >(cat)) & wait", ["hi\n", "", ""]),
        ("exec 3>&1; echo hi > >(cat >&3) & wait", ["hi\n", "", ""]),
        (
            "{ echo a; ls no; } > >(tee f) 2> >(cat >&2) & wait",
            ["a\n", NO, "a\n"],
        ),
        // What comes before it counts for the substitution, too.
        (
            "cat 2> f < <(echo e >&2; echo in) & wait",
            ["in\n", "", "e\n"],
        ),
        (
            "cat < <(echo e >&2; echo in) 2> f & wait",
            ["in\n", "e\n", ""],
        ),
        // The job's own files change later.
        ("{ exec > >(tee f); echo hi; } & wait", ["hi\n", "", "hi\n"]),
        (
            "{ exec > >(while read -r l; do echo $l; done); echo hi; } & wait",
            ["hi\n", "", ""],
        ),
        (
            "{ echo a > >(sleep 0.05; cat); exec > f; echo b; } & wait",
            ["a\n", "", "b\n"],
        ),
    ];
    let checks = checks.iter().map(|(code, expected)| async move {
        // A circle through a file ends at the limit.
        let code = format!("ulimit -f 64; {code}");
        for exe in [
            Path::new("/bin/bash"),
            &support::jbash(env!("CARGO_BIN_EXE_jbash")),
        ] {
            let seen = ends(exe, &code, 10).await;
            assert_eq!(seen.expect(&code), *expected, "{code}");
        }
        io::Result::Ok(())
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}

/// A fast job has ended before its substitution starts, a slow one after it.
#[tokio::test]
async fn jobs_and_their_substitutions_end_in_any_order() -> io::Result<()> {
    let code = "for i in {1..50}; do \
            { echo $i; } > >(while read -r l; do echo $l; done) & \
            { sleep 0.01; echo $i; } > >(cat) & \
            [ $((i % 5)) != 0 ] || wait; \
        done";
    let mut expected: Vec<_> = (1..=50).chain(1..=50).map(|i| format!("{i}")).collect();
    expected.sort();
    let exe = support::jbash(env!("CARGO_BIN_EXE_jbash"));
    let runs = (0..4).map(|_| async {
        let [output, errors, _] = ends(&exe, code, 20).await?;
        let mut lines: Vec<_> = output.lines().collect();
        lines.sort_unstable();
        assert_eq!(
            (lines, errors.as_str()),
            (expected.iter().map(String::as_str).collect(), "")
        );
        io::Result::Ok(())
    });
    futures::future::try_join_all(runs).await?;
    Ok(())
}

/// After `set -m` a job had no process group of its own: `kill -- -$!` found none, and `kill %1` left
/// the `sleep` of `{ sleep 5; } &` behind.
#[tokio::test]
async fn jobs_have_their_own_process_group_after_set_m() -> io::Result<()> {
    // The program says itself that it runs, as a kill before that misses it in Bash, too. It holds the
    // FIFO open, so the last `read` sees its end only when it is gone.
    const SLEEP: &str = "/bin/sh -c 'exec 4>p; exec /bin/sleep 30'";
    let ends = |job: String, kill: &str| {
        format!(
            "exec 2>/dev/null; mkfifo p; set -m; {job} & exec 3<p; {kill}; wait $!; echo $?; read -t 5 x <&3; echo $?"
        )
    };
    let group = |job: String| {
        format!(
            "{job} & exec 3<p; [ $(/bin/ps -o pgid= -p $!) = $! ] && echo own || echo shared; kill $!"
        )
    };
    let program = || SLEEP.to_string();
    let codes = [
        ends(program(), "kill -- -$!"),
        ends(format!("{{ {SLEEP}; }}"), "kill %1"),
        ends(format!("{{ {SLEEP}; echo no; }}"), "kill -- -$!"),
        ends(format!("({SLEEP}; echo no)"), "kill -INT %1"),
        ends(format!("{{ {SLEEP}; }} | {{ cat; }}"), "kill %1"),
        format!("mkfifo p; set -m; {}", group(program())),
        format!("mkfifo p; (set -m; {})", group(program())),
        format!("mkfifo p; set -m; ({})", group(program())),
        format!("mkfifo p; set -m; set +m; {}", group(program())),
        "set -m; { exit 3; } & fg %1 >/dev/null; echo $?".into(),
    ];
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// `jobs -l` and `jobs %1` ended with 99, `wait -f` and `logout` too or with 2, and `suspend`
/// stopped a script for ever.
#[tokio::test]
async fn jobs_shows_numbers_and_single_jobs() -> io::Result<()> {
    const NUMBER: &str = "sed 's/ [0-9]\\{2,\\} / N /'";
    // Bash 5.3 and JBash leave more room for the state than macOS Bash.
    let codes = [
        format!("sleep 9 & jobs -l | {NUMBER}; jobs -l %1 | {NUMBER}; [ \"$(jobs -l | awk '{{print $2}}')\" = $! ]; echo $?"),
        "sleep 9 & sleep 9 & jobs %2; jobs %1 %2; jobs %-; jobs %%; jobs -r %1; jobs -s %1; echo $?".into(),
        "sleep 9 & jobs %sleep; jobs %?9; [ $(jobs -p %1) = $! ]; echo $?".into(),
        "sleep 9 & exec 2>/dev/null; jobs %1 %3 %1; echo $?; jobs %none; echo $?".into(),
        "jobs %1 2>/dev/null; echo $?; jobs; echo $?".into(),
        "suspend 2>/dev/null; echo $?; (suspend 2>/dev/null; echo $?); suspend 2>/dev/null | cat; echo ${PIPESTATUS[0]}".into(),
        "logout 2>/dev/null; echo $?".into(),
    ]
    .map(|code| format!("( {code}; kill $(jobs -p) 2>/dev/null ) | tr -s ' '"));
    like_bash(&codes.each_ref().map(String::as_str)).await?;
    // macOS Bash has no `wait -f`.
    let tmp = TempDir::new()?;
    for (args, output, code) in [
        (
            ["-c", "sh -c 'exit 3' & wait -f $!; echo $?"].as_slice(),
            "3\n",
            0,
        ),
        (&["--login", "-c", "logout 3; echo no"], "", 3),
    ] {
        let out = run(jbash(tmp.path()).args(args), "").await?;
        assert_eq!(String::from_utf8_lossy(&out.stdout), output, "{args:?}");
        assert_eq!(out.status.code(), Some(code), "{args:?}");
    }
    Ok(())
}
