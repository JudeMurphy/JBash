//! Exit statuses that would tell a caller that all is well when it isn't.

#[path = "support/like.rs"]
mod like;
#[allow(dead_code, reason = "other tests need the rest")]
mod support;

use like::like_bash;
use nix::{
    sys::signal::{Signal, kill},
    unistd::Pid,
};
use std::{
    fs, io,
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    time::Duration,
};
use support::{TempDir, finish, jbash, shell};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::{sleep, timeout},
};

/// `! exit 3` ended a script with 0.
#[tokio::test]
async fn a_negated_exit_keeps_its_status() -> io::Result<()> {
    like_bash(&[
        "! exit 3",
        "! exit 0",
        "! (exit 3); echo $?",
        "(! exit 3); echo $?; x=$(! exit 4); echo $?",
        "f() { ! return 3; }; f; echo $?; g() { ! return 0; }; g; echo $?",
        "f() { ! exit 4; }; f; echo no",
        "f() { exit 5; }; ! f; echo no",
        "! { exit 6; }; echo no",
        "! eval 'exit 7'; echo no",
        "if ! exit 3; then echo no; fi; echo no",
        "! exit 3 || echo no",
        "trap 'echo bye $?' EXIT; ! exit 3",
        "for i in 1 2; do ! break; done; echo $? $i; ! true; echo $?; ! false; echo $?",
    ])
    .await
}

/// `printf %d abc` returned 0, and its message passed every redirect.
#[tokio::test]
async fn printf_reports_a_bad_number() -> io::Result<()> {
    like_bash(&[
        "printf '%d\\n' abc; echo $?; printf '%d\\n' abc 2>/dev/null",
        "printf '%d|%s\\n' 1 a x b; echo $?; printf '%b%d\\n' 'a\\c' x; echo $?",
        "printf '%5d|%-5s|%.2f\\n' 3 a 1.5; echo $?; printf '%d %d\\n' 3; echo $?",
        "printf '%d\\n' 1_0 >/dev/null; echo $?; printf '%x\\n' zz ff 0xff; echo $?",
        "printf -v v '%d' abc; echo $? $v; printf -v v '%05.1f' 2.25; echo $? $v",
        "printf -- '%d\\n' x; echo $?; printf '%d%%\\n' 5 x; echo $?",
        "printf '%d\\n' \"'a\" -7 +7 ' 7' 010 ''; echo $?; printf 'a\\n' x y; echo $?",
        "printf '%d\\n' x | cat; echo ${PIPESTATUS[*]}; printf '%d' 5 && echo ok",
    ])
    .await
}

/// `break` outside a loop ended the script with 0, and nothing after it ran.
#[tokio::test]
async fn break_ends_loops_only() -> io::Result<()> {
    like_bash(&[
        "break; echo $?; continue; echo $?; break abc; echo $?; exit 3",
        "f() { break; echo in; }; f; echo $?; break && echo yes; ! break; echo $?",
        "(break; echo a); x=$(continue; echo b); echo $x; { break; echo c; }; set -e; break; echo d",
        "case a in a) break;; esac; echo a; echo 'break; echo in' >s; . ./s; echo $?",
        "while read -r l; do break; done <<<x; break; echo $?; trap 'break; echo t' EXIT",
        "f() { break; }; for i in 1 2; do f; echo no; done; echo $i",
        "f() { continue; }; for i in 1 2; do f; echo no; done; echo $i",
        "for i in 1 2; do (break; echo no); echo $?; done; for i in 1 2; do eval break; done; echo $i",
        "for i in 1 2; do for j in 1 2; do break 9; done; echo no; done; echo $? $i $j",
        "for i in 1 2; do for j in 1 2; do continue 9; done; echo no; done; echo $? $i $j",
        "for i in 1 2; do for j in 1 2; do continue 2; done; echo no; done; echo $? $i $j",
        "for i in 1 2; do break 0; echo no; done; echo $? $i; while break; do echo no; done; echo $?",
        "for i in 1 2; do break abc; echo no; done; echo no",
        "for i in 1 2; do break 1 2; echo no; done; echo no",
        "trap 'break' USR1; for i in 1 2 3; do kill -USR1 $$; :; done; echo $i",
    ])
    .await
}

