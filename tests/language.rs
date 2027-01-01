//! What the language of Bash has and JBash did not. Where the two Bash versions differ, the
//! expected text is that of Bash 5.3.

#[path = "support/like.rs"]
mod like;
#[allow(dead_code, reason = "other tests need the rest")]
mod support;

use like::like_bash;
use std::io;
use support::{TempDir, finish, jbash, shell};

/// Checks what scripts print, each with its exit status behind it.
async fn gives(cases: &[(&str, &str)]) -> io::Result<()> {
    let checks = cases.iter().map(|(code, expected)| async move {
        let dir = TempDir::new()?;
        let ours = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), dir.path())
            .args(["-c", code, "s", "a", "b"])
            .spawn()?;
        let ours = finish(ours, 20).await?;
        let text = String::from_utf8_lossy(&ours.stdout);
        let status = ours.status.code().unwrap_or(-1);
        assert_eq!(format!("{text}|{status}"), *expected, "{code}");
        io::Result::Ok(())
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}

/// `select` was a syntax error.
#[tokio::test]
async fn select_asks_until_it_has_an_answer() -> io::Result<()> {
    like_bash(&[
        "select x in a b c; do echo \"$x:$REPLY\"; break; done 2>&1 <<< 2; echo $?",
        "select x in a b c; do echo \"$x:$REPLY\"; done 2>&1 <<< $'1\\n\\n9\\n x \\n3'; echo $?",
        "PS3='$x> '; select x in a; do break; done 2>&1 <<< 1; echo $x",
        "select x in $(seq 1 30); do break; done 2>&1 <<< 30; echo $x",
        "COLUMNS=20; select x in aaaa b c d e f g h i j k l m; do break; done 2>&1 <<< 2",
        "set -- 'a b' c; select x; do echo \"$x\"; break; done 2>/dev/null <<< 1; f() { select y; do return 7; done; }; f q <<< 1 2>/dev/null; echo $?; type f",
        "for i in 1 2; do select x in a b; do continue 2; done; done 2>/dev/null <<< $'1\\n2'; echo $i $x",
        "select x in a b; do case $x in a) continue;; b) exit 4;; esac; done 2>/dev/null <<< $'1\\n2'",
        "readonly x; select x in a; do echo no; done 2>/dev/null <<< 1; echo $?; select 1x in a; do :; done 2>/dev/null; echo $?",
        "echo select; select=1; for select in $select 2; do echo $select; done; for x in; do echo no; done; echo $?",
        "{ select x in a b; do echo $x; done <<< 2; } 2>/dev/null & wait; echo 1 | select x in a b; do echo $x; done 2>/dev/null",
    ])
    .await
}

/// `SECONDS=5` and `RANDOM=1` changed nothing.
#[tokio::test]
async fn seconds_and_random_take_a_value() -> io::Result<()> {
    gives(&[
        ("SECONDS=5; echo $((SECONDS / 2)); SECONDS=-100; echo $((SECONDS < -90)); unset SECONDS; SECONDS=x; echo $SECONDS", "2\n1\nx\n|0"),
        ("RANDOM=1; echo $RANDOM $RANDOM $RANDOM; RANDOM=42; a=$RANDOM; RANDOM=42; [ $a = $RANDOM ] && echo same", "16807 10791 19566\nsame\n|0"),
        ("RANDOM=7; a=$RANDOM; f() { echo $RANDOM; }; RANDOM=7; f; echo $a; unset RANDOM; RANDOM=3; echo $RANDOM", "19344\n19344\n3\n|0"),
    ])
    .await
}

/// `printf '%(%Y)T'` was an error.
#[tokio::test]
async fn printf_prints_times() -> io::Result<()> {
    gives(&[
        ("TZ=UTC printf '%(%Y-%m-%d %H:%M:%S)T|' 0 1 86400", "1970-01-01 00:00:00|1970-01-01 00:00:01|1970-01-02 00:00:00||0"),
        ("TZ=UTC printf '[%12(%F)T] [%-12(%F)T] [%.4(%F)T]' 0 0 0", "[  1970-01-01] [1970-01-01  ] [1970]|0"),
        ("export TZ=Asia/Tokyo; printf '%(%Z %z %H)T\n' 1700000000; TZ=America/New_York printf '%(%Z %z %H)T\n' 1700000000 1690000000", "JST +0900 07\nEST -0500 17\nEDT -0400 00\n|0"),
        ("for t in -1 -2 ''; do [ $(printf '%(%s)T' $t) -gt 1700000000 ]; echo $?; done", "0\n0\n0\n|0"),
        ("LC_ALL=C TZ=UTC printf '%(%A %B %p)T %s\n' 0 x; printf -v x '%(%s)T' 5; echo $x; printf '%(%Y)d' 0; echo \"|$?\"", "Thursday January AM x\n5\n%(|1\n|0"),
    ])
    .await
}

