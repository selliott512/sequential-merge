//! Validated working-tree application with same-directory staging and rollback.

// Imports

use crate::{
    git::{GitRepository, validate_path},
    repository::{PlannedChange, RepositoryPlan},
};
use std::{
    borrow::Cow,
    fs,
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

// Constants

/// Process-local suffixes for atomically reserved transaction directories.
static NEXT: AtomicU64 = AtomicU64::new(0);

// Types and implementations

/// Staged output and original bytes retained beside one destination.
struct StagedFile<'a> {
    destination: PathBuf,
    directory: PathBuf,
    original: Cow<'a, str>,
    proposed: Cow<'a, str>,
    applied: bool,
    retain: bool,
}

// Remove staging files unless a failed rollback requires manual recovery.
impl Drop for StagedFile<'_> {
    /// Clean temporary artifacts while retaining backups explicitly reported for recovery.
    fn drop(&mut self) {
        if !self.retain {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }
}

// Public functions

/// Apply a complete validated plan without staging changes or creating commits.
pub fn apply_plan(repo: &GitRepository, plan: &RepositoryPlan) -> Result<(), String> {
    apply_plan_with_force(repo, plan, false)
}

/// Apply a plan, optionally allowing unrelated working-tree and index changes.
pub fn apply_plan_with_force(
    repo: &GitRepository,
    plan: &RepositoryPlan,
    force: bool,
) -> Result<(), String> {
    apply_with(repo, plan, force, |source, destination| {
        fs::rename(source, destination)
    })
}

/// Require a clean repository, unchanged HEAD, and matching regular-file contents.
pub fn validate_plan(repo: &GitRepository, plan: &RepositoryPlan) -> Result<(), String> {
    validate_plan_with_force(repo, plan, false)
}

/// Validate a plan, optionally allowing unrelated working-tree and index changes.
pub fn validate_plan_with_force(
    repo: &GitRepository,
    plan: &RepositoryPlan,
    force: bool,
) -> Result<(), String> {
    validate_repository(repo, plan, force)?;
    for change in &plan.changes {
        checkout_contents(repo, change)?;
    }
    Ok(())
}

// Private functions

