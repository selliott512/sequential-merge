//! Repository dry-run tests for file selection, proposed changes, and preservation of Git state.

// Imports

use common::TestRepository;
use sequential_merge::{
    Configuration,
    apply::{apply_plan, validate_plan},
    git::GitRepository,
    repository::{FileKind, FileSelector, RepositoryPlan, plan_merge},
};
use std::{fs, path::Path, process::Command};

/// Shared disposable Git repository fixtures.
mod common;

// Constants

/// A record profile with explicitly scoped source-code reference rules.
const CONFIG: &str = r#"
commit=false
stable='stable'
[profiles.oids]
files=['registry/**/*.txt']
pattern='(?m)^(?<group>1\.)(?<number>[0-9]+) -- (?<name>[a-z-]+)(?: = [^\n]*)?\n'
[profiles.oids.references.src]
files=['src/**/*.rs']
registry='registry/oids.txt'
pattern='"${group}(?<number>${number})"'
"#;

// Functions

/// Create two diverged branches with scoped collisions, one-sided changes, and a reference edit.
fn fixture() -> TestRepository {
    let repo = TestRepository::new();
    repo.write(".sequential-merge.toml", CONFIG);
    repo.write("registry/oids.txt", "1.1 -- base\n");
    repo.write("registry/stable-edited.txt", "1.1 -- untouched\n");
    repo.write("registry/nested/other.txt", "1.1 -- other-base\n");
    repo.write("src/references.rs", "let old = \"1.1\";\n");
    repo.commit();
    repo.git(&["checkout", "-b", "stable"]);
    repo.write(
        "registry/oids.txt",
        "1.1 -- base\n1.2 -- stable\n1.3 -- more\n",
    );
    repo.write(
        "registry/nested/other.txt",
        "1.1 -- other-base\n1.2 -- stable-other\n",
    );
    repo.write("registry/stable-only.txt", "1.1 -- stable-only\n");
    repo.write("registry/empty.txt", "");
    repo.write(
        "registry/stable-edited.txt",
        "1.1 -- untouched\n1.2 -- stable-edit\n",
    );
    repo.write("src/references.rs", "let stable = \"1.2\";\n");
    repo.commit();
    repo.git(&["checkout", "local"]);
    repo.write("registry/oids.txt", "1.1 -- base\n1.2 -- local\n");
    repo.write(
        "registry/nested/other.txt",
        "1.1 -- other-base\n1.2 -- local-other\n",
    );
    repo.write("registry/local-only.txt", "unvalidated local text\n");
    repo.write(
        "src/references.rs",
        "let old = \"1.1\";\nlet new = (\"1.2\", \"1.2\");\n",
    );
    repo.commit();
    repo
}

/// Plan the fixture using a selected configuration and explicit stable branch.
fn plan(repo: &TestRepository, config_text: &str) -> Result<RepositoryPlan, String> {
    let config: Configuration = toml::from_str(config_text).unwrap();
    plan_merge(
        &GitRepository::discover(&repo.root).unwrap(),
        &config,
        "stable",
        None,
    )
}

// Tests

/// Preview, apply, and commit on a clean CRLF checkout of LF snapshots.
#[test]
fn cli_application_preserves_crlf_checkouts() {
    let repo = fixture();
    let expected = plan(&repo, CONFIG).unwrap();
    repo.git(&["config", "core.autocrlf", "true"]);
    // Make Git write these paths again even if their index stat data still matches.
    for change in &expected.changes {
        fs::remove_file(repo.root.join(&change.path)).unwrap();
    }
    repo.git(&["checkout-index", "--all", "--force", "--index"]);
    let status = repo.git(&["status", "--porcelain"]).stdout;
    assert!(status.is_empty(), "{}", String::from_utf8_lossy(&status));
    let run = |flag| {
        let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&repo.root)
            .args(["merge", flag])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };

    run("--dry-run");
    for change in &expected.changes {
        let original = change.original.as_ref().unwrap().replace('\n', "\r\n");
        assert_eq!(
            fs::read(repo.root.join(&change.path)).unwrap(),
            original.as_bytes()
        );
    }

    run("--git-commit");
    for change in &expected.changes {
        assert_eq!(
            fs::read(repo.root.join(&change.path)).unwrap(),
            change.content.replace('\n', "\r\n").as_bytes()
        );
        let path = change.path.to_str().unwrap().replace('\\', "/");
        assert_eq!(
            repo.git(&["show", &format!("HEAD:{path}")]).stdout,
            change.content.as_bytes()
        );
    }
    assert!(repo.git(&["status", "--porcelain"]).stdout.is_empty());
}

