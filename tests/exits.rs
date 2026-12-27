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
