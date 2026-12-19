//! Shared disposable Git repositories for read-only integration tests.

// Imports

use std::{
    fs,
    path::PathBuf,
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

// Constants

/// A process-local fixture counter avoiding directory name collisions.
static NEXT: AtomicU64 = AtomicU64::new(0);

// Types and implementations

/// An isolated Git repository used only for integration-test snapshots.
pub struct TestRepository {
    pub root: PathBuf,
}

// Remove the disposable repository after its test completes.
impl Drop for TestRepository {
    /// Clean up all committed and untracked test fixtures.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// Build deterministic repository history without changing user Git configuration.
impl TestRepository {
    /// Stage fixture changes and return the new commit ID.
    pub fn commit(&self) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "--allow-empty", "-m", "fixture"]);
        String::from_utf8(self.git(&["rev-parse", "HEAD"]).stdout)
            .unwrap()
            .trim()
            .into()
    }

    /// Run Git successfully within the fixture with unrelated user settings disabled.
    pub fn git(&self, args: &[&str]) -> Output {
        let output = Command::new("git")
            .current_dir(&self.root)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_COMMON_DIR")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env(
                "GIT_CONFIG_GLOBAL",
                if cfg!(windows) { "NUL" } else { "/dev/null" },
            )
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    /// Allocate and initialize a temporary repository with private fixture configuration.
    pub fn new() -> Self {
        for _ in 0..1000 {
            let root = std::env::temp_dir().join(format!(
                "sequential-merge-git-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&root) {
                Ok(()) => {
                    let repo = Self { root };
                    repo.git(&["init", "-b", "local"]);
                    repo.git(&["config", "user.name", "Test"]);
                    repo.git(&["config", "user.email", "test@example.invalid"]);
                    repo.git(&["config", "commit.gpgsign", "false"]);
                    repo.git(&["config", "core.autocrlf", "false"]);
                    return repo;
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create test directory: {error}"),
            }
        }
        panic!("cannot allocate fixture directory")
    }

    /// Write one repository-relative fixture, creating its parent directories.
    pub fn write(&self, path: &str, text: &str) {
        let path = self.root.join(path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, text).unwrap();
    }
}