/// Preserve executable permissions when replacing a tracked file's contents.
#[test]
#[cfg(unix)]
fn cli_application_preserves_executable_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let repo = fixture();
    let path = repo.root.join("src/references.rs");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    repo.commit();
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&repo.root)
        .arg("merge")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::metadata(path).unwrap().permissions().mode() & 0o777,
        0o755
    );
}

/// Apply exactly the planned contents, preserve Git state, and refuse a repeat until committed.
#[test]
fn cli_application_updates_files_without_staging_or_committing() {
    let repo = fixture();
    let expected = plan(&repo, CONFIG).unwrap();
    let head = repo.git(&["rev-parse", "HEAD"]).stdout;
    let index = fs::read(repo.root.join(".git/index")).unwrap();
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&repo.root)
            .arg("merge")
            .args(flags)
            .output()
            .unwrap()
    };
    let preview = run(&["--dry-run", "-vv"]);
    assert!(preview.status.success());
    for change in &expected.changes {
        assert_eq!(
            fs::read_to_string(repo.root.join(&change.path)).unwrap(),
            change.original.as_deref().unwrap()
        );
    }
    let output = run(&["-vv"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        String::from_utf8(preview.stdout)
            .unwrap()
            .replace("Would update", "Updating")
    );
    for change in &expected.changes {
        assert_eq!(
            fs::read_to_string(repo.root.join(&change.path)).unwrap(),
            change.content
        );
    }
    assert_eq!(fs::read(repo.root.join(".git/index")).unwrap(), index);
    assert_eq!(repo.git(&["rev-parse", "HEAD"]).stdout, head);
    assert!(!repo.root.join("registry/stable-only.txt").exists());
    for flags in [vec![], vec!["--dry-run"]] {
        let output = run(&flags);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("must be clean"));
    }
    repo.commit();
    let output = run(&[]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("Updating 0 files total"));
    assert!(repo.git(&["status", "--porcelain"]).stdout.is_empty());
}

/// Use the CLI stable override ahead of configured values and reject incomplete arguments.
#[test]
fn cli_arguments_and_overrides_are_checked() {
    let repo = fixture();
    repo.write(
        ".sequential-merge.toml",
        &CONFIG.replace("stable='stable'", "stable='missing'"),
    );
    repo.commit();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&repo.root)
            .args(args)
            .output()
            .unwrap()
    };
    assert_eq!(run(&["merge"]).status.code(), Some(1));
    assert_eq!(
        run(&["merge", "--dry-run", "--stable"]).status.code(),
        Some(2)
    );
    assert_eq!(run(&["merge", "--dry-run"]).status.code(), Some(1));
    let output = run(&["merge", "--dry-run", "--stable", "stable"]);
    assert_eq!(
        output.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("Would update 3 files total"));
    let output = run(&[
        "merge",
        "--dry-run",
        "--stable",
        "stable",
        "--profile",
        "missing",
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
}

/// Refuse staged, unstaged, and untracked changes in both application and preview modes.
#[test]
fn cli_clean_tree_requirement_applies_to_both_modes() {
    for dirty in ["unstaged", "staged", "untracked"] {
        let repo = fixture();
        if dirty == "untracked" {
            repo.write("notes.txt", "notes");
        } else {
            repo.write("src/references.rs", "dirty");
        }
        if dirty == "staged" {
            repo.git(&["add", "src/references.rs"]);
        }
        for flags in [vec![], vec!["--dry-run"]] {
            let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
                .current_dir(&repo.root)
                .arg("merge")
                .args(flags)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty());
            assert!(String::from_utf8_lossy(&output.stderr).contains("must be clean"));
        }
    }
}