/// `shift 1 2` went on, and `return x` went on inside of the function.
#[tokio::test]
async fn wrong_numbers_end_what_they_end_in_bash() -> io::Result<()> {
    like_bash(&[
        "shift 1 2; echo no",
        "f() { shift 1 2; echo no; }; f a b; echo no",
        "(shift 1 2; echo no); echo $?; trap 'echo X $?' EXIT; shift 1 2 || echo no",
        "f() { return 1 2; echo no; }; f; echo no",
        "exit 1 2; echo no",
        "shift 5; echo $?; shift -1; echo $?; shift -- 1; echo $1; shift ' 1 '; echo $#; shift -- 7; echo $?",
        "f() { return 300; }; f; echo $?; f() { return -1; }; f; echo $?; (exit -1); echo $?; exit ' 4 '",
    ])
    .await?;
    // Bash 3.2 ends the script.
    gives(&[
        (
            "shift x; echo $? $1; (exit x; echo $?); f() { return x; echo no; }; f; echo $?",
            "2 a\n2\n2\n|0",
        ),
        ("set -e; shift x; echo no", "|2"),
    ])
    .await
}

/// With `set -u` the job `echo "$1" &` ended with 1.
#[tokio::test]
async fn an_unset_variable_ends_a_job_with_127() -> io::Result<()> {
    like_bash(&[
        "set -u; echo \"$1$3\" & wait $!; echo $?; cat \"$3\" & wait $!; echo $?; x=$3 & wait $!; echo $?",
        "set -u; f() { echo $3; }; f & wait $!; echo $?; true | echo $3 & wait $!; echo $?; echo >$3 & wait $!; echo $?",
        "set -u; echo $3 | cat $4; echo ${PIPESTATUS[@]}; f() { echo $3; }; f | cat; echo ${PIPESTATUS[@]}",
        "echo ${x?bad} & wait $!; echo $?; echo ${x?bad} | cat; echo ${PIPESTATUS[@]}",
        "set -eu; echo $3 | cat; echo ${PIPESTATUS[@]}; echo $3 & wait $! || echo $?",
    ])
    .await?;
    // Bash 3.2 gives 127 here, too.
    gives(&[(
        "set -u; { echo $3; } & wait $!; echo $?; (echo $3); echo $?; (echo $3 & wait $!; echo $?)",
        "1\n1\n1\n|0",
    )])
    .await
}

/// An ERR handler ran once more for `( ( false ) >file )` than for `( ( false ) )`.
#[tokio::test]
async fn nested_subshells_with_files_fail_once() -> io::Result<()> {
    gives(&[
        ("set -E; trap 'echo E$BASH_SUBSHELL >&2' ERR; ( ( false ) >f ) 2>&1; echo $?", "E2\n1\n|0"),
        ("set -E; trap 'echo E$BASH_SUBSHELL >&2' ERR; { ( ( ( false ) ) 2>&1 ) >f; } 2>&1; cat f", "E0\nE3\n|0"),
        ("set -E; trap 'echo E >&2' ERR; { ( ( false ) >f ) & wait $!; } 2>&1", "E\nE\n|1"),
        ("set -E; trap 'echo E >&2' ERR; exec 2>&1; ( ( false ) </none ) 2>/dev/null; echo $?", "E\n1\n|0"),
    ])
    .await?;
    like_bash(&[
        "( ( ( echo $BASH_SUBSHELL; echo e >&2 ) 2>&1 ) >f ); cat f; ( ( trap 'echo x' EXIT; exit 3 ) 2>&1 ); echo $?",
    ])
    .await
}