/// Stage every output before installing any, rolling back installed files on failure.
fn apply_with(
    repo: &GitRepository,
    plan: &RepositoryPlan,
    force: bool,
    mut install: impl FnMut(&Path, &Path) -> std::io::Result<()>,
) -> Result<(), String> {
    validate_repository(repo, plan, force)?;
    let mut staged = Vec::new();

    // Make Unix staging directories private before creating any copies inside them.
    let directory_builder = {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(false);
        builder
    };
    // Prepare synced output and recovery bytes without touching original files.
    for change in &plan.changes {
        let original = checkout_contents(repo, change)?;
        // An owned original is the CRLF checkout verified against the LF snapshot.
        let proposed = match &original {
            Cow::Borrowed(_) => Cow::Borrowed(change.content.as_str()),
            Cow::Owned(_) => Cow::Owned(with_crlf(&change.content)),
        };
        let destination = repo.root().join(&change.path);
        let directory = loop {
            let candidate = destination.parent().unwrap().join(format!(
                ".sequential-merge-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match directory_builder.create(&candidate) {
                Ok(()) => break candidate,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("stage {:?}: {e}", change.path)),
            }
        };
        let entry = StagedFile {
            destination,
            directory,
            original,
            proposed,
            applied: false,
            retain: false,
        };
        let mut recovery = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(entry.directory.join("recovery.txt"))
            .map_err(|e| e.to_string())?;
        writeln!(
            recovery,
            "Destination: {:?}\nLocal commit: {}",
            entry.destination, plan.revisions.local
        )
        .map_err(|e| e.to_string())?;
        recovery.sync_all().map_err(|e| e.to_string())?;
        let permissions = fs::metadata(&entry.destination)
            .map_err(|e| e.to_string())?
            .permissions();
        for (name, text) in [
            ("original", entry.original.as_ref()),
            ("proposed", entry.proposed.as_ref()),
        ] {
            let path = entry.directory.join(name);
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|e| e.to_string())?;
            file.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
            file.set_permissions(permissions.clone())
                .map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
        }
        staged.push(entry);
    }

    // Recheck HEAD and all destinations after staging and before the first replacement.
    if force {
        repo.check_idle()?;
        validate_git_paths(repo, plan)?;
    }
    if repo.head()? != plan.revisions.local {
        return Err("HEAD changed while staging merge outputs".into());
    }
    for (entry, change) in staged.iter().zip(&plan.changes) {
        recheck_destination(repo, &change.path, &entry.original)?;
    }
    for index in 0..staged.len() {
        let entry = &staged[index];
        let path = &plan.changes[index].path;
        let install_result = recheck_destination(repo, path, &entry.original).and_then(|()| {
            install(&entry.directory.join("proposed"), &entry.destination)
                .map_err(|e| format!("update {path:?}: {e}"))
        });
        if let Err(mut error) = install_result {
            // Avoid overwriting edits made after a destination was installed.
            for (entry, change) in staged.iter_mut().zip(&plan.changes).rev() {
                if !entry.applied {
                    continue;
                }
                if fs::read(&entry.destination).ok().as_deref() != Some(entry.proposed.as_bytes()) {
                    entry.retain = true;
                    error.push_str(&format!(
                        "; rollback refused changed {:?}; original retained at {:?}",
                        change.path,
                        entry.directory.join("original")
                    ));
                } else if let Err(e) =
                    fs::rename(entry.directory.join("original"), &entry.destination)
                {
                    entry.retain = true;
                    error.push_str(&format!(
                        "; rollback failed for {:?}: {e}; original retained at {:?}",
                        change.path,
                        entry.directory.join("original")
                    ));
                }
            }
            return Err(error);
        }
        staged[index].applied = true;
    }
    Ok(())
}

/// Match the original snapshot exactly, allowing a full LF-to-CRLF checkout conversion.
fn checkout_contents<'a>(
    repo: &GitRepository,
    change: &'a PlannedChange,
) -> Result<Cow<'a, str>, String> {
    let original = change
        .original
        .as_deref()
        .ok_or("merge application requires an existing local file")?;
    let working = read_destination(repo, &change.path)?;
    if working == original.as_bytes() {
        return Ok(Cow::Borrowed(original));
    }
    if working.len() > original.len() && !original.contains("\r\n") {
        let checkout = with_crlf(original);
        if working == checkout.as_bytes() {
            return Ok(Cow::Owned(checkout));
        }
    }
    let path = repo.root().join(&change.path);
    Err(format!(
        "{path:?}: working file differs from the committed local snapshot"
    ))
}

/// Read a regular working file after rejecting symlinks anywhere in its path.
fn read_destination(repo: &GitRepository, relative_path: &Path) -> Result<Vec<u8>, String> {
    validate_path(relative_path)?;
    let mut path = repo.root().to_owned();
    for component in relative_path.components() {
        path.push(component);
        let metadata = fs::symlink_metadata(&path).map_err(|e| format!("{path:?}: {e}"))?;
        if metadata.file_type().is_symlink() {
            return Err(format!("{path:?}: symlink destinations are unsupported"));
        }
    }
    if !fs::metadata(&path).map_err(|e| e.to_string())?.is_file() {
        return Err(format!("{path:?}: destination must be a regular file"));
    }
    fs::read(&path).map_err(|e| format!("{path:?}: {e}"))
}

/// Require the exact original working bytes once the replacement has been staged.
fn recheck_destination(repo: &GitRepository, path: &Path, original: &str) -> Result<(), String> {
    if read_destination(repo, path)? != original.as_bytes() {
        return Err(format!(
            "{path:?}: working file changed while staging merge outputs"
        ));
    }
    Ok(())
}