/// Apply commit flags ahead of configuration and reject contradictory options.
#[test]
fn cli_commit_flags_override_configuration() {
    let repo = fixture();
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&repo.root)
            .arg("merge")
            .args(flags)
            .output()
            .unwrap()
    };
    let conflict = run(&["--git-commit", "--no-git-commit"]);
    assert_eq!(conflict.status.code(), Some(2));
    assert!(conflict.stdout.is_empty());
    let preview = run(&["--git-commit", "--dry-run", "-v"]);
    let report = String::from_utf8(preview.stdout).unwrap();
    assert!(report.contains("Would create commit\n  Update sequential records"));
    assert!(!report.contains("Merge stable records,"));
    let output = run(&["--git-commit"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(repo.git(&["status", "--porcelain"]).stdout.is_empty());

    let repo = fixture();
    repo.write(
        ".sequential-merge.toml",
        &CONFIG.replace("commit=false", "commit=true"),
    );
    repo.commit();
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&repo.root)
        .args(["merge", "--no-git-commit"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("Creating commit"));
    assert!(!repo.git(&["status", "--porcelain"]).stdout.is_empty());
    assert!(
        repo.git(&["diff", "--cached", "--name-only"])
            .stdout
            .is_empty()
    );
}

/// Leave applied files unstaged and HEAD unchanged when a commit hook rejects the commit.
#[test]
#[cfg(unix)]
fn cli_commit_hook_failure_preserves_applied_changes() {
    use std::os::unix::fs::PermissionsExt;
    let repo = fixture();
    let hook = repo.root.join(".git/hooks/pre-commit");
    fs::write(&hook, "#!/bin/sh\necho rejected-by-test-hook >&2\nexit 1\n").unwrap();
    fs::set_permissions(hook, fs::Permissions::from_mode(0o755)).unwrap();
    let head = repo.git(&["rev-parse", "HEAD"]).stdout;
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&repo.root)
        .args(["merge", "--git-commit"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("file updates succeeded, but commit failed"));
    assert!(error.contains("rejected-by-test-hook"));
    assert_eq!(repo.git(&["rev-parse", "HEAD"]).stdout, head);
    assert!(
        repo.git(&["diff", "--cached", "--name-only"])
            .stdout
            .is_empty()
    );
    assert!(
        fs::read_to_string(repo.root.join("registry/oids.txt"))
            .unwrap()
            .contains("1.4 -- local")
    );
}

/// Create an ordinary commit and preserve its records through a subsequent Git merge.
#[test]
fn cli_default_commit_supports_the_complete_workflow() {
    let repo = fixture();
    // Keep reference edits independent so this scenario exercises a clean subsequent Git merge.
    repo.git(&["checkout", "stable"]);
    repo.write("src/references.rs", "let old = \"1.1\";\n");
    repo.commit();
    repo.git(&["checkout", "local"]);
    repo.write(
        ".sequential-merge.toml",
        &CONFIG.replace("commit=false\n", ""),
    );
    repo.commit();
    let head = repo.git(&["rev-parse", "HEAD"]).stdout;
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&repo.root)
            .arg("merge")
            .args(flags)
            .output()
            .unwrap()
    };
    let preview = run(&["--dry-run", "-vv"]);
    assert!(preview.status.success());
    assert!(
        String::from_utf8_lossy(&preview.stdout)
            .contains("Would create commit\n  Update sequential records")
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]).stdout, head);
    let output = run(&["-vv"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let hash = String::from_utf8(repo.git(&["rev-parse", "HEAD"]).stdout).unwrap();
    assert!(
        String::from_utf8_lossy(&output.stdout)
            .contains(&format!("Creating commit {}\n", hash.trim()))
    );
    assert!(repo.git(&["status", "--porcelain"]).stdout.is_empty());
    let parents = String::from_utf8(
        repo.git(&["rev-list", "--parents", "-n", "1", "HEAD"])
            .stdout,
    )
    .unwrap();
    assert_eq!(parents.split_whitespace().count(), 2);
    let message = String::from_utf8(repo.git(&["log", "-1", "--format=%B"]).stdout).unwrap();
    assert!(message.lines().next().unwrap().len() <= 50);
    assert!(message.lines().all(|line| line.len() <= 72));
    let paths = String::from_utf8(
        repo.git(&["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"])
            .stdout,
    )
    .unwrap();
    assert_eq!(paths.lines().count(), 3);
    assert!(!paths.contains("stable-only"));
    let repeat = run(&[]);
    assert!(repeat.status.success());
    assert!(!String::from_utf8_lossy(&repeat.stdout).contains("Creating commit"));
    let merge = Command::new("git")
        .current_dir(&repo.root)
        .args(["merge", "--no-edit", "stable"])
        .output()
        .unwrap();
    assert_eq!(merge.status.code(), Some(1));
    let conflicts =
        String::from_utf8(repo.git(&["diff", "--name-only", "--diff-filter=U"]).stdout).unwrap();
    assert_eq!(
        conflicts.lines().collect::<Vec<_>>(),
        ["registry/nested/other.txt", "registry/oids.txt"]
    );
    repo.git(&[
        "checkout",
        "--ours",
        "--",
        "registry/nested/other.txt",
        "registry/oids.txt",
    ]);
    repo.commit();
    assert!(repo.git(&["status", "--porcelain"]).stdout.is_empty());
    assert!(repo.root.join("registry/stable-only.txt").exists());
    assert!(
        fs::read_to_string(repo.root.join("src/references.rs"))
            .unwrap()
            .contains("\"1.4\"")
    );
}

/// Reject dirty input contents from a subdirectory without touching files, index, or HEAD.
#[test]
fn cli_dry_run_preserves_repository_state() {
    let repo = fixture();
    repo.write(
        "src/references.rs",
        "dirty source that must remain unchanged",
    );
    repo.git(&["add", "src/references.rs"]);
    repo.write(
        "registry/oids.txt",
        "dirty registry that must remain unchanged",
    );
    let head = repo.git(&["rev-parse", "HEAD"]).stdout;
    let index = fs::read(repo.root.join(".git/index")).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(repo.root.join("src"))
        .args(["merge", "--dry-run", "-vv"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("must be clean"));
    assert_eq!(fs::read(repo.root.join(".git/index")).unwrap(), index);
    assert_eq!(repo.git(&["rev-parse", "HEAD"]).stdout, head);
    assert_eq!(
        fs::read_to_string(repo.root.join("src/references.rs")).unwrap(),
        "dirty source that must remain unchanged"
    );
    assert_eq!(
        fs::read_to_string(repo.root.join("registry/oids.txt")).unwrap(),
        "dirty registry that must remain unchanged"
    );
    assert!(!repo.root.join("registry/stable-only.txt").exists());
}

/// Skip fetching in previews and honor both CLI overrides of the configured fetch setting.
#[test]
fn cli_fetch_updates_remote_refs_before_planning() {
    let repo = fixture();
    repo.git(&["remote", "add", "origin", "."]);
    repo.write(".sequential-merge.toml", &format!("fetch=true\n{CONFIG}"));
    repo.commit();
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&repo.root)
            .arg("merge")
            .args(flags)
            .output()
            .unwrap()
    };
    let remote_ref = repo.root.join(".git/refs/remotes/origin/stable");
    let preview = run(&["--dry-run"]);
    assert!(preview.status.success(), "{preview:?}");
    assert!(String::from_utf8_lossy(&preview.stdout).contains("Skipping git fetch in dry run"));
    assert!(!remote_ref.exists());

    let disabled = run(&["-R", "--stable", "origin/stable"]);
    assert_eq!(disabled.status.code(), Some(1));
    assert!(!remote_ref.exists());

    repo.write(".sequential-merge.toml", CONFIG);
    repo.commit();
    let fetched = run(&["-r", "--stable", "origin/stable"]);
    assert!(fetched.status.success(), "{fetched:?}");
    assert!(remote_ref.exists());
}

