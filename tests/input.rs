//! What commands and `read` get to read.

#[path = "support/like.rs"]
mod like;
#[allow(dead_code, reason = "other tests need the rest")]
mod support;

use futures::{StreamExt as _, TryStreamExt as _, stream};
use like::like_bash;
use std::{fs::File, io, path::Path, process::Output};
use support::{TempDir, finish, jbash, shell};
use tokio::io::AsyncWriteExt as _;

/// Runs a script on standard input, from a file and from a pipe.
async fn from_input(exe: &Path, script: &str) -> io::Result<[Output; 2]> {
    let dir = TempDir::new()?;
    std::fs::write(dir.path().join("script"), script)?;
    let file = File::open(dir.path().join("script"))?;
    let file = finish(shell(exe, dir.path()).arg("-s").stdin(file).spawn()?, 20).await?;
    let mut child = shell(exe, dir.path()).arg("-s").spawn()?;
    // The shell may end before it has read all.
    let _ = child
        .stdin
        .take()
        .unwrap()
        .write_all(script.as_bytes())
        .await;
    Ok([file, finish(child, 20).await?])
}

#[tokio::test]
async fn a_text_may_be_longer_than_a_pipe() -> io::Result<()> {
    // Around the space every pipe has, the space of a new one, and the most it can have.
    let sizes = "for n in 1 511 512 513 4096 16383 16384 16385 65535 65536 65537 300000; do \
        x=$(printf '%0*d' $n 7); wc -c <<<\"$x\"; { read -r y; cat; } <<<\"$x\"; echo ${#y}; done";
    like_bash(&[
        sizes,
        "x=$(printf '%0*d' 200000 7); cat <<E | wc -c\n$x\nE\n",
        "x=$(printf '%0*d' 200000 7); exec 3<<<\"$x\"; echo open; wc -c <&3; exec 3<<<\"$x\"; exec 3>&-",
        "x=$(printf '%0*d' 200000 7); true <<<\"$x\"; head -c 3 <<<\"$x\"; echo $?",
        "x=$(printf '%0*d' 200000 7); wc -c <<<\"$x\" & wait; (cat <<<\"$x\") | wc -c",
        // Nothing stays behind, and nobody else may read it.
        "mkdir t; export TMPDIR=$PWD/t; x=$(printf '%0*d' 200000 7); wc -c <<<\"$x\"; ls -A t; \
            stat -f %p /dev/fd/0 <<<\"$x\"",
        "TMPDIR=/nope; export TMPDIR; x=$(printf '%0*d' 200000 7); wc -c <<<\"$x\"",
    ])
    .await
}

