//! Exit statuses that would tell a caller that all is well when it isn't.

#[path = "support/like.rs"]
mod like;
#[allow(dead_code, reason = "other tests need the rest")]
mod support;

use like::like_bash;
use nix::{
    sys::signal::{SigSet, Signal, kill},
    unistd::Pid,
};
use std::{
    fs, io,
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::Path,
    time::Duration,
};
use support::{TempDir, finish, jbash, shell};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    time::{sleep, timeout},
};

/// A folder with scripts that have already run. macOS checks each new program before its first
/// start. With some hundred at once the checking program crashed, and for seconds nobody on the Mac
/// could start another one. So a test makes each script once, and its shells get links to it.
async fn scripts<const N: usize>(
    names: [&str; N],
    text: impl Fn(&str) -> String,
) -> io::Result<TempDir> {
    let dir = TempDir::new()?;
    for name in names {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(&path, format!("#!/bin/sh\necho {}\n", text(name)))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        tokio::process::Command::new(&path).output().await?;
    }
    Ok(dir)
}

/// Two shells that both find no script would also be the same.
async fn finds(code: &str, output: &str) -> io::Result<()> {
    let dir = TempDir::new()?;
    let bash = shell(Path::new("/bin/bash"), dir.path())
        .args(["-c", code])
        .spawn()?;
    let out = finish(bash, 5).await?;
    assert_eq!(String::from_utf8_lossy(&out.stdout), output, "{code}");
    Ok(())
}