/// Preserve unrelated dirty paths and reject changes to affected paths even when forced.
#[test]
fn cli_force_preserves_unrelated_changes() {
    let repo = fixture();
    repo.write(".sequential-merge.toml", &format!("force=true\n{CONFIG}"));
    repo.commit();
    let before = fs::read_to_string(repo.root.join("registry/oids.txt")).unwrap();
    let run = |flags: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&repo.root)
            .arg("merge")
            .args(flags)
            .output()
            .unwrap()
    };

    repo.write("untracked", "leave untracked\n");
    repo.write("staged", "leave staged\n");
    repo.git(&["add", "--", "staged"]);
    let strict = run(&["-F", "--dry-run"]);
    assert_eq!(strict.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&strict.stderr).contains("must be clean"));

    repo.write("registry/oids.txt", "1.9 -- workspace\n");
    let dirty = run(&["--force", "--git-commit"]);
    assert_eq!(dirty.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(repo.root.join("registry/oids.txt")).unwrap(),
        "1.9 -- workspace\n"
    );
    repo.git(&["add", "--", "registry/oids.txt"]);
    repo.write("registry/oids.txt", &before);
    let staged = run(&["--dry-run"]);
    assert_eq!(staged.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&staged.stderr).contains("changes in the index"));
    repo.git(&["restore", "--staged", "--", "registry/oids.txt"]);

    let committed = run(&["-f", "--git-commit"]);
    assert!(committed.status.success(), "{committed:?}");
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]).stdout,
        b"staged\n"
    );
    assert_eq!(
        fs::read(repo.root.join("untracked")).unwrap(),
        b"leave untracked\n"
    );
    let paths = repo
        .git(&["show", "--format=", "--name-only", "HEAD"])
        .stdout;
    assert!(
        paths
            .split(|byte| *byte == b'\n')
            .all(|path| path != b"staged")
    );
}