#[tokio::test]
async fn read_takes_a_line_as_bash_does() -> io::Result<()> {
    like_bash(&[
r#"printf 'a\033[1mb\n' | { read -r l; printf '%s' "$l" | od -An -c; }"#,
r#"printf 'a\003b\004c\nd\n' | { read -r l; echo $?; printf '%s' "$l" | od -An -c; read -r l; echo "$l"; }"#,
r#"read a b <<< 'x\ y z'; echo "[$a][$b]""#,
r#"read a b <<< 'x\\y z\'; echo "[$a][$b]""#,
r#"printf 'a\\\nb\nc\n' >f; read x <f; echo "[$x]"; { read x; read y; } <f; echo "[$x][$y]""#,
r#"printf 'a\\' >f; read x <f; echo $? "[$x]"; read -r x <f; echo $? "[$x]""#,
r#"printf '  a  b  \n' >f; read x <f; echo "[$x]"; read <f; echo "[$REPLY]"; IFS= read x <f; echo "[$x]"; read x y <f; echo "[$x][$y]"; read x y z <f; echo "[$x][$y][$z]""#,
r#"printf 'a\nb\nc\n' >f; { read x; cat; } <f; { read x; head -1; read y; echo "$x $y"; } <f"#,
r"printf 'a\nb\nc\n' | { read x; cat; }",
r#"printf 'a' >f; read x <f; echo $? $x; : >f; x=1; read x <f; echo $? "[$x]""#,
"read x </dev/null; echo $?",
"x=5; read x <&-; echo $? $x",
r#"read x </; echo $? "[$x]""#,
"declare -i n; read n <<< 2+3; echo $n",
r#"printf 'a\0b c\0' >f; while IFS= read -r -d '' x; do echo "[$x]"; done <f; while read -rd '' x; do echo "[$x]"; done <f"#,
r#"printf 'a,b,c' >f; while read -d , x; do echo "[$x]"; done <f; echo "[$x]""#,
"read -d xy x <<< 'abxcd'; echo $x",
"{ read -n 3 x; read y; } <<< abcdef; echo $x $y; { read -n 3 x; read y; } < <(echo abcdef); echo $x $y",
r#"read -n 5 x y <<< 'a b c d'; echo "[$x][$y]""#,
r#"exec 3<<< 'q w'; read -u 3 a b; echo $a $b; read -u3 a; echo $? "[$a]"; exec 3<&-; read -u 3 a 2>/dev/null; echo $?"#,
"read -p 'prompt> ' x <<< a; echo $x",
"read -s x <<< a; echo $x",
r"read -rsp 'p' x <<< 'a\b'; echo $x",
"read -- x <<< a; echo $x",
"read -r -- x y <<< 'a b c'; echo $x-$y",
"read 1a <<< x; echo $?",
"read a 1b <<< 'x y'; echo $? $a",
"read 'a[2]' <<< x; echo ${a[2]}",
"read -t 5 x <<< a; echo $? $x",
"f() { local x; read x <<< in; echo $x; }; x=out; f; echo $x",
"export x=1; read x <<< 7; env | grep ^x=",
"unset x; read x <<< 7; echo $x; set -a; read y <<< 8; env | grep ^y=",
r#"while read -r a b; do echo "$b $a"; done <<< $'1 2\n3 4 5\n\n6'"#,
r#"printf 'a\r\nb\r\n' >f; while read -r l; do printf '%s' "$l" | od -An -c; done <f"#,
r"printf 'x\n%0600d\ny\n%09000d\nz\n' 0 0 >f; while read -r l; do echo ${#l}; done <f; { read a; read a; read a; cat | wc -c; } <f",
r"printf 'a b\nc d\n' >f; while read -r x y; do while read -r z; do echo $x $z; done <f; done <f",
"exec <f; read x; echo $x; cat",
r"printf 'a\nb\nc\nd\n' >f; exec 4<f; read -u 4 x; (read -u 4 y; echo $y); read -u 4 z; echo $x $z; cat <&4",
r"printf 'a\nb\nc\nd\n' >f; exec 5<>f; read -u 5 x; echo XX >&5; read -u 5 y; echo $x $y; cat f",
r"printf 'a\nb\n' >f; { read x; x=$(cat); echo $x; } <f",
"set -e; read x </dev/null || echo no; read x </dev/null; echo not",
"trap 'echo e' EXIT; while read x; do break; done <<< a; echo $x",
r"printf 'é ü\n' >f; read a b <f; echo $a-$b",
r#"printf 'a\tb\tc\n' >f; IFS=$'\t' read a b <f; echo "$a|$b"; IFS=, read a b c <<< '1,,3'; echo "$a|$b|$c""#,
r#"read x y <<< 'one'; echo "$x|$y|"; y=old; read x y <<< ''; echo "$x|$y|""#,
"alias read=echo; read x <<< a; echo $x",
"read() { echo f; }; read x <<< a",
"x=1 read y <<< a; echo $y $x",
"read -z x <<< a; echo $?",
"read -t x y <<< a; echo $?",
"set -x; read a b <<< '1 2'; echo $a",
"read a a <<< '1 2'; echo $a",
"read _ x <<< '1 2'; echo $x",
r#"read IFS x <<< '1 2 3'; echo "$IFS|$x""#,
"read PATH <<< /bin; echo $PATH; type ls",
"read RANDOM <<< 1; echo $?",
r#"printf 'a\n' | read x; echo "[$x]""#,
"seq 5 | while read n; do [ $n = 3 ] && continue; echo $n; done",
"seq 5 | while read n; do cat >/dev/null; echo $n; done",
    ])
    .await
}

/// A folder kept `read -t` waiting, and nothing looked at `TMOUT`.
#[tokio::test]
async fn read_takes_its_time_from_tmout_and_no_folder() -> io::Result<()> {
    let dir = TempDir::new()?;
    // As in Bash 5.3. The older one takes no parts of seconds.
    let code = "mkfifo f; exec 3<>f; TMOUT=.02; read -u 3 x; echo $?; read -t 5 -u 3 x & \
        echo a >&3; wait $!; echo $?; TMOUT=0; echo b >&3; read -u 3 x; echo $? $x; \
        TMOUT=no; echo c >&3; read -u 3 x; echo $? $x; exec 2>/dev/null; \
        read -t .02 x < .; echo $?; read x < .; echo $?; TMOUT=.02; read x < .; echo $?";
    let mut bash = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), dir.path());
    let out = finish(bash.args(["-c", code]).spawn()?, 5).await?;
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(text, "142\n0\n0 b\n0 c\n1\n1\n1\n");
    Ok(())
}

