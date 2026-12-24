use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

pub(crate) static TEST_TEMP_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) struct TempDirGuard {
    pub(crate) path: PathBuf,
}

impl TempDirGuard {
    pub(crate) fn new(prefix: &str) -> Self {
        let seq = TEST_TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "agent-cockpit-test-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    pub(crate) fn uncreated(prefix: &str) -> Self {
        let seq = TEST_TEMP_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "agent-cockpit-test-{prefix}-{}-{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        Self { path }
    }
}

impl std::ops::Deref for TempDirGuard {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

impl AsRef<Path> for TempDirGuard {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

pub(crate) fn run_cmd(cwd: &Path, cmd: &str, args: &[&str]) {
    let output = Command::new(cmd)
        .current_dir(cwd)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{} {:?} failed: {}",
        cmd,
        args,
        String::from_utf8_lossy(&output.stderr)
    );
}

pub(crate) fn init_temp_repo(prefix: &str) -> TempDirGuard {
    let root = TempDirGuard::new(prefix);
    run_cmd(&root, "git", &["init"]);
    run_cmd(&root, "git", &["config", "user.email", "test@example.com"]);
    run_cmd(&root, "git", &["config", "user.name", "tester"]);
    fs::write(root.join("README.md"), "seed\n").unwrap();
    run_cmd(&root, "git", &["add", "README.md"]);
    run_cmd(&root, "git", &["commit", "-m", "init"]);
    root
}