/// A DEBUG handler ran for simple commands only, and not for those in pipelines and jobs.
#[tokio::test]
async fn a_debug_handler_runs_for_every_part() -> io::Result<()> {
    let start = "trap 'echo \"D:$BASH_COMMAND\"' DEBUG;";
    let codes = [
        "echo a | cat | tr a b",
        "echo a | { cat; }; (echo a) | cat",
        "[[ -n a ]]; if [[ a && ! -e /x ]]; then :; fi; case \"a b\" in *) :;; esac",
        "for i in a \"b c\"; do :; done; for i in; do :; done; for i in $(echo x); do break; done",
        "for ((;;)); do break; done; for ((i=0;i<2;i+=1)); do :; done; while ((x++<1)); do :; done",
        "f() { [[ a ]]; for i in 1; do :; done; }; f; set -T; f",
        "true | cat & wait; sleep 0 & wait; true && false & wait; { true; } & wait",
        "select x in a; do break; done 2>/dev/null <<< 1",
    ]
    .map(|code| format!("{start} {code}"));
    like_bash(&codes.each_ref().map(String::as_str)).await?;
    like_bash(&[
        "trap 'D=$((D+1))' DEBUG; echo a | cat; true & wait; echo $D",
        "trap 'exit 3' DEBUG; [[ a ]]; echo no",
        "trap 'exit 3' DEBUG; echo a | cat; echo no",
        "trap 'D=$((D+1)); ((D != 2))' DEBUG; shopt -s extdebug; [[ a ]]; echo one; echo $D",
        "trap 'D=$((D+1)); ((D != 2))' DEBUG; shopt -s extdebug; echo a | cat; echo ${PIPESTATUS[@]} $D",
        "trap false DEBUG; shopt -s extdebug; for i in 1 2; do echo $i; done; for ((i=0;i<2;i++)); do echo $i; done; case a in a) echo a;; esac",
        "trap 'echo D' DEBUG; x=$(echo a | cat); echo $x",
        "trap 'echo D; break' DEBUG; for i in 1 2; do echo $i; done; echo end",
        "trap 'echo D; continue' DEBUG; for i in 1 2; do echo $i; done; echo end",
        "trap 'echo D; break' DEBUG; for ((i=0;i<2;i++)); do echo $i; done; echo end",
        "trap 'echo D; break 2' DEBUG; for j in 1 2; do for i in 1; do echo x; done; done; echo end",
        "N=0; trap 'N=$((N+1)); [ $N != 1 ] || break' DEBUG; select i in 1 2; do echo $i; done <<< 1 2>/dev/null; echo end",
    ])
    .await?;
    // In Bash 3.2 `continue` ends the script, and the lines start at 2.
    gives(&[
        (
            "N=0; trap 'N=$((N+1)); [ $N != 2 ] || continue' DEBUG; for ((i=0;i<2;i++)); do echo $i; done; echo end",
            "0\n1\nend\n|0",
        ),
        (
            "f() { trap 'return 4' DEBUG; for i in 1 2; do echo $i; done; echo no; }; f; echo $?",
            "4\n|0",
        ),
        (
        "trap 'echo $LINENO' DEBUG\nfor ((i=0;\ni<1;i++)); do\n:\ndone\necho a |\ncat\n[[ a ]]\n\nfor i in 1\ndo :\ndone",
        "2\n2\n4\n2\n2\n6\n7\na\n8\n10\n11\n|0",
    )])
    .await
}

/// A file that `.` reads with arguments could not `set` those of the script if a DEBUG handler
/// called a function.
#[tokio::test]
async fn a_debug_handler_keeps_what_a_file_sets() -> io::Result<()> {
    like_bash(&[
        "echo 'set -- p q; n=1; :' >x; f() { :; }; trap f DEBUG; set -- a; . ./x arg; echo \"$@\"",
        "echo 'set -- p q; f; :' >x; f() { :; }; set -- a; . ./x arg; echo \"$@\"",
    ])
    .await
}

/// A bracket without an end was text in `@(a|[b)`, so the group matched `a`.
#[tokio::test]
async fn an_open_bracket_takes_the_end_of_the_group() -> io::Result<()> {
    like_bash(&[
        "shopt -s extglob\n[[ a == @(a|[[:alpha:]) ]]; echo $?; [[ b == @(b|[a) ]]; echo $?; [[ '@(b|[a)' == @(b|[a) ]]; echo $?",
        "shopt -s extglob\ncase a in @(a|[[:alpha:])) echo no;; esac; [[ a == !([[:alpha:]) ]]; echo $?; [[ a == @([ab]|[[:alpha:]]) ]]; echo $?",
    ])
    .await
}

/// `hash` without a name listed nothing, a wrong format printed nothing at all, and the backtick
/// of `{Z..a}x` was a sign like the others.
#[tokio::test]
async fn hash_lists_programs() -> io::Result<()> {
    gives(&[
        ("hash; hash -l; ls / >f; ls / >f; cat f >g; cat g | cat >f; hash", "hash: hash table empty\nhits\tcommand\n   2\t/bin/ls\n   1\t/bin/cat\n|0"),
        ("hash cat; hash -t cat; hash; hash -l; (hash -r; hash); hash -r; hash", "/bin/cat\nhits\tcommand\n   1\t/bin/cat\nbuiltin hash -p /bin/cat cat\nhash: hash table empty\nhash: hash table empty\n|0"),
    ])
    .await?;
    like_bash(&[
        "printf 'a%dq%y' 3; echo \"|$?\"; printf 'a%z'; printf -v x 'ab%z'; echo \"[$x]\"; printf '%5'; echo $?",
        "echo {Z..a}x; echo no",
        "(echo a{Y..b}c{1..2}); echo $?; echo {Z..a} x{Z..a} {X..c}",
    ])
    .await
}

