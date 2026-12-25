use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> io::Result<Self> {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        fs::create_dir_all(&target)?;
        Ok(Self(nix::unistd::mkdtemp(&target.join("jbash.XXXXXXXX"))?))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.0) {
            eprintln!("cannot clean up {}: {error}", self.0.display());
        }
    }
}
