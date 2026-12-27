//! Exit statuses that would tell a caller that all is well when it isn't.

#[path = "support/like.rs"]
mod like;
#[allow(dead_code, reason = "other tests need the rest")]
mod support;

use like::like_bash;
use std::io;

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