/// `disown` did nothing and returned 99.
#[tokio::test]
async fn disown_forgets_jobs() -> io::Result<()> {
    gives(&[(
        "(exit 3) & until ! kill -0 $! 2>/dev/null; do :; done; disown; wait $!; echo $?",
        "3\n|0",
    )])
    .await?;
    let start = "sleep 9 & a=$!; sleep 8 & b=$!; sleep 7 & c=$!;";
    let end = "jobs | wc -l; kill $a $b $c; exit 0";
    let codes = [
        "disown; jobs | sed 's/.*sleep/sleep/'; wait $c; echo $?;",
        "disown %1 $b; echo $?;",
        "disown -a; echo $?; disown; echo $?;",
        "disown -r; echo $?;",
        "disown -h %1; echo $?;",
        "disown %8 %1; echo $?; disown -x; echo $?; disown %sleep; echo $?; disown '%?9'; echo $?;",
        "disown -- %%; (disown; echo $?); f() { sleep 6 & d=$!; disown; }; f; kill $d;",
    ]
    .map(|code| format!("{start} {code} {end}"));
    like_bash(&codes.each_ref().map(String::as_str)).await?;
    like_bash(&[
        "disown; echo $?; disown -a; echo $?",
        "sleep 0 & disown -a; wait $!; echo $?",
    ])
    .await
}

/// After `ulimit -n 13` or 14 the shell found no descriptors to start `program &`.
#[tokio::test]
async fn a_background_program_needs_few_descriptors() -> io::Result<()> {
    like_bash(&[
        "ulimit -n 13; /bin/echo hi & wait $!; echo $?; /bin/echo on",
        "ulimit -n 14; /bin/echo hi & wait $!; echo $?; /bin/echo on & wait",
    ])
    .await
}

/// A name reference was a variable with a name in it.
#[tokio::test]
async fn name_references_lead_to_their_variable() -> io::Result<()> {
    gives(&[
        ("v=1; declare -n r=v; echo $r; r=2; r+=3; echo $v ${!r} ${#r}; declare -p r; w=\"$r!\"; r=\"$r!\"; echo $v $w", "1\n23 v 2\ndeclare -n r=\"v\"\n23! 23!\n|0"),
        ("f() { local -n r=$1; r+=(c); echo \"${r[@]} ${#r[@]} ${r[1]} ${!r[@]} ${r[@]:1}\"; r[5]=z; }; a=(a b); f a; declare -p a; f n; echo ${n[@]}", "a b c 3 b 0 1 2 b c\ndeclare -a a=([0]=\"a\" [1]=\"b\" [2]=\"c\" [5]=\"z\")\nc 1  0 \nc z\n|0"),
        ("f() { local -n m=$1; m[a]=1; m['b c']=2; }; declare -A z; f z; echo ${#z[@]} \"${z[b c]}\"", "2 2\n|0"),
        ("swap() { local -n a=$1 b=$2; local t=$a; a=$b; b=$t; }; x=1 y=2; swap x y; echo $x $y; f() { local -n x=x; x=5; }; f; echo $x", "2 1\n5\n|0"),
        ("v=1; declare -n r=v; unset -n r; echo \"${r-none} $v\"; declare -n r=v; unset r; echo \"${v-none}\"; unset -n r; unset -n r; echo $?", "none 1\nnone\n0\n|0"),
        ("a=1 b=2; declare -n r; for r in a b; do echo $r ${!r}; r+=x; done; echo $a $b", "1 a\n2 b\n1x 2x\n|0"),
        ("v=5; declare -n r=v; ((r++)); let r+=2; echo $v $((r+1)); for i in {1..50}; do r=$i; s=$v; done; echo $v $s", "8 9\n50 50\n|0"),
        ("declare -n r=v; read r <<< hi; echo $v; printf -v r %s yo; echo $v; mapfile -t r <<< a; echo ${v[0]}; [[ -v r ]]; echo $?; [[ -R r ]]; echo $?", "hi\nyo\na\n0\n0\n|0"),
        ("a=(1 2 3); declare -n r=a[1]; echo $r; r=x; ((a[0]++)); echo ${a[@]} ${r:-d}; declare -n p=q q=s; p=4; echo $s", "2\n2 x 3 x\n4\n|0"),
        ("declare -n r=1x; echo $?; declare -n r=r; echo $?; declare -n r=v; export r=5; declare -p v; readonly r; declare -p v; (v=2); echo $?", "1\n1\ndeclare -x v=\"5\"\ndeclare -rx v=\"5\"\n1\n|0"),
        ("declare -n r=v; echo \"${r:-d}\"; : ${r:=e}; echo $v; (r=2; echo $v); f() { local v=in; r=set; echo $v; }; f; echo $v", "d\ne\n2\nset\ne\n|0"),
    ])
    .await
}