/// Shell code in the background ended with the script, so its last commands never ran.
#[tokio::test]
async fn background_code_outlives_the_script() -> io::Result<()> {
    like_bash(&[
        "(sleep 0.1; echo late) & exit 4",
        "sleep 0.1 && echo late & echo first",
        "f() { sleep 0.1; echo late; }; f & (exit 7)",
        "f() { sleep 0.1; }; (f; f; echo late) & exit 2",
        "(trap 'echo late' EXIT; sleep 0.1) & exit 2",
        "(false || sleep 0.1; echo late) & set -e; false",
        "( (sleep 0.1; echo late) & ); echo first",
        "(sleep 0.1; (sleep 0.1; echo late) &) & trap 'echo bye' EXIT",
        "trap '' TERM; trap 'echo no' USR1; (sleep 0.1; echo late) & exit 2",
        "(sleep 0.1; echo late) & exec sh -c 'echo first; exit 5'",
        "(sleep 0.1; echo late) & exec no-such-program; echo no",
        "echo '(sleep 0.1; echo late) & exit 3' | \"$BASH\"",
        "echo a > >(sleep 0.1; cat)",
        "echo a | tee >(while read -r l; do sleep 0.1; echo \"[$l]\"; done) >/dev/null; exit 2",
        "exec 3>&1 > >(while read -r l; do echo \"[$l]\" >&3; done); echo a; echo b; exit 2",
        "exec 5< <(while :; do echo y; done); read -r -u 5 x; echo $x; exit 3",
    ])
    .await
}

