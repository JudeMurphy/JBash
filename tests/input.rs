//! What commands and `read` get to read.

#[path = "support/like.rs"]
mod like;
#[allow(dead_code, reason = "other tests need the rest")]
mod support;

use like::like_bash;
use std::io;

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