/// The shell went on with the program that it had found first, also from a folder that was no
/// longer in PATH, and looked up a relative folder from where it had started.
#[tokio::test]
async fn a_program_comes_from_the_present_path() -> io::Result<()> {
    let text = |name: &str| format!("{name} \"${{0#$PWD/}}\"");
    let made = scripts(["a", "b", "sub/bin", "start/bin"], text).await?;
    let make = format!(
        "for d in a b sub/bin start/bin; do mkdir -p $d; ln {}/$d $d/foo; done; \
        s=/usr/bin:/bin; cd start; PATH=",
        made.path().display()
    );
    finds(&format!("{make}../a:$s; foo"), "a ../a/foo\n").await?;
    let codes = [
        "../a:$s; foo; PATH=../b:$s; foo",
        "$PWD/../a:$s; foo; PATH=$PWD/../b:$s; foo; hash -t foo 2>/dev/null | wc -l",
        "$PWD/../a:$s; foo; PATH=$PWD/../b:$s foo; foo; (PATH=$PWD/../b:$s; foo); foo",
        "$PWD/../a:$s; foo; f() { local PATH=$PWD/../b:$s; foo; }; f; foo",
        "$PWD/../a:$s; g() { foo; }; foo; PATH=$PWD/../b:$s g; foo; unset PATH; foo; echo $?",
        "$PWD/../a:$s; hash -p $PWD/../b/foo foo; foo; PATH=$s; foo; echo $?",
        // Not where it started, but where it is.
        "bin:$s; foo | sed 's/ .*//'; cd ../sub; foo | sed 's/ .*//'; type -P foo; type -aP foo; (exec foo) | wc -l",
        "bin:$s; export PATH; cd ../sub; env foo; x=$(foo); echo ${x% *}; foo > out & wait; wc -l < out",
        ":$s; cd ../sub/bin; foo | sed 's/ .*//'; type -P foo; cd ../../start/bin; foo | cat; cd /; foo; echo $?",
        ".:$s; cd ../sub/bin; foo; cd ../../a; foo",
        "$s; HOME=${PWD%/*}; PATH='~/a:/usr/bin:/bin'; foo | sed 's/ .*//'",
    ]
    .map(|code| format!("{make}{code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// Three folders with a program `foo` of their own, one of them with a `cat`, too. The code makes
/// them out of the scripts beside it.
async fn folders() -> io::Result<(TempDir, String)> {
    let text = |name: &str| match name {
        "cat" => "own cat".to_owned(),
        folder => format!("{folder} \"${{0#$root/}}\""),
    };
    let made = scripts(["a", "b", "sub/bin", "cat"], text).await?;
    let from = made.path().display();
    let code = format!(
        "export root=$PWD; for d in a b sub/bin; do mkdir -p $d; ln {from}/$d $d/foo; done; \
        ln {from}/cat b/cat; echo text | tee t > b/t; s=/usr/bin:/bin; PATH="
    );
    finds(&format!("{code}b:$s; foo; cat t"), "b b/foo\nown cat\n").await?;
    Ok((made, code))
}

/// Behind `.` in PATH the shell kept the program of the folder it had been in before.
#[tokio::test]
async fn a_program_is_looked_up_again_after_cd() -> io::Result<()> {
    let (_made, make) = folders().await?;
    let codes = [
        ".:$PWD/b:$s; foo; cd a; foo; cd ..; foo; x=$(hash -t foo; type foo); echo ${x//$root/}",
        ":$PWD/b:$s; foo; cd a; foo | cat; x=$(foo); echo $x",
        "./.:$PWD/b:$s; foo; cd a; foo; cd ../sub/bin; foo; cd ..; foo",
        ".:$PWD/b:$s; cd a; foo; cd ../sub; foo; x=$(type -P foo); echo ${x#$root/}",
        "$PWD/b:.:$s; foo; cd a; foo",
        "a:$PWD/b:$s; foo; foo; type foo; hash -t foo",
        ".:a:$s; foo; cd b; foo; cd ../sub/bin; foo",
        // A place that the script gave itself counts everywhere.
        ".:$s; hash -p $PWD/a/foo foo; foo; cd b; foo",
        ".:$s; cat t; cd b; cat t; cat t | head -1; cd ..; cat t",
        // What was found in a folder with a name stays, as long as nobody asks for more.
        "$PWD/a:$PWD/b:$s; foo; rm a/foo; foo 2>/dev/null; echo $?",
        "$PWD/a:$PWD/b:$s; shopt -s checkhash; foo; rm a/foo; foo; foo",
        "$PWD/a:$PWD/b:$s; set +h; foo; rm a/foo; foo; hash -t foo 2>/dev/null; echo $?",
        "$PWD/a:$PWD/b:$s; set -o posix; foo; rm a/foo; foo",
        "$PWD/a:$PWD/b:$s; foo; set +h; rm a/foo; foo; set -h; foo 2>/dev/null; echo $?",
        "$PWD/a:$PWD/b:$s; foo; rm a/foo; hash -r foo; echo $?; foo; hash -t foo | wc -l",
        "$PWD/a:$s; hash -r foo no/slash nowhere cat 2>/dev/null; echo $?; hash -t foo cat | wc -l",
    ]
    .map(|code| format!("{make}{code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// `hash` did not find functions and builtins, which Bash passes over.
#[tokio::test]
async fn hash_passes_over_functions_and_builtins() -> io::Result<()> {
    like_bash(&[
        "f() { :; }; hash -r f; echo $?; hash f; echo $?; hash -r declare; echo $?; hash declare; echo $?",
        "f() { :; }; hash -r f nowhere cat declare 2>/dev/null; echo $?; hash -t cat; hash nowhere; echo $?",
        "hash f/g; echo $?; alias a=b; hash a; echo $?; hash if; echo $?; enable -n echo; hash echo; hash -t echo",
    ])
    .await
}

/// After `cd` the shell still said `./foo` where there is none, or the place behind `.`.
#[tokio::test]
async fn the_shell_names_the_program_that_it_would_run() -> io::Result<()> {
    let (_made, make) = folders().await?;
    let codes = [
        ".:$s; cd a; foo; cd ..; hash -t foo; echo $?; command -v foo; echo $?; type -p foo; echo $?; \
            type foo; echo $?; command -V foo; echo $?; foo; echo $?",
        ".:$PWD/b:$s; foo; cd a; hash -t foo; command -v foo; type -p foo; type -P foo; type foo; foo; \
            cd ../sub; x=$(hash -t foo; type foo); echo ${x//$root/}",
        ".:$PWD/b:$s; cd a; foo; cd ..; hash -t foo; echo $?; x=$(command -v foo; type foo); \
            echo ${x//$root/}; foo; hash -d foo; cd a; hash -t foo; echo $?",
        "a:$s; foo; hash -t foo; cd b; hash -t foo; type -p foo; foo; echo $?",
        "../b:$s; cd a; foo; hash -t foo; cd ../b; foo; hash -t foo; rm foo; foo; echo $?",
        "$s; hash -p foo foo; foo; echo $?; hash -t foo; cd a; foo; hash -t foo; cd ../b; mv foo ls; \
            hash -p ls ls; ls; cd ..; ls > /dev/null; echo $?; hash -t ls",
    ]
    .map(|code| format!("{make}{code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// With `.` in PATH a file in the present folder ran instead of the program that the script had
/// named with `hash -p`, whoever had put it there.
#[tokio::test]
async fn a_place_from_hash_p_wins_over_a_planted_file() -> io::Result<()> {
    let made = scripts(["planted"], str::to_owned).await?;
    let make = format!(
        "ln {}/planted cat; mkdir a; echo text > t; s=/usr/bin:/bin; PATH=",
        made.path().display()
    );
    finds(&format!("{make}.:$s; cat t"), "planted\n").await?;
    let runs = "cat t; cat t | cat; x=$(cat t); echo $x; (cat t); cat t & wait; command cat t; \
        f() { cat t; }; f; eval 'cat t'; type cat; type -p cat; command -v cat; hash -t cat; \
        cd a; cat ../t; cd ..; exec cat t";
    let paths = [
        ".:$s",
        ":$s",
        ":/bin",
        "/usr/bin:.:/bin",
        "./.:$s",
        "/bin::",
        "a/..:$s",
        "$s",
    ];
    let mut codes = paths
        .map(|path| format!("{make}{path}; hash -p /bin/cat cat; {runs}"))
        .to_vec();
    codes.extend([
        // Only what the search itself has found stands behind the folder.
        format!("{make}.:$s; cd a; cat ../t; cd ..; {runs}"),
        format!("{make}.:$s; cd a; cat ../t; cd ..; hash -p /bin/cat cat; {runs}"),
        format!("{make}.:$s; cd a; hash cat; hash -r cat; cd ..; {runs}"),
        format!("{make}$s; hash -p /bin/cat cat; PATH=.:$s; {runs}"),
        format!("{make}$PWD/a:.:$s; hash -p $PWD/a/none cat; cat t 2>/dev/null; echo $?"),
        format!("{make}.:$s; command -p cat t; {runs}"),
        format!("{make}.:$s; hash -p a cat 2>/dev/null; echo $?; cat t"),
        format!("{make}.:$s; hash cat -p /bin/cat 2>/dev/null; echo $?; cat t"),
    ]);
    // Beside another option `-p` counted for nothing.
    for options in [
        "-r -p /bin/cat",
        "-rp /bin/cat --",
        "-p /bin/cat -r",
        "-dp/bin/cat",
        "-p /bin/cat -d",
        "-lrp /bin/cat",
        "-l -d -p /bin/cat",
    ] {
        codes.push(format!("{make}.:$s; hash {options} cat; echo $?; {runs}"));
    }
    like_bash(&codes.iter().map(String::as_str).collect::<Vec<_>>()).await
}

/// After one command with a PATH of its own the shell had forgotten what `hash -p` had said.
#[tokio::test]
async fn a_path_for_one_command_changes_no_places() -> io::Result<()> {
    let made = scripts(["a", "b", "safe"], str::to_owned).await?;
    let make = format!(
        "root=$PWD; for d in a b safe; do mkdir $d; for n in cat foo; do ln {}/$d $d/$n; done; done; \
        echo text > t; g() {{ cat t; }}; say() {{ x=$(type cat; hash -t foo); echo ${{x//$root/}}; }}; \
        exec 2>/dev/null; s=/usr/bin:/bin; PATH=$PWD/b:$s; hash -p $PWD/safe/cat cat; ",
        made.path().display()
    );
    finds(&format!("{make}foo; cat t"), "b\nsafe\n").await?;
    let codes = [
        "PATH=$s cat t; cat t; say",
        "PATH=$s command cat t; cat t; say",
        "PATH=$s env cat t; cat t; say",
        "PATH=$PWD/a:$s cat t; PATH=$PATH cat t; cat t; say",
        "x=$(PATH=$s cat t); echo $x; (PATH=$s cat t); PATH=$s cat t | cat; cat t; say",
        "foo; PATH=$PWD/a:$s foo; foo; say",
        "PATH=$PWD/a:$s foo; say; foo",
        "PATH=$PWD/a:$s hash foo; say; foo; cat t",
        "PATH=$s type cat | wc -l; PATH=$s hash -t cat | wc -l; PATH=$s hash -d cat; cat t; say",
        "shopt -s execfail; PATH=$s exec ./none; cat t; say",
        // It counts for all that these run, and then Bash forgets the places.
        "PATH=$s g; cat t; say",
        "PATH=$s eval 'cat t; g'; cat t; say",
        "echo 'cat t; foo' > x; PATH=$PWD/a:$s . ./x; cat t; say",
        "f() { local PATH=$s; cat t; }; f; cat t; say",
        "PATH=$s; cat t; say",
        "set +h; cat t; say; hash -p $PWD/a/cat cat; echo $?; hash cat; echo $?; set -h; cat t; say",
    ]
    .map(|code| format!("{make}{code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// A file with that name in the present folder ran instead of the one in PATH, whoever put it
/// there.
#[tokio::test]
async fn a_sourced_name_is_looked_up_in_path() -> io::Result<()> {
    let make = "root=$PWD; mkdir lib next; for d in . lib next; do \
        echo \"echo $d \\$# \\${BASH_SOURCE#\\$root/}\" > $d/x.sh; done; \
        echo 'echo own' > own.sh; s=/usr/bin:/bin; ";
    let codes = [
        "PATH=$PWD/lib:$s; . x.sh; source x.sh a b; . -- x.sh -p c",
        "PATH=$PWD/lib:$s . x.sh; . x.sh; PATH=$PWD/lib; . x.sh; unset PATH; . x.sh",
        "for p in . '' ./next next $PWD/next; do PATH=$p:$PWD/lib:$s; . x.sh; done",
        "PATH=$PWD/lib:$s; . ./x.sh; . own.sh; cd next; . x.sh; . own.sh 2>/dev/null; echo $?",
        "PATH=$PWD/lib:$s; shopt -u sourcepath; . x.sh",
        "PATH=$PWD/lib:$PWD/next:$s; chmod 0 lib/x.sh; . x.sh; mkdir next/own.sh; . own.sh",
        "PATH=$PWD/lib:$s; f() { . x.sh; }; f; (. x.sh); x=$(. x.sh); echo $x; . x.sh | cat",
        "PATH=$PWD/lib:$s; command . x.sh; builtin source x.sh; . x.sh & wait",
        "PATH=$PWD/lib:$s; echo 'return 3' > lib/r.sh; . r.sh; echo $?; type . source",
        "PATH=$PWD/lib:$s; set -o posix; . x.sh; . ./own.sh",
    ]
    .map(|code| format!("{make}{code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await?;
    // As Bash 5.3 does. The older one has no such option, and takes the last one also with `posix`.
    let dir = TempDir::new()?;
    let mut bash = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), dir.path());
    let code = "PATH=$PWD/lib:$s; . -p $PWD/next:$PWD/lib x.sh y; . -p '' x.sh; . -p lib ./x.sh; \
        exec 2>/dev/null; . -p $PWD/lib own.sh; echo $?; set -o posix; . own.sh; echo no";
    let out = finish(bash.args(["-c", &format!("{make}{code}")]).spawn()?, 5).await?;
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(text, "next 1 next/x.sh\n. 0 ./x.sh\n. 0 ./x.sh\n1\n");
    assert_eq!(out.status.code(), Some(1));
    Ok(())
}

/// Between the capital and the small letters are signs that mean something in a word.
#[tokio::test]
async fn braces_count_over_the_signs_between_the_letters() -> io::Result<()> {
    like_bash(&[
        "echo {a..Z}; echo {Z..a}; echo \"{a..Z}\"",
        "for i in {Y..c}; do printf '<%s>' \"$i\"; done; a=({Z..b}); echo ${#a[@]}",
    ])
    .await?;
    // Only Bash 5.3 knows these. It lets the backslash take the meaning of the quote after it, so
    // that what a script had quoted is a command. Here it is a sign like the others.
    let dir = TempDir::new()?;
    let mut bash = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), dir.path());
    let code = r#"echo {A..z..27}'$(echo q)'; echo {A..z..27}"q r"x'y'; echo {A..z..27}`echo q`
        echo {A..z..27}{'q',"r"} {A..z..27}{1,2}'q' {{A..z..27},b}'c'; echo {A..z..27}q {a,b}\'"#;
    let out = finish(bash.args(["-c", code]).spawn()?, 5).await?;
    let expected = r"A$(echo q) \$(echo q) w$(echo q)
Aq rxy \q rxy wq rxy
Aq \q wq
Aq Ar \q \r wq wr A1q A2q 1q 2q w1q w2q Ac \c wc bc
Aq q wq a' b'
";
    assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
    Ok(())
}

/// Programs got the signal back, whatever the script and its caller had said.
#[test]
fn an_ignored_sigpipe_stays_ignored() -> io::Result<()> {
    use std::os::unix::process::CommandExt as _;
    let dir = TempDir::new()?;
    fs::write(dir.path().join("big"), "x line of text\n".repeat(20_000))?;
    for code in [
        "/bin/cat big | true; echo ${PIPESTATUS[*]}",
        "cat big | head -1; echo ${PIPESTATUS[*]}",
        "grep -n x big | head -1; echo ${PIPESTATUS[*]}",
        "sort big | true; echo ${PIPESTATUS[*]}",
        "(sed -n 1,19999p big) | true; echo ${PIPESTATUS[*]}",
        "f() { cat big; echo after $? >&2; }; f | true; echo ${PIPESTATUS[*]}",
        "while echo y; do :; done | head -1; echo ${PIPESTATUS[*]}",
        "while :; do echo y; s=$?; [ $s = 0 ] || exit $s; done | true; echo ${PIPESTATUS[*]}",
        "f() { while :; do echo y || return; done; }; f | true; echo ${PIPESTATUS[*]}",
        "exec cat big | true; echo ${PIPESTATUS[*]}",
        "yes | head -1; echo ${PIPESTATUS[*]}",
        "echo {1..20000} | true; echo ${PIPESTATUS[*]}",
        "set -e -o pipefail; echo {1..20000} | true; echo no",
    ] {
        for by_script in [false, true] {
            let run = |exe: &std::path::Path| -> io::Result<_> {
                let mut shell = shell(exe, dir.path());
                let shell = shell.as_std_mut();
                let trap = if by_script { "trap '' PIPE; " } else { "" };
                shell.args(["-c", &format!("{trap}{code}")]);
                if !by_script {
                    // SAFETY: signal may be called there.
                    unsafe {
                        shell.pre_exec(|| {
                            nix::libc::signal(nix::libc::SIGPIPE, nix::libc::SIG_IGN);
                            Ok(())
                        });
                    }
                }
                let out = shell.output()?;
                let errors = String::from_utf8_lossy(&out.stderr).into_owned();
                let mut lines: Vec<_> = errors.lines().map(str::to_owned).collect();
                // The words for a builtin are those of the shell.
                lines.retain(|line| !line.contains("echo: "));
                let builtin = lines.len() < errors.lines().count();
                Ok((out.status, out.stdout, lines, builtin))
            };
            assert_eq!(
                run(&jbash(env!("CARGO_BIN_EXE_jbash")))?,
                run("/bin/bash".as_ref())?,
                "{code} {by_script}"
            );
        }
    }
    Ok(())
}

/// Such a stage went on for ever, because the handler of its parent counted as its own.
#[tokio::test]
async fn a_handler_for_sigpipe_is_not_that_of_a_subshell() -> io::Result<()> {
    like_bash(&[
        "trap 'x=1' PIPE; while :; do echo y; done | head -1; echo ${PIPESTATUS[*]}",
        "trap 'x=1' PIPE; (for ((;;)); do echo y; done) | head -1; echo ${PIPESTATUS[*]}",
        "trap 'rm -f x' EXIT TERM PIPE; x=$(while :; do echo y; done | head -1); echo $x",
        "f() { while :; do printf y; done; }; trap 'x=1' PIPE; f | head -c 1; trap -p PIPE",
    ])
    .await
}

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

/// `printf '%b' 'a\"b'` lost the backslash, which broke JSON.
#[tokio::test]
async fn printf_takes_the_escapes_of_bash() -> io::Result<()> {
    like_bash(&[
        r#"printf '%b\n' 'a\"b' '{"a":"\"b\""}' 'a\\"b' 'a\\\"b' '\"'; printf '%b|%s' '\"' '\"'"#,
        r#"printf '%s%b' 1 '\"\c\"' 2; echo; printf -v v '%b' 'a\"b\tc'; echo "$v"; printf 'a\"%b"' 'b\"'"#,
        // In a format these are the signs alone.
        r#"printf "\'%s\'\?\n" a b; printf '%%\?%5s\?\\?\\\?\n' a; printf -v v "\'%b\?" '\?'; echo "$v""#,
        r#"printf "%\'d\n" 1000 2>/dev/null; echo $?; printf "%'d\n" 5; printf '\E[1m%b\n' 'a\E[0m\e' '\\E'"#,
    ])
    .await
}

/// The format ended at `\c` and started again as long as an argument was left: endless output, or
/// all memory with `-v`. macOS enforces no limit for memory, so one second of work is the limit.
#[tokio::test]
async fn a_format_has_no_end_of_its_own() -> io::Result<()> {
    let codes = [
        r"printf 'x\c%s' a; echo; printf '\cite{%s}\n' key other; printf '\cite{%s}\n'",
        r"printf -v v 'x\c%s' a; echo $v; printf -v v '\c'; echo $v; printf -- 'a\c%d\n' 1 2",
        r"printf 'a\cb\n' x y; printf '%s\c' a b; echo; printf 'x\c'; echo; printf '\c\c%s\n' a",
        r"printf '\\c%s\n' a b; printf '\\\c%s\n' a; printf '%s\\\\c%s\n' a b c",
        r"printf '\%s|' a b; printf '\%%|\%d|' 1; printf '\\%s|\\\%s' c d; echo; printf 'a%s\' b c; echo",
        // In an argument for `%b` it still ends everything.
        r"printf '%b|%s' 'a\cb' c d; echo; printf '%s%b\c|' 1 2 3 'a\cb' 5 6; echo; printf '%b' 'a\\cb'",
    ]
    .map(|code| format!("ulimit -t 1; {{ {code}; }} | /usr/bin/head -c 4096"));
    like_bash(&codes.each_ref().map(String::as_str)).await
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
        "for i in 1 2; do eval break; done; echo $i",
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

/// A function, a group in brackets, a compound stage and a background list start without a
/// loop around them, as in Bash 5.3. In Bash 3.2 `break` reached the loop of the caller.
#[tokio::test]
async fn break_stays_in_its_function() -> io::Result<()> {
    let checks = [
        (
            "f() { break; echo in $?; }; for i in 1 2; do f; echo $? $i; done",
            "in 0\n0 1\nin 0\n0 2\n",
        ),
        (
            "f() { continue; echo in; }; for i in 1 2; do f; echo $i; done",
            "in\n1\nin\n2\n",
        ),
        (
            "f() { for j in 1 2; do break 2; done; echo in; }; for i in 1 2; do f; done",
            "in\nin\n",
        ),
        (
            "f() { for j in 1 2; do continue 2; done; echo $j; }; for i in 1 2; do f; done",
            "2\n2\n",
        ),
        (
            "f() { eval break; echo in; }; for i in 1 2; do f; done",
            "in\nin\n",
        ),
        (
            "f() { return 3; }; for i in 1 2; do while f; [ $? = 3 ]; do break; done; echo $i; done",
            "1\n2\n",
        ),
        (
            "f() { :; }; for i in 1 2; do f; break; done; echo $i",
            "1\n",
        ),
        (
            "f() { g; echo f; }; g() { break; }; while :; do f; break; echo no; done",
            "f\n",
        ),
        ("f() (break; echo q); for i in 1 2; do f; done", "q\nq\n"),
        (
            "for i in 1 2; do (break; echo a); echo $?; done",
            "a\n0\na\n0\n",
        ),
        (
            "for i in 1 2; do (for j in 1 2; do break 2; done; echo in); echo $i; done",
            "in\n1\nin\n2\n",
        ),
        (
            "for i in 1 2; do { break; echo a; } | cat; echo $i; done",
            "a\n1\na\n2\n",
        ),
        ("for i in 1 2; do break | cat; echo $i; done", "1\n2\n"),
        (
            "for i in 1 2; do { break; echo a; } & wait $!; done",
            "a\na\n",
        ),
        (
            "n=0; f() { if ((n > 40)); then break; fi; ((n++)); }; while ((n < 100)); do f; ((k++ > 200)) && exit; done; echo $n $k",
            "100 100\n",
        ),
    ];
    let program = jbash(env!("CARGO_BIN_EXE_jbash"));
    for (script, text) in checks {
        let home = TempDir::new()?;
        let mut command = shell(&program, home.path());
        let output = finish(command.args(["-c", script]).spawn()?, 20).await?;
        assert_eq!(String::from_utf8_lossy(&output.stdout), text, "{script}");
    }
    Ok(())
}

/// Shell code in the background ended with the script, so its last commands never ran.
#[tokio::test]
async fn background_code_outlives_the_script() -> io::Result<()> {
    like_bash(&[
        "(sleep 0.1; echo late) & exit 4",
        "{ sleep 0.1; echo late; } | { cat; } & exit 4",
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
        format!(": | {{ {beat}; }} >/dev/null 2>&1 & echo $!"),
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

/// With `set -E` and an `ERR` handler, or `set -T` and a `DEBUG` handler, `kill $!` ended only the
/// shell of the job and its program lived on. The `ERR` handler ran for the program, too.
#[tokio::test]
async fn a_program_is_its_job_with_any_handler() -> io::Result<()> {
    let program = "sh -c 'echo $$ >p; exec sleep 20'";
    // The job has ended after the `wait`, so if the program is the job, it is gone.
    let kill = "read x <p; kill $!; wait $! 2>/dev/null; echo $?; kill $x 2>/dev/null || echo gone";
    let err = "trap 'echo E $?' ERR; set -E; mkfifo p";
    let debug = "trap : DEBUG; set -T; mkfifo p";
    let mut codes = vec![
        format!("{err}; x=$({program} & {kill}); echo $x; ({program} & {kill})"),
        format!("{err}; f() {{ {program} & {kill}; }}; f; {program} & read x <p; kill %1; wait $!; echo $?"),
        "set -Eeuo pipefail; trap 'echo E $?' ERR; mkfifo p; sh -c 'echo $$ >p; exec sleep 20' & read x <p; kill $!; wait $! || echo $?; kill $x 2>/dev/null || echo gone".into(),
        // A shell stays for what is more than a program, and has the handler.
        format!("{err}; {{ sh -c 'echo $$ >p; exit 4'; }} & read x <p; wait; [ $x = $! ] || echo other; echo $?"),
    ];
    for handler in [err, debug] {
        for job in [
            "",
            "V=1 ",
            "command ",
            "nice ",
            "! ",
            "v=$(echo a) ",
            "( ",
            "( V=1 ",
        ] {
            let end = if job.starts_with('(') { " )" } else { "" };
            codes.push(format!("{handler}; {job}{program}{end} & {kill}"));
        }
        codes.push(format!("{handler}; {program} 3>o & {kill}"));
        codes.push(format!("{handler}; ( {program} ) 3>o & {kill}"));
    }
    codes.push(format!("{err}; ( ( {program} ) ) & {kill}"));
    // Bash 3.2 gives up to open a FIFO when `:` ends meanwhile. This opens at once.
    let kill_open = kill.replace("<p", "<>p");
    codes.push(format!("{err}; : | {program} & {kill_open}"));
    codes.extend(
        [
            "sh -c 'exit 4'",
            "( sh -c 'exit 4' )",
            "false",
            "V=1 false",
            "V=$(false)",
            "no-such-program 2>/dev/null",
            "false | cat",
            "true | false",
            "f",
            "eval false",
            "( false )",
            "{ false; }",
            ": && false",
            "( :; sh -c 'exit 4' )",
        ]
        .map(|job| format!("{err}; f() {{ sh -c 'exit 4'; }}; {job} & wait; echo $?")),
    );
    like_bash(&codes.iter().map(String::as_str).collect::<Vec<_>>()).await
}

/// `( case a in a) echo x;; esac )` was a syntax error.
#[tokio::test]
async fn a_case_ends_in_front_of_a_parenthesis() -> io::Result<()> {
    like_bash(&[
        "(case a in a) echo x;; esac); f() ( case b in a) ;; (b) echo y;; esac ); f; (case a in b) ;; esac)",
        "( case a in a) echo x;; esac | cat ); ( : && case a in a) case b in b) echo y;; esac;; esac ) & wait",
        "x=$(case a in (a) echo x;; esac); echo $x; cat <(case a in (b) ;; (a) echo y;; esac)",
        "case esac in a) ;; (esac) echo x;; esac; case esac in a | esac) echo y;; esac; case esac in \"esac\") echo z;; esac",
        "case a in esac; echo x; (case a in esac); echo y",
    ])
    .await
}

/// A function whose own redirection failed ended the script.
#[tokio::test]
async fn a_function_without_its_files_fails_alone() -> io::Result<()> {
    like_bash(&[
        "f() { echo in; } <no; f || echo $?; { f; echo $?; }; (f; echo $?); x=$(f; echo $?); echo $x; f",
        "f() { echo in; } <no; { f; echo $?; } & wait; for i in 1 2; do f; echo $i; done; if f; then :; else echo $?; fi",
        "f() { echo in; } >&7; g() { f; echo $?; }; g; f | cat; trap 'echo err' ERR; f; set -e; f || echo or; f; echo no",
        "f() { echo in; } <$((1/0)); f; echo no",
        "set -u; f() { echo in; } <$no; f; echo no",
    ])
    .await
}

/// `f() { ...; } > "$1"` wrote into the file that the first argument of its caller names.
#[tokio::test]
async fn a_function_names_its_files_by_its_own_arguments() -> io::Result<()> {
    like_bash(&[
        "set -- outer; f() { echo hi $1; } >\"$1\"; f inner; echo *; cat inner",
        "f() { read a; read b <&3; echo $a $b; } <\"$1\" 3<\"$2\"; echo 1 >a; echo 2 >b; f a b",
        "f() { cat; } < <(echo \"$1 $#\"); f a b; f() { cat; } <<<\"$1\"; f a; f() { cat; } <<E\n$1 $#\nE\nf x y",
        "f() { cat; } <\"$1\"; echo a >in; f in | cat; f in & wait; (f in); x=$(f in); echo $x",
        "f() { [ $1 = 0 ] || f $(($1-1)); echo $1; } >>\"o$1\"; f 2; cat o2 - o1 - o0 </dev/null",
        "f() { echo a; } >\"${FUNCNAME[0]} $(echo ${#FUNCNAME[@]} $#)\"; f 1 2 3; ls",
        "f() { shift; echo $1; } >\"$2\" 2>\"$1\"; f a b; ls; cat b; f() { echo a; } >$1; f 'x y'; echo $?; ls",
        // It has begun when one of them doesn't open.
        "set -T; trap 'echo \"R $? $FUNCNAME $1\"' RETURN; f() { :; } >no/such; f a; echo $?",
        "set -e; trap 'echo E' ERR; f() (:) >no/such; f; echo no",
    ])
    .await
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
        // With `execfail` it ended the script all the same while a substitution was running.
        "shopt -s execfail; exec 3< <(echo hi; sleep .1); exec ./no; echo on; read x <&3; echo $x",
        "shopt -s execfail; exec 3> >(cat); exec /etc/hosts; echo on $?",
        "shopt -s execfail; exec 3> >(cat); exec sh -c 'exit 127'; echo no",
        "shopt -s execfail; exec 3> >(cat); (exec /etc/hosts; echo no); echo $?",
        "exec 3</nope; exec sh -c 'exit 3'; echo no",
    ])
    .await
}

/// The next pipe that nobody read ended the shell, and it had the files of the program.
#[tokio::test]
async fn a_failed_exec_changes_nothing() -> io::Result<()> {
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    // As in Bash 5.3. The older one keeps the files of the program, too.
    for (exec, after, expected) in [
        (
            "",
            "echo {1..20000} | true; echo ${PIPESTATUS[*]}",
            "141 0\n",
        ),
        (
            "> out",
            "echo still; /bin/echo here; cat out",
            "still\nhere\n",
        ),
        ("< no", "read x; echo [$x]", "[]\n"),
        ("<&- >&-", "echo still; read x; echo [$x]", "still\n[]\n"),
        (
            "3< no",
            "echo three >&3; cat out3; cat <&3 | wc -c | tr -d ' '",
            "three\n0\n",
        ),
        (
            "; mkfifo p; cat p & exec ./no 63> p",
            "wait; echo ended",
            "ended\n",
        ),
        (
            "",
            "trap 'echo got' USR1; kill -USR1 $$; echo end",
            "got\nend\n",
        ),
        ("", "/bin/sh -c 'kill -PIPE $$; echo no'; echo $?", "141\n"),
    ] {
        let dir = TempDir::new()?;
        let code = format!(
            "shopt -s execfail; echo x > no; exec 3<> out3; exec 2>/dev/null; exec ./no {exec}; {after}"
        );
        let out = finish(shell(&exe, dir.path()).args(["-c", &code]).spawn()?, 5).await?;
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{code}");
        assert_eq!(out.status.code(), Some(0), "{code}");
    }
    Ok(())
}

/// As file 8 the program took the socket through which the shell learns of signals. After a failed
/// `exec` the shell waited for its next program without an end.
#[tokio::test]
async fn a_failed_exec_takes_no_file_from_the_shell() -> io::Result<()> {
    let make = "echo text > t; printf '#! /none/sh -x\n' > lost; mkdir d; printf '#!./d\n' > dir; \
        chmod +x lost dir; shopt -s execfail; exec 2>/dev/null; ";
    let then = "/usr/bin/true; echo $?; x=$(/bin/echo in); echo $x; /bin/echo pipe | /bin/cat";
    let mut codes: Vec<_> = (3..=23)
        .map(|n| format!("{make}exec {n}<t; exec ./t; {then}; read x <&{n}; echo $x"))
        .collect();
    codes.extend(
        [
            "exec ./t 8<t",
            "exec 8<t; exec ./lost",
            "exec 8<t; exec ./dir",
            "exec 8<t; cd d; exec ../dir",
            "exec 8<t; exec ./d; exec ./none; exec ./t/none; exec none",
            "exec 8>out; { exec ./t; }",
            "{ exec ./t; } 8<t",
            "f() { exec ./t; }; f 8<t",
            "exec 8<&0; exec ./t",
        ]
        .map(|code| format!("{make}{code}; {then}")),
    );
    // What can start still does, readable or not, with a script as interpreter or without any.
    codes.extend(
        ["#!/bin/sh", "#!  /bin/sh -e", "#!./again", "#!/bin/sh#x", "#!", "", ":"].map(|line| {
            format!(
                "{make}printf '#!/bin/sh\necho again\n' > again; chmod +x again; \
                printf '%s\necho ran; read x <&8; echo $x\n' '{line}' > p; chmod +x p; exec 8<t; exec ./p; echo $?"
            )
        }),
    );
    codes.push(format!(
        "{make}cp /bin/cat c; chmod 111 c; exec 8<t; exec ./c t"
    ));
    // macOS looks for the end of the first line in 512 bytes. Without it the shell runs the file.
    codes.extend([500, 501, 600].map(|n| {
        format!(
            "{make}printf '#!/none/sh %0{n}d\necho ran\n' 1 > i; chmod +x i; exec 8<t; exec ./i; echo on"
        )
    }));
    codes.push(format!(
        "{make}printf '#!/none/sh' > i; chmod +x i; exec 8<t; exec ./i; echo on"
    ));
    like_bash(&codes.iter().map(String::as_str).collect::<Vec<_>>()).await?;
    // The handler runs in the shell that could not start the program. The older Bash runs none.
    let dir = TempDir::new()?;
    let code = format!("echo text > t; trap '{then}' EXIT; exec 8<t; exec ./t 2>/dev/null");
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    let out = finish(shell(&exe, dir.path()).args(["-c", &code]).spawn()?, 5).await?;
    assert_eq!(String::from_utf8_lossy(&out.stdout), "0\nin\npipe\n");
    assert_eq!(out.status.code(), Some(126));
    Ok(())
}

/// The handler never ran, as nothing sends the signal to the shell itself.
#[tokio::test]
async fn a_handler_for_sigpipe_runs_when_nobody_reads() -> io::Result<()> {
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    // As in Bash 5.3. The older one prints the lost lines later.
    for (code, expected) in [
        ("echo a >&4; echo b >&4; echo after", "hit\nhit\nafter\n"),
        (
            "printf a >&4 || echo failed; echo after",
            "hit\nfailed\nafter\n",
        ),
        (
            "f() { echo a >&4; echo in; }; f; echo after",
            "hit\nin\nafter\n",
        ),
        (
            "for i in 1 2; do echo $i >&4; done; echo after",
            "hit\nhit\nafter\n",
        ),
        ("while echo y >&4; do :; done; echo after", "hit\nafter\n"),
        ("trap 'echo hit; exit 3' PIPE; echo a >&4; echo no", "hit\n"),
        (
            "(echo a >&4; echo no); echo a >&4 | cat; echo after",
            "after\n",
        ),
        ("trap '' PIPE; echo a >&4 || echo failed", "failed\n"),
        (
            "trap 'echo no' PIPE; trap 'echo hit' USR1; trap - PIPE; echo a >&4; echo no",
            "",
        ),
        ("/bin/echo a >&4; echo b; echo c", "b\nc\n"),
        // Bash 5.3 runs this one again and again.
        (
            "trap 'echo hit; echo again >&4' PIPE; echo a >&4; echo after",
            "hit\nafter\n",
        ),
    ] {
        let dir = TempDir::new()?;
        let code =
            format!("exec 2>/dev/null; mkfifo f; exec 3<>f 4>f 3<&-; trap 'echo hit' PIPE; {code}");
        let out = finish(shell(&exe, dir.path()).args(["-c", &code]).spawn()?, 5).await?;
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{code}");
    }
    Ok(())
}

/// A script could handle a signal that its caller had it ignore, as `nohup` does with HUP.
#[tokio::test]
async fn an_ignored_signal_stays_ignored() -> io::Result<()> {
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    // As in Bash 5.3. The older one ignores them, too, but doesn't list them.
    for (code, expected) in [
        (
            "trap 'echo got' USR1 TERM; trap; kill -USR1 $$; kill -TERM $$; echo end",
            "trap -- '' SIGHUP\ntrap -- '' SIGPIPE\ntrap -- 'echo got' SIGTERM\n\
             trap -- '' SIGUSR1\ngot\nend\n",
        ),
        (
            "trap - USR1; kill -USR1 $$; trap -p USR1 INT; echo end",
            "trap -- '' SIGUSR1\nend\n",
        ),
        (
            "trap 'echo bye' EXIT HUP; kill -HUP $$; echo end",
            "end\nbye\n",
        ),
        (
            "(trap 'echo got' HUP; kill -HUP $BASHPID; echo end) & wait",
            "end\n",
        ),
        (
            "trap 'echo got' HUP; /bin/sh -c 'kill -HUP $$; echo program'",
            "program\n",
        ),
    ] {
        let dir = TempDir::new()?;
        let mut caller = shell("/bin/sh".as_ref(), dir.path());
        let ignore = "trap '' HUP PIPE USR1; exec \"$0\" -c \"$1\"";
        caller.args(["-c", ignore]).arg(&exe).arg(code);
        let out = finish(caller.spawn()?, 5).await?;
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{code}");
    }
    Ok(())
}

/// The shell waited without an end for its first program when its caller blocked SIGCHLD.
#[tokio::test]
async fn a_caller_can_block_sigchld() -> io::Result<()> {
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    let mut blocked = SigSet::empty();
    blocked.add(Signal::SIGCHLD);
    blocked.add(Signal::SIGUSR1);
    let mask = "/usr/bin/perl -MPOSIX -e '$s = POSIX::SigSet->new; \
        sigprocmask(SIG_BLOCK, POSIX::SigSet->new, $s); print $s->ismember($_) for SIGCHLD, SIGUSR1'";
    let checks = [
        ("/usr/bin/true; echo k", "k\n"),
        (
            "x=$(/bin/echo a); echo $x; /bin/echo b | /bin/cat",
            "a\nb\n",
        ),
        (
            "/bin/echo a & wait $!; echo $?; (/bin/echo b; :) & wait; echo c",
            "a\n0\nb\nc\n",
        ),
        // Its programs get the rest of what the caller blocks.
        (&format!("{mask}; :"), "01"),
        (&format!("({mask}; :) & wait; {mask}; :"), "0101"),
    ];
    for bash in [Path::new("/bin/bash"), &exe] {
        for (code, expected) in checks {
            let dir = TempDir::new()?;
            let mut cmd = shell(bash, dir.path());
            // SAFETY: pthread_sigmask only changes the child's signal mask.
            unsafe { cmd.pre_exec(move || blocked.thread_block().map_err(io::Error::from)) };
            let out = finish(cmd.args(["-c", code]).spawn()?, 5).await?;
            assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{code}");
        }
    }
    Ok(())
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
        // The first kill must reach the program even when it has only just started.
        ("coproc cat; kill -0 $! && [ $! = $COPROC_PID ]; echo $?; kill -9 %1; wait %1; echo $?", "0\n137\n"),
        ("coproc cat; kill -INT %1; kill -QUIT %1; echo ok >&${COPROC[1]}; read -r -u ${COPROC[0]} x; echo $x; kill -9 %1; wait %1; echo $?", "ok\n137\n"),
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

/// `{ x=$((1/0)); } 2>log` said so on the shell's own standard error, and the log was empty.
#[tokio::test]
async fn an_error_goes_where_its_command_says() -> io::Result<()> {
    let commands = [
        "{ echo a; x=$((1/0)); }",
        "{ { x=$((1/0)); } 2>inner; }",
        "{ x=$((1/0)); } 2>inner | cat",
        "for i in 1 2; do x=${q?gone}; done",
        "while :; do echo ${q!x}; break; done",
        "readonly r=1; if :; then r=2; fi",
        "set -u; case $q in *) ;; esac",
        "f() { until x=$((1/0)); do :; done 2>inner; echo no; }; f",
        "((1/0))",
    ];
    let codes = commands.map(|command| {
        format!("({command} 2>log; echo no) 2>out; wc -l log out; ! [ -e inner ] || wc -l inner")
    });
    like_bash(&codes.each_ref().map(String::as_str)).await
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

/// An `ERR` or `DEBUG` handler never ran in the function or subshell that set it, so
/// `main() { trap 'exit 1' ERR; …; }` went on after a failure.
#[tokio::test]
async fn a_handler_runs_in_the_function_or_subshell_that_sets_it() -> io::Result<()> {
    like_bash(&[
        "main() { trap 'echo failed; exit 1' ERR; echo one; false; echo two; }; main; echo no",
        "( trap 'echo E; exit 9' ERR; false; echo no ); echo $?",
        "f() ( trap 'echo sub; exit 3' ERR; false; echo no ); f; echo $?",
        "x=$(trap 'echo E' ERR; false; echo on); echo $x; echo a | { trap 'echo E' ERR; false; cat; }",
        "{ trap 'echo E' ERR; (exit 4) & wait $!; echo $?; } & wait",
        "f() { set -e; trap 'echo E $?' ERR; sh -c 'exit 4'; echo no; }; f; echo no",
        "f() { /bin/sh -c 'exit 3'; }; { trap 'echo E' ERR; f; } & wait $!; echo $?",
        // Functions and subshells below don't have it.
        "f() { trap 'echo E' ERR; g; (false; echo s); false; echo f; }; g() { false; echo g; }; f; echo on",
        "f() { trap 'echo E' ERR; (trap 'echo S' ERR; false; echo s); false; echo f; }; f",
        "trap 'echo E' ERR; f() { false; echo f; }; f; (false; echo s); set -E; f; (false; echo s)",
        "trap 'echo E' ERR; f() { trap; set -E; false; trap - ERR; echo f; }; f; false; (set +E; false; echo s)",
        // Its caller keeps it. A command counts if there was a handler when it began.
        "f() { trap 'echo E' ERR; false; return 4; }; f; echo on; f; echo on",
        "f() { trap 'echo E' ERR; }; f; g() { false; echo g; }; g; false; echo end",
        "f() { g; false; echo f; }; g() { trap 'echo E' ERR; }; f; false; echo on",
        "eval 'trap \"echo E\" ERR; false'; echo on; eval false",
        "f() { trap 'echo D' DEBUG; echo f; g; }; g() { echo g; }; f; echo on; g",
        "( trap 'echo D' DEBUG; echo a; (echo s); f() { echo f; }; f; echo b )",
        "trap '' ERR; f() { trap; trap 'echo E' ERR; false; }; f; false; trap",
        // What else the handler can do.
        "for i in 1 2 3; do trap 'echo E; continue' ERR; false; echo no; done; echo $?",
        "for i in 1 2; do for j in 1 2; do trap 'echo E; break 2' ERR; sh -c 'exit 3'; echo no; done; done; echo $?",
        "f() { trap 'echo E; return' ERR; g; echo no; }; g() { return 3; }; f; echo on; f() { trap 'trap - ERR; echo E' ERR; false; false; }; f; false",
    ])
    .await
}

/// `trap 'echo "line $LINENO: $BASH_COMMAND"' ERR` gave the line of `trap` and the values in the
/// command, such as a password, or the last `echo` of the handler itself. That one held the one
/// before it, so 2,000 failures wrote 26 MB.
#[tokio::test]
async fn a_handler_sees_the_command_that_it_runs_for() -> io::Result<()> {
    like_bash(&[
        "trap 'echo \"[$BASH_COMMAND]\"' ERR; v=secret; false \"$v\" 'a  b' $v; x=$(exit 4); v=1 false >o 2>&1; echo on",
        "f() { trap 'echo \"[$BASH_COMMAND]\"' ERR; for i in 1 2 3; do x=$(false); done; g $i; true | false; }; g() { return $1; }; f",
        "trap g ERR; g() { : a; echo \"$FUNCNAME $BASH_COMMAND\" $(echo 1; echo \"$BASH_COMMAND\"); }; false b; false c",
        "trap 'echo \"[$BASH_COMMAND]\"' EXIT; v=secret; false \"$v\"; f() { exit $1; }; f 3",
        // A function's commands run on faster paths, but the handler of its caller asks for them.
        "f() { [ $1 = b ]; }; trap 'echo \"[$BASH_COMMAND]\"' ERR; f a; for i in {1..300}; do [ $i -le 300 ]; done; [ $i = 1 ]",
        "trap 'echo \"[$BASH_COMMAND]\"' ERR; echo a >o; f() { grep -q b o; }; f; f() { cat o | grep b; }; f; f() { for i in {1..99}; do [ $i = b ]; done; }; f",
        "f() { ls o 2>&1 >/dev/null 3<&2 4>&-; echo a >&\"$o\"; }; declare -f f",
        // It runs before the command's words are expanded and its files are opened.
        "trap 'echo \"[$BASH_COMMAND]\"' DEBUG; echo a >o; v=1 w=2; trap - DEBUG; echo; cat o",
        "trap 'x=2; echo D' DEBUG; x=1; echo $x; f() { trap 'echo F' DEBUG; echo b >o; trap - DEBUG; }; f; trap - DEBUG; echo; cat o",
        // It can end the shell, and with `extdebug` skip the command.
        "( trap 'echo D; exit 3' DEBUG; echo no ); echo $?; f() { trap 'exit 4' DEBUG; x=1; }; f; echo no",
        "set -e; trap 'false; echo no' DEBUG; echo no",
        "shopt -s extdebug; trap '[ \"$BASH_COMMAND\" != \"echo b\" ]' DEBUG; echo a; echo b; echo c; echo $?",
        // What it comes in doesn't count for it.
        "( trap 'echo E' ERR; trap 'false; echo X' EXIT; : ) && echo on",
        "set -e; trap 'false; echo no' USR1; if { kill -USR1 $$; :; }; then echo no; fi; echo no",
        "trap 'echo E' ERR; trap 'false; echo U' USR1; { kill -USR1 $$; :; } || :; ! kill -USR1 $$; echo on",
        "trap 'echo E; exit 5' ERR; trap 'echo X $?; false; echo x' EXIT; false; echo no",
        // But `eval` turns `set -e` off for all that runs meanwhile.
        "set -e; trap 'false; echo U' USR1; if eval 'kill -USR1 $$; :'; then echo t; fi; echo on",
    ])
    .await?;

    // Bash 3.2 counts lines in its own way, and runs no handler for some of these.
    let code = r#"trap 'echo "$LINENO: $BASH_COMMAND"' ERR
if x=$(trap 'echo E' ERR; trap 'false; echo X' EXIT; echo a); then echo $x; fi
false "$x" 2>&1
f() {
  return 3
}
f
[[ b < a ]]
for i in 1; do
  ( exit 3 )
done
g() { trap 'echo "$LINENO in $FUNCNAME
$LINENO"' ERR
  :
  false
}
g || :
g
trap 'echo "$LINENO"' EXIT USR1
trap 'echo "$LINENO: $BASH_COMMAND"' DEBUG
kill -USR1 $$
x=1"#;
    let folder = TempDir::new()?;
    let child = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), folder.path())
        .args(["-c", code])
        .spawn()?;
    let out = finish(child, 20).await?;
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        r#"a X
3: false "$x" 2>&1
7: return 3
8: [[ b < a ]]
10: ( exit 3 )
15 in g
15
18 in 
18
21: kill -USR1 $$
1: kill -USR1 $$
1
22: x=1
1: x=1
1
"#
    );
    Ok(())
}

/// `trap 'rm -f "$file"' RETURN` in a function did nothing, so the file stayed.
#[tokio::test]
async fn a_return_handler_runs_at_the_end_of_a_function_or_sourced_file() -> io::Result<()> {
    like_bash(&[
        "f() { local t=$PWD/tmp; >\"$t\"; trap 'rm -f \"$t\"' RETURN; [ -e tmp ] && echo there; }; f; [ -e tmp ] || echo gone",
        "f() { local x=1; trap 'echo \"R $? $x $FUNCNAME $1 $#\"' RETURN; x=2; false; }; f a b; echo \"$? [$x]\"",
        "f() { trap 'echo \"R $?\"' RETURN; while :; do case x in x) return 4;; esac; done; echo no; }; f; echo $?",
        "f() { trap 'echo \"R $?\"' RETURN; (return 4); echo \"in $?\"; sh -c 'exit 3'; eval 'return 5'; }; f; echo $?",
        "f() { trap 'false; echo \"R $?\"' RETURN; sh -c 'exit 3'; }; f; echo $?",
        "f() { trap 'echo \"R $?\"' RETURN; false; builtin return 4; }; f; echo $?",
        "set -T; trap 'echo \"R $?\"' RETURN; f() (exit 3); g() [[ a = b ]]; h() if :; then false; fi; f; g; h; . /dev/null; echo $?",
        // As with `ERR` it depends on who set it.
        "f() { g; echo f; }; g() { trap 'echo R' RETURN; echo g; }; f; echo b; h() { echo h; }; h",
        "trap 'echo R' RETURN; f() { trap; echo a; }; f; f() { trap - RETURN; echo a; }; f; trap",
        "f() { trap 'echo R; trap - RETURN' RETURN; echo a; }; f; trap; f",
        "set -T; trap 'echo \"R $FUNCNAME\"' RETURN; f() { g; echo a; }; g() { echo g; }; f; (f; echo s); x=$(g); echo \"$x\"; f | cat",
        "f() { trap 'echo R' RETURN; (g; echo s); echo f; }; g() { echo g; }; f",
        // A file that `.` reads, with its own arguments.
        "echo 'echo \"s $*\"; return 3; echo no' >s; f() { trap 'echo \"R $? $*\"' RETURN; . ./s a; echo \"f $?\"; }; f b; . ./s; echo b",
        "trap 'echo R; return 7' RETURN; . /dev/null; echo $?; trap 'echo R; break' RETURN; for i in 1 2; do . /dev/null; echo $i; done",
        // It has ended by then.
        "echo 'echo s' >s; echo '. ./s' >t; f() { trap 'echo \"R $FUNCNAME ${#FUNCNAME[@]}\"' RETURN; . ./t; }; f",
        "echo 'echo \"s $1\"' >s; set -- o; trap 'echo \"R $1\"; return 3; echo after' RETURN; . ./s a; echo \"$? $1\"; . ./s; echo $?",
        // Not at the end of a file that the shell reads as it starts.
        "echo 'trap \"echo R\" RETURN; . /dev/null; echo e' >e; BASH_ENV=./e \"$BASH\" -c 'echo a; . /dev/null; echo b'",
        // What ends the shell or the function in another way.
        "f() { trap 'echo R; exit 6' RETURN; echo a; }; (f; echo no); echo $?; x=$(f; echo no); echo \"$? $x\"; f; echo no",
        "trap 'echo X' EXIT; f() { trap 'echo R' RETURN; exit 3; }; (f; echo no); echo $?; f; echo no",
        "set -e; f() { trap 'false; echo R' RETURN; echo a; }; f; echo no",
        "set -e; f() { trap 'echo R' RETURN; false; echo in; }; f || echo or; f; echo no",
        "f() { trap 'echo R' RETURN; echo $((1/0)); echo in; }; f 2>/dev/null; echo end",
        // The files of the call, without those of the definition.
        "f() { trap 'echo R' RETURN; echo a; } >out; f; echo -; cat out; f >all; echo -; cat all out",
        "f() { trap 'read x; echo \"R $x\"' RETURN; read y; echo \"$y\"; }; printf '1\\n2\\n3\\n' | { f; read z; echo $z; }",
        // Where the call is.
        "f() { trap 'echo R' RETURN; echo a; return 3; }; f | cat; f & wait $!; echo $?; if f; then :; else echo else; fi; ! f; echo $?",
        "f() { trap 'echo R' RETURN; echo $i; }; for i in 1 2 3; do f; [ $i = 2 ] && break; done; echo end",
        "f() { trap 'echo \"R $1\"' RETURN; [ $1 = 0 ] && return; f $(($1-1)); echo \"e $1\"; }; f 2; echo end",
        "f() { trap 'echo E' ERR; trap 'echo R; false; echo r' RETURN; echo a; }; f; echo end",
    ])
    .await
}

/// `exit` and `return` in a `DEBUG` handler had no effect.
#[tokio::test]
async fn a_debug_handler_can_end_the_shell_function_or_loop() -> io::Result<()> {
    like_bash(&[
        "trap 'n=$((n+1)); [ $n -gt 3 ] && exit 9' DEBUG; echo 1; echo 2; echo 3; echo 4; echo 5",
        "f() { trap 'echo D; exit 3' DEBUG; echo no; }; (f; echo no); echo $?; x=$(f); echo \"$? $x\"; f; echo no",
        "f() { trap 'echo D; return' DEBUG; echo no; }; f; trap - DEBUG; echo end",
        "trap 'echo D; break' DEBUG; for i in 1 2; do echo $i; done; echo end",
        "trap 'echo D; false' DEBUG; echo a; echo $?; trap 'echo D; return 3' DEBUG; echo b; echo $?",
        "set -e; trap false DEBUG; echo no",
    ])
    .await
}

/// `[ … ] && …` as the last command of a loop, an `if` or `{ }` ended the script with `set -e`,
/// and the ERR trap ran once more for each command around the one that failed.
#[tokio::test]
async fn only_the_command_that_failed_counts() -> io::Result<()> {
    like_bash(&[
        "set -e; for i in 1 2; do [ $i = 1 ] && echo $i; done; echo yes $?",
        "trap 'echo ERR $?' ERR; for i in 1 2; do [ $i = 1 ] && echo $i; done; echo yes $?",
        "set -e; i=0; while [ $i -lt 2 ]; do i=$((i+1)); [ $i = 1 ] && echo $i; done; echo yes $?",
        "trap 'echo ERR $?' ERR; i=0; while [ $i -lt 2 ]; do i=$((i+1)); [ $i = 1 ] && echo $i; done; echo yes $?",
        "set -e; until false; do false && :; break; done; echo yes $?",
        "trap 'echo ERR $?' ERR; until false; do false && :; break; done; echo yes $?",
        "set -e; if true; then false && :; fi; echo yes $?",
        "trap 'echo ERR $?' ERR; if true; then false && :; fi; echo yes $?",
        "set -e; { false && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { false && :; }; echo yes $?",
        "set -e; case a in a) false && :;; esac; echo yes $?",
        "trap 'echo ERR $?' ERR; case a in a) false && :;; esac; echo yes $?",
        "set -e; ( false && : ); echo yes $?",
        "set -e; f() { false && :; }; f; echo yes $?",
        "trap 'echo ERR $?' ERR; f() { false && :; }; f; echo yes $?",
        "set -e; f() { for i in 1; do false && :; done; }; f; echo yes $?",
        "trap 'echo ERR $?' ERR; f() { for i in 1; do false && :; done; }; f; echo yes $?",
        "set -e; f() { for i in 1; do false && :; done; echo in; }; f; echo yes $?",
        "trap 'echo ERR $?' ERR; f() { for i in 1; do false && :; done; echo in; }; f; echo yes $?",
        "set -e; trap 'echo ERR $?' ERR; f() (false); f; echo yes $?",
        "trap 'echo ERR $?' ERR; f() (false); f; echo yes $?",
        "set -e; f() (false); f || echo or; ! f; if f; then :; else echo else; fi; f; echo yes $?",
        "set -e; for i in 1; do false; done; echo yes $?",
        "trap 'echo ERR $?' ERR; for i in 1; do false; done; echo yes $?",
        "set -e; { false; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { false; }; echo yes $?",
        "set -e; if false; then :; fi; echo yes $?",
        "trap 'echo ERR $?' ERR; if false; then :; fi; echo yes $?",
        "set -e; { ! true; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { ! true; }; echo yes $?",
        "set -e; ! true; echo yes $?",
        "trap 'echo ERR $?' ERR; ! true; echo yes $?",
        "set -e; { ! { false; }; }; echo yes $?",
        "set -e; for ((i=0;i<2;i++)); do ((i)) && echo $i; done; echo yes $?",
        "trap 'echo ERR $?' ERR; for ((i=0;i<2;i++)); do ((i)) && echo $i; done; echo yes $?",
        "set -e; { { false && :; }; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { { false && :; }; }; echo yes $?",
        "set -e; ( : ) < nofile; echo yes $?",
        "set -e; f() { :; }; f < nofile; echo yes $?",
        "trap 'echo ERR $?' ERR; f() { :; }; f < nofile; echo yes $?",
        "set -e; true | { false && :; }; echo yes $?",
        "set -e; { false && :; } | true; echo yes $?",
        "trap 'echo ERR $?' ERR; { false && :; } | true; echo yes $?",
        "set -e; true | for i in 1; do false && :; done; echo yes $?",
        "set -e; x=$(false && :); echo yes $?",
        "trap 'echo ERR $?' ERR; x=$(false && :); echo yes $?",
        "set -e; x=$(for i in 1; do false && :; done); echo yes $?",
        "trap 'echo ERR $?' ERR; x=$(for i in 1; do false && :; done); echo yes $?",
        "set -e; { x=$(false); }; echo yes $?",
        "trap 'echo ERR $?' ERR; { x=$(false); }; echo yes $?",
        "set -e; { false || false; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { false || false; }; echo yes $?",
        "set -e; { false && : || false; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { false && : || false; }; echo yes $?",
        "set -e; { false || false && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { false || false && :; }; echo yes $?",
        "set -e; { [[ a = b ]] && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { [[ a = b ]] && :; }; echo yes $?",
        "set -e; { ((0)) && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { ((0)) && :; }; echo yes $?",
        "set -e; { true && false; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { true && false; }; echo yes $?",
        "set -e; true && false; echo yes $?",
        "trap 'echo ERR $?' ERR; true && false; echo yes $?",
        "set -e; true && { false && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; true && { false && :; }; echo yes $?",
        "set -e; { false && :; } && :; echo yes $?",
        "trap 'echo ERR $?' ERR; { false && :; } && :; echo yes $?",
        "set -e; { false && :; } || echo or; echo yes $?",
        "trap 'echo ERR $?' ERR; { false && :; } || echo or; echo yes $?",
        "set -e; { false && :; }; f() { return 3; }; f; echo yes $?",
        "trap 'echo ERR $?' ERR; { false && :; }; f() { return 3; }; f; echo yes $?",
        "set -e; { f() { return 3; }; f && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { f() { return 3; }; f && :; }; echo yes $?",
        "set -e; f() { return 3; }; { f; }; echo yes $?",
        "trap 'echo ERR $?' ERR; f() { return 3; }; { f; }; echo yes $?",
        "set -e; eval 'false && :'; echo yes $?",
        "trap 'echo ERR $?' ERR; eval 'false && :'; echo yes $?",
        "set -e; eval 'for i in 1; do false && :; done'; echo yes $?",
        "trap 'echo ERR $?' ERR; eval 'for i in 1; do false && :; done'; echo yes $?",
        "set -e; { eval 'false && :'; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { eval 'false && :'; }; echo yes $?",
        "set -e; { false && :; } & wait $!; echo yes $?",
        "trap 'echo ERR $?' ERR; { false && :; } & wait $!; echo yes $?",
        "set -e; for i in 1; do false && :; done & wait $!; echo yes $?",
        "trap 'echo ERR $?' ERR; for i in 1; do false && :; done & wait $!; echo yes $?",
        "set -e; for i in 1; do continue; done; echo yes $?",
        "trap 'echo ERR $?' ERR; for i in 1; do continue; done; echo yes $?",
        "set -e; for i in 1 2; do false && : ; continue; done; echo yes $?",
        "trap 'echo ERR $?' ERR; for i in 1 2; do false && : ; continue; done; echo yes $?",
        "set -e; for i in 1; do false && :; done | cat; echo yes $?",
        "trap 'echo ERR $?' ERR; for i in 1; do false && :; done | cat; echo yes $?",
        "set -e; time { false && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; time { false && :; }; echo yes $?",
        "set -e; { (false && :); }; echo yes $?",
        "set -e; { (exit 3) && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { (exit 3) && :; }; echo yes $?",
        "set -e; { sh -c 'exit 3' && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { sh -c 'exit 3' && :; }; echo yes $?",
        "set -e; { sh -c 'exit 3'; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { sh -c 'exit 3'; }; echo yes $?",
        "set -e; { cat nofile && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { cat nofile && :; }; echo yes $?",
        "set -e; { cat nofile | cat && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { cat nofile | cat && :; }; echo yes $?",
        "set -e; set -o pipefail; { cat nofile | cat && :; }; echo yes $?",
        "trap 'echo ERR $?' ERR; set -o pipefail; { cat nofile | cat && :; }; echo yes $?",
        "set -e; set -o pipefail; { cat nofile | cat; }; echo yes $?",
        "trap 'echo ERR $?' ERR; set -o pipefail; { cat nofile | cat; }; echo yes $?",
        "set -e; for i in; do :; done; echo yes $?",
        "trap 'echo ERR $?' ERR; for i in; do :; done; echo yes $?",
        "set -e; while false; do :; done; echo yes $?",
        "trap 'echo ERR $?' ERR; while false; do :; done; echo yes $?",
        "set -e; { command false && :; }; echo yes $?",
        "set -e; { command false; }; echo yes $?",
        "set -e; command eval 'false && :'; echo yes $?",
        "set -e; { local x; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { local x; }; echo yes $?",
        "set -e; declare -r r=1; { false && r=2; }; echo yes $?",
        "trap 'echo ERR $?' ERR; declare -r r=1; { false && r=2; }; echo yes $?",
        "set -e; { test -f nofile && echo; }; { test -f nofile && echo; }; echo yes $?",
        "trap 'echo ERR $?' ERR; { test -f nofile && echo; }; { test -f nofile && echo; }; echo yes $?",
        "set -e; f() { if true; then test -f x && echo; fi; }; f; echo yes $?",
        "trap 'echo ERR $?' ERR; f() { if true; then test -f x && echo; fi; }; f; echo yes $?",
        "set -e; f() { { test -f x && echo; }; }; f; echo yes $?",
        "trap 'echo ERR $?' ERR; f() { { test -f x && echo; }; }; f; echo yes $?",
        "set -e; f() { test -f x && echo; return; }; f; echo yes $?",
        "trap 'echo ERR $?' ERR; f() { test -f x && echo; return; }; f; echo yes $?",
        "set -e; f() { return 1; }; if f; then :; fi; echo yes $?",
        "trap 'echo ERR $?' ERR; f() { return 1; }; if f; then :; fi; echo yes $?",
        "set -e; g() { false && :; }; f() { g; echo in; }; f; echo yes $?",
        "trap 'echo ERR $?' ERR; g() { false && :; }; f() { g; echo in; }; f; echo yes $?",
        "set -e; g() { false && :; }; { g; }; echo yes $?",
        "trap 'echo ERR $?' ERR; g() { false && :; }; { g; }; echo yes $?",
        "set -e; trap 'false && :' EXIT; echo yes $?",
        "trap 'echo ERR $?' ERR; trap 'false && :' EXIT; echo yes $?",
        "set -e; trap 'false && :' USR1; kill -USR1 $$; echo yes $?",
        "trap 'echo ERR $?' ERR; trap 'false && :' USR1; kill -USR1 $$; echo yes $?",
        "set -e; for i in 1; do eval 'false && :'; done; echo yes $?",
        "trap 'echo ERR $?' ERR; for i in 1; do eval 'false && :'; done; echo yes $?",
    ])
    .await
}

/// A trap for ERR or DEBUG that called a subshell started itself again in there, and so on until the
/// shell hung or the memory was full. With `( )`, a job or a group in a pipe Bash 5.3 does so, too.
/// Then this follows macOS Bash. The check at the start ends that before it does harm.
#[tokio::test]
async fn a_trap_does_not_start_itself_in_a_subshell() -> io::Result<()> {
    let codes = [
        "set -E; trap '@x=$(false); echo e $? $x' ERR; false; echo a",
        "set -Eeuo pipefail; trap '@echo \"failed $(false)\"' ERR; echo a; false; echo b",
        "set -E; trap '@echo e $(false; echo c)' ERR; false; (false; echo s); x=$(false; echo t); echo $x",
        "set -E; trap '@(false; echo s); echo e' ERR; false; echo a; (false; echo b)",
        "set -E; trap '@{ false; echo p; } | cat; echo e' ERR; false; echo a",
        "set -E; trap '@cat <(false; echo p); echo e' ERR; false; echo a",
        "set -E; trap '@{ false; echo j; } & wait $!; echo e' ERR; false; echo a",
        "set -E; trap '@eval \"x=\\$(false; echo v)\"; echo e $x' ERR; false; eval false; echo $?",
        "set -E; f() { g; }; g() { false; }; trap '@echo \"e $FUNCNAME $(false; f; echo in)\"' ERR; f; g | cat; x=$(f); echo $x",
        "set -E; f() { false; echo f; }; trap '@x=$(y=$(false; f); echo $y; f); echo e $x' ERR; false; f; echo a",
        "set -T; trap '@echo t $x; x=$(echo d; echo d)' DEBUG; echo a; echo b",
        "set -T; trap '@(echo t)' DEBUG; echo a; (echo b)",
        "set -T; trap '@echo t | cat' DEBUG; echo a; echo b",
        // Other traps still run in there.
        "set -ET; trap 'echo err' ERR; trap '@x=$(false)' DEBUG; echo a; echo $x",
    ]
    .map(|code| code.replace('@', "[ $BASH_SUBSHELL -lt 5 ] || exit; "));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// A file that can't be opened ended the rest of the line, not only its command. What is in
/// brackets is an expression for one kind of array and a key for the other.
#[tokio::test]
async fn elements_and_redirections_in_commands() -> io::Result<()> {
    like_bash(&[
        "a=(5 6 7); i=1; ((a[i]++)); ((a[i+1]*=2)); echo ${a[*]} $((a[a[0]-4]))",
        "a=(1 2); echo $((a[ 1 ])) $((a[1,0]))",
        "a=(1 2 3); i=0; echo $((a[i++])) $i $((a[++i])) $i",
        "a[3]=1; echo $((a[3]<<2)) ${#a[@]}",
        "echo $((u[2]))",
        "set -u; a=(1); echo $((a[0])); echo $((a[5])); echo n",
        "a=(1 2 3); for ((i=0;i<3;i++)); do ((s+=a[i])); done; echo $s",
        "a=(3 4); b=(1 0); echo $((a[b[0]])) $((a[b[a[0]-3]]))",
        "{ :; } < nofile; echo yes $?",
        "for i in 1; do :; done < nofile; echo $?",
        "while :; do break; done < nofile; echo $?",
        "if :; then :; fi < nofile || echo or",
        "( : ) < nofile; echo $?",
        "{ echo a; } > /nodir/x; echo $?",
        "{ echo a; } > /nodir/x && echo no; echo b",
        "f() { { :; } < nofile; echo in $?; }; f",
        "if { :; } < nofile; then echo t; else echo e; fi",
        "while read x; do echo $x; done < nofile; echo $?",
        "for i in 1 2 3; do { :; } < nofile; echo $i; done",
        "[[ a ]] < nofile; echo $?",
        "((1)) < nofile; echo $?",
        "{ :; } < nofile | cat; echo ${PIPESTATUS[*]}",
        "{ echo x; } 2>f <nofile; echo $?; cat f | grep -c nofile",
        "{ :; } < ${x?no}; echo no",
        "{ :; } < $((1/0)); echo no",
        "{ :; } < \"\"; echo $?",
        "case a in a) :;; esac < nofile; echo $?",
        "{ :; } <&9; echo $?",
        "x=$( { :; } < nofile; echo i $?); echo $x",
        "cat <<$$'E'\na\n$$E\necho b",
        "cat <<$$E\na\n$$E\necho b",
        "cat <<$$\"E\"$\na\n$$E$\necho b",
    ])
    .await
}

/// `((m[$word]++))` counted all words as one. Bash 3.2 has no such arrays: these are the answers
/// of 5.3.
#[tokio::test]
async fn a_key_is_not_an_expression() -> io::Result<()> {
    let checks = [
        (
            "declare -A m; for w in a b a; do ((m[$w]++)); done; echo ${m[a]} ${m[b]}",
            "2 1\n",
            0,
        ),
        (
            "declare -A m; ((m[x]=5)); ((m[x]+=2)); echo $((m[x])) $((m[x]+1))",
            "7 8\n",
            0,
        ),
        (
            "declare -A m; k=x; ((m[$k]=5)); echo $((m[$k]*2)) $((${m[$k]}+1)) ${m[x]}",
            "10 6 5\n",
            0,
        ),
        (
            "declare -A m; k=\"a b\"; ((m[$k]++)); echo ${m[a b]}; echo $((m[$k]+1))",
            "1\n2\n",
            0,
        ),
        (
            "declare -A m; ((m[a.b]++)); ((m[a-b]=3)); echo ${m[a.b]} ${m[a-b]}",
            "1 3\n",
            0,
        ),
        (
            "declare -A m; k=a.b; ((m[$k]++)); ((m[$k]++)); echo ${m[a.b]}",
            "2\n",
            0,
        ),
        (
            "declare -A m; ((m[1+1]=5)); echo ${m[1+1]} [${m[2]}]",
            "5 []\n",
            0,
        ),
        (
            "declare -A m; let m[z]=4; echo ${m[z]}; let \"m[z]+=1\"; echo ${m[z]}",
            "4\n5\n",
            0,
        ),
        (
            "declare -A m; i=3; ((m[i]=1)); echo \"[${m[i]}][${m[3]}]\"",
            "[1][]\n",
            0,
        ),
        ("declare -A m; m[k]=j; m[j]=7; echo $((m[k]))", "0\n", 0),
        (
            "declare -A m; m[k]=\"m[j]\"; m[j]=7; echo $((m[k]))",
            "7\n",
            0,
        ),
        ("declare -A m; ((m[q])); echo $? ${#m[@]}", "1 0\n", 0),
        ("declare -A m; ((m[q]||1)); echo $? ${#m[@]}", "0 0\n", 0),
        (
            "declare -A m; n=0; while ((n<5)); do ((m[x]++, n++)); done; echo ${m[x]}",
            "5\n",
            0,
        ),
        (
            "declare -A m; for i in 1 2 3 4 5 6 7 8 9; do k=$((i%3)); m[$k]=$((m[$k]+i)); done; echo ${m[0]} ${m[1]} ${m[2]}",
            "18 12 15\n",
            0,
        ),
        (
            "declare -A m; for i in 1 2 3 4 5 6 7 8 9; do k=x$((i%3)); m[$k]=$((m[$k]+i)); done; echo ${m[x0]} ${m[x1]} ${m[x2]}",
            "18 12 15\n",
            0,
        ),
        (
            "declare -A m; for w in a b a c a a b a; do ((m[$w]++)); ((m[$w]>2)) && echo $w; done; echo ${m[a]} ${m[b]}",
            "a\na\na\n5 2\n",
            0,
        ),
        (
            "f() { local -A l; for w in x y x; do ((l[$w]++)); done; echo ${l[x]}; }; f; echo ${l[x]}",
            "2\n\n",
            0,
        ),
        (
            "declare -A m=([a]=1 [b]=2); s=0; for k in a b; do ((s+=m[$k])); done; echo $s",
            "3\n",
            0,
        ),
        (
            "declare -A m; k=\"a'b\"; ((m[\\$k]++)); echo ${#m[@]}",
            "1\n",
            0,
        ),
        (
            "declare -A m; k=\"a b\"; [[ m[$k] -eq 0 ]] && echo zero; m[$k]=3; [[ m[$k] -eq 3 ]]; echo $?",
            "zero\n0\n",
            0,
        ),
        (
            "declare -A m; x=\"m[a]\"; m[a]=4; echo $((x)) $((x+1))",
            "4 5\n",
            0,
        ),
        ("declare -Ai m; m[a]=1+2; m[a]+=3; echo ${m[a]}", "6\n", 0),
        (
            "declare -A m; ((m[a]=1,m[b]=2)); for k in a b c; do echo $((m[$k])); done",
            "1\n2\n0\n",
            0,
        ),
        (
            "declare -A m; echo $((m[$(echo a)]=6)); echo ${m[a]}",
            "6\n6\n",
            0,
        ),
        (
            "declare -A m; k=a; echo $((++m[$k])) $((m[$k]++)) $((--m[$k])) ${m[a]}",
            "1 1 1 1\n",
            0,
        ),
    ];
    let home = TempDir::new()?;
    let program = jbash(env!("CARGO_BIN_EXE_jbash"));
    let checks = checks.map(|(script, text, status)| {
        let mut command = shell(&program, home.path());
        async move {
            let output = finish(command.args(["-c", script]).spawn()?, 20).await?;
            let result = (
                String::from_utf8_lossy(&output.stdout),
                output.status.code(),
            );
            assert_eq!(result, (text.into(), Some(status)), "{script}");
            io::Result::Ok(())
        }
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}

/// It counted bytes also where a character has several. Then `${x: -1}` was empty, too.
#[tokio::test]
async fn a_length_is_in_characters() -> io::Result<()> {
    let code = "x=äöü; set -- a日b; a=(\"$x\" y); echo ${#x} ${#1} ${#a[0]} ${#a[@]} $((${#x}+1))
        for i in 1 2 3 4 5 6 7 8 9; do n=${#x}; done; echo $n ${x: -1} ${x:1:-1} ${x:0:2} ${1: -2:1}
        LC_ALL=C; echo ${#x}; LC_ALL=en_US.UTF-8; echo ${#x}; echo ${x:2:-2}; echo no";
    let home = TempDir::new()?;
    for (name, locale, counted) in [
        ("LC_ALL", "en_US.UTF-8", "3 3 3 2 4\n3 ü ö äö 日\n"),
        ("LANG", "de_DE.UTF-8", "3 3 3 2 4\n3 ü ö äö 日\n"),
        ("LC_ALL", "C", "6 5 6 2 7\n6 ü ö äö 日\n"),
    ] {
        let mut command = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), home.path());
        for name in ["LC_ALL", "LC_CTYPE", "LANG"] {
            command.env_remove(name);
        }
        let output = finish(command.args(["-c", code]).env(name, locale).spawn()?, 20).await?;
        let result = (
            String::from_utf8_lossy(&output.stdout),
            output.status.code(),
        );
        assert_eq!(
            result,
            (format!("{counted}6\n3\n").into(), Some(1)),
            "{locale}"
        );
    }
    Ok(())
}

/// An archive ran the script packed in it, now that the lines before an error run.
#[tokio::test]
async fn a_binary_file_is_no_script() -> io::Result<()> {
    let far = |zeros: usize| [&b"#"[..], &vec![b'0'; zeros], b"\0\necho ran\n"].concat();
    let mut archive = b"a.sh\0\0\0ustar".to_vec();
    archive.extend(b"\0\necho ran >proof\necho second\n\xff\xfe\0");
    let refused = "cannot execute binary file";
    let checks = [
        (archive, "", refused, 126),
        (b"x\0y\necho ran\n".to_vec(), "", refused, 126),
        (b"\0".to_vec(), "", refused, 126),
        (b"\x7fELF\necho ran\n".to_vec(), "", refused, 126),
        (b"#!/bin/sh\nx\0y\necho ran\n".to_vec(), "", refused, 126),
        (far(78), "", refused, 126),
        (far(79), "ran\n", "", 0),
        (b"echo a\n:\0\necho b\n".to_vec(), "a\nb\n", "", 0),
        (b"#!/bin/sh\necho a\n:\0\n".to_vec(), "a\n", "", 0),
        (b"".to_vec(), "", "", 0),
        // Packed data after the end of an installer.
        (
            b"echo a\nexit 4\n\xff\xfe\0\0if )(\n".to_vec(),
            "a\n",
            "",
            4,
        ),
        (b"echo a\necho b \xff\nexit 4\n".to_vec(), "a\n", "UTF-8", 2),
        (b"if :; then\necho a\n\xff\nfi\n".to_vec(), "", "UTF-8", 2),
    ];
    let program = jbash(env!("CARGO_BIN_EXE_jbash"));
    for (text, stdout, stderr, status) in checks {
        let home = TempDir::new()?;
        std::fs::write(home.path().join("s"), &text)?;
        let mut command = shell(&program, home.path());
        let output = finish(command.arg("s").spawn()?, 20).await?;
        let errors = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            (
                String::from_utf8_lossy(&output.stdout),
                output.status.code()
            ),
            (stdout.into(), Some(status)),
            "{text:?} {errors}"
        );
        assert!(errors.contains(stderr), "{text:?} {errors}");
        assert!(!home.path().join("proof").exists());
        // Bash reads such a file with `.`.
        if text.starts_with(b"x\0") {
            let mut command = shell(&program, home.path());
            let output = finish(command.args(["-c", ". ./s 2>/dev/null"]).spawn()?, 20).await?;
            assert_eq!(output.stdout, b"ran\n");
        }
    }
    Ok(())
}

/// `${x////_}` put the text between all letters, without an error, so a file name made from a
/// path was wrong. `&` in the text stood for itself. The answers are those of Bash 5.3.
#[tokio::test]
async fn replaces_as_bash_does() -> io::Result<()> {
    let home = TempDir::new()?;
    let script = include_str!("support/replace.sh");
    let mut command = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), home.path());
    let output = finish(command.args(["-c", script]).spawn()?, 20).await?;
    let text = String::from_utf8_lossy(&output.stdout);
    let expected = include_str!("support/replace.out");
    for (ours, bash) in text.lines().zip(expected.lines()) {
        assert_eq!(ours, bash);
    }
    assert_eq!(text, expected);
    Ok(())
}

/// `[[ 5 == [\d] ]]` was true, and so were `[\s]` and `[\a]` for what they mean in a regex.
#[tokio::test]
async fn a_backslash_in_a_set_means_the_next_character() -> io::Result<()> {
    like_bash(&[
        r#"q='[a&&b]'; for c in 5 d ' ' s w A D '\' '<' - '&' '~' a; do
            [[ $c == [\d] ]] && echo d "$c"; [[ $c == [\s\w] ]] && echo sw "$c"
            [[ $c == [!\D] ]] && echo D "$c"; [[ $c == [\A-\D] ]] && echo A-D "$c"
            [[ $c == [\a\<] ]] && echo a "$c"; [[ $c == $q ]] && echo and "$c"
            [[ $c == [a~~b] ]] && echo not "$c"
            case $c in [\d\-]) echo case "$c";; esac
        done"#,
        r#"p='[\d]'; x=5d5; echo "${x#$p}" "${x#[\d]}" "${x%$p}" "${x%%[\d]*}" "${x//$p/_}" "${x/[\d]/_}""#,
        r#"touch 5 d s; p='[\d]'; echo $p [\s]*"#,
    ])
    .await
}

/// A quoted `-` in a set was a range, and a quoted `!` excluded what follows.
#[tokio::test]
async fn a_set_takes_what_is_quoted_as_it_is() -> io::Result<()> {
    like_bash(&[
        r#"s=a-c; for c in a b c - '!' '^' : ']' '['; do
            [[ $c == ["a-c"] ]] && echo 1 "$c"; [[ $c == [a"-"c] ]] && echo 2 "$c"
            [[ $c == ["a"-"c"] ]] && echo 3 "$c"; [[ $c == ["!a"] ]] && echo 4 "$c"
            [[ $c == ["^a"] ]] && echo 5 "$c"; [[ $c == [!"a-b"] ]] && echo 6 "$c"
            [[ $c == [[":alpha:"]] ]] && echo 7 "$c"; [[ $c == ["$s"] ]] && echo 8 "$c"
            [[ $c == [$s] ]] && echo 9 "$c"; [[ $c == ['a-']* ]] && echo 10 "$c"
        done"#,
        r#"for c in b - a; do case $c in ["a-c"]) echo set "$c";; [a-c]) echo range "$c";; esac; done"#,
        r#"v='a-b!'; echo "${v//["a-b"]/_}" "${v#["b-c"]}" "${v%["!a"]}" "${v//[a"-"b]/_}""#,
    ])
    .await
}

/// `echo ["ab"]` and `echo [$x]` found no files.
#[tokio::test]
async fn a_set_with_quotes_or_variables_finds_files() -> io::Result<()> {
    like_bash(&[
        r#"touch a b c -; x=ab; y=a-c; echo ["ab"] [$x] ["$x"] [a"b"] [\a] ["a-c"] [$y] ["$y"] ["a"b]*"#,
        r#"touch a; x=a; echo "["a"]" "["$x] [$x"]" [$x/$x] ["xy"] ['b c'] [ a ]; for f in ["a"]; do echo $f; done"#,
        r#"mkdir d; touch d/a d/b; x=ab; echo d/["ab"] ["d"]/a [$x"d"]/[$x] "d"/[$x] [d]/"a" d/["]"a]"#,
        r#"touch 1 a; for i in {1..40}; do echo [$i]; done | uniq; set -f; x=a; echo [$x]; set +f; shopt -s nullglob; echo ["xy"] [$x] on"#,
        "touch a1; i=1; echo a[$i] a[$(echo 1)] a[$((0+1))] a[\"$i\"] \"a[$i]\" a\\[$i] 'a['$i]",
        "shopt -s extglob\ntouch a b c; x=a; echo @($x|b) !(\"b\") @(\"a|b\")",
        "mkdir -p d/e; touch d/e/a1 d/a2; i=1; echo d/e/a[$i] d/[e]/a[$i] d/a[$((i+1))] */*[$i]",
        // How a name has to begin.
        "shopt -s extglob\ntouch a ab abb +a b +; echo a+(b) +(a) a@(b) @(a)b ab?(b) +a* \"+\"[a]; x='(b)'; echo a+$x \"a+\"$x",
        "shopt -s nocaseglob; touch Ab x; echo a[bc] \"a\"[B] a[$(echo B)]",
    ])
    .await
}

/// A folder that `$(< )` was to read ended the script. The status is that of the Bash of macOS,
/// in 5.3 it is 0.
#[tokio::test]
async fn a_folder_has_nothing_to_read() -> io::Result<()> {
    like_bash(&[
        "x=$(< .) || echo caught; echo on",
        "x=1; x=$(< /); echo \"$? [$x]\"; echo \"a$(< .)b\" $?; x=$(< .)$(echo hi); echo $? $x",
        "f() { local x; x=$(< .) && echo no; echo $?; }; f; if x=`< .`; then echo no; fi",
        "trap 'echo err' ERR; x=$(< .); echo on; trap - ERR; set -e; x=$(< .); echo no",
    ])
    .await
}

/// Where `BASH_ENV` named a file that may not be read, as in a sandbox, every command failed with 126.
#[tokio::test]
async fn the_shell_starts_without_a_file_that_it_cannot_read() -> io::Result<()> {
    let names = ["./e", ".", "/dev/null/x", "./no"];
    let runs = names.map(|name| {
        format!(
            "echo 'echo e' > e; chmod 0 e; export BASH_ENV={name}; \"$BASH\" -c 'echo a $?'; echo $?
             echo 'echo b; exit 3' > s; \"$BASH\" s; echo $?; echo 'echo c' | \"$BASH\"
             # A file that isn't there is no error.
             \"$BASH\" -c : 2>&1 | grep -c 'denied\\|irectory'"
        )
    });
    let mut codes: Vec<_> = runs.iter().map(String::as_str).collect();
    codes.push(
        "echo 'echo e' > .bash_profile; chmod 0 .bash_profile; echo 'echo p' > .profile
         HOME=$PWD \"$BASH\" --login -c 'echo a'; echo $?",
    );
    // Nobody sees the message.
    codes.push("echo : > e; chmod 0 e; BASH_ENV=./e \"$BASH\" -c 'echo a' 2>&-; echo $?");
    like_bash(&codes).await
}

/// `{ false | tee log; }` left one code in `PIPESTATUS`, that of the block, so a failure in the
/// last pipeline of a block, a loop or an `if` read as success.
#[tokio::test]
async fn a_block_leaves_the_codes_of_its_last_pipeline() -> io::Result<()> {
    let show = r#"s() { echo "$? ${PIPESTATUS[*]}"; }; "#;
    let codes = [
        "{ false | tee log; }; [ ${PIPESTATUS[0]} = 0 ] && echo passed",
        "for t in a b; do false | cat; done; echo ${PIPESTATUS[0]}",
        "{ false | true; }; s; { { false | true; }; :; }; s; { x=1; }; s; { (exit 3) | (exit 4); }; s",
        "for t in a b; do false | true; done; s; for ((i=0;i<2;i++)); do true | false; done; s",
        "i=0; while [ $i -lt 2 ]; do i=$((i+1)); false | true; done; s; until false | true; do :; done; s",
        "while true | false; do :; done; s; while :; do false | true; break; done; s",
        "for x in a b; do false | true; continue; done; s; for a in 1; do for b in 1; do false | true; done; done; s",
        "if true; then false | true; fi; s; if false; then :; fi; s; if false; then :; elif true | false; then :; fi; s",
        "case a in a) false | true;; esac; s; case a in b) ;; esac; s; false | true; case a in a) ;; esac; s",
        "true | false; for x in; do :; done; s; true | false; f() { :; }; s; true | false; { g() { :; }; }; s",
        // These have a code of their own.
        "(false | true); s; f() { false | true; return 5; }; f; s; { f; }; s; eval 'false | true'; s",
        "true | false; [[ a = b ]]; s; true | false; { ((0)); }; s; true | false; { x=$(exit 3); }; s",
        "! { false | true; }; s; ! (false | true); s; ! [[ a = b ]]; s; ! ((0)); s; ! false; s; ! false | true; s",
        "! if false | true; then false | false; fi; s; { ! [[ a ]]; }; s",
        "{ false | true; } && true; s; { false | true; } || true; s; true && { false | true; }; s; false && { :; }; s",
        "false || { false | true | false; }; s; { true | false; } && true; s",
        "{ false | true; } | cat; s; { false | true; } > out; s; for t in a; do false | true; done < /dev/null; s",
        "true | false; { :; } < nofile; s; true | false; { false | true; } > /nodir/x; s; { false | true; } <<X\nhi\nX\ns",
        "{ time false | true; } 2> /dev/null; s; time { false | true; }; s",
        "set -o pipefail; { false | true; }; s; if false | true; then :; else true; fi; s",
        "x=$({ false | true; }; s); echo \"<$x>\"; { false | true; }; x=${PIPESTATUS[*]}; echo \"<$x>\"",
        "{ sh -c 'exit 3' | true; }; s; { nosuch | true; }; s; { sleep 0.01 & wait $!; }; s",
        "set -e; f() { if false | true; then false | true; fi; }; f; s; { false | true; }; s; { true | false; }; echo no",
        "trap 's; false | true | true' EXIT; { false | true; }",
    ]
    .map(|code| format!("{show}{code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// `cd` and `pushd` went into a folder that may not be searched, and all after them failed or, with
/// a relative name, came from nowhere.
#[tokio::test]
async fn cd_needs_the_right_to_search() -> io::Result<()> {
    like_bash(&[
        "mkdir a; chmod 0 a; cd a || { chmod 700 a; echo stop; exit 3; }; echo went on",
        "mkdir a; chmod 600 a; cd a; echo $?; cd ./a/; echo $?; pushd a; echo $?; CDPATH=.; cd a; echo $?; ls -d a; chmod 700 a",
        "mkdir a; chmod 0 a; (cd a && echo in); { cd a && echo in; } | cat; x=$(cd a && echo in); echo \"$? $x\"; chmod 700 a",
        "mkdir a; chmod +a 'everyone deny search' a; cd a; echo $?; chmod -N a; cd a; echo $?",
        "mkdir a; chmod 100 a; cd a; echo $? ${PWD##*/}; cd ..; chmod 700 a",
        "mkdir -p a/b; ln -s a/b l; cd l; echo $? ${PWD##*/}; cd ..; cd a/b/..; echo $? ${PWD##*/}; cd .; echo $?; pushd b >out; echo $?",
        "echo x > f; cd f; echo $?; cd f/; echo $?; cd nosuch; echo $?; cd nosuch/..; echo $?; pushd f; echo $?",
        "mkdir a; chmod 0 a; set -e; trap 'chmod 700 a' EXIT; cd a; echo no",
    ])
    .await
}

/// In a folder that was gone, was made again or could not be read the shell did not start.
#[tokio::test]
async fn a_shell_starts_without_a_present_folder() -> io::Result<()> {
    let scripts = [
        "cd /tmp; echo hi; pwd",
        "pwd >&2; echo $?; x=$(pwd); echo \"$? ${x##*/} ${PWD##*/}\"; dirs >&2; pushd / >&2; echo $?",
        "cat ../f; echo $?; cat ../f | cat; (cat ../f); x=$(cat ../f); echo $x; ../s; cat ../f & wait",
        "echo x > new; echo $?; [ -d . ]; echo $?; [ -e ../f ]; echo $?; echo *; echo ../f*; ls | wc -l",
        "cd ..; echo $?; cat f; cd nosuch; echo $?",
        "cd /; echo ${OLDPWD##*/}; cat ../f; echo $?",
        "exec cat ../f",
    ];
    let folders = [
        ("", "rmdir ../d"),
        ("", "rmdir ../d; mkdir ../d; echo > ../d/new"),
        ("", "chmod 0 ."),
        ("", "chmod 100 ."),
        ("env -u PWD ", "chmod 100 ."),
        ("env -u PWD ", "rmdir ../d"),
    ];
    let codes = folders.iter().flat_map(|(env, change)| {
        let make = "mkdir -p up/d; cd up; echo text > f; echo echo ran > s; chmod +x s; cd d";
        let start = format!("{make}; {change}; exec {env}\"$0\" -c \"$1\"");
        scripts.map(|script| {
            format!(
                "/bin/bash -c '{start}' \"$BASH\" '{script}' 2>/dev/null; echo $?; chmod -R 700 up"
            )
        })
    });
    let codes: Vec<_> = codes.collect();
    let codes: Vec<_> = codes.iter().map(String::as_str).collect();
    like_bash(&codes).await
}

/// When the folder of a script was deleted or got another name, no program started any more and
/// `cd ..` failed, also in subshells, pipelines and jobs. In Bash they go on there.
#[tokio::test]
async fn a_shell_goes_on_in_a_deleted_folder() -> io::Result<()> {
    let start = "top=$PWD; at() { x=$(pwd); echo \"$? ${x#$top} ${PWD#$top} ${OLDPWD#$top}\"; }; \
        echo text > f; echo 'echo ran $1' > s; chmod +x s; mkdir -p q/s r; cd q; ";
    let gone = [
        "date > new; date > /dev/null; echo $?; at; /bin/echo hi; cd ..; echo $?; at; /bin/echo x",
        "cd .; echo $?; at; cd .; at; /bin/echo hi; cd ..; at; cd - 2> /dev/null; echo $?; at",
        "(/bin/echo in; cd ..; at; /bin/ls); at; (cd .; at; /bin/echo in); cat ../f",
        "echo a | /bin/cat; echo b | cat | tr b c; /bin/echo d | /bin/cat; echo ${PIPESTATUS[*]}; { /bin/echo in; cat ../f; cd ..; at; } | cat; at",
        "/bin/echo hi & wait $!; echo $?; { /bin/echo in; cat ../f; cd ..; at; } & wait $!; echo $?; at",
        "x=$(/bin/echo hi); echo \"$? $x\"; x=$(cd ..; at); echo \"$x\"; cat <(/bin/echo in; cat ../f); at",
        // Which of the shells sees it first differs.
        "cat <(cd ..; at) <(/bin/echo in); at",
        "exec 3< <(sleep .05; /bin/echo in; cd ..; at); /bin/echo hi; cat <&3; at",
        "exec /bin/echo hi",
        "exec cat ../f",
        "trap '/bin/echo bye; at' EXIT; /bin/echo hi",
        "cat ../f; cat < ../f; read x < ../f; echo \"$? $x\"; ../s a; . ../s b; sh ../s c 2> /dev/null",
        "[ -e ../f ]; echo $?; [ -d . ]; echo $?; [[ -d .. ]]; echo $?; [ -e ../q ]; echo $?; [ -e x ]; echo $?",
        "echo hi > ../g; cat ../g; rm ../g; ls; echo $?; ls ..; echo *; touch x; echo $?; find .; ./no; echo $?; no; echo $?",
        "echo ../*; pushd ../r > /dev/null; at; /bin/echo hi; cd nosuch; echo $?; cd ../nosuch; echo $?; cd /; /bin/pwd",
        "mkdir ../q; echo new > ../q/new; ls; cd .; echo $?; ls; at",
        "set -e; date > /dev/null; ulimit -n 100; /bin/echo hi 3< /dev/null; cd ..; at",
        // Another shell leaves the folder while this one is still in it.
        "/bin/echo; exec 3< <(until [ -e ../go ]; do sleep .01; done; cat ../f; cd ..; /bin/ls); cd ../r; > ../go; cat <&3; at",
    ];
    let own = [
        // In a folder that is deleted along with its parent macOS finds `..` only now and then, but
        // always after it was asked for.
        "cd s; rm -r ../../q; [ -e .. ]; cd ..; echo $?; at; cd ..; echo $?; at; /bin/echo x",
        "cd s; rm -r ../../q; [ -e .. ]; cd ../..; at; /bin/echo x",
        "mv ../q ../t; echo b > b; echo $?; [ -e b ]; echo $?; cat b; /bin/ls ..; at; cd .; at; cd ..; at",
        "chmod 0 .; /bin/echo hi; echo $?; cd . 2> /dev/null; echo $?; /bin/echo hi; chmod 700 $top/q",
        // Without rights nobody gets in any more, but who is there stays.
        "(:) | cat; mv ../q ../r/q; chmod 0 .; echo x | cat; (/bin/echo y); { /bin/echo z; } & wait; cat <(/bin/echo b); chmod 700 $top/r/q",
        "cd ..; (cd q; rm -r ../q; date > /dev/null; echo $?; cat ../f; cd ..; at; /bin/ls); at; /bin/echo x",
        "cd ..; (cd q; (rm -r ../q; cd ..; at); /bin/echo in; cd ..; at); at; /bin/echo x",
        "cd ..; (cd q/s; (cd ..; rm -r s; at); /bin/echo in; cat ../../f; cd ../..; at) | cat; at",
        "cd ..; (cd q; x=$(cd s; rm -r ../../q; at); echo \"$x\"; { cat ../f; cd ..; at; } & wait; cat <(cat ../f)); at",
        "cd ..; (cd q; rm -r ../q; { /bin/echo a; cat ../f; } | cat; cat <(/bin/echo b); /bin/echo c & wait; { /bin/echo d; cat ../f; } & wait; (cd /; pwd); cat ../f); at",
        "cd ..; x=$(cd q; rm -r ../q; /bin/echo hi; cat ../f; cd ..; at); echo \"$x\"; at",
        // What the shell reads for Git takes the thread to the top of the files.
        "cd ..; git init -q; (cd q; git status --short; rm -r ../q; /bin/echo hi; cat ../f; cd ..; at); at",
        "cd ..; { cd q; rm -r ../q; /bin/echo hi; cat ../f; cd ..; at; } | cat; at; /bin/ls",
        "cd ..; { cd q; rm -r ../q; /bin/echo hi; cat ../f; cd ..; at; } & wait; at; /bin/ls",
        "{ until [ -e $top/go ]; do sleep .01; done; /bin/echo in; cd ..; at; } & rm -r ../q; > $top/go; wait; at",
        "cd ..; (cd q; { mv \"$PWD\" $top/here; echo x > ../up; } | cat); cat up",
        // The shell of a job is not on the thread that starts the next process.
        "cd ..; { (cd q; rm -r ../q; { rm -f ./*; cat ../f; /bin/cat ../f; } & wait); } & wait; ls",
        "cd ..; { x=$(cd q; rm -r ../q; { cat ../f; cd ..; at; } & wait); echo \"$x\"; at; } & wait; at",
        // No program starts between the two moments, only a job deletes the folder or its shell does.
        "(until [ -e $top/go ]; do sleep .01; done; rm -r ../q) & > $top/go; while [ -e ../q ]; do :; done; [ -e ../f ]; echo $?; echo ../*; at",
        "echo b > b; { until [ -e ../go ]; do :; done; [ -e b ]; echo $?; echo *; cat < b; } & cd ..; mv q t; > go; wait",
        // Another folder gets the name.
        "echo b > b; { until [ -e ../go ]; do :; done; echo *; cat < b; } & cd ..; mv q t; mkdir q; > q/n; > go; wait",
        "mv ../q ../t; mkdir ../q; > ../q/n; /bin/ls; ls; mv ../q ../u; mkdir ../q; echo *; cd .; ls; at",
    ];
    let gone = gone.map(|code| format!("{start}rm -r ../q; {code}"));
    let own = own.map(|code| format!("{start}{code}"));
    let codes: Vec<_> = gone.iter().chain(&own).map(String::as_str).collect();
    like_bash(&codes).await
}

/// After `cd link` and `cd ../b` the shell called itself in the `b` beside the link and was in the one
/// beside the folder. Once the first was deleted, `rm ./*` emptied the other. Before that `cd ../b`
/// failed if there was no other.
#[tokio::test]
async fn a_folder_behind_a_link_is_the_one_that_pwd_says() -> io::Result<()> {
    let start = "top=$PWD; at() { x=$(pwd); echo \"$? ${x#$top} ${PWD#$top} ${OLDPWD#$top}\"; }; \
        mkdir -p a/sub/deep a/b a/only b; ln -s a/sub l; ln -s nowhere n; \
        for d in . a a/b b; do echo $d > $d/f; done; exec 2> /dev/null; ";
    let codes = [
        "cd l; cd ../b; at; cat f; /bin/cat f; rm -r $PWD; rm -f ./*; cat $top/a/b/f; at",
        "cd l; cd ../b; mv $PWD $top/c; rm -f ./*; cat $top/a/b/f; ls $top/c; cd .; at",
        "(cd l; cd ../b; rm -r $PWD; rm -f ./*; at) | cat; cat a/b/f",
        "x=$(cd l; cd ../b; rm -r $PWD; rm -f ./*; at); echo \"$x\"; cat a/b/f",
        "{ cd l; cd ../b; rm -r $PWD; rm -f ./*; at; } & wait; cat a/b/f",
        "rm -r a/b; cd l; cd ../b; echo $?; at; /bin/cat f; cd - > /dev/null; at",
        "cd l; cd ../only; echo $?; at; cd ..; at; cat f",
        "cd l; cat ../f; /bin/cat ../f; [ -e ../only ]; echo $?; cd ..; at; cat f",
        "for d in no/.. f/.. n/.. a/no/../b ../no; do cd $d; echo $?; at; done",
        "cd l/../b; at; /bin/cat f; cd $top/l/deep/../..; at; cd a/./sub//../b/.; at; cat f",
        "cd /..; pwd; cd $top/a/../l/deep; at; cd ../../b; at; /bin/cat f",
        "cd -P l; at; cd ../b; at; cat f; cd -L ../../l/..; at",
        "cd l; pushd ../b > /dev/null; at; /bin/cat f; popd > /dev/null; at; cd deep; cd ../..; at",
        "cd l; mv $top/a $top/z; cd ..; at; cat f; /bin/cat f",
        "cd l; rm $top/l; cat ../f; /bin/cat ../f; echo *; cd .; at; cd ..; at; cat f",
        "cd a/sub; chmod 0 .; cd ..; echo $?; at; cat f; chmod 700 sub",
        // The path leads to another folder than before, but the shell is still in the first one.
        "cd l; echo l > g; echo b > ../../b/g; ln -sfn b $top/l; cat g; /bin/cat g; rm -f ./g; at; (cd $top; ls a/sub b); cd .; at; cat g",
        "cd b; mv $top/b $top/c; mkdir $top/b; echo new > $top/b/f; cat f; /bin/cat f; rm -f ./f; cat $top/b/f; cd ..; cat c/f b/f",
        "cd b; P=$PWD; mv $P $P.z; echo x >> $P/f; echo $?; echo y >> f; cat $P.z/f",
        // Somebody else gives the name to another folder while the shell is in the first one.
        "(until [ -e b/in ]; do :; done; mv b c; mkdir b; echo new > b/f; > go) & \"$BASH\" -c 'cd b; > in; until [ -e ../go ]; do :; done; sh -c \"cat f\"; rm -f ./f'; wait; cat b/f; ls c",
        "readonly PWD; cd a; cat f; /bin/ls; cd ..; cat f; x=$(pwd); echo ${x#$top}; exec cat f",
        "(cd l; ln -sfn b $top/l; [ -e deep ]; echo $?; echo *; > x; cat <(ls); { ls; } | cat; at) | cat; ls a/sub b",
        "x=$(cd l; ln -sfn b $top/l; echo *; (ls; cd ..; ls); ls); echo \"$x\"; { cd l; rm l; ls; cat < f; } 2>&1 & wait",
    ]
    .map(|code| format!("{start}{code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// After `(cd sub; make)` a script that ended with `exec ./server` started it in `sub`.
#[tokio::test]
async fn exec_begins_where_the_shell_is() -> io::Result<()> {
    let codes = [
        "(cd b; :); exec /bin/cat f",
        "cd b; (cd ..); exec /bin/cat f",
        "f() ( cd b; cat f ); f; exec sh -c 'cat f b/f'",
        "(cd b; exec cat f); echo $?; (cd b; (cd ..); exec cat f); { cd b; (cd ..); exec cat f; } | cat; exec cat f",
        "{ cd b; (cd ..); exec cat f; } & wait $!; (cd b; { (cd ..); exec cat f; } & wait $!); exec cat f",
        "shopt -s execfail; (cd b); exec ./no; cat f; cd b; (cd ..; exec ./no; cat f); cat f; (cd ..); exec cat f",
        "cd b; rm -r ../b; (cd ..; cat f); exec cat ../f",
    ]
    .map(|code| format!("mkdir b; echo R > f; echo B > b/f; exec 2> /dev/null; {code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// A subshell that had gone to a disk image kept it in use after its end, as its thread still was
/// there, and `hdiutil detach` failed.
#[tokio::test]
async fn no_thread_stays_in_a_folder() -> io::Result<()> {
    let start = "top=$PWD; mkdir -p q/s; echo text > f; \
        see() { until [ -e $top/$1 ]; do sleep .01; done; }; \
        where() { /usr/sbin/lsof -w -a -p $1 -d cwd,twd -Fn | sed -n \"s#^n.*${top##*/}#in #p\" | sort -u; }; ";
    let codes = [
        "(cd q; cat ../f); where $$",
        "(cd q; cat ../f) | cat; { cd q; cat ../f; } | cat; where $$",
        "x=$(cd q; cat ../f); cat <(cd q; cat ../f); where $$",
        "echo q | while read d; do cd $d; cat ../f; done; f() { cd q; }; f | cat; where $$",
        "(cd q; (cd s; cat ../../f); where $$ | grep -c /s)",
        "cd q; cat <(cat ../f); cd ..; where $$",
        "cd q; exec 3< <(see go; cat ../f); cd ..; > go; cat <&3; where $$",
        "(sleep .01; echo j) & wait; cd q; cat ../f; cd ..; where $$",
        "cd q; (cd ..; see go; cat f) & cd ..; where $$; > go; wait; where $$",
        // A job is where the shell was, and later where it goes itself.
        "cd q; { see go; cd ..; > gone; see end; } & cd ..; where $!; > go; see gone; where $!; > end; wait",
        "(cd q; (cd s); { see go; } & echo $! > ../job); where $(cat job); > go",
        "(cd q; x=$(:); { cd ..; > gone; see go; } & echo $! > ../job); see gone; /usr/sbin/lsof -w -p $(cat job) -Fn | grep -c '/q$'; > go",
    ]
    .map(|code| format!("{start}{code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// `x=$(< <(echo hi))` left `x` empty, with status 0. Only a file was copied.
#[tokio::test]
async fn a_command_substitution_copies_a_process_substitution() -> io::Result<()> {
    like_bash(&[
        "x=$(< <(echo hi)); echo \"[$x] $?\"; x=`< <(echo a; echo; exit 3)`; echo \"[$x] $?\"",
        "x=$(0< <(sleep 0.05; echo late)); echo \"[$x]\"; x=$(< <(false)); echo \"[$x] $?\"",
        "x=$(< <(yes | head -100000)); echo ${#x}; x=$(< <(cat < <(echo deep))); echo $x",
        "f() { for i in 1 2; do printf '%s,' \"$(< <(echo $i $1; cat <&3))\"; done; }; f a 3<<< b",
        "f() { echo \"$(< $1)$(< <(cat $1; echo in))\"; }; f <(echo out)",
        "set -e; x=$(< <(echo a) < /dev/null); echo \"[$x]\"; x=$(3< <(sleep 0) echo a); echo $x",
    ])
    .await
}

/// `exec 3< <(echo $i)` in a loop ended with an error after 60 rounds: the pipe stayed open under a
/// second number, 63, then 62 and so on. A reader behind `exec 3> >( )` never saw the end.
#[tokio::test]
async fn exec_keeps_a_substitution_only_under_its_number() -> io::Result<()> {
    like_bash(&[
        "for i in {1..100}; do exec 3< <(echo $i); read x <&3 || break; done; echo $i $x",
        "f() { exec 3< <(echo $1); }; for i in {1..70}; do f $i; done; read x <&3; echo $x",
        "exec 3> >(cat > o; echo end >> o); echo hi >&3; exec 3>&-
         until grep -q end o; do sleep 0.01; done 2>/dev/null; cat o",
        "exec 3< <(:); a=$(/bin/ls /dev/fd); for i in {1..9}; do exec 3< <(:); done
         [ \"$a\" = \"$(/bin/ls /dev/fd)\" ]; echo $?",
        "exec 63<<<file 3< <(echo a); cat /dev/fd/3 /dev/fd/63; cat <(echo b) - < <(echo c)",
    ])
    .await
}

/// `kill $k; wait $k 2>/dev/null` said "Terminated: 15" on stderr: the message came again from each
/// command that passed on the end of the program, and there without its redirection.
#[tokio::test]
async fn only_the_command_that_starts_a_program_says_how_it_ended() -> io::Result<()> {
    like_bash(&[
        "exec 2>&1; sleep 9 & k=$!; kill $k; wait $k 2>/dev/null; echo $?",
        "exec 2>&1; { sleep 9; } & k=$!; { kill $k && wait $k; } 2>/dev/null; echo $?",
        "exec 2>&1; f() { sleep 9 & kill $!; wait $! 2>/dev/null; }; f; echo $?; f || echo $?",
        "exec 2>&1; { \"$BASH\" -c 'kill $$'; } 2>/dev/null; echo $?",
        "{ sh -c 'kill $$'; } 2>&1 | grep -c Terminated",
    ])
    .await
}

/// With 61 of them open the shell stopped with an error. Bash takes a number above 63 then.
#[tokio::test]
async fn more_substitutions_than_numbers_below_64() -> io::Result<()> {
    like_bash(&[
        "f() { if [ $1 -lt 70 ]; then f $(($1+1)) <(echo $1); else echo deep; fi; }; f 0",
        "c=cat; for i in {1..70}; do c=\"$c <(echo $i)\"; done; eval \"$c 9< /dev/null\"",
    ])
    .await
}

/// `f() { [ -p /dev/stdin ] && cat; }; echo a | f` printed nothing, and `[ -e "$1" ]` was false for
/// `f <(echo a)`: the tests asked for the files of the process instead of those of the shell.
#[tokio::test]
async fn file_tests_see_the_files_of_the_shell() -> io::Result<()> {
    like_bash(&[
        "f() { [ -p /dev/stdin ] && cat; }; echo a | f; echo b | (test -p /dev/fd/0 && cat)",
        "f() { if [ ! -e $1 ]; then echo missing; return 1; fi; cat $1; }; f <(echo a); echo $?",
        "echo data > file; mkdir dir; exec 9>&1
         ops() {
           for o in e f d p c r w L O; do [ -$o $1 ] && printf $o; done
           [[ -e $1 && ! -p $1 ]]; echo $?
         }
         t() { for f in stdin stdout fd/0 fd/1 fd/5 fd/7; do ops /dev/$f >&9; done; }
         t < file; t > out; t < dir; t 5< file 7>> out; t <&-; echo | t; t < /dev/null 5< <(:)",
        ": > old; echo > new; touch -t 202001010000 old
         f() {
           [ /dev/fd/5 -nt no ]; echo $?; [ no -ot /dev/fd/5 ]; echo $?; [ /dev/fd/6 -nt no ]; echo $?
           [[ /dev/fd/5 -ot new ]]; echo $?; [ /dev/fd/5 -ef /dev/fd/7 ]; echo $?
           [ -e /dev/fd/+1 ]; echo $?; [ -e /dev/fd/x ]; echo $?; chmod 0 old; [ old -ef old ]; echo $?
         }
         f 5< old 7< new",
        ": > f; touch -a -t 203001010000 f; [ -N f ]; echo $?
         touch -m -t 203101010000 f; [[ -N f ]]; echo $?; [ -N no ]; echo $?",
        "echo a > f; \"$BASH\" -c '[ -f /dev/fd/5 ] && cat /dev/fd/5' 5< f",
        // The shell read this folder itself and showed its own files.
        "ln -s /dev/fd d; [ \"$(ls d/)\" = \"$(/bin/ls d/)\" ]; echo $?",
    ])
    .await
}

/// `f() { cat $1 <(echo in); }; f <(echo out)` printed only `in`, without an error: both had the
/// number 63. So it was with a script that got one from its caller.
#[tokio::test]
async fn a_substitution_leaves_the_others_alone() -> io::Result<()> {
    let mut codes = [
        "f() { cat $1 <(echo in); }; f <(echo out)",
        "f() { { cat $1 <(echo in); } 2>/dev/null; (cat $1 <(echo on)) | cat; }; f <(echo out) 2>&1",
        "g() { cat \"$@\"; }; f() { g \"$@\" <(echo c); }; f <(echo a) <(echo b)",
        "f() { [ $1 = 5 ] && cat $2 $3 $4 $5 <(echo z) || f $(($1+1)) \"${@:2}\" <(echo $1); }; f 1",
        "exec 63<<<file; cat <(echo a) /dev/fd/63; exec 62<<<two 61<&-; cat <(echo a) /dev/fd/63 /dev/fd/62",
        // A number that was closed is free.
        "exec 63<&-; cat <(echo a) 62<<<file; \"$BASH\" -c 'exec 63<&-; cat <(echo b) 62<<<file' 63<<<two",
        "echo 'cat $1 <(echo in)' > s; . ./s <(echo out)",
    ]
    .map(String::from)
    .to_vec();
    // The same for scripts, with and without the shortcuts for reads.
    for (script, args) in [
        ("cat $1 <(echo in)", "<(echo out)"),
        ("cat <(echo in) $2 <(echo on) $1", "<(echo a) <(echo b)"),
        (
            "cat $1 $2 <(echo in) $3 $4",
            "<(echo a) <(echo b) <(echo c) <(echo d)",
        ),
        (
            "cat $1 <(echo in) | head -5; sort -r $2 <(echo in)",
            "<(echo out) <(echo z)",
        ),
        ("diff $1 <(echo a) && echo same", "<(echo a)"),
        (
            "for i in {1..40}; do cat <(echo $i) <(echo $i); done | tail -1; cat $1",
            "<(echo out)",
        ),
        (
            "echo a | tee $1 >(cat > o) > /dev/null; until [ -s o ]; do sleep 0.01; done; cat o",
            ">(cat)",
        ),
        ("exec cat $1 <(echo in)", "<(echo out)"),
        ("f() { cat $1 $2 <(echo c); }; f $1 <(echo b)", "<(echo a)"),
        ("x=$(cat $1 <(echo in)); echo $x", "<(echo out)"),
        ("cat $1 <(echo in) & wait", "<(echo out)"),
    ] {
        codes.push(format!("\"$BASH\" -c '{script}' x {args}"));
        codes.push(format!(
            "o=; [ ${{BASH##*/}} = bash ] || o=--no-fuse; \"$BASH\" $o -c '{script}' x {args}"
        ));
    }
    like_bash(&codes.iter().map(String::as_str).collect::<Vec<_>>()).await
}

/// `exec 4<&3-` closed 4 and left 3 open, and `echo x 4>&1-` lost the output without an error.
#[tokio::test]
async fn a_written_dash_moves_a_file() -> io::Result<()> {
    like_bash(&[
        "printf 'a\nb\n' > f; exec 3< f; exec 4<&3-; read x <&4; echo $x; read y <&3; echo \"$? $y\"",
        "exec 3<<<x; cat <&3-; cat <&3; echo $?; exec 3<&3-; cat <&3; exec 0<&3-; cat; ls /dev/fd/3",
        "exec 3>&1; exec 1>&1-; echo hi; exec 1>&3-; echo ho; echo no >&3; echo $?",
        "exec 3>&1 4>&3- 5>&4-; echo x >&5; echo y >&4; echo $?; echo z >&3; echo $?",
        "exec 3>&1; sh -c 'echo in >&4; echo no >&3' 4>&3-; echo $?; (exec 4>&3-; echo s >&4; echo t >&3)
         echo still >&3",
        "x=3; exec 3>&1; exec 4>&$x-; echo hi >&4; echo no >&3; echo $?",
        "x=3-; exec 3>&1; exec 4>&$x; echo hi >&4; echo no >&3; echo $?",
        "x=-; exec 3>&1; exec 3>&$x; echo no >&3; echo $?",
        "exec 4>&9-; echo $?; echo a 4>&9-; echo $?",
        "cat <&-; echo $?; cat 0<&-; echo $?",
    ])
    .await?;
    // After a command that is no program both are as before. In Bash 5.3 only when the new number
    // was open, in 3.2 never.
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    for (code, expected) in [
        ("exec 5>&1; echo a >&5-; echo b >&5", "a\nb\n"),
        (
            "exec 5>&1; f() { echo f; echo g >&5; }; f >&5-; echo $?; echo b >&5",
            "f\n1\nb\n",
        ),
        (
            "exec 4>&1; echo a 5>&4- >&5; echo b >&4; echo c >&5; echo $?",
            "a\nb\n1\n",
        ),
        ("echo hi 4>&1- >&4; echo on", "hi\non\n"),
    ] {
        let here = TempDir::new()?;
        let out = finish(shell(&exe, here.path()).args(["-c", code]).spawn()?, 20).await?;
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{code}");
    }
    Ok(())
}

/// `CDPATH` did nothing, and `cd -P ..` and `pwd -P` failed in a folder that is gone or renamed.
#[tokio::test]
async fn cd_finds_folders_as_bash_does() -> io::Result<()> {
    let start = "top=$PWD; HOME=$PWD; exec 2>/dev/null; mkdir -p a/s/deep a/b b/t; echo A >a/f; ln -s ../b/t a/l
        say() { sed \"s#$top#@#\"; }
        to() { cd \"$@\" >$top/o; echo \"$? $(say <$top/o) ${PWD#$top} ${OLDPWD#$top}\"; }\n";
    let codes = [
        // The folders of `CDPATH` in their order, then this one. Only a name without a dot is looked for.
        "CDPATH=a; to s; to -; to b/nosuch; to ./s; to f; to s/deep; to ..; to ../..",
        "CDPATH=nosuch::$top/a:$top/b; to t; to ..; to b; to a; to s; to nosuch",
        "CDPATH=a/; to -P l; to -; CDPATH='~/a'; to s",
        "CDPATH=a; (to s); x=$(cd s); echo ${x#$top}; cd s | say; to .; CDPATH=b to t",
        // A name can be that of a variable.
        "CDPATH=a; shopt -s cdable_vars; b=b; v=b/t; to b; to $top; to v; to nov",
        "HOME=; to; unset HOME; to; OLDPWD=; to -; unset OLDPWD; to -",
        "PWD=x; to a; unset PWD; to ..",
        // Without links.
        "to -P a/l; to ..; to -PL ../a/l; to -LP .; to -P ../../a/l/..; to -; to -- -",
        "set -P; to a/l; to ..; to -L ../a/l; pwd | say; pwd -L | say; to $top; pushd a/l | say; to
            pushd a >o; popd | say",
        "cd a/l; set -P; to .; to -",
        // From a folder that is gone or has another name now.
        "cd a/s; rm -r ../s; to -P ..; cat f",
        "cd a/s; rm -r ../s; set -P; to ..; cat f",
        "cd a/s; rm -r ../s; cd -P .; echo $?; cd -Pe .; echo $?; pwd -P; echo $?; cd ..; cat f",
        "cd a; mv ../a ../z; pwd -P | say; to -P s; cat ../f",
        "cd a; mv ../a ../z; set -P; to ..; cat z/f",
    ];
    let codes = codes.map(|code| format!("{start}{code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// With the limit of 256 that macOS gives apps, `300>f` ended a program with a panic, and a builtin ran.
#[tokio::test]
async fn a_file_gets_no_number_above_the_limit() -> io::Result<()> {
    like_bash(&[
        "ulimit -Sn 64; /bin/echo a 70>f; echo $?; echo a 64>f; echo $?; { echo a; } 70>f; echo $?; exec 70>f; echo $?",
        "ulimit -Sn 64; cat 70</dev/null; echo $?; cat 70<<<x; echo $?; cat 70<<x\ny\nx\necho $?; exec 70>&1; echo $?",
        "ulimit -Sn 64; /bin/echo a 70>f & wait $!; echo $?; echo a | cat 70>f; echo $?; x=$(/bin/echo a 70>f); echo $? $x",
        "ulimit -Sn 64; /bin/echo a 63>f; echo $?; exec 63>f; echo x >&63; cat f; /bin/echo a 70>&-; echo $?; exec 70>&-; echo $?",
        "(ulimit -Sn 64; /bin/echo a 70>f; echo $?; echo a 70>f; echo $?); /bin/echo a 70>f; echo $?",
        // Bash starts these two. Here they fail, but not with a panic.
        "exec 70>f; ulimit -Sn 64; /bin/echo a > o; [ $? -lt 128 ]; echo $?; (exec /bin/echo a > o); [ $? -lt 128 ]; echo $?",
        "/bin/echo a 2000000000>f; [ $? -lt 128 ]; echo $?",
    ])
    .await
}

/// `echo hi >&3` did not know a file from the caller of the shell, and `3>&-` left it open for
/// programs, so that who read from it waited for them.
#[tokio::test]
async fn files_of_the_caller_are_like_others() -> io::Result<()> {
    let ours = [
        // Reading and writing.
        (
            "echo hi >&3; read -u 4 x; read y <&4; echo $x $y; cat <&4",
            "3>&1 4<f",
        ),
        (
            "exec 5>&3; echo a >&5; echo b >&3; echo c >/dev/fd/3; exec 6>&3-; echo d >&3; echo e >&6",
            "3>&1",
        ),
        (
            "echo no >&5; echo $?; cat <&5; echo $?; [ -t 3 ]; echo $?",
            "3>&1",
        ),
        (
            "(echo sub >&3); { echo grp >&3; }; f() { echo fn >&3; }; f; echo pipe | cat >&3
             x=$(echo in >&3); eval 'echo ev >&3'; echo job >&3 & wait; sh -c 'echo child >&3'",
            "3>&1",
        ),
        (
            "[ -p /dev/fd/3 ]; echo $?; [ -e /dev/fd/3 ] 3>&-; echo $?; exec 3>f; [ -f /dev/fd/3 ]; echo $?
             exec 3>&-; [ -e /dev/fd/3 ]; echo $?; [ -e /dev/fd/7 ]; echo $?",
            "3>&1 | cat",
        ),
        // Closing them, for one command and for good.
        (
            "sh -c 'echo a >&3' 3>&-; echo $?; sh -c 'echo b >&3'; exec sh -c 'echo c >&3; echo d' 3>&-",
            "3>&1",
        ),
        (
            "exec 3>&-; sh -c 'echo a >&3'; echo $?; echo b >&3; echo $?",
            "3>&1",
        ),
        (
            "{ sh -c 'echo a >&3'; echo b >&3; } 3>&-; echo $?; (exec 3>&-; sh -c 'echo c >&3'); echo d >&3",
            "3>&1",
        ),
        (
            "f() { sh -c 'echo a >&3'; }; f 3>&-; echo $?; { sh -c 'echo b >&3'; } 3>&- & wait $!; echo $?",
            "3>&1",
        ),
        (
            "exec 3>o; echo a >&3; sh -c 'echo b >&3'; exec 3>&-; echo c >&3; cat o",
            "3>&1",
        ),
        (
            "sh -c 'echo a >&3' 3>o; cat o; echo b >&3; exec 4>&3 3>&-; sh -c 'echo c >&4; echo d >&3'",
            "3>&1",
        ),
    ];
    let ours = ours.map(|(script, files)| {
        let script = script.replace('\'', "'\\''");
        format!("printf '1\\n2\\n3\\n' > f; \"$BASH\" -c '{script}' {files} 2>/dev/null; echo $?")
    });
    let mut codes: Vec<_> = ours.iter().map(String::as_str).collect();
    // The reader sees the end although a program goes on.
    codes.extend([
        "{ \"$BASH\" -c 'sleep 30 3>&- >/dev/null 2>&1 & echo $! >p; echo a >&3' 3>&1 >/dev/null; } | cat
         kill $(cat p); echo $?",
        // The worker has closed all captured files. Wait for it to see o before removing the folder.
        "{ \"$BASH\" -c '{ until [ -e o ]; do sleep .01; done; >seen; } 3>&- >/dev/null 2>&1 & echo a >&3' 3>&1 >/dev/null
         } | cat; >o; until [ -e seen ]; do sleep .01; done; echo end",
        "{ \"$BASH\" -c 'echo a >&3; exec 3>&-; until [ -e seen ]; do sleep .01; done' 3>&1 >/dev/null & } |
         { cat; >seen; echo end; }",
        "{ \"$BASH\" -c 'f() { exec 3>&-; }; f >o; until [ -e seen ]; do sleep .01; done' 3>&1 >/dev/null & } |
         { cat; >seen; echo end; }",
        "{ { f() { exec >&-; }; f 2>o; until [ -e seen ]; do sleep .01; done; } & } | { cat; >seen; echo end; }",
    ]);
    like_bash(&codes).await?;
    // None of the shell's own files can be reached.
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    let here = TempDir::new()?;
    let code = "trap : EXIT; cat <(echo a) >(cat) & wait; read -t .01 x < <(sleep .1)
         for i in {3..60}; do echo x >&$i; cat <&$i; echo x >/dev/fd/$i; cat </dev/fd/$i; done; echo $?";
    let out = finish(shell(&exe, here.path()).args(["-c", code]).spawn()?, 20).await?;
    assert_eq!(String::from_utf8_lossy(&out.stdout), "a\n1\n");
    Ok(())
}

/// The commands of a handler left their own `PIPESTATUS` behind.
#[tokio::test]
async fn a_handler_leaves_the_codes_of_a_pipeline() -> io::Result<()> {
    // As in Bash 5.3. Bash 3.2 runs no ERR handler behind a subshell, and leaves the codes of others.
    for (code, codes) in [
        ("trap : ERR; true | (exit 3)", "0 3"),
        (
            "trap 'false | true | true' ERR; { true | (exit 3); }",
            "0 3",
        ),
        ("trap 'x=$(exit 5)' ERR; (exit 4) | (exit 3)", "4 3"),
        ("trap : ERR; (exit 2) | false", "2 1"),
        ("trap ':|:' ERR; false", "1"),
        ("trap : ERR; set -o pipefail; (exit 3) | true", "3 0"),
        ("trap ':|:' DEBUG; true | (exit 3) | true", "0 3 0"),
        ("trap ':|:|:' USR1; true | (kill -USR1 $$; exit 3)", "0 3"),
    ] {
        let dir = TempDir::new()?;
        let code = format!("{code}; echo ${{PIPESTATUS[*]}}");
        let ours = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), dir.path())
            .args(["-c", &code])
            .spawn()?;
        let ours = finish(ours, 20).await?;
        assert_eq!(
            String::from_utf8_lossy(&ours.stdout),
            format!("{codes}\n"),
            "{code}"
        );
    }
    Ok(())
}

/// Compares with what Bash 5.3 writes, where 3.2 does something else.
async fn gives(cases: &[(&str, &str)]) -> io::Result<()> {
    for (code, out) in cases {
        let dir = TempDir::new()?;
        let ours = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), dir.path())
            .args(["-c", code])
            .spawn()?;
        let ours = finish(ours, 20).await?;
        assert_eq!(String::from_utf8_lossy(&ours.stdout), *out, "{code}");
    }
    Ok(())
}

/// After `echo x >"$1"` with `set -u` a script went on, with 1. After one with a program it ended.
#[tokio::test]
async fn a_file_without_a_name_ends_what_opens_it() -> io::Result<()> {
    like_bash(&[
        "set -u; trap 'echo \"X $?\"' EXIT; echo a >\"$1\"; echo no",
        "set -u; f() { echo a; }; f >\"$1\" || echo no; echo no",
        "set -u; x=1 >\"$1\"; echo no",
        "set -u; if exec 3>\"$1\"; then echo no; fi; echo no",
        "set -u; read x <<<\"$1\"; echo no",
        "echo a >\"$((1/0))\"; echo no",
        "echo 'set -u; : >\"$1\"; echo no' >s; . ./s; echo no",
        "set -u; f() { echo a; } >\"$1\"; trap 'echo \"X $?\"' EXIT; f; echo no",
    ])
    .await?;
    // Only the program or the part of a pipeline.
    like_bash(&[
        "set -u; /bin/echo a >\"$1\"; echo $?; no-such-program >\"$1\"; echo $?",
        "/bin/echo a >\"$((1/0))\"; echo $?",
        "set -u; /bin/echo a >\"$1\" | echo b >\"$1\" | cat; echo ${PIPESTATUS[*]}",
        "set -u; /bin/echo a >\"$1\" & wait $!; echo $?; (echo a) >\"$1\" & wait $!; echo $?",
        "set -u; trap 'echo E' ERR; /bin/echo a >\"$1\"; echo $?; set -e; /bin/echo a >\"$1\"; echo no",
    ])
    .await
}

/// The names of files behind `( )` were worked out in the shell around it, which ended with them.
#[tokio::test]
async fn a_subshell_opens_its_files_itself() -> io::Result<()> {
    like_bash(&[
        "set -u; (echo a) >\"$1\"; echo $?; f() (echo a) >\"$1\"; f; echo $?",
        "(echo a) >\"$((1/0))\"; echo $?; (trap 'echo no' EXIT) >no/such; echo $?",
        "i=0; (echo a) >o$((++i)); echo $i; cat o1; f() (echo b) >o$((++i)); f; echo $i; cat o1",
        "(echo $BASH_SUBSHELL) >o$BASH_SUBSHELL; cat o1; f() (echo $1) >$1$BASH_SUBSHELL; f x; cat x1",
        "for i in 1 2; do (break; echo no) >o$i; done; ls; set -e; (false; echo no) >o; echo no",
        // A handler waits until it has ended.
        "mkfifo p; trap 'echo H' USR1; (cat) <p & (kill -USR1 $$; echo x) >p; wait $!; echo end",
    ])
    .await
}

/// A handler for RETURN wrote to the terminal after a `return` in `f() { … } >file`.
#[tokio::test]
async fn a_return_keeps_the_files_of_the_function() -> io::Result<()> {
    like_bash(&[
        "set -T; trap 'echo R' RETURN; f() { [ $1 = a ] && return 3; echo b; } >x$1; f a; echo $?; f b; echo --; cat xa; echo --; cat xb",
        "set -T; trap 'echo R' RETURN; f() { return; } >x; f >y; echo --; cat x; echo --; cat y",
    ])
    .await
}

/// With `set -T` a DEBUG handler ran once too few for each function.
#[tokio::test]
async fn a_debug_handler_sees_a_function_begin() -> io::Result<()> {
    like_bash(&[
        "set -T; trap 'echo \"D $BASH_COMMAND $FUNCNAME $1\"' DEBUG; f() { echo a; }; f x; f() (echo b) >o; f y; cat o",
        "trap 'echo \"D $BASH_COMMAND\"' DEBUG; f() { echo a; }; f",
        "set -T; trap '((n++)); [ \"$n\" = 2 ] && exit 4' DEBUG; f() { echo no; }; f; echo no",
        "set -ET; trap 'echo D; false' DEBUG; trap 'echo E' ERR; f() { echo a; }; f",
    ])
    .await?;
    gives(&[
        ("set -T; trap 'echo \"D $LINENO\"' DEBUG\nf()\n{\n echo a\n}\nf", "D 6\nD 3\nD 4\na\n"),
        (
            "set -T; trap 'n=$((n+1)); [ $n = 2 ] && return 4; :' DEBUG; f() { echo no; }; f; echo $?",
            "4\n",
        ),
    ])
    .await
}

/// `shift 5` with fewer arguments gave 2.
#[tokio::test]
async fn shift_fails_with_1() -> io::Result<()> {
    like_bash(&[
        "shift; echo $?; set -- a b; shift 5; echo $? $*; shift 2; echo $? $#; shift 0; echo $?",
        "f() { shift 2; echo $? $*; shift; echo $? $#; }; f a; set -- a b c; shift 1; echo $? $*",
    ])
    .await
}

/// A file that `.` read kept what it had `set`, and a `shift` of its last argument showed those of the script.
#[tokio::test]
async fn set_in_a_file_with_arguments_reaches_the_script() -> io::Result<()> {
    let codes = [
        "shift; echo $#; shift; echo $? $#",
        "set -- x y",
        "set - x; shift",
        "set a -- b",
        "set -e a; set +e",
        "set -o pipefail; set +o pipefail; set -u; set +u",
        "eval \"set -- x y\"; return 3",
        "set -- x; echo \"set -- y z\" >t; . ./t; echo $*",
        "echo \"set -- y z\" >t; . ./t 2; echo $*; set -- w",
        "set -- x; echo : >t; . ./t 2; echo $*",
        "set -- x; echo : >t; . ./t; echo $*",
        "set -- x; f() { set -- q; }; f",
        "echo \"set -- y z\" >t; . ./t; f() { :; }; for i in 1 2; do f; done",
    ]
    .map(|file| format!("echo '{file}' >s; set -- a b; . ./s 1; echo $? $*; . ./s; echo $*"));
    like_bash(&codes.each_ref().map(String::as_str)).await?;
    like_bash(&[
            "echo 'set -- x' >s; f() { . ./s 1; echo $*; }; set -- a; f q; echo $*; (. ./s 1; echo $*); echo $*",
            "echo 'set -- x y; return 3' >s; set -- a; trap 'echo R $*' RETURN; . ./s 1; echo $? $*",
    ])
    .await?;
    // Bash 3.2 gives the script the `1`.
    gives(&[(
        "echo 'echo \"set -- y z\" >t; . ./t 2; echo $*' >s; set -- a b; . ./s 1; echo $*",
        "y z\na b\n",
    )])
    .await
}

/// `echo a >&0` failed, also where the input can be written to.
#[tokio::test]
async fn a_builtin_writes_to_the_input() -> io::Result<()> {
    like_bash(&[
        "\"$BASH\" -c 'echo a >&0; printf %s b >&0; { /bin/echo c; echo d >&3; } 3>&0 >&0; echo $?' <>o; cat o",
        "mkfifo p; \"$BASH\" -c 'echo a >&0; read x; echo got $x' <>p",
    ])
    .await?;
    // Bash 3.2 writes the lines later, where there is another file.
    gives(&[(
        "\"$BASH\" -c 'echo a >&0; echo $?' </dev/fd/0; \"$BASH\" -c 'echo a >&0; echo $?' <&-",
        "1\n1\n",
    )])
    .await
}

/// `[]` and `a[]b` stayed with `nullglob` and were no error with `failglob`.
#[tokio::test]
async fn brackets_are_a_pattern() -> io::Result<()> {
    like_bash(&[
        "shopt -s nullglob; echo [] a[]b [!]z [^] []] [; echo \"[\"a\"]\" [\"\"] \\[] [\\] '['] a[ b] ]a[",
        "shopt -s nullglob; >a; x=; y=a; echo [$x] [$y] [\"$x\"] [\"$y\"]; a=([] x[1]); echo ${#a[@]}; for i in [] b; do echo $i; done",
        ">'[]'; >'a[]b'; echo [] a[]b x[]; shopt -s nullglob; echo [] a[]b x[]; set -f; echo x[]",
        "echo x[] [] [!]; case [] in []) echo m;; esac; shopt -s failglob; echo x[]; echo no",
    ])
    .await
}

/// An ERR handler ran once for each pair of parentheses in `( ( false ) )`.
#[tokio::test]
async fn nested_subshells_fail_once() -> io::Result<()> {
    gives(&[
        (
            "set -E; trap 'echo E' ERR; ( ( ( false ) ) ); echo $?",
            "E\nE\n1\n",
        ),
        (
            "set -E; trap 'echo E' ERR; ( ( false ) ) & wait $!; echo $?",
            "E\nE\n1\n",
        ),
    ])
    .await?;
    like_bash(&[
        "( ( echo $BASH_SUBSHELL ) ); ( ( ( echo $BASH_SUBSHELL ) ) ) & wait; ( ( : ); echo $BASH_SUBSHELL )",
        "( ( trap 'echo X $BASH_SUBSHELL' EXIT; exit 3 ) ); echo $?; ( ( exit 4 ) >o ); echo $?; ( ! ( false ) ); echo $?",
    ])
    .await
}

/// A handler for ERR ran in `if cat <( … )` if the substitution had set it.
#[tokio::test]
async fn a_condition_holds_inside_of_a_process_substitution() -> io::Result<()> {
    gives(&[(
        "if cat <(trap 'echo E' ERR; trap 'false; echo X' EXIT; false; echo a); then echo y; fi; echo on",
        "a\nX\ny\non\n",
    )])
    .await
}

/// With a DEBUG handler `$!` was not the program of `a | program &`, which went on after `kill $!`.
#[tokio::test]
async fn a_program_is_its_job_with_a_debug_handler() -> io::Result<()> {
    let start = "sh -c 'echo $$ >n; mv n p; exec sleep 9' & p=$!; until [ -e p ]; do sleep .01; done; [ $(cat p) = $p ] && echo same; kill $(cat p); wait $p; echo $?";
    let codes = [
        format!("trap : DEBUG; {start}"),
        format!("trap : DEBUG; : | {start}"),
        format!("set -T; trap : DEBUG; : | {start}"),
        format!("set -T; trap : DEBUG; {{ {start}; }} | cat; echo end"),
    ];
    like_bash(&codes.each_ref().map(String::as_str)).await
}

/// `exec` with an option ended with 99 in a subshell, a pipe, a substitution and a job. Claude Code
/// starts `rg`, `grep` and `find` that way, so none of them gave an answer there.
#[tokio::test]
async fn exec_takes_its_options_in_subshells() -> io::Result<()> {
    const ZED: &str = "exec -a zed sh -c 'echo \"$0\" \"$@\"'";
    let forms = [
        "(Z)",
        "(Z); echo $?",
        "Z | cat; echo ${PIPESTATUS[*]}",
        "echo a | Z; echo ${PIPESTATUS[*]}",
        "echo a | Z | cat; echo ${PIPESTATUS[*]}",
        "(Z) | cat; echo a | (Z) | head -2; echo a | (Z); echo ${PIPESTATUS[*]}",
        "x=$(Z); echo $x; x=$(echo $(Z)); echo $x; x=`Z`; echo $x; x=$((Z) | tr a-z A-Z); echo $x",
        "Z & wait $!; echo $?; (Z) & wait $!; echo $?; { Z; echo no; } & wait $!; echo $?",
        "{ Z; echo no; } | cat; (Z; echo no); (Z && echo no); ((Z); echo after)",
        "f() { Z s \"$@\"; echo no; }; (f 1 2); f 3 | cat; x=$(f 4); echo $x; f 5 & wait",
        "f() { (Z s \"$@\"); }; f a b; f c | head -1; x=$(f d); echo $x; f e & wait",
        "(Z >out); cat out; (Z 2>/dev/null >&2); echo $?; (Z) >out; cat out; Z >out | cat; cat out",
        "(exec 3>&1; Z >&3) >/dev/null; (exec -a zed cat <&5 5<<<hey); (exec -a zed cat) <<<text",
        "(A=1 Z); (A=1 exec -a zed sh -c 'echo $0 $A'; echo no); echo \"[$A]\"",
        "cat <(Z); echo a | while read l; do Z; echo no; done; for i in 1 2; do (Z $i); done",
        "(cd /; umask 077; export B=2; exec -a zed sh -c 'pwd; umask; echo $0 $B')",
        "(eval 'exec -a zed /bin/echo ev'; echo no); (command Z; echo no); (builtin Z; echo no); command Z | cat; \\builtin Z | cat",
        "set -o posix; (Z; echo no); echo $?",
        "set -e; x=$(Z); echo $x; (exec -a zed sh -c 'exit 3'); echo no",
        "{ sleep 0.1; echo job; } & Z; echo no",
        "builtin Z; echo no",
        "command Z; echo no",
    ]
    .map(|code| code.replace('Z', ZED));
    like_bash(&forms.each_ref().map(String::as_str)).await?;
    like_bash(&[
        "(exec -c /usr/bin/env); echo $?; (A=1 exec -c /usr/bin/env) | wc -l; echo a | (exec -c /usr/bin/env) | head -2",
        "(exec -c /bin/sh -c 'echo \"[$HOME]\"')",
        "(exec -l sh -c 'echo $0'); exec -l sh -c 'echo $0' | cat; x=$(exec -l /bin/echo hi); echo $x",
        "(exec -l -a zed sh -c 'echo $0'); (exec -lazed sh -c 'echo $0'); (exec -cla zed sh -c 'echo $0')",
        "(exec -a x -a y sh -c 'echo $0'); (exec -a zed -- sh -c 'echo $0'); (exec -a '' sh -c 'echo \"[$0]\"')",
        "(exec -a -x sh -c 'echo $0'); (exec -a 'a b' sh -c 'echo \"$0\"'); o='-a zed'; (exec $o sh -c 'echo $0')",
        // Without a program nothing ends, and the files stay.
        "(exec -c; echo on $?); (exec -a x; echo on $?); (exec -l >out; echo in); cat out",
        "(exec -z sh; echo on $?); echo $?; (exec -a; echo on $?); echo $?",
        // It is a program, also if there is a builtin or a function of that name.
        "echo() { /bin/echo f; }; (exec echo hi); (exec -a x echo hi); (exec export A=1) 2>/dev/null; echo $?",
        "(exec /usr/bin/env) | grep -c ^_=; (exec -a x /usr/bin/env) | grep -c ^_=",
    ])
    .await
}

/// The status and the handlers after `exec` with options in a subshell.
#[tokio::test]
async fn exec_with_options_ends_as_the_program_does() -> io::Result<()> {
    like_bash(&[
        "for n in 0 1 2 3 99 126 127; do (exec -a x sh -c \"exit $n\"; echo no); echo $?; done",
        "for n in 0 2 127; do (exec sh -c \"exit $n\"; echo no); echo $?; done",
        "for n in 0 2 126 127; do (trap 'echo bye' EXIT; exec -a x sh -c \"exit $n\"); echo $?; done",
        "trap 'echo bye' EXIT; (exec -a x sh -c 'echo $0'); echo $?",
        "exec 2>/dev/null; (exec -a x nosuch; echo no); echo $?; (exec -a x /etc/hosts; echo no); echo $?",
        "exec 2>/dev/null; (exec -a x /etc; echo no); echo $?; x=$(exec -c nosuch; echo no); echo $? $x",
        "exec 2>/dev/null; exec -a x nosuch | cat; echo ${PIPESTATUS[*]}; (exec -a x nosuch) & wait $!; echo $?",
        "exec 2>/dev/null; (builtin exec nosuch; echo no); echo $?; (command exec nosuch; echo no); echo $?",
        "exec 2>/dev/null; shopt -s execfail; (exec -a x nosuch; echo on $?); (exec -l /etc/hosts; echo on $?); echo $?",
        "exec 2>/dev/null; shopt -s execfail; exec -a x nosuch; echo on $?; { :; } & exec -c /etc/hosts; echo on $?",
        "trap '' TERM; (exec -a x sh -c 'kill -TERM $$; echo alive'); echo $?",
        "(exec -a x sh -c 'kill -TERM $$') 2>/dev/null; echo $?; (exec -a x sh -c 'kill -PIPE $$') | cat; echo ${PIPESTATUS[*]}",
        "(exec -a x sh -c 'echo $$ >pid; exit 3') & wait $!; echo $?; [ $(cat pid) = $! ]; echo $?",
        "set -o pipefail; (exec -a x sh -c 'exit 3') | cat; echo $?; ! (exec -a x false); echo $?",
    ])
    .await?;

    // At the top level the message named the option.
    let tmp = TempDir::new()?;
    let exe = jbash(env!("CARGO_BIN_EXE_jbash"));
    for code in ["exec -a x nosuch", "exec -cl nosuch", "builtin exec nosuch"] {
        let child = shell(&exe, tmp.path()).args(["-c", code]).spawn()?;
        let out = finish(child, 5).await?;
        let text = String::from_utf8_lossy(&out.stderr);
        assert_eq!(text, "exec: nosuch: not found\n", "{code}");
        assert_eq!(out.status.code(), Some(127), "{code}");
    }
    Ok(())
}

/// A queue waited two hours for a word that was in its log: `grep` was a function with `exec -a`,
/// so the loop never saw it. A stage that can't start must not hold up the others either.
#[tokio::test]
async fn a_loop_sees_what_exec_with_a_name_finds() -> io::Result<()> {
    like_bash(&[
        "function grep { (exec -a ugrep /usr/bin/grep \"$@\"); }; (sleep 0.1; echo 'No receipt' >log) &
            touch log; until [ -f log ] && tail -1 log | grep -q 'No receipt'; do sleep 0.02; done; echo went on",
        "function rg { (if local +r -x V 2>/dev/null; then V=0; fi; exec -a rg /usr/bin/grep ${1+\"$@\"}); }
            seq 1 50000 | rg 9 | head -3; x=$(seq 1 50000 | rg 77 | wc -l); echo $x; rg nosuch </dev/null; echo $?",
        "f() { (exec -a x cat \"$@\"); }; seq 1 100000 | f | f | tail -1; yes | f | head -1; echo ${PIPESTATUS[*]}",
        "exec 2>/dev/null; yes | (exec -a x nosuch); echo ${PIPESTATUS[*]}; yes | (exec -a x nosuch) | cat; echo ${PIPESTATUS[*]}",
        "exec 2>/dev/null; mkfifo p; cat p & (exec -a x nosuch) >p; wait; (exec -a x nosuch) <p & echo >p; wait $!; echo $?",
        "exec 2>/dev/null; x=$(seq 1 100000 | (exec -a x nosuch) | cat); echo \"[$x]\"; (exec -a x nosuch) | cat; echo end",
    ])
    .await
}