/// `TMOUT=1e-3` was a thousandth of a second, and `read -t inf` waited for ever.
#[tokio::test]
async fn a_time_has_no_exponent_and_no_name() -> io::Result<()> {
    like_bash(&[
        "for t in 1e-3 1E-3 1e0 inf infinity nan; do \
            TMOUT=$t; read -r x < <(sleep 0.02; echo k); echo $t $? $x; done",
        "for t in 1e-3 1E3 1e0 inf infinity nan; do read -t $t x <<< a; echo $t $? $x; done",
        "for t in 0 1 +1; do TMOUT=$t; read x <<< a; echo $? $x; read -t 1 x <<< b; echo $? $x; done",
    ])
    .await
}

/// These always have more to read, and the time was looked at only while there was nothing.
#[tokio::test]
async fn read_stops_in_time_where_there_is_always_more() -> io::Result<()> {
    let dir = TempDir::new()?;
    for code in [
        "read -t 0.05 x < /dev/zero; echo $?",
        "while :; do printf x; done | { read -t 0.05 x; echo $?; }",
    ] {
        let mut jbash = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), dir.path());
        let out = finish(jbash.args(["-c", code]).spawn()?, 5).await?;
        // As Bash since 4.0. The one of macOS returns 1.
        assert_eq!(String::from_utf8_lossy(&out.stdout), "142\n", "{code}");
    }
    Ok(())
}

#[tokio::test]
async fn read_splits_a_line_as_bash_does() -> io::Result<()> {
    let lines = r"'' ' ' ' a' 'a ' ' a  b ' 'a b c d ' ':' '::' ':a' 'a:' 'a::' 'a:b:' 'a : b' 'a :: b' \
        'a: :b:' ' : ' ': :' 'a b:c:d' 'a b : ' 'a,b,,c,' 'a\ b c' 'a\' '\' '\:a:b' 'a:b\ ' 'a b\ ' '\a\b' 'a\\ b'";
    let mut codes = Vec::new();
    for ifs in ["", " ", ":", ": ", " \t\n", ", :"] {
        for raw in ["", "-r"] {
            codes.push(format!(
                "for l in {lines}; do export IFS='{ifs}'; for n in 'a' 'a b' 'a b c'; do IFS=' '; set -- $n; \
                    IFS='{ifs}'; a= b= c=; read {raw} \"$@\" <<<\"$l\"; echo \"$l=$?[$a][$b][$c]\"; done; \
                    read {raw} -a v <<<\"$l\"; echo \"${{#v[@]}}[${{v[0]}}][${{v[1]}}][${{v[2]}}]\"; done"
            ));
        }
    }
    like_bash(&codes.iter().map(String::as_str).collect::<Vec<_>>()).await
}

#[tokio::test]
async fn read_may_have_its_own_separators() -> io::Result<()> {
    like_bash(&[
        "set -a; read 'x[2]' y <<<'1 2'; env | grep ^y=",
        r#"n="a b"; IFS=: read $n <<<1:2; echo $a $b"#,
        r#"readonly IFS; IFS=: read a b <<<1:2; echo $? $a"#,
        r#"IFS= read -r a <<<"  x "; echo "[$a]""#,
        r#"v=:; IFS=$v read a b <<<1:2; echo $a $b"#,
        r#"v=:; IFS="$v," read a b c <<<1:2,3; echo $a $b $c"#,
        r#"IFS=$'\t' read a b <<<$'1\t2 3'; echo "$a|$b""#,
        r#"IFS=: IFS=, read a b <<<1:2,3; echo $a $b"#,
        r#"IFS=: read 1a <<<x; echo $? "[$IFS]""#,
        r#"IFS=: read -z <<<x; echo $? "[$IFS]""#,
        r#"IFS+=: read a b <<<"1:2 3"; echo $a $b"#,
        r#"x=1 read a <<<1; echo "$a$x""#,
        r#"IFS=: read a b </dev/null || echo no "[$IFS]""#,
        r#"set -e; IFS=: read a </dev/null; echo not"#,
        r#"while IFS=, read -r a b; do echo "$b-$a"; done <<<$'1,2\n3,4,5'; echo "[$IFS]""#,
        r#"set -x; IFS=: read a <<<1"#,
        r#"read() { echo "f[$IFS]"; }; IFS=: read a"#,
        r#"enable -n read; IFS=: read a <<<1; echo $?"#,
        r#"export IFS; IFS=: read a <<<1; env | grep -c ^IFS"#,
        r#"i=1; IFS=$((i+1)) read a b <<<1213; echo $a $b"#,
        // The two random home paths can disagree about whether x is a separator.
        r#"HOME=/tmp/ax; IFS=~ read a b <<<x; echo $a"#,
        r#"HOME=/tmp/ab; IFS=~ read a b <<<x; echo $a"#,
        r#"IFS=:a read x y <<<1a2; echo $x $y"#,
        r#"IFS=: read x y <nofile; echo $? "[$IFS]""#,
    ])
    .await
}