/// Refuse an unfinished Git operation even when the worktree and index are otherwise clean.
#[test]
fn cli_git_operations_are_rejected() {
    let repo = fixture();
    let head = repo.git(&["rev-parse", "HEAD"]).stdout;
    fs::write(repo.root.join(".git/MERGE_HEAD"), head).unwrap();
    for flags in [vec![], vec!["--dry-run"], vec!["--force", "--dry-run"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&repo.root)
            .arg("merge")
            .args(flags)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("operation in progress"));
    }
}

/// Match long-option behavior for short merge options and reject opposing switches.
#[test]
fn cli_short_options_match_long_options() {
    let repo = fixture();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&repo.root)
            .arg("merge")
            .args(args)
            .output()
            .unwrap()
    };
    let long = run(&[
        "--config",
        ".sequential-merge.toml",
        "--profile",
        "oids",
        "--stable",
        "stable",
        "--dry-run",
        "--git-commit",
        "-vv",
    ]);
    let short = run(&[
        "-c",
        ".sequential-merge.toml",
        "-p",
        "oids",
        "-s",
        "stable",
        "-n",
        "-g",
        "-v",
        "-v",
    ]);
    assert!(
        long.status.success(),
        "{}",
        String::from_utf8_lossy(&long.stderr)
    );
    assert!(
        short.status.success(),
        "{}",
        String::from_utf8_lossy(&short.stderr)
    );
    assert_eq!(short.stdout, long.stdout);
    assert!(String::from_utf8_lossy(&short.stdout).contains("Would create commit"));
    let output = run(&["-n", "-G"]);
    assert!(output.status.success());
    assert!(!String::from_utf8_lossy(&output.stdout).contains("Would create commit"));
    for args in [
        vec!["-g", "-G"],
        vec!["--git-commit", "-G"],
        vec!["-g", "--no-git-commit"],
        vec!["-f", "--no-force"],
        vec!["--git-fetch", "-R"],
        vec!["--commit"],
        vec!["--no-commit"],
        vec!["-s"],
    ] {
        let output = run(&args);
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
    }
    assert!(repo.git(&["status", "--porcelain"]).stdout.is_empty());
}

