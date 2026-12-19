//! End-to-end CLI tests for output, errors, and preservation of input files.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

/// A process-local counter for generating collision-resistant fixture directory names.
static NEXT: AtomicU64 = AtomicU64::new(0);

/// An isolated temporary directory holding CLI test fixtures.
struct TestDirectory {
    root: PathBuf,
}

// Clean up fixture files when a test directory goes out of scope.
impl Drop for TestDirectory {
    /// Remove disposable fixtures during normal test cleanup.
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

// Allocate temporary fixture directories and write their input files.
impl TestDirectory {
    /// Allocate an isolated fixture directory without requiring a Git repository.
    fn new() -> Self {
        for _ in 0..1000 {
            let root = std::env::temp_dir().join(format!(
                "sequential-merge-cli-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&root) {
                Ok(()) => return Self { root },
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create fixture directory: {e}"),
            }
        }
        panic!("cannot allocate fixture directory")
    }

    /// Write a fixture relative to the temporary directory.
    fn write(&self, path: &str, content: &str) {
        fs::write(self.root.join(path), content).unwrap();
    }
}

/// Inspect named multiline records through the CLI without changing either input file.
#[test]
fn inspect_file_is_read_only() {
    let r = TestDirectory::new();
    r.write("config.toml", include_str!("../examples/config.toml"));
    r.write("records.txt", include_str!("../examples/snippets.txt"));
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&r.root)
        .args([
            "inspect-file",
            "--config",
            "config.toml",
            "--profile",
            "messages",
            "records.txt",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let preview = String::from_utf8(output.stdout).unwrap();
    assert!(preview.contains("Matched records:  3"));
    assert!(preview.contains("MULTI_LINE_MESSAGE"));
    assert!(preview.contains("COMMENT_MSG"));
    assert_eq!(
        fs::read_to_string(r.root.join("records.txt")).unwrap(),
        include_str!("../examples/snippets.txt")
    );
    assert_eq!(
        fs::read_to_string(r.root.join("config.toml")).unwrap(),
        include_str!("../examples/config.toml")
    );
}

/// Produce a named-profile merge on stdout while preserving every input file.
#[test]
fn merge_file_command_is_read_only_and_reports_mappings() {
    let r = TestDirectory::new();
    r.write("config.toml", include_str!("../examples/config.toml"));
    for (name, text) in [
        ("base", "1.1 -- base\n"),
        ("local", "1.1 -- base\n1.2 -- local\n"),
        ("stable", "1.1 -- base\n1.2 -- stable\n"),
    ] {
        r.write(name, text);
    }
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&r.root)
        .args([
            "merge-file",
            "--config",
            "config.toml",
            "--profile",
            "oids",
            "base",
            "local",
            "stable",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        "1.1 -- base\n1.2 -- stable\n1.3 -- local\n"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("2 -> 3"));
    assert_eq!(
        fs::read_to_string(r.root.join("base")).unwrap(),
        "1.1 -- base\n"
    );
    assert_eq!(
        fs::read_to_string(r.root.join("local")).unwrap(),
        "1.1 -- base\n1.2 -- local\n"
    );
    assert_eq!(
        fs::read_to_string(r.root.join("stable")).unwrap(),
        "1.1 -- base\n1.2 -- stable\n"
    );
}

/// Report a record conflict before emitting any merged stdout content.
#[test]
fn merge_file_command_emits_no_partial_result_on_conflict() {
    let r = TestDirectory::new();
    r.write("config.toml", include_str!("../examples/config.toml"));
    r.write("base", "");
    r.write("local", "1.1 -- same\n");
    r.write("stable", "1.1  -- same\n");
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&r.root)
        .args([
            "merge-file",
            "--config",
            "config.toml",
            "--profile",
            "oids",
            "base",
            "local",
            "stable",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("different content"));
}

/// Check that each documented scenario produces the expected output and preserves its inputs.
#[test]
fn persistent_examples_match_expected_without_changing_inputs() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (directory, profile) in [
        ("oids", "oids"),
        ("messages", "messages"),
        ("xml-oids", "xml_oids"),
    ] {
        let paths: Vec<_> = ["base.txt", "local.txt", "stable.txt"]
            .iter()
            .map(|file| format!("examples/{directory}/{file}"))
            .collect();
        let before: Vec<_> = paths
            .iter()
            .map(|path| fs::read(root.join(path)).unwrap())
            .collect();
        let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(root)
            .args([
                "merge-file",
                "--config",
                "examples/config.toml",
                "--profile",
                profile,
            ])
            .args(&paths)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{directory}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            output.stdout,
            fs::read(root.join(format!("examples/{directory}/expected.txt"))).unwrap(),
            "{directory}"
        );
        for (path, original) in paths.iter().zip(before) {
            assert_eq!(fs::read(root.join(path)).unwrap(), original, "{path}");
        }
    }
}

/// Reject obsolete or unavailable commands before opening or modifying merge inputs.
#[test]
fn obsolete_and_unavailable_commands_are_rejected() {
    let dir = TestDirectory::new();
    dir.write("base", "1 base\n");
    dir.write("local", "1 base\n2 local\n");
    dir.write("stable", "1 base\n2 stable\n");
    for args in [
        vec![],
        vec!["--profile", "example", "base", "local", "stable"],
        vec!["git-driver", "base", "local", "stable"],
        vec!["inspect", "--profile", "example", "local"],
        vec![
            "merge-records",
            "--profile",
            "example",
            "base",
            "local",
            "stable",
        ],
        vec!["inspect-file", "--unknown", "local"],
        vec!["inspect-file", "--config"],
        vec!["inspect-file", "--profile"],
        vec!["inspect-file", "local"],
        vec!["inspect-file", "--profile", "example"],
        vec!["inspect-file", "--profile", "example", "base", "local"],
        vec!["merge-file", "--profile", "example", "base", "local"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&dir.root)
            .args(&args)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(output.stdout.is_empty());
        let diagnostic = String::from_utf8_lossy(&output.stderr);
        assert!(diagnostic.starts_with("sequential-merge: "));
        assert!(diagnostic.contains("Usage:"));
        assert!(diagnostic.ends_with('\n'));
        assert!(!diagnostic.ends_with("\n\n"));
    }
    assert_eq!(
        fs::read_to_string(dir.root.join("base")).unwrap(),
        "1 base\n"
    );
    assert_eq!(
        fs::read_to_string(dir.root.join("local")).unwrap(),
        "1 base\n2 local\n"
    );
    assert_eq!(
        fs::read_to_string(dir.root.join("stable")).unwrap(),
        "1 base\n2 stable\n"
    );
}

/// Keep file commands read-only when configuration, arguments, or input text are invalid.
#[test]
fn standalone_errors_preserve_inputs_and_emit_no_result() {
    let dir = TestDirectory::new();
    let original = "1.1 -- local\n";
    dir.write("base", "");
    dir.write("local", original);
    dir.write("stable", "1.1 -- stable\n");
    let cases = [
        ("[profiles.oids]\npattern='('\n", "local"),
        (include_str!("../examples/config.toml"), "missing-file"),
        ("[profiles.oids]\npattern='x'\nresolve=false\n", "local"),
        ("[profiles.other]\npattern='x'\n", "local"),
        ("not valid TOML", "local"),
    ];
    for (config, local) in cases {
        dir.write("config.toml", config);
        let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&dir.root)
            .args([
                "merge-file",
                "--config",
                "config.toml",
                "--profile",
                "oids",
                "base",
                local,
                "stable",
            ])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&output.stderr).starts_with("sequential-merge: "));
        assert!(output.stdout.is_empty());
        assert_eq!(
            fs::read_to_string(dir.root.join("local")).unwrap(),
            original
        );
    }
    dir.write("config.toml", include_str!("../examples/config.toml"));
    fs::write(dir.root.join("binary"), [0xff, 0xfe]).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&dir.root)
        .args([
            "inspect-file",
            "--config",
            "config.toml",
            "--profile",
            "oids",
            "binary",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(fs::read(dir.root.join("binary")).unwrap(), [0xff, 0xfe]);
}

/// Show help successfully without loading configuration, with no diagnostic output.
#[test]
fn help_exits_successfully_on_stdout() {
    let dir = TestDirectory::new();
    for option in ["--help", "-h"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&dir.root)
            .arg(option)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0));
        assert!(output.stderr.is_empty());
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(help.starts_with("Usage:"));
        assert!(help.contains("  Common options:\n"));
        for option in [
            "-c, --config",
            "-h, --help",
            "-p, --profile",
            "-v, --verbose",
        ] {
            assert_eq!(
                help.matches(option).count(),
                1,
                "{option} should appear once"
            );
        }
        assert!(help.contains("required for file commands, defaults to all for merge"));
        assert!(help.contains("repository root for merge; current directory otherwise"));
        assert!(
            help.ends_with(
                "\nExit status: 0 success, 1 operation failed, 2 incorrect invocation.\n"
            )
        );
        assert!(help.starts_with("Usage:\n    sequential-merge COMMAND [OPTIONS]"));
        assert!(help.contains("Place common and command-specific options after COMMAND."));
        assert!(help.contains("sequential-merge inspect-file [OPTIONS] FILE"));
        assert!(help.contains("sequential-merge merge-file [OPTIONS] BASE LOCAL STABLE"));
        assert!(help.contains("File commands (use the common options above)"));
        assert!(help.contains("  Additional merge command options:\n"));
        assert!(help.contains("BASE    File containing the common ancestor"));
        assert!(help.contains("Merge one file to stdout without changing any files"));
        for (flag, argument, description) in [
            ("-c, --config", "PATH", "Config file;"),
            ("-p, --profile", "NAME", "Profile to use;"),
            ("-s, --stable", "REV", "Stable revision;"),
        ] {
            let line = help
                .lines()
                .find(|line| line.trim_start().starts_with(flag))
                .unwrap();
            assert_eq!(line.find(flag), Some(6));
            assert_eq!(line.find(argument), Some(22));
            assert_eq!(line.find(description), Some(28));
        }
        for line in help
            .lines()
            .filter(|line| line.trim_start().starts_with("Default:"))
        {
            assert_eq!(line.find("Default:"), Some(30));
        }
    }
}