#[tokio::test]
async fn read_does_what_only_newer_versions_do() -> io::Result<()> {
    let dir = TempDir::new()?;
    // The output of Bash 5.3.
    for (code, wanted) in [
        (r"printf 'a\0b\n' | { read x; echo $x; }", "ab\n"),
        ("read -N 3 a b <<<'a b c'; echo \"[$a][$b]\"", "[a b][]\n"),
        ("read -N 9 a <<<ab; echo $? \"[$a]\"", "1 [ab\n]\n"),
        ("read -n 0 a <<<ab; echo $? \"[$a]\"", "0 []\n"),
        ("{ read -n 2 a; read b; } <<<é1é2; echo $a $b", "é1 é2\n"),
        ("sleep 1 | { read -t 0.05 a; echo $?; }", "142\n"),
        (
            "{ printf ab; sleep 1; } | { read -t 0.3 a; echo $? $a; }",
            "142 ab\n",
        ),
        (
            "read -t 0 </dev/null; echo $?; sleep 1 | { read -t 0; echo $?; }",
            "0\n1\n",
        ),
        ("read -t 0.5 a <<<x; echo $? $a", "0 x\n"),
        ("readonly r=1; read r <<<2; echo $? $r", "1 1\n"),
        ("declare -u u; read u <<<abc; echo $u", "ABC\n"),
        ("read 'a[$((1+1))]' b <<<'x y'; echo ${a[2]} $b", "x y\n"),
        // Nobody edits here.
        (
            "echo a b | { read -e x y; echo \"$? [$x][$y]\"; }; read -rei text -p no x <<<c; echo $x",
            "0 [a][b]\nc\n",
        ),
    ] {
        let mut ours = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), dir.path());
        let ours = finish(
            ours.env("LC_ALL", "en_US.UTF-8")
                .args(["-c", code])
                .spawn()?,
            20,
        );
        assert_eq!(
            String::from_utf8_lossy(&ours.await?.stdout),
            wanted,
            "{code}"
        );
    }
    Ok(())
}

/// `mapfile` read single bytes. It ended at a Ctrl-D that began a line, split lines at Ctrl-C and
/// took NUL bytes and names that are none.
#[tokio::test]
async fn mapfile_takes_lines_as_bash_does() -> io::Result<()> {
    let dir = TempDir::new()?;
    // The output of Bash 5.3.
    for (code, wanted) in [
        (
            r"mapfile a < <(printf 'a\n\nb'); declare -p a",
            "declare -a a=([0]=$'a\\n' [1]=$'\\n' [2]=\"b\")\n",
        ),
        (
            r"printf 'a\3b\n\4\nc\0d\ne' >f; mapfile -t a <f; echo ${#a[@]} ${a[0]} ${#a[1]} ${a[2]} ${a[3]}",
            "4 a\u{3}b 1 c e\n",
        ),
        (
            r#"printf 'a\377b\n' >g; mapfile -t a <g; read -r b <g; [ "$a" = "$b" ]; echo $?"#,
            "0\n",
        ),
        (
            r"printf '%s\n' {1..9} >h; { mapfile -t -s 1 -n 2 a; echo ${a[*]}; mapfile -tn1; echo $MAPFILE; cat; } <h | xargs",
            "2 3 4 5 6 7 8 9\n",
        ),
        (
            r"printf '%s\n' {1..9} | { mapfile -t -s1 -n 2 a; echo ${a[*]}; head -n 1; } | xargs",
            "2 3 4\n",
        ),
        (
            r"a=(1 2 3 4); mapfile -t -O 1 a <<<x; echo ${a[*]}; mapfile -t a <<<y; echo ${a[*]}; b=5; mapfile -tO2 b <<<z; declare -p b",
            "1 x 3 4\ny\ndeclare -a b=([0]=\"5\" [2]=\"z\")\n",
        ),
        (
            r#"mapfile -td '' a < <(printf 'a b\0c'); echo ${#a[@]} "$a"; mapfile -d :x a <<<a:b; echo ${a[*]}; readarray -t a b </dev/null; echo ${#a[@]}"#,
            "2 a b\na: b\n0\n",
        ),
        (
            "exec 3<<<x; mapfile -tu3 a; echo $a; f() { local a; mapfile -t a <<<in; }; f; echo $a",
            "x\nx\n",
        ),
        (
            "for x in 1a '-s -1 a' '-n x a' '-u 9 a'; do mapfile $x <<<y || echo no $x; done 2>/dev/null",
            "no 1a\nno -s -1 a\nno -n x a\nno -u 9 a\n",
        ),
        (
            "declare -A k; readonly r=1; for x in k r; do mapfile $x <<<y || echo $x; done 2>/dev/null",
            "k\nr\n",
        ),
    ] {
        let mut ours = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), dir.path());
        let ours = finish(ours.args(["-c", code]).spawn()?, 20).await?;
        assert_eq!(String::from_utf8_lossy(&ours.stdout), wanted, "{code}");
    }
    Ok(())
}

