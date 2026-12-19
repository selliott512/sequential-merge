//! Read-only Git integration tests for snapshots and reference eligibility.

// Imports

use common::TestRepository;
use sequential_merge::{
    Configuration,
    git::GitRepository,
    merge::{RecordInputs, merge_records},
    references::rewrite_references,
};
use std::{fs, path::Path};

/// Shared repository fixtures for integration testing.
mod common;

// Tests

/// Find real changed lines and apply configured rules with real record-merge mappings.
#[test]
fn configuration_snapshots_and_reference_rewriting_work_together() {
    let repo = TestRepository::new();
    repo.write("oids", "1.1 -- base\n");
    repo.write("src/refs.rs", "let old = \"1.2\";\n");
    let base = repo.commit();
    repo.git(&["checkout", "-b", "stable"]);
    repo.write("oids", "1.1 -- base\n1.2 -- stable\n");
    repo.commit();
    repo.git(&["checkout", "local"]);
    repo.write("oids", "1.1 -- base\n1.2 -- local\n");
    repo.write("src/refs.rs", "let old = \"1.2\";\nlet new = \"1.2\";\n");
    let local = repo.commit();
    let git = GitRepository::discover(&repo.root.join("src")).unwrap();
    assert_eq!(
        git.root().canonicalize().unwrap(),
        repo.root.canonicalize().unwrap()
    );
    let config: Configuration = toml::from_str(
        r#"
stable='stable'
[profiles.oids]
files=['oids']
pattern='(?m)^(?<group>1\.)(?<number>[0-9]+) -- (?<name>[^\n]+)\n'
[profiles.oids.references.src]
files=['src/**/*.rs']
registry='oids'
pattern='"${group}(?<number>${number})"'
"#,
    )
    .unwrap();
    let revisions = git.revisions(config.stable.as_deref().unwrap()).unwrap();
    assert_eq!(revisions.base, base);
    assert_eq!(revisions.local, local);
    let profile = &config.profiles["oids"];
    let path = Path::new("oids");
    let b = git
        .read_file_at_commit(&revisions.base, path)
        .unwrap()
        .unwrap();
    let l = git
        .read_file_at_commit(&revisions.local, path)
        .unwrap()
        .unwrap();
    let s = git
        .read_file_at_commit(&revisions.stable, path)
        .unwrap()
        .unwrap();
    let merged = merge_records(
        "oids",
        &profile.record_pattern().unwrap(),
        RecordInputs {
            base: &b,
            local: &l,
            stable: &s,
        },
    )
    .unwrap();
    let source = git
        .read_file_at_commit(&revisions.local, Path::new("src/refs.rs"))
        .unwrap()
        .unwrap();
    let eligible = git
        .changed_local_lines(&revisions, Path::new("src/refs.rs"))
        .unwrap();
    assert_eq!(eligible, vec![std::ops::RangeInclusive::new(2, 2)]);
    let rewritten = rewrite_references(
        &source,
        &eligible,
        &profile.reference_rules("oids").unwrap(),
        &merged.mappings,
    )
    .unwrap();
    assert_eq!(
        rewritten.content,
        "let old = \"1.2\";\nlet new = \"1.3\";\n"
    );
    assert_eq!(
        repo.git(&["rev-parse", "HEAD"]).stdout,
        format!("{local}\n").as_bytes()
    );
    assert!(repo.git(&["status", "--porcelain"]).stdout.is_empty());
}