/// Only shell code needs the shell: `cd dir && server &` must not hold up the script.
#[tokio::test]
async fn a_server_in_the_background_does_not_hold_the_script() -> io::Result<()> {
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    let checks = [
        "cd . && ./server & exit 4",
        "cd . && ./server & kill -0 $! && exit 4",
        "{ cd .; ./server; } & exit 4",
        "(cd .; if :; then ./server; fi) & exit 4",
        "(cd .; exec ./server) & exit 4",
        "(cd .; command ./server) & exit 4",
        "f() { ./server; }; f >/dev/null 2>&1 & exit 4",
        "x=$( { cd .; ./server; } >/dev/null 2>&1 & echo 4); exit $x",
        "f() { cd .; ./server; }; g() { :; f; }; g & exit 4",
        "(exec >log 2>&1; ./server; :) & exit 4",
        "{ exec >&- 2>&-; ./server; :; } & exit 4",
        "f() { exec >>log 2>/dev/null; ./server; :; }; f & exit 4",
        "coproc { cd .; ./server; }; exit 4",
    ]
    .map(async |code| {
        let home = TempDir::new()?;
        let server = home.path().join("server");
        fs::write(
            &server,
            "#!/bin/sh\nexec >&- 2>&-\n>up\nwhile [ -e up ]; do sleep 0.05; done\n",
        )?;
        fs::set_permissions(&server, fs::Permissions::from_mode(0o755))?;
        let result = finish(shell(&exe, home.path()).args(["-c", code]).spawn()?, 10).await;
        assert_eq!(result.expect(code).status.code(), Some(4), "{code}");
        // The server is there still, or comes up now.
        let up = async {
            while fs::remove_file(home.path().join("up")).is_err() {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(5), up).await.expect(code);
        io::Result::Ok(())
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}

/// The script waited for all shell code in the background, for a loop without end for ever. As
/// in Bash such a job is a process: it goes on without the script, and others can find it.
#[tokio::test]
async fn a_job_goes_on_without_its_script() -> io::Result<()> {
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    // Ends by itself in case this test fails.
    let beat = "for i in {1..200}; do echo $i >beat; sleep 0.05; done";
    let checks = [
        format!("({beat}) & echo $!"),
        format!("{{ {beat}; }} >/dev/null 2>&1 & echo $!"),
        format!("f() {{ {beat}; }}; f >/dev/null 2>&1 & echo $!"),
        format!("x=$( ({beat}) >/dev/null 2>&1 & echo $!); echo $x"),
        format!("(: | cat; {beat}) >/dev/null 2>&1 & echo $!"),
        format!("( ({beat}) & echo $! )"),
        format!("(exec >log 2>&1; {beat}) & echo $!"),
        format!("f() {{ exec >>log 2>/dev/null; {beat}; }}; f & echo $!"),
    ]
    .map(async |code| {
        let home = TempDir::new()?;
        let mut child = shell(&exe, home.path()).args(["-c", &code]).spawn()?;
        let status = timeout(Duration::from_secs(5), child.wait())
            .await
            .expect(&code)?;
        assert_eq!(status.code(), Some(0), "{code}");
        let mut line = String::new();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        timeout(Duration::from_secs(5), stdout.read_line(&mut line)).await??;
        let job = Pid::from_raw(line.trim().parse().expect(&code));

        let file = home.path().join("beat");
        for _ in 0..2 {
            let beats = async {
                while fs::remove_file(&file).is_err() {
                    sleep(Duration::from_millis(5)).await;
                }
            };
            timeout(Duration::from_secs(5), beats).await.expect(&code);
        }
        kill(job, Signal::SIGTERM).expect(&code);
        let ends = async {
            while kill(job, None).is_ok() {
                sleep(Duration::from_millis(5)).await;
            }
        };
        timeout(Duration::from_secs(5), ends).await.expect(&code);
        io::Result::Ok(())
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}

/// What a job sees and what others see of it.
#[tokio::test]
async fn a_job_is_a_process() -> io::Result<()> {
    like_bash(&[
        "(exec sh -c 'echo $$ >pid; exit 3') & wait $!; echo $?; [ $(cat pid) = $! ]; echo $?",
        "(echo $$; sh -c 'echo $PPID' >pid; :) >job & wait; [ $(cat pid) = $! ]; echo $?; [ $(cat job) = $$ ]; echo $?",
        "x=1; { x=2; cd /; umask 077; ulimit -n 99; trap 'echo no' EXIT; trap - EXIT; } & wait; echo $x; umask; pwd | grep -c '^/$'",
        "trap 'echo bye' EXIT; trap 'echo no' USR1; (sleep 5; echo no) & kill -USR1 $!; wait $!; echo $?",
        "(trap 'echo t; exit 5' TERM; >up; for i in {1..100}; do sleep 0.05; done) & until [ -e up ]; do sleep 0.01; done; kill $!; wait $!; echo $?",
        "(sh -c 'kill -INT $PPID; kill -QUIT $PPID'; echo alive) & wait $!; echo $?",
        "(sleep 0.2; kill $$ 2>/dev/null) >/dev/null 2>&1 & echo work",
        "exec 3>f; (echo a >&3; exec 3>&-; echo b) & wait; cat f; echo c >&3; cat f",
        "x=$( (sleep 5) >/dev/null 2>&1 & kill $!; wait $!; echo $?); echo $x",
        "for i in {1..60}; do (exit $i) & p=\"$p $!\"; done; s=0; for q in $p; do wait $q; s=$((s+$?)); done; echo $s",
        "for i in {1..40}; do x=$( { /bin/echo 1; } & { /bin/echo 1; } & wait); echo $x; done",
        "f() { [ $1 = 0 ] || { f $(($1-1)) & wait; echo $1; }; }; f 6",
    ])
    .await
}

/// Darwin gave the signal to the wrong thread now and then, and the job went on.
#[tokio::test]
async fn a_new_job_can_be_killed() -> io::Result<()> {
    let ends = "kill $!; wait $! 2>/dev/null; s=$?; [ $s = 143 ] || echo $s; done";
    let jobs = ["{ :; sleep 1; }", "(sleep 1; :)", "cat <p"];
    let codes = jobs.map(|job| {
        format!("exec 2>/dev/null; mkfifo p; exec 5<>p; for i in {{1..100}}; do {job} >p & {ends}")
    });
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// `exec > log` in a redirected group, function, subshell or job wrote elsewhere.
#[tokio::test]
async fn exec_changes_the_files_of_what_it_is_in() -> io::Result<()> {
    like_bash(&[
        "( exec 3>&1 > log; echo x; echo y >&3 ) & wait; cat log",
        "( exec > log; /bin/echo prog; echo builtin ) & wait; cat log",
        "( exec 2> log; echo err >&2; ls /nope ) & wait; cat log",
        "( exec 2>/dev/null; ls /nope; echo k >&2 ) & wait",
        r#"echo a > in; ( exec < in; read l; echo "[$l]" ) & wait"#,
        "echo a > in; ( exec < in; cat ) & wait",
        "( ( exec > log; echo x ) ; echo out ) & wait; cat log",
        "( f() { exec > log; }; f; echo x ) & wait; cat log",
        "( x=$(echo a); exec > log; echo $x; ( echo sub ); echo b | cat ) & wait; cat log",
        "( echo x ) > log 2>&1 & wait; cat log",
        "( exec >> log; echo x ) > other & wait; cat log other",
        "exec 3>&1; { echo a >&3; echo b; } >log & wait; cat log",
        "( exec 3>&1 >log; echo a >&3; exec >&3; echo b ) & wait; cat log",
        "( { exec >log; echo x; } >other; echo y; exec >&-; echo z ) & wait; cat log other",
        "( f() { exec >log; echo x; }; f >other; echo y; f; echo z ) & wait; cat log other",
        "( exec 2>&1 >log; echo a; echo b >&2 ) & wait; cat log",
        "( exec >log 2>&1; ls /nope; echo b >&2; echo c ) & wait; wc -l <log",
        "echo a >in; ( exec <in; cat; exec <in; read l; echo $l ) & wait",
        "( exec > log; echo x ) > other; cat log other",
        "{ exec > log; echo x; } > other; echo after; cat log other",
        "{ exec > log; echo x; }; echo after",
        "f() { exec > log; echo x; }; f > other; echo after; cat log other",
        "f() { exec > log; echo x; } > other; f; echo after; cat log other",
        "f() { exec > log; echo x; }; f; echo after",
        r#"echo a >in; (exec <in; read l; echo "[$l]") </dev/null"#,
        "echo a >in; exec <in; read l; echo $l",
        r#"x=$(exec >log; echo x); echo "[$x]"; cat log"#,
        "x=$(exec 2>&1; ls /nope); echo ${#x}",
        "(exec >log; echo x) | cat; cat log",
        r#"echo a >in; echo b | { exec <in; read l; echo "$l"; }"#,
        "echo b | { exec >log; cat; }; cat log",
        "printf 'a\\nb\\n' >in; while read l; do exec >log; echo $l; done <in; cat log >&2",
        "printf 'a\\nb\\n' >in; while read l; do exec >>log; echo $l; done <in >other; echo z; cat log other",
        "{ exec 3>f; } >other; echo x >&3; cat f",
        "{ exec 3>f; } 3>other; echo x >&3; cat f other",
        "{ echo a >&3; } 3>f; echo b >&3; cat f",
        "{ exec >log; } >&-; echo b; cat log",
        "( exec 0</dev/null; cat ); echo $?",
        "for i in 1 2; do exec >log$i; echo $i; done >other; cat log1 log2 other",
        "if exec >log; then echo x; fi >other; cat log other",
        "case a in a) exec >log; echo x;; esac >other; cat log other",
        "{ { exec >log; echo x; } >o1; echo y; } >o2; cat log o1 o2",
        "{ exec >log; echo x; false; } >other || echo no; cat log other",
        "f() { exec >log; return 3; }; f >other; echo $?; cat log other",
        "for i in 1 2 3; do { exec >log; break; } >other; done; echo z; cat log other",
        "printf 'a\\nb\\n' >in; { read x; { read y; echo $x$y; } ; } <in",
        "printf 'a\\nb\\n' >in; { read x; f() { read y; echo $x$y; }; f; } <in",
        "exec 5>f; { echo a >&5; } 5>g; echo b >&5; cat f g",
        "( trap 'echo bye' EXIT; exec >log ) >other; cat log other",
        "trap 'echo bye' EXIT; { exec >log; } >other; cat log other",
        "{ exit 3; } >other; echo no",
        "trap 'echo bye' EXIT; { exit 3; } >other",
        "f() { x=$(echo in); echo $x; } 2>/dev/null; f >log; f; cat log",
        "{ sleep 0.2; echo a; } >f & { exec >g; echo b; } & wait; cat f g",
        "eval 'exec >log; echo x'; echo y",
        "{ cat <<<a; } >log; cat log",
        "{ /bin/echo a; echo b; } >log; cat log",
        "{ ls /nope; } 2>log; wc -l <log",
        "echo a | while read l; do echo $l; exec >log; echo b; done; cat log",
        r#"exec 3>&1; x=$({ exec >&3; echo direct; } ); echo "[$x]""#,
        "{ ( exec >&- ; echo x ); echo $?; } >log 2>/dev/null; cat log",
    ])
    .await
}

/// After `exec no-such-program` the script went on and could end with 0.
#[tokio::test]
async fn a_failed_exec_ends_the_script() -> io::Result<()> {
    like_bash(&[
        "exec no-such-program; echo no",
        "exec no-such-program || echo no; echo no",
        "exec /etc/hosts; echo no",
        "exec -a x no-such-program; echo no",
        "exec 2>/dev/null no-such-program; echo no",
        "f() { exec no-such-program; }; f; echo no",
        "if exec no-such-program; then echo no; fi; echo no",
        "(exec no-such-program; echo no); echo $?; x=$(exec no-such-program; echo no); echo $? $x",
        "{ exec no-such-program; echo no; } & wait $!; echo $?",
        "echo a | exec no-such-program; echo $?",
        "shopt -s execfail; exec no-such-program; echo $?",
        "exec 3</nope; exec sh -c 'exit 3'; echo no",
    ])
    .await
}

/// Beside other threads a job stays part of the shell, which then waits for it. Takes the 2
/// seconds after which the shell says so.
#[tokio::test]
async fn a_signal_ends_the_wait_for_background_code() -> io::Result<()> {
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    let home = TempDir::new()?;
    let code = "trap : TERM; trap 'echo bye' EXIT; : | { (for i in {1..99}; do sleep 0.1; done) & :; }; exit 4";
    let mut child = shell(&exe, home.path()).args(["-c", code]).spawn()?;
    let mut line = String::new();
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    timeout(Duration::from_secs(10), stderr.read_line(&mut line)).await??;
    assert_eq!(
        line,
        "jbash: the script has ended, waiting for its background job: \
         ( for i in {1..99}; do sleep 0.1; done )\n"
    );
    kill(Pid::from_raw(child.id().unwrap() as i32), Signal::SIGTERM)?;
    let result = finish(child, 10).await?;
    assert_eq!(
        (result.status.signal(), result.stdout.as_slice()),
        (Some(15), b"bye\n".as_slice())
    );
    Ok(())
}

/// `kill $COPROC_PID` found no such process, and the `wait` after it hung.
#[tokio::test]
async fn coprocesses_are_jobs() -> io::Result<()> {
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    let checks = [
        ("coproc cat; kill $COPROC_PID; wait $COPROC_PID; echo $?", "143\n"),
        ("coproc cat; kill -0 $! && [ $! = $COPROC_PID ]; echo $?; kill -9 %1; wait %1; echo $?", "0\n137\n"),
        ("coproc cat; echo hi >&${COPROC[1]}; read -r -u ${COPROC[0]} x; echo $x; eval \"exec ${COPROC[1]}>&-\"; wait; echo end", "hi\nend\n"),
        ("coproc X { trap 'exit 7' TERM; echo up; while :; do sleep 0.05; done; }; read -r -u ${X[0]} x; kill $X_PID; wait $X_PID; echo $? $x", "7 up\n"),
        ("coproc cat; echo last", "last\n"),
    ]
    .map(async |(code, expected)| {
        let home = TempDir::new()?;
        let result = finish(shell(&exe, home.path()).args(["-c", code]).spawn()?, 10).await;
        let result = result.expect(code);
        assert_eq!(String::from_utf8_lossy(&result.stdout), expected, "{code}");
        io::Result::Ok(())
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}

/// `readonly x=1; f() { x=2; }; f; rm …` went on after the function with 0.
#[tokio::test]
async fn an_error_leaves_all_functions() -> io::Result<()> {
    like_bash(&[
        "readonly x=1; f() { x=2; echo no; }; f; echo no",
        "readonly x=1; f() { g; echo no; }; g() { x=2; }; trap 'echo bye $?' EXIT; f || echo no",
        "readonly x=1; f() { x=2; }; (f; echo no); echo $?; y=$(f; echo no); echo $? \"$y\"",
        "readonly x=1; f() { x=2; }; trap 'echo no' ERR; f; echo no",
        "readonly x=1; f() { x=2; }\nf; echo no\necho $?\nif f; then echo no; fi; echo no\necho $?",
        "readonly x=1; f() { local x=2; echo $? $x; }; f; set -e; f; echo no",
        "readonly x=1; f() { local a=3 x b=4; echo $? $a $b; declare -i x=5; echo $? $x; }; f",
        "readonly x=1; for x in 2 3; do echo no; done; echo $? $x",
        "f() { local -r y=1; y=2; echo no; }; f; echo no",
        "set -e\nreadonly x=1\nx=2\necho no",
        "f() { x=$((1/0)); echo no; }; f; echo no",
        "f() { local x=$((1/0)); echo no; }\nf; echo no\necho $? $x",
        "echo a >$((1/0)); echo no\necho $?\nx=$((1/0)) true; echo no\necho $?",
        "f() { echo ${1:?need}; echo no; }; f || echo no; echo no",
        "f() { set -u; echo $x; echo no; }; trap 'echo bye $?' EXIT; f; echo no",
        "echo 'echo ${x?bad}; echo no' >s; . ./s; echo no",
        "set -u; ((x)); echo no",
        "echo 'f() { x=$((1/0)); }; f; echo no\necho $?\necho ${y?bad}\necho no' >s; \"$BASH\" s; echo $?",
    ])
    .await
}

/// After `echo ${x!}` or a refused `r=2 true` a script with `set -e` went on and ended with 0.
#[tokio::test]
async fn errors_end_a_script_with_errexit() -> io::Result<()> {
    let codes = [
        "echo ${x!}",
        "echo ${x!} || echo or",
        "f() { echo ${x!}; }; f",
        "(echo ${x!}); echo no",
        "echo ${x?gone}",
        "set -u; echo $x",
        "f() { echo ${x?gone}; }; f",
        "r=2 || echo or",
        "r=2 true",
        "r=2 true || echo or",
        "r=2 /usr/bin/true",
        "until export r=4; do echo u; break; done",
        "export r=4 || echo or",
        "read r <<<z || echo or",
        "printf -v r z || echo or",
        "getopts a r -a || echo or",
        "let r=4 || echo or",
        "((r=4)) || echo or",
        "! for r in 1; do echo in; done",
        "for r in 1; do echo in; done || echo or",
        // These go on.
        "until eval 'r=9'; do echo u; break; done",
        "declare r=4 || echo or",
        "unset r || echo or",
        "f() { local r=4 || echo or; }; f",
        "set -u; for ((i=0; i<2; i+=1/0)); do echo in; done",
        "for ((i=1/0; i<2; i++)); do echo in; done",
        "if ((1/0)); then echo t; else echo f; fi",
        "eval 'echo $((1/0))' || echo or",
    ];
    let codes = codes.map(|code| format!("set -e; readonly r=1; {code}\necho last $?"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// `echo ${a[1/0]}` in a `-c` string let the next line run, which ended with 0.
#[tokio::test]
async fn an_invalid_subscript_ends_a_command_string() -> io::Result<()> {
    let codes = [
        "echo ${a[1/0]}",
        "echo ${a[1/0]} || echo or",
        "a[1/0]=2; echo no",
        "f() { a[1/0]=2; }; f",
        "(a[1/0]=2; echo no); echo $?",
        "x=$(echo ${a[1/0]}; echo no); echo $? $x",
        "trap 'echo bye $?' EXIT; echo ${a[1/0]}",
        "echo 'a[1/0]=2; echo no\necho next' >s; \"$BASH\" s",
    ];
    let codes = codes.map(|code| format!("{code}\necho last $?"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// `a=([i+1]=x)` and `declare a[i+1]=x` wrote to index 0 without a word.
#[tokio::test]
async fn subscripts_of_new_elements_are_expressions() -> io::Result<()> {
    let codes = [
        "a=([1+1]=5)",
        "a=([i]=5 [$i+1]=6 7)",
        "a=([i++]=5 [i++]=6)",
        "a=([0x10]=x [010]=y [ 2 ]=z)",
        "a=([\"1\"]=x ['2']=y [$(echo 3)]=z)",
        "a=(1 2 3); a+=([3+1]=x [9]=y z)",
        "a=(\"[1+1]=5\")",
        "x='[1+1]=5'; a=($x)",
        "declare a=([1+1]=5)",
        "declare -a a=([i]=5 6)",
        "declare a[1+1]=5",
        "typeset -a a=([1+1]=5 [i]=6)",
        "readonly a=([1+1]=5)",
        "f() { local a=([1+1]=5); echo ${!a[@]}; }; f",
        "f() { local -a a=([i*2]=5); echo ${!a[@]}; }; f",
        "a[-1]=x",
        "a[-1]+=x",
        "a=([1/0]=2); echo no",
        "a=([1 2]=x); echo no",
        "echo 'a=([1/0]=2); echo no\\necho next' >s; \"$BASH\" s",
    ];
    let end = "echo \"$? $i ${#a[@]} ${!a[*]}|${a[*]}\"";
    let codes = codes.map(|code| format!("i=3; {code}\n{end}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// `((1/0)) || echo wrong` ended the script.
#[tokio::test]
async fn a_wrong_expression_fails_only_its_command() -> io::Result<()> {
    like_bash(&[
        "((1/0)); echo $?; ((1+)) || echo $?; ((08)) && echo no; echo $?",
        "if ((1/0)); then echo no; else echo $?; fi; while ((1/0)); do echo no; done; echo $?",
        "for ((i=1/0; i<2; i++)); do echo no; done; echo $?",
        "for ((i=0; i<1/0; i++)); do echo no; done; echo $?",
        "for ((i=0; i<2; i+=1/0)); do echo $i; done; echo $?",
        "for ((i=0; i<2; i++)); do x=$((1/0)); echo no; done; echo no",
        "[[ 1/0 -eq 1 ]]; echo $?; [[ a = a && 1/0 -gt 2 || a = a ]]; echo $?; [[ ! 1/0 -gt 2 ]]; echo $?",
        "[[ $((1/0)) = a ]]; echo no",
        "(( $((1/0)) )); echo no",
        "f() { ((1/0)); echo $?; }; f; echo $?",
    ])
    .await
}

/// `echo ${x!}` printed `${x!}` and returned 0.
#[tokio::test]
async fn a_bad_substitution_is_an_error() -> io::Result<()> {
    like_bash(&[
        "echo ${x!}; echo no",
        "echo \"a${x!}b\"; echo no",
        "echo ${x:-${y!}}; echo no",
        "f() { echo ${1a}; echo no; }; f; echo no",
        "(echo ${x!}; echo no); echo $?; y=$(echo ${}; echo no); echo $? \"$y\"",
        "echo ${x y}; echo no\necho $?",
        "cat <<X; echo $?\na ${x!} b\nX\ncat <<'X'; echo $?\na ${x!} b\nX",
        "echo '${x!}' \\${x!} \"\\${x!}\" $'${x!}' \"$\"{x!} a$ {b}; a='$'; echo $a{x!} ${a}{x!}",
        "[[ 'a${' = a'${' ]]; echo $?; case 'a${b}' in *'${b}') echo yes;; esac; echo ${x:-'${'}",
    ])
    .await
}

/// `eval ")"` ended the whole script, also before `||`. So did a trap and a sourced file that
/// can't be parsed. The number is 1 in Bash 3.2 and 2 in 5.3.
#[tokio::test]
async fn a_syntax_error_in_eval_fails_only_its_command() -> io::Result<()> {
    like_bash(&[
        "eval \")\"; echo b $(($? > 0))",
        "printf 'fi\\necho no\\n' >bad; . ./bad; echo b $(($? > 0))",
        "eval \"if\"; echo b $(($? > 0))",
        "set -e; eval \")\"; echo no",
        "printf 'fi\\necho no\\n' >bad; set -e; . ./bad; echo no",
        "set -e; eval \")\" || echo or; echo b",
        "trap \")\" EXIT; echo a",
        "trap \"echo x; )\" EXIT; exit 3",
        "trap \")\" USR1; kill -USR1 $$; echo $?; kill -USR1 $$; echo n",
        "f() { eval \")\"; echo f $(($? > 0)); }; f; echo b $(($? > 0))",
        "f() { eval \"if\"; }; f; echo b $(($? > 0))",
        "printf 'fi\\necho no\\n' >bad; . ./bad || echo or; echo b",
        "x=$(eval \")\"; echo i); echo $x $(($? > 0))",
        "(eval \")\"; echo i); echo $(($? > 0))",
        "for i in 1 2; do eval \")\"; echo $i; done",
        "if eval \")\"; then echo t; else echo e $(($? > 0)); fi",
        "printf 'fi\\necho no\\n' >bad; x=$(. ./bad; echo $(($? > 0))); echo $x",
        "eval \"\\\"abc\"; echo $(($? > 0))",
        "eval \"f() {\"; echo $(($? > 0)); f; echo $(($? > 0))",
        "trap \")\" ERR; false; echo b $(($? > 0))",
        "eval \")\" >f; echo $(($? > 0)); command eval \")\"; echo $(($? > 0)); builtin eval \")\"; echo $(($? > 0))",
        "eval \")\" & wait $!; echo $(($? > 0))",
        "eval \")\" | cat; echo $((PIPESTATUS[0] > 0))",
        "while eval \")\"; do echo no; done; echo $(($? > 0))",
        "eval \")\"; eval \"echo ok\"; echo $(($? > 0))",
        "eval \")\"; exit $(($? > 0))",
        "eval \"echo a; exit 4; )\"; echo $(($? > 0))",
        "f() { . ./bad; return 7; }; printf 'fi\\necho no\\n' >bad; f; echo $?",
        "trap \"echo bye\" EXIT; eval \")\"; echo b",
        "fi; echo no",
        "echo a; x=$(echo a; )); echo no",
    ])
    .await?;
    // 3.2 goes on here, 5.3 doesn't.
    let home = TempDir::new()?;
    let mut command = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), home.path());
    let posix = command.args(["-c", "set -o posix; eval ')'; echo no"]);
    let output = finish(posix.spawn()?, 20).await?;
    assert_eq!((output.stdout, output.status.code()), (vec![], Some(2)));
    Ok(())
}

/// Only the line with the error ended, so half a result with status 0 looked like a whole one.
#[tokio::test]
async fn an_error_ends_all_lines_of_a_substitution() -> io::Result<()> {
    like_bash(&[
        "x=$(\necho a\necho $((1/0))\necho b\n); echo \"[$x]\" $?",
        "x=$(\necho a\nreadonly r=1; r=2\necho b\n); echo \"[$x]\" $?",
        "x=$(\necho a\nf() { echo $((1/0)); echo f; }; f\necho b\n) || echo or; echo \"[$x]\"",
        "x=$(\necho a\n(echo $((1/0)))\necho b\n); echo \"[$x]\" $?",
        "x=$(\necho a\nfalse\necho $?\nexit 4\necho b\n); echo \"[$x]\" $?",
        "x=$(\ntrap 'echo bye' EXIT\necho $((1/0))\necho b\n); echo \"[$x]\" $?",
        "set -e; x=$(\necho a\nfalse\necho b\n) || echo or; echo \"[$x]\"",
        "echo \"$(\necho a\necho $((1/0))\necho b\n)\"; echo $?",
    ])
    .await
}