/// A signal ends the wait for input that never comes.
#[tokio::test]
async fn a_signal_ends_mapfile() -> io::Result<()> {
    let dir = TempDir::new()?;
    let code = "trap 'echo bye' EXIT; mkfifo p; (sleep 0.05; kill $$) & mapfile a <>p; echo no";
    let mut ours = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), dir.path());
    let ours = finish(ours.args(["-c", code]).spawn()?, 5).await?;
    assert_eq!(String::from_utf8_lossy(&ours.stdout), "bye\n");
    Ok(())
}

#[tokio::test]
async fn read_leaves_the_rest_to_others() -> io::Result<()> {
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    for code in [
        "read x; cat; echo $x",
        "read x; head -n 1; read y; echo $x $y",
        "(read x; echo $x); (read x; echo $x); cat",
        "x=$(read y; echo $y); read z; echo $x $z; cat",
        "read -n 1 x; read y; echo $x $y; cat",
        "exec 3<&0; read -u 3 x; cat; echo $x",
        "while read x; do echo $x; cat; done",
        "read x & wait; cat",
        "for i in 1 2; do read x; echo $x; done; exec cat",
    ] {
        let mut results = Vec::new();
        for exe in [&own, Path::new("/bin/bash")] {
            let dir = TempDir::new()?;
            let text = "one\ntwo three\n\nfour\n".repeat(400);
            std::fs::write(dir.path().join("in"), &text)?;
            let file = File::open(dir.path().join("in"))?;
            let mut cmd = shell(exe, dir.path());
            let file = finish(cmd.args(["-c", code]).stdin(file).spawn()?, 20).await?;
            let mut child = shell(exe, dir.path()).args(["-c", code]).spawn()?;
            let _ = child.stdin.take().unwrap().write_all(text.as_bytes()).await;
            let pipe = finish(child, 20).await?;
            results.push(
                [file, pipe].map(|r| (String::from_utf8_lossy(&r.stdout).into_owned(), r.status)),
            );
        }
        assert!(results[0] == results[1], "{code}");
    }
    Ok(())
}

