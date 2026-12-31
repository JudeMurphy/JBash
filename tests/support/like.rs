use crate::support::{self, TempDir, finish, shell};
use std::{io, path::PathBuf};

/// Runs each script in both shells, all at the same time, since most of them wait. On a busy Mac
/// `diff <(echo a) <(echo a)` fails now and then in Bash itself, so Bash may answer three times.
pub async fn like_bash(codes: &[&str]) -> io::Result<()> {
    let checks = codes.iter().map(|code| async move {
        let answer = |program: PathBuf| async move {
            let folder = TempDir::new()?;
            let child = shell(&program, folder.path()).args(["-c", code]).spawn()?;
            let named = |err: io::Error| io::Error::new(err.kind(), format!("{err}: {code}"));
            let output = finish(child, 20).await.map_err(named)?;
            let text = String::from_utf8_lossy(&output.stdout).into_owned();
            io::Result::Ok((text, output.status))
        };
        let ours = answer(support::jbash(env!("CARGO_BIN_EXE_jbash"))).await?;
        let mut bash = answer("/bin/bash".into()).await?;
        for _ in 0..2 {
            if ours != bash {
                bash = answer("/bin/bash".into()).await?;
            }
        }
        assert_eq!(ours, bash, "{code}");
        io::Result::Ok(())
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}