/// Separate summary, per-file counts, and indented diffs across verbosity levels.
#[test]
fn cli_verbosity_levels_separate_summary_details_and_diffs() {
    let repo = fixture();
    let run = |flags: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&repo.root)
            .args(["merge", "--dry-run"])
            .args(flags)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    };
    let summary = run(&[]);
    assert_eq!(
        summary,
        "Would update 2 record files\nWould update 1 reference files\nWould update 3 files total\n"
    );
    let verbose = run(&["-v"]);
    assert_eq!(verbose, run(&["--verbose"]));
    assert!(verbose.contains("  Base   : "));
    assert!(verbose.contains("  Local  : "));
    assert!(verbose.contains("for branch local"));
    assert!(verbose.contains("  Stable : "));
    assert!(verbose.contains("for revision stable"));
    assert!(verbose.contains("  registry/oids.txt : 3 records"));
    assert!(verbose.contains("  src/references.rs : 2 references"));
    assert!(!verbose.contains("@@ "));
    let full = run(&["-vv"]);
    assert_eq!(full, run(&["-v", "-v"]));
    assert!(!full.contains("Proposed contents:"));
    assert!(full.contains("    @@ "));
    assert!(full.contains("    +1.4 -- local"));
    repo.write(".sequential-merge.toml", &format!("verbose = 2\n{CONFIG}"));
    repo.commit();
    assert_eq!(run(&[]), run(&["-vv"]));
    let overridden = run(&["-v"]);
    assert!(overridden.contains("Git Information"));
    assert!(!overridden.contains("@@ "));

    repo.git(&["checkout", "--detach"]);
    let detached = run(&["-v"]);
    assert!(!detached.contains("for branch"));
    assert!(detached.contains("for revision stable"));
}

/// Reject malformed selectors and support root-relative wildcards with zero or several directories.
#[test]
fn file_selectors_have_explicit_portable_semantics() {
    let selector = FileSelector::new(&[
        "src/**/*.rs".into(),
        "registry/*.txt".into(),
        "one/?.xml".into(),
    ])
    .unwrap();
    for path in [
        "src/a.rs",
        "src/nested/a.rs",
        "src/a/b/c.rs",
        "registry/oids.txt",
        "one/é.xml",
    ] {
        assert!(selector.matches(Path::new(path)), "{path}");
    }
    for path in [
        "else/src/a.rs",
        "registry/deep/a.txt",
        "one/ab.xml",
        "src/a.rs.bak",
    ] {
        assert!(!selector.matches(Path::new(path)), "{path}");
    }
    for pattern in ["", "../src/*", "/absolute/*", "src/a**b", "src//*.rs"] {
        assert!(FileSelector::new(&[pattern.into()]).is_err(), "{pattern}");
    }
    assert!(FileSelector::new(&[]).is_err());
}

/// Report no changes when committed local and stable snapshots are identical.
#[test]
fn identical_versions_produce_an_empty_plan() {
    let repo = fixture();
    repo.git(&["branch", "-f", "stable", "HEAD"]);
    let plan = plan(&repo, CONFIG).unwrap();
    assert!(plan.changes.is_empty());
    assert!(plan.mappings.is_empty());
}

/// Compute all changes before printing and leave stdout empty when any record merge conflicts.
#[test]
fn late_conflicts_produce_no_partial_cli_report() {
    let repo = fixture();
    repo.write("registry/oids.txt", "1.1 -- base = changed\n1.2 -- local\n");
    repo.commit();
    repo.git(&["checkout", "stable"]);
    repo.write(
        "registry/oids.txt",
        "1.1 -- base = different\n1.2 -- stable\n1.3 -- more\n",
    );
    repo.commit();
    repo.git(&["checkout", "local"]);
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&repo.root)
        .args(["merge", "--dry-run"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("conflicting edits"));
}