#[tokio::test]
async fn a_script_on_standard_input_shares_it() -> io::Result<()> {
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    let scripts: &[&str] = &[
        // The tag of a here-document, without its quotes.
        "cat <<$'E'\n$E one\n$E\necho DATA\nE\nread z; echo \"z=$z\"\nL1\n",
        "cat <<$\"E\"\n$E one\n$E\necho DATA\nE\nread z; echo \"z=$z\"\nL1\n",
        "cat <<a$'E'\n$E one\n$E\necho DATA\naE\nread z; echo \"z=$z\"\nL1\n",
        "cat <<$'a b'\n$E one\n$E\necho DATA\na b\nread z; echo \"z=$z\"\nL1\n",
        "cat <<$'E\\tF'\n$E one\n$E\necho DATA\nE\tF\nread z; echo \"z=$z\"\nL1\n",
        "cat <<$'it\\'s'\n$E one\n$E\necho DATA\nit's\nread z; echo \"z=$z\"\nL1\n",
        "cat <<$$'E'\none\n$$E\necho $((1+1))\nread z; echo \"z=$z\"\nL1\n",
        "cat <<\\$\"E x\"\n$E one\n$E\necho DATA\n$E x\nread z; echo \"z=$z\"\nL1\n",
        "cat <<$'\\x45\\1051'\n$E one\n$E\necho DATA\nEE1\nread z; echo \"z=$z\"\nL1\n",
        // Commands that end late, then one that reads a line which is not a command.
        "true && \\\necho hi\nread z; echo \"z=$z\"\nL1\necho next\n",
        "true || \\\necho hi\nread z; echo \"z=$z\"\nL1\necho next\n",
        "echo hi | \\\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa | \\\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa && \\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa &&\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "cat <<E |\nbody body body body body\nE\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "cat <<E &&\nbody body body body body\nE\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "cat <<E | \\\nbody body body body body\nE\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "! \\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "echo aaaaaaaaaaaaaaaaaaaa &&\n\\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "if true; then echo aaaaaaaaaaaaa; fi &&\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "{ echo aaaaaaaaaaaaaaa; } |\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "cat <<E && cat <<F &&\nxxxxxxxxxxxxxxxxxxx\nE\nyyyyyyyyyyyy\nF\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "function fffffffffffffffffffffff\n\n{ :; }\nread z; echo \"z=$z\"\nL1\necho next\n",
        "echo 'aaaaaaaaaaaaaaa' && # c\\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "time \\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "echo aaaaaaaaaaaaaaaaaaaaa |\n#c\n#d\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "echo aaaaaaaaaaaaaaaaaaaaa &&\\\n\\\n\\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "echo aaaaaaaaaaaaaaaaaaaaaa | tr a b |\r\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "f() {\n echo aaaaaaaaaaaaaaaaaaaaaaaa; }\nf\nread z; echo \"z=$z\"\nL1\necho next\n",
        "{ if true; then echo aaaaaaaaaaaaaaaaaa; fi\n}\nread z; echo \"z=$z\"\nL1\necho next\n",
        "{ echo aaaaaaaaaaaaaaaaaaaa; } && \\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "(echo aaaaaaaaaaaaaaaaaaa) && \\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "case a in a) echo aaaaaaaaaaaaaaaaa;; esac && \\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "cat <<E | cat\nxxxxxxxxxxxxxxxxxxxxxxxxxxxx\nE\nread z; echo \"z=$z\"\nL1\necho next\n",
        "{ echo aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n} &&\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "f() {\necho aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n} &&\\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "if echo aaaaaaaaaaaaaaaaaaaaaaaaa\nthen echo }\nfi ||\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "{\necho aaaaaaaaaaaaaaaaaaaaaa {\n}\n\nread z; echo \"z=$z\"\nL1\necho next\n",
        "for i in 1 2 # }\ndo echo aaaaaaaaaaaaaaaaaaaaaa\ndone |\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "case x in\n(x) echo aaaaaaaaaaaaaaaaaaaaaaaaaaa\nesac |\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "{\ncat <<E\naaaaaaaaaaaaaaaaaaaaaaaaaaaa\nE\n} | \\\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "{\necho aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \\\n}\n}\nread z; echo \"z=$z\"\nL1\necho next\n",
        "echo 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n' |\ncat\nread z; echo \"z=$z\"\nL1\necho next\n",
        "cat <<EOF\naaaaaaaaaaaaaaaaaaaaaaaa\nEO\\\nF\nread z; echo \"z=$z\"\nL1\necho next\n",
        "{ \\\necho aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n}&& \\\ntrue\nread z; echo \"z=$z\"\nL1\necho next\n",
        "cat\necho a\necho b\n",
        "echo 1; read x\nhallo\necho \"<$x>\"\n",
        "while read l; do echo \"[$l]\"; done\n1\n2\n",
        "cat <<E\nx\nE\necho y\n",
        "cat <<'E O'\nx\nE O\necho y\n",
        "cat <<\\E\n$x\nE\necho y\n",
        "cat <<-E\n\tx\n\tE\necho y\n",
        "cat <<A; cat <<B\n1\nB\nA\n2\nA\nB\necho y\n",
        "cat <<''\na\n\necho y\n",
        "cat <<E\na\\\nE\nE\necho y\n",
        "cat <<E\nE\\\nx\nE\necho y\n",
        "if true\nthen\n echo a\nfi\necho b\n",
        "f() {\n echo file\n}\nf\n",
        "f()\n{\n echo x\n}\nf\n",
        "for i in 1 2\ndo\n echo $i\ndone\necho e\n",
        "case a in\n a) echo 1;;\nesac\necho e\n",
        "(\necho a\n)\necho e\n",
        "[[ a == a &&\n b == b ]]\necho $?\n",
        "echo a |\ncat\necho e\n",
        "echo a |\n# note\n\ncat\necho e\n",
        "true &&\n echo a ||\n echo b\necho e\n",
        "echo a | # note\ncat\necho e\n",
        "true && # x\necho r\necho e\n",
        "echo 'a\nb'\necho e\n",
        "echo \"a\n'b\n\"\necho e\n",
        "echo `echo a\necho b`\necho e\n",
        "echo $(echo a\necho b)\necho e\n",
        "echo ${x:-a\nb}\necho e\n",
        "echo $((1+\n2))\necho e\n",
        "echo $'a\\'\nb'\necho e\n",
        "((1+\n1))\necho $?\n",
        "a=(1\n2\n3)\necho ${#a[@]}\n",
        "echo a\\\nb\necho e\n",
        "echo a \\\n b \\\n c\necho e\n",
        "echo a; fi\necho e\n",
        "echo a\n)\necho e\n",
        "if true\nthen echo a\n",
        "echo 'a\n",
        "echo a",
        "",
        "\n\n# c\n\necho a\n",
        "exit 3\necho no\n",
        "echo a; exit\necho no\n",
        "set -e\nfalse\necho no\n",
        "trap 'echo e' EXIT\necho a\n",
        "false\n",
        "(exit 4)\n",
        "nope_x\n",
        "return 3\necho a\n",
        "cat &\nwait\necho e\n",
        "sleep 0.1 &\nwait\necho e\n",
        "x=1\necho $x\nbash -c 'cat'\necho z\n",
        "(cat)\nq\n",
        "cat | cat\nq\n",
        "{ read a; read b; }\n1\n2\necho $a$b\n",
        "read a <<< x\necho $a\n",
        "read -n 2 a\nabc\necho $a\n",
        "python3 -c 'import sys; print(sys.stdin.read())'\nrest\n",
        "alias q='echo Q'\nshopt -s expand_aliases\nq\n",
        "alias q='echo Q'\nshopt -s expand_aliases\nalias q='echo Q'\nq\n",
        "shopt -s extglob\necho !(a\n)\n",
        "function f {\n echo done\n}\nf\necho e\n",
        "until false\ndo\nbreak\ndone\necho e\n",
        "{\necho a\n} >o\ncat o\n",
        "{\necho a\n} |\ncat\necho e\n",
        "f() (\necho a\n)\nf\n",
        "echo é\necho ü\n",
        "echo a\r\necho b\n",
        "exec 3<&0\ncat <&3\nq\n",
        "sed -n 1p\nq\nr\n",
        "seq 3 | while read x; do echo $x; done\necho e\n",
        "ssh() { cat >/dev/null; }\nssh\necho no\n",
        "ssh() { cat >/dev/null; }\nssh </dev/null\necho yes\n",
        "echo a;\\\necho b\n",
        "# x \\\necho a\n",
        "echo a # b \\\necho c\n",
        "a=1 \\\n\necho $a\n",
        "echo <\\\n",
        "coproc cat\necho e\n",
        "{ echo a\n}; echo b\necho e\n",
        "f() { echo x; }\nf\n",
        "f() {\nif true; then\necho a\nfi\n} && f\necho e\n",
        "f () {\necho a\n} >o; f; cat o\necho e\n",
        "case x in x) {\necho a; }\n;; esac\necho e\n",
        "if {\ntrue; }\nthen echo a\nfi\necho e\n",
        "{\necho a\n} |\ncat\nread x\nv\necho $x\n",
        "f() {\necho '}'\nread x\n}\nf\nv\necho $x\n",
        "{ {\necho a\n} }\necho e\n",
        "f() { g() {\necho a\n}\n}\nf; g\necho e\n",
    ];
    let checks = scripts.iter().map(|script| {
        let own = &own;
        async move {
            let ours = from_input(own, script).await?;
            let bash = from_input(Path::new("/bin/bash"), script).await?;
            for (ours, bash) in ours.iter().zip(&bash) {
                assert_eq!(
                    (String::from_utf8_lossy(&ours.stdout), ours.status),
                    (String::from_utf8_lossy(&bash.stdout), bash.status),
                    "{script}"
                );
            }
            io::Result::Ok(())
        }
    });
    let mut checks = stream::iter(checks).buffer_unordered(8);
    while checks.try_next().await?.is_some() {}
    Ok(())
}