/// Show each command's own options without requiring config files or a Git repository.
#[test]
fn help_is_available_for_each_command() {
    let dir = TestDirectory::new();
    for command in ["inspect-file", "merge", "merge-file"] {
        for option in ["--help", "-h"] {
            let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
                .current_dir(&dir.root)
                .args([command, option])
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(0));
            assert!(output.stderr.is_empty());
            let help = String::from_utf8(output.stdout).unwrap();
            assert!(help.starts_with(&format!("Usage:\n    sequential-merge {command} [OPTIONS]")));
            assert_eq!(help.matches("sequential-merge ").count(), 1);
            assert!(help.contains("-c, --config"));
            assert!(help.contains("-h, --help"));
            assert!(help.contains("-p, --profile"));
            assert!(help.contains("-v, --verbose"));
            assert_eq!(help.contains("-G, --no-git-commit"), command == "merge");
            assert!(help.ends_with(
                "\nExit status: 0 success, 1 operation failed, 2 incorrect invocation.\n"
            ));
            assert_eq!(
                help.contains("  Positional parameters:"),
                command != "merge"
            );
            if command == "inspect-file" {
                assert!(help.contains("FILE    Registry file to inspect"));
                assert!(!help.contains("BASE    "));
            } else if command == "merge-file" {
                assert!(help.contains("BASE    File containing the common ancestor"));
                assert!(!help.contains("FILE    "));
            }
        }
    }
}

