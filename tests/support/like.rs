use crate::support::{self, TempDir, finish, shell};
use std::{io, path::Path};

/// Runs each script in both shells, all at the same time, since most of them wait.
pub async fn like_bash(codes: &[&str]) -> io::Result<()> {
    let checks = codes.iter().map(|code| async move {
        let (here, there) = (TempDir::new()?, TempDir::new()?);
        let bash = Path::new("/bin/bash");
        let named = |err: io::Error| io::Error::new(err.kind(), format!("{err}: {code}"));
        let ours = support::jbash(env!("CARGO_BIN_EXE_jbash"));
        let (mut ours, mut bash) = (shell(&ours, here.path()), shell(bash, there.path()));
        let ours = finish(ours.args(["-c", code]).spawn()?, 20);
        let ours = ours.await.map_err(named)?;
        let bash = finish(bash.args(["-c", code]).spawn()?, 20);
        let bash = bash.await.map_err(named)?;
        assert_eq!(
            (String::from_utf8_lossy(&ours.stdout), ours.status),
            (String::from_utf8_lossy(&bash.stdout), bash.status),
            "{code}"
        );
        io::Result::Ok(())
    });
    futures::future::try_join_all(checks).await?;
    Ok(())
}