#[tokio::test]
async fn a_script_on_standard_input_may_have_long_commands() -> io::Result<()> {
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    // To parse all again after each line took minutes.
    let text = "a line of (text) 'for' {all}\n".repeat(12_000);
    let steps = "if true; then\n  x=$(echo a)\nfi\n".repeat(2000);
    for (script, end) in [
        (format!("wc -l <<'E'\n{text}E\necho end\n"), "12000\nend\n"),
        (
            format!("f() {{\n{steps}echo $x\n}}\nf\necho end\n"),
            "a\nend\n",
        ),
    ] {
        for result in from_input(&own, &script).await? {
            let output = String::from_utf8_lossy(&result.stdout);
            assert_eq!(output.trim_start(), end);
        }
    }
    Ok(())
}

/// Nothing ran when a line further down was wrong, not even the `exit` before the attachment of
/// a script. As in Bash the lines before it run.
#[tokio::test]
async fn lines_before_a_syntax_error_run() -> io::Result<()> {
    let checks = [
        ("echo a\nfi\necho b", "a\n", 2),
        ("echo a\necho b; fi\necho c", "a\n", 2),
        ("echo a\nexit 3\n)))) garbage \"", "a\n", 3),
        ("echo a\nexit 0\n\x01\x02 ' \" (", "a\n", 0),
        ("x=1\nif true; then\necho $x\nfi\necho b\nfor", "1\nb\n", 2),
        ("echo a; fi", "", 2),
        ("cat <<E\nhi $((1+1))\nE\nfi", "hi 2\n", 2),
        ("f() {\necho in\n}\nf\nf() {", "in\n", 2),
        ("set -e\nfalse\nfi", "", 1),
        ("trap 'echo bye' EXIT\necho a\nfi", "a\nbye\n", 2),
        ("echo a &&\nfi", "", 2),
        (
            "while read l; do echo $l; done <<E\n1\n2\nE\ndone",
            "1\n2\n",
            2,
        ),
        ("echo a\necho \"open", "a\n", 2),
        (
            "shopt -s extglob\n[[ ab == a@(b|c) ]] && echo m\nfi",
            "m\n",
            2,
        ),
    ];
    let program = jbash(env!("CARGO_BIN_EXE_jbash"));
    for (script, text, status) in checks {
        let home = TempDir::new()?;
        let file = home.path().join("s");
        std::fs::write(&file, script)?;
        let sourced = format!("{text}{}", if status == 2 { "=2\n" } else { "" });
        for (args, text) in [
            (vec!["-c", script], text),
            (vec!["s"], text),
            (vec!["-c", ". ./s; echo =$?"], &sourced),
        ] {
            // With a handler the sourced file's comes last.
            if script.contains("trap") && args.len() == 2 && args[1].starts_with('.') {
                continue;
            }
            let mut command = shell(&program, home.path());
            let output = finish(command.args(&args).spawn()?, 20).await?;
            let status = if text.ends_with("=2\n") { 0 } else { status };
            let result = (
                String::from_utf8_lossy(&output.stdout),
                output.status.code(),
            );
            assert_eq!(result, (text.into(), Some(status)), "{args:?} {script}");
        }
    }
    Ok(())
}