/// Skip local record-file deletions even when stable edits the file and references remain.
#[test]
fn locally_deleted_record_files_are_ignored() {
    let repo = fixture();
    fs::remove_file(repo.root.join("registry/oids.txt")).unwrap();
    repo.commit();
    let out = plan(&repo, CONFIG).unwrap();
    assert_eq!(out.record_files, 2);
    assert_eq!(out.mappings.len(), 1);
    assert!(
        out.changes
            .iter()
            .all(|change| change.path != Path::new("registry/oids.txt")
                && change.path != Path::new("src/references.rs"))
    );
    assert!(!repo.root.join("registry/oids.txt").exists());
}

/// Restrict processing to an explicitly selected profile even when another profile is unconfigured.
#[test]
fn optional_profile_selection_limits_the_plan() {
    let repo = fixture();
    let config: Configuration =
        toml::from_str(&(CONFIG.to_owned() + "\n[profiles.unused]\npattern='x'\n")).unwrap();
    let git = GitRepository::discover(&repo.root).unwrap();
    assert!(plan_merge(&git, &config, "stable", None).is_err());
    assert!(plan_merge(&git, &config, "stable", Some("oids")).is_ok());
}

/// Reject stale HEAD and mismatched file snapshots before any application writes.
#[test]
fn plan_application_rejects_stale_inputs() {
    let repo = fixture();
    let mut out = plan(&repo, CONFIG).unwrap();
    out.changes[0].original = Some("incorrect original".into());
    assert!(
        validate_plan(&GitRepository::discover(&repo.root).unwrap(), &out)
            .unwrap_err()
            .contains("differs")
    );
    let out = plan(&repo, CONFIG).unwrap();
    repo.commit();
    assert!(
        apply_plan(&GitRepository::discover(&repo.root).unwrap(), &out)
            .unwrap_err()
            .contains("HEAD changed")
    );
    assert!(repo.git(&["status", "--porcelain"]).stdout.is_empty());
}

/// Keep source-scoped mappings separate and leave stable-only files to Git.
#[test]
fn plan_combines_records_and_only_local_reference_edits() {
    let repo = fixture();
    let out = plan(&repo, CONFIG).unwrap();
    assert_eq!(out.mappings.len(), 2);
    assert_eq!(out.changes.len(), 3);
    assert_eq!(out.record_files, 3);
    let changes: std::collections::BTreeMap<_, _> = out
        .changes
        .iter()
        .map(|c| (c.path.to_str().unwrap(), c))
        .collect();
    assert_eq!(
        changes["registry/oids.txt"].content,
        "1.1 -- base\n1.2 -- stable\n1.3 -- more\n1.4 -- local\n"
    );
    assert_eq!(
        changes["registry/nested/other.txt"].content,
        "1.1 -- other-base\n1.2 -- stable-other\n1.3 -- local-other\n"
    );
    assert!(!changes.contains_key("registry/empty.txt"));
    assert!(!changes.contains_key("registry/stable-only.txt"));
    assert!(!changes.contains_key("registry/stable-edited.txt"));
    assert_eq!(changes["src/references.rs"].kind, FileKind::Reference);
    assert_eq!(
        changes["src/references.rs"].content,
        "let old = \"1.1\";\nlet new = (\"1.4\", \"1.4\");\n"
    );
    assert_eq!(changes["src/references.rs"].reference_edits.len(), 2);
    assert!(!changes.contains_key("registry/local-only.txt"));
    assert!(repo.git(&["status", "--porcelain"]).stdout.is_empty());
}

/// Count multiline additions and renumbered records once each, independently of diff line counts.
#[test]
fn record_counts_use_whole_records() {
    let repo = TestRepository::new();
    let config = r#"
[profiles.messages]
files=['messages.txt']
pattern='(?m)^(?<number>[0-9]+) -- (?<name>[a-z]+)\n(?:  [^\n]*\n)*'
"#;
    repo.write("messages.txt", "1 -- base\n  base body\n");
    repo.commit();
    repo.git(&["checkout", "-b", "stable"]);
    repo.write(
        "messages.txt",
        "1 -- base\n  base body\n2 -- stable\n  stable body\n3 -- more\n  more body\n",
    );
    repo.commit();
    repo.git(&["checkout", "local"]);
    repo.write(
        "messages.txt",
        "1 -- base\n  base body\n2 -- local\n  local body\n",
    );
    repo.commit();
    let out = plan(&repo, config).unwrap();
    assert_eq!(out.changes.len(), 1);
    assert_eq!(out.changes[0].updated_records, 3);
    assert!(
        out.changes[0]
            .content
            .contains("4 -- local\n  local body\n")
    );
}

