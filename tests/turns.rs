//! In a file of its own, because the tests of a file run at the same time and the others would
//! wait for a turn here, too.
mod support;
use std::{
    fs::File,
    io,
    path::Path,
    time::{Duration, Instant},
};
use support::{TempDir, finish, run, shell};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    process::Command,
    time::{sleep, timeout},
};

fn jbash(home: &Path) -> Command {
    shell(&support::jbash(env!("CARGO_BIN_EXE_jbash")), home)
}

/// All shells of a Mac take turns when they start programs. One that hangs while it starts must
/// not stop the others, and a program that runs must not keep its turn.
#[tokio::test]
async fn programs_start_in_turns() -> io::Result<()> {
    const PATIENCE: Duration = Duration::from_millis(100);
    let tmp = TempDir::new()?;
    let places = "/bin /sbin /usr /usr/bin /usr/lib /usr/libexec /usr/sbin /usr/share /System \
        /System/Applications /System/Library /System/Volumes";
    let places = places.split_whitespace().map(File::open);
    let places: Vec<File> = places.collect::<io::Result<_>>()?;

    let code = "for i in 1 2 3 4 5 6 7 8 9 10 11 12; do /bin/echo $i; done | /usr/bin/tail -n 1";
    // macOS checks a new program at its first start, which can take as long as the wait below.
    run(jbash(tmp.path()).args(["-c", code]), "").await?;
    for place in &places {
        place.lock()?;
    }
    let start = Instant::now();
    let out = run(jbash(tmp.path()).args(["--no-fuse", "-c", code]), "").await?;
    let time = start.elapsed();
    for place in &places {
        place.unlock()?;
    }
    assert_eq!(out.stdout, b"12\n");
    assert!(time >= PATIENCE, "nobody waited for a turn: {time:?}");
    assert!(time < 8 * PATIENCE, "each program waited: {time:?}");

    let code = "for i in {1..12}; do /bin/sleep 9 & done; echo up; read -r x; kill $(jobs -p)";
    let mut child = jbash(tmp.path()).args(["-c", code]).spawn()?;
    let mut up = [0; 3];
    child.stdout.as_mut().unwrap().read_exact(&mut up).await?;
    // Another shell may have one of them for a moment.
    for place in &places {
        let free = async {
            while place.try_lock().is_err() {
                sleep(Duration::from_millis(1)).await;
            }
        };
        let free = timeout(Duration::from_secs(2), free).await;
        assert!(free.is_ok(), "a program that runs keeps its turn");
        place.unlock()?;
    }
    child.stdin.as_mut().unwrap().write_all(b"\n").await?;
    finish(child, 5).await?;
    Ok(())
}
