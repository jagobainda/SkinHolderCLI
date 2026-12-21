use std::{
    env, fs,
    io::ErrorKind,
    path::PathBuf,
    process,
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(unix)]
use std::os::unix::fs::DirBuilderExt;

use crate::config::Paths;

pub struct Profile {
    root: PathBuf,
    pub paths: Paths,
}

impl Profile {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = env::var_os("SKINHOLDER_TEST_TMP").map_or_else(env::temp_dir, PathBuf::from);
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        let root = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let root = parent.join(format!("skinholder-core-test-{}-{id}", process::id()));
            match builder.create(&root) {
                Ok(()) => break root,
                Err(error) if error.kind() == ErrorKind::AlreadyExists => (),
                Err(error) => panic!("test directory: {error}"),
            }
        };
        let paths = Paths {
            config: root.join("config"),
            state: root.join("state"),
        };
        builder.create(&paths.config).unwrap();
        builder.create(&paths.state).unwrap();
        Self { root, paths }
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}
