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