/// Execute both low-level commands with short options and preserve dash-prefixed input paths.
#[test]
fn short_options_work_for_file_commands() {
    let dir = TestDirectory::new();
    dir.write("config.toml", include_str!("../examples/config.toml"));
    for (name, content) in [
        ("-base", "1.1 -- base\n"),
        ("-local", "1.1 -- base\n1.2 -- local\n"),
        ("-stable", "1.1 -- base\n1.2 -- stable\n"),
    ] {
        dir.write(name, content);
    }
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&dir.root)
        .args([
            "inspect-file",
            "-c",
            "config.toml",
            "-p",
            "oids",
            "-v",
            "--",
            "-local",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("Matched records:  2"));
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&dir.root)
        .args([
            "merge-file",
            "-c",
            "config.toml",
            "-p",
            "oids",
            "--verbose",
            "--",
            "-base",
            "-local",
            "-stable",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"1.1 -- base\n1.2 -- stable\n1.3 -- local\n");
    for option in ["-c", "-p"] {
        let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&dir.root)
            .args(["inspect-file", option])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
    }
}

/// Display byte offsets, original numeric padding, and escaped record text without Rust wrappers.
#[test]
fn inspect_file_table_uses_utf8_byte_offsets_and_plain_fields() {
    let dir = TestDirectory::new();
    dir.write(
        "config.toml",
        "[profiles.example]\n\
         pattern='(?m)^(?<group>(?:[0-9]+\\.)+)(?<number>[0-9]+)\\t(?<name>[^\\r\\n]+)\\n'\n",
    );
    let source = "é intro\n1.2.0010\titem\n";
    dir.write("records.txt", source);
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&dir.root)
        .args([
            "inspect-file",
            "--config",
            "config.toml",
            "--profile",
            "example",
            "records.txt",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.stderr.is_empty());
    let preview = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<_> = preview.lines().collect();
    assert_eq!(
        lines[0],
        "Byte Start  Byte End  Group  Number  Name  Record"
    );
    let fields: Vec<_> = lines[2].split_whitespace().take(5).collect();
    assert_eq!(fields, ["9", "23", "1.2.", "0010", "item"]);
    assert!(lines[2].ends_with(r"1.2.0010\titem\n"));
    assert!(preview.ends_with("Matched records:  1\nUnmatched spans:  1\n"));
    assert_eq!(
        fs::read_to_string(dir.root.join("records.txt")).unwrap(),
        source
    );
}