/// Detect changed lines and missing files using committed contents.
#[test]
fn line_ranges_use_committed_local_coordinates() {
    let repo = TestRepository::new();
    repo.write("refs", "one\r\ntwo\r\nthree\r\nfour\r\nfive");
    repo.write("deleted", "gone\n");
    repo.write("empty", "");
    repo.write("onlydelete", "one\ntwo\nthree\n");
    repo.commit();
    repo.git(&["branch", "stable"]);
    repo.write(
        "refs",
        "one\r\nchanged\r\nthree\r\ninserted\r\nfour\r\nfive",
    );
    repo.write("new", "first\nsecond");
    repo.write("onlydelete", "one\nthree\n");
    fs::remove_file(repo.root.join("deleted")).unwrap();
    repo.commit();
    let git = GitRepository::discover(&repo.root).unwrap();
    let revisions = git.revisions("stable").unwrap();
    repo.write("refs", "uncommitted and unrelated");
    repo.git(&["add", "refs"]);
    let staged_before = repo.git(&["diff", "--cached"]).stdout;
    let ranges = git
        .changed_local_lines(&revisions, Path::new("refs"))
        .unwrap();
    assert_eq!(
        ranges,
        vec![
            std::ops::RangeInclusive::new(2, 2),
            std::ops::RangeInclusive::new(4, 4)
        ]
    );
    assert_eq!(
        git.changed_local_lines(&revisions, Path::new("new"))
            .unwrap(),
        vec![std::ops::RangeInclusive::new(1, 2)]
    );
    assert!(
        git.changed_local_lines(&revisions, Path::new("deleted"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        git.read_file_at_commit(&revisions.local, Path::new("empty"))
            .unwrap()
            .as_deref(),
        Some("")
    );
    assert_eq!(
        git.read_file_at_commit(&revisions.local, Path::new("absent"))
            .unwrap(),
        None
    );
    assert_eq!(
        fs::read_to_string(repo.root.join("refs")).unwrap(),
        "uncommitted and unrelated"
    );
    assert!(
        git.changed_local_lines(&revisions, Path::new("onlydelete"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(repo.git(&["diff", "--cached"]).stdout, staged_before);
    repo.git(&["config", "diff.external", "definitely-not-a-real-command"]);
    assert_eq!(
        git.changed_local_lines(&revisions, Path::new("refs"))
            .unwrap(),
        ranges
    );
}

/// Treat spaces and wildcard characters in explicit paths literally rather than as path selectors.
#[test]
fn literal_paths_and_invalid_revisions_are_checked() {
    let repo = TestRepository::new();
    let name = if cfg!(unix) {
        "name * with\nnewline.txt"
    } else {
        "name with space.txt"
    };
    repo.write(name, "old\n");
    repo.commit();
    repo.git(&["branch", "stable"]);
    repo.write(name, "new\n");
    repo.commit();
    let git = GitRepository::discover(&repo.root).unwrap();
    let revisions = git.revisions("stable").unwrap();
    assert_eq!(
        git.read_file_at_commit(&revisions.local, Path::new(name))
            .unwrap()
            .as_deref(),
        Some("new\n")
    );
    assert_eq!(
        git.changed_local_lines(&revisions, Path::new(name))
            .unwrap(),
        vec![std::ops::RangeInclusive::new(1, 1)]
    );
    assert!(git.revisions("missing-branch").is_err());
    assert!(git.revisions("--help").is_err());
    assert!(git.read_file_at_commit("HEAD", Path::new(name)).is_err());
    assert!(
        git.read_file_at_commit(&revisions.local, Path::new("../escape"))
            .is_err()
    );
}

/// Refuse unrelated histories and multiple best merge bases instead of selecting one arbitrarily.
#[test]
fn missing_and_multiple_merge_bases_are_errors() {
    let repo = TestRepository::new();
    repo.write("file", "base\n");
    let base = repo.commit();
    repo.git(&["branch", "stable"]);
    let tree = String::from_utf8(repo.git(&["rev-parse", "HEAD^{tree}"]).stdout).unwrap();
    let tree = tree.trim();
    let left = String::from_utf8(
        repo.git(&["commit-tree", tree, "-p", &base, "-m", "left"])
            .stdout,
    )
    .unwrap();
    let right = String::from_utf8(
        repo.git(&["commit-tree", tree, "-p", &base, "-m", "right"])
            .stdout,
    )
    .unwrap();
    let left = left.trim();
    let right = right.trim();
    let a = String::from_utf8(
        repo.git(&["commit-tree", tree, "-p", left, "-p", right, "-m", "a"])
            .stdout,
    )
    .unwrap();
    let b = String::from_utf8(
        repo.git(&["commit-tree", tree, "-p", right, "-p", left, "-m", "b"])
            .stdout,
    )
    .unwrap();
    repo.git(&["update-ref", "refs/heads/local", a.trim()]);
    repo.git(&["update-ref", "refs/heads/stable", b.trim()]);
    let git = GitRepository::discover(&repo.root).unwrap();
    assert!(git.revisions("stable").unwrap_err().contains("found 2"));
    let unrelated =
        String::from_utf8(repo.git(&["commit-tree", tree, "-m", "unrelated"]).stdout).unwrap();
    repo.git(&["update-ref", "refs/heads/stable", unrelated.trim()]);
    assert!(
        git.revisions("stable")
            .unwrap_err()
            .contains("no merge base")
    );
}

/// Reject symlink and non-UTF-8 snapshot inputs without reading their working-tree targets.
#[test]
fn unsupported_snapshot_inputs_are_rejected() {
    let repo = TestRepository::new();
    fs::write(repo.root.join("binary"), [0xff, 0xfe]).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("binary", repo.root.join("link")).unwrap();
    repo.commit();
    repo.git(&["branch", "stable"]);
    let git = GitRepository::discover(&repo.root).unwrap();
    let revisions = git.revisions("stable").unwrap();
    assert!(
        git.read_file_at_commit(&revisions.local, Path::new("binary"))
            .is_err()
    );
    #[cfg(unix)]
    assert!(
        git.read_file_at_commit(&revisions.local, Path::new("link"))
            .is_err()
    );
}