/// Reject staged and tracked working-tree changes to planned paths.
fn validate_git_paths(repo: &GitRepository, plan: &RepositoryPlan) -> Result<(), String> {
    let paths: Vec<_> = plan
        .changes
        .iter()
        .map(|change| change.path.clone())
        .collect();
    repo.check_index_paths(&paths)?;
    repo.check_worktree_paths(&paths)
}

/// Verify the repository state and the local revision before checking file contents.
fn validate_repository(
    repo: &GitRepository,
    plan: &RepositoryPlan,
    force: bool,
) -> Result<(), String> {
    if force {
        repo.check_idle()?;
        validate_git_paths(repo, plan)?;
    } else {
        repo.check_clean()?;
    }
    if repo.head()? != plan.revisions.local {
        return Err("HEAD changed since the merge plan was computed; run merge again".into());
    }
    Ok(())
}

/// Convert LF endings to CRLF while preserving existing CRLF and an unterminated last line.
fn with_crlf(text: &str) -> String {
    let mut converted = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        match line.strip_suffix('\n') {
            Some(body) if !body.ends_with('\r') => {
                converted.push_str(body);
                converted.push_str("\r\n");
            }
            _ => converted.push_str(line),
        }
    }
    converted
}

// Tests

/// Transaction tests with deterministic installation failures.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::{git::GitRevisions, repository::FileKind};
    use std::process::Command;

    /// Restore already-installed files when a later replacement fails.
    #[test]
    fn failed_install_rolls_back_prior_files() {
        let root =
            std::env::temp_dir().join(format!("sequential-merge-rollback-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&root)
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            );
        };
        git(&["init", "-q"]);
        fs::write(root.join(".gitattributes"), "a text eol=crlf\n").unwrap();
        fs::write(root.join("a"), "old a\r\n").unwrap();
        fs::write(root.join("b"), "old b").unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "base",
        ]);
        let repo = GitRepository::discover(&root).unwrap();
        let head = repo.head().unwrap();
        let plan = RepositoryPlan {
            revisions: GitRevisions {
                base: head.clone(),
                local: head.clone(),
                stable: head,
            },
            local_branch: None,
            stable_name: String::new(),
            mappings: vec![],
            record_files: 2,
            reference_files: 0,
            changes: [("a", "\n"), ("b", "")]
                .into_iter()
                .map(|(name, eol)| PlannedChange {
                    path: name.into(),
                    kind: FileKind::Record,
                    original: Some(format!("old {name}{eol}")),
                    content: format!("new {name}{eol}"),
                    reference_edits: vec![],
                    updated_records: 1,
                })
                .collect(),
        };
        for concurrent_edit in [false, true] {
            let mut calls = 0;
            let apply_result = apply_with(&repo, &plan, false, |source, target| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let directory = source.parent().unwrap();
                    assert_eq!(fs::metadata(directory)?.permissions().mode() & 0o077, 0);
                }
                calls += 1;
                if calls == 2 {
                    assert_eq!(fs::read(root.join("a"))?, b"new a\r\n");
                    if concurrent_edit {
                        fs::write(root.join("a"), "unexpected edit")?;
                    }
                    Err(std::io::Error::other("injected write failure"))
                } else {
                    fs::rename(source, target)
                }
            });
            let error = apply_result.unwrap_err();
            assert!(error.contains("injected write failure"));
            assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "old b");
            if concurrent_edit {
                assert_eq!(
                    fs::read_to_string(root.join("a")).unwrap(),
                    "unexpected edit"
                );
                assert!(error.contains("rollback refused"));
                let backup = fs::read_dir(&root)
                    .unwrap()
                    .map(|entry| entry.unwrap().path())
                    .find(|path| {
                        path.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .starts_with(".sequential-merge-")
                    })
                    .unwrap();
                assert_eq!(
                    fs::read_to_string(backup.join("original")).unwrap(),
                    "old a\r\n"
                );
            } else {
                assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "old a\r\n");
                repo.check_clean().unwrap();
            }
        }
        fs::remove_dir_all(root).unwrap();
    }
}