/// Skip unchanged binary reference candidates and reject locally modified ones.
#[test]
fn reference_candidates_require_utf8_only_when_locally_changed() {
    let repo = TestRepository::new();
    let path = "src/binary.rs";
    repo.write("src/references.rs", "let old = \"1.1\";\n");
    fs::write(repo.root.join(path), [0, 0xff]).unwrap();
    repo.write("registry/oids.txt", "1.1 -- base\n");
    repo.commit();
    repo.git(&["checkout", "-b", "stable"]);
    repo.write("registry/oids.txt", "1.1 -- base\n1.2 -- stable\n");
    repo.commit();
    repo.git(&["checkout", "local"]);
    repo.write("registry/oids.txt", "1.1 -- base\n1.2 -- local\n");
    repo.write("src/references.rs", "let new = \"1.2\";\n");
    repo.commit();

    let out = plan(&repo, CONFIG).unwrap();
    assert_eq!(out.changes.len(), 2);
    assert!(out.changes.iter().any(|change| {
        change.path == Path::new("src/references.rs") && change.content == "let new = \"1.3\";\n"
    }));

    fs::write(repo.root.join(path), [0, 0xfe]).unwrap();
    repo.commit();
    let error = plan(&repo, CONFIG).unwrap_err();
    assert!(
        error.contains("binary.rs") && error.contains("utf-8"),
        "{error}"
    );
}

/// Allow deletions of referencing files and preserve eligible edits in a surviving local copy.
#[test]
fn reference_deletions_are_allowed() {
    let repo = fixture();
    let path = "src/references.rs";
    repo.git(&["checkout", "stable"]);
    repo.git(&["rm", "--", path]);
    repo.commit();
    repo.git(&["checkout", "local"]);

    let out = plan(&repo, CONFIG).unwrap();
    let change = out
        .changes
        .iter()
        .find(|change| change.path == Path::new(path))
        .unwrap();
    assert_eq!(change.reference_edits.len(), 2);

    repo.git(&["rm", "--", path]);
    repo.commit();
    let out = plan(&repo, CONFIG).unwrap();
    assert!(
        out.changes
            .iter()
            .all(|change| change.path != Path::new(path))
    );
}

/// Refuse detected referencing-file renames rather than counting moved lines as new references.
#[test]
fn reference_renames_are_rejected() {
    let repo = fixture();
    // Retain base contents so Git can identify this as an exact rename.
    repo.write("src/references.rs", "let old = \"1.1\";\n");
    repo.git(&["mv", "src/references.rs", "src/moved.rs"]);
    repo.commit();
    assert!(plan(&repo, CONFIG).unwrap_err().contains("rename"));
}

/// Reject ambiguous ownership, record/reference overlap, and missing registries.
#[test]
fn unsafe_or_ambiguous_configurations_fail_before_application() {
    let repo = fixture();
    let duplicate =
        CONFIG.to_owned() + "\n[profiles.other]\nfiles=['registry/*.txt']\npattern='x'\n";
    assert!(
        plan(&repo, &duplicate)
            .unwrap_err()
            .contains("both profiles")
    );
    assert!(
        plan(&repo, &CONFIG.replace("src/**/*.rs", "registry/*.txt"))
            .unwrap_err()
            .contains("both records and references")
    );
    assert!(
        plan(
            &repo,
            &CONFIG.replace("registry='registry/oids.txt'", "registry='missing.txt'")
        )
        .unwrap_err()
        .contains("selected by its profile")
    );
}