/// After the tag of a here document the number of the next word touched the `>` behind it:
/// `head -n 5 > file` wrote file 5, and the output was lost.
#[tokio::test]
async fn a_number_after_a_tag_is_a_word() -> io::Result<()> {
    like_bash(&[
        "echo 5 > o; cat o",
        "cat <<E | echo 5 > o\nx\nE\ncat o",
        "cat <<E | head -n 1 > o\nx\ny\nE\ncat o",
        "cat <<E | head -n 1 | cat > o\nx\ny\nE\ncat o",
        "cat <<E; echo 5 > o\nx\nE\ncat o",
        "cat <<E && echo 7 >> o\nx\nE\ncat o",
        "cat <<E | head -n 1 < /dev/null\nx\nE\n",
        "cat <<'E' | head -n 1 >o\nx\nE\ncat o",
        "cat <<E | sleep 0 2>/dev/null\nx\nE\n",
        "cat <<E | echo a5 > o\nx\nE\ncat o",
        "cat <<E | echo 5 6 > o\nx\nE\ncat o",
        "cat <<E | echo '5' > o\nx\nE\ncat o",
        "x=$(cat <<E | head -n 1 > o\nx\nE\n); cat o",
        "cat <<E 2>&1 | echo 2 >&1\nx\nE\n",
        "cat <<< x | head -n 1 > o; cat o",
        "cat <<A <<B | echo 3 > o\nA\nb\nB\ncat o",
        "cat <<E | echo 5 \\\n > o\nx\nE\ncat o",
        "cat <<-E | (echo 1 > o)\n\tx\n\tE\ncat o",
        "if true; then cat <<E | echo 9 > o\nx\nE\nfi; cat o",
        "cat <<E 2>/dev/null 3>&1 | tr x 5 1>o\nx\nE\ncat o",
        "cat <<E \t 7 2> o\nx\nE\ncat o",
        "cat <<A - <<B 5>o\na\nA\nb\nB\ncat o",
        "echo 5 <<E 6 > o\nx\nE\ncat o",
        "{ cat <<E; echo 1 2 > o; } 2> p\nx\nE\ncat o p",
        "cat <<E 2>o\nx\nE\ncat o",
        "cat << E 2>o | head -n 1 >p\nx\nE\ncat o p",
        "cat <<E | head -n 1>o\nx\ny\nE\necho $?; cat o",
        "cat <<E | head -n 1 >o\nx\ny\nE\ncat o",
        "cat <<E | tail -n 2 | head -n 1 >o\nx\ny\nz\nE\ncat o",
        "cat <<E | echo 5 2>o\nx\nE\ncat o",
        "echo q >i; cat <<E | cat 5 5<i\nx\nE\necho $?",
        "echo q >i; cat <<E | cat - 5<i <&5\nx\nE\n",
        "cat <<E 5>o 6>p >&5\nx\nE\ncat o",
        "cat <<E| head -n 1 >>o\nx\nE\ncat <<E | head -n 1 >>o\ny\nE\ncat o",
    ])
    .await
}