/// Leave absent semantic fields blank, explain fallback identity, and count spans separately.
#[test]
fn inspect_file_table_handles_optional_fields_and_zero_records() {
    let dir = TestDirectory::new();
    dir.write(
        "config.toml",
        "[profiles.example]\npattern='(?m)^item[^\\r\\n]*\\n'\n",
    );
    for source in [
        "prefix\nitem\tvalue\\suffix\nsuffix\n",
        "only unmatched text",
        "",
    ] {
        dir.write("records.txt", source);
        let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
            .current_dir(&dir.root)
            .args([
                "inspect-file",
                "--config",
                "config.toml",
                "--profile",
                "example",
                "records.txt",
            ])
            .output()
            .unwrap();
        assert!(output.status.success());
        let preview = String::from_utf8(output.stdout).unwrap();
        let lines: Vec<_> = preview.lines().collect();
        if source.starts_with("prefix") {
            let start = lines[0].find("Group").unwrap();
            let end = lines[0].find("Record").unwrap();
            assert!(lines[2][start..end].trim().is_empty());
            assert!(lines[2].ends_with(r"item\tvalue\\suffix\n"));
            assert!(preview.contains("Matched records:  1\nUnmatched spans:  2\n"));
            assert!(preview.ends_with("Note: blank Name cells use content-derived identity.\n"));
        } else {
            assert_eq!(lines.len(), 5);
            assert!(preview.contains("Matched records:  0"));
            assert!(preview.contains(if source.is_empty() {
                "Unmatched spans:  0"
            } else {
                "Unmatched spans:  1"
            }));
            assert!(!preview.contains("Note:"));
        }
    }
}

/// Validate configured reference rules without applying them during explicit file commands.
#[test]
fn file_commands_validate_but_do_not_apply_reference_rules() {
    let dir = TestDirectory::new();
    let config = r#"
stable='stable'
[profiles.oids]
files=['registry/oids.txt']
pattern='(?m)^(?<group>1\.)(?<number>[0-9]+) -- (?<name>[^\n]+)\n'
[profiles.oids.references.src]
files=['src/**/*.rs']
registry='registry/oids.txt'
pattern='"${group}(?<number>${number})"'
"#;
    dir.write("config.toml", config);
    dir.write("base", "1.1 -- base\n");
    dir.write("local", "1.1 -- base\n1.2 -- local\n");
    dir.write("stable", "1.1 -- base\n1.2 -- stable\n");
    dir.write("refs.rs", "\"1.2\"\n");
    for command in ["inspect-file", "merge-file"] {
        let mut process = Command::new(env!("CARGO_BIN_EXE_sequential-merge"));
        process.current_dir(&dir.root).args([
            command,
            "--config",
            "config.toml",
            "--profile",
            "oids",
        ]);
        if command == "inspect-file" {
            process.arg("local");
        } else {
            process.args(["base", "local", "stable"]);
        }
        let output = process.output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("reference rules are not applied")
        );
        assert_eq!(
            fs::read_to_string(dir.root.join("refs.rs")).unwrap(),
            "\"1.2\"\n"
        );
        assert_eq!(
            fs::read_to_string(dir.root.join("local")).unwrap(),
            "1.1 -- base\n1.2 -- local\n"
        );
    }
    dir.write(
        "config.toml",
        &config.replace("(?<number>${number})", "${number}"),
    );
    let output = Command::new(env!("CARGO_BIN_EXE_sequential-merge"))
        .current_dir(&dir.root)
        .args([
            "inspect-file",
            "--config",
            "config.toml",
            "--profile",
            "oids",
            "local",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("oids.src"));
}
