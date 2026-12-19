//! Tests for named reference-rule configuration and strict TOML validation.

// Imports

use sequential_merge::{Configuration, merge::Mapping, references::rewrite_references};

// Tests

/// Parse named reference tables and use them with the pure rewrite engine without file selection.
#[test]
fn named_reference_rules_are_scoped_and_executable() {
    let text = r#"
stable = 'upstream'
[profiles.oids]
files = ['registry/**/*.txt']
pattern = '(?<group>1\.2\.)(?<number>[0-9]+) -- (?<name>.+)'
[profiles.oids.references.src]
files = ['src/**/*.rs']
registry = 'registry/oids.txt'
pattern = '"${group}(?<number>${number})"'
[profiles.oids.references.config]
files = ['config/**/*.xml']
registry = 'registry/oids.txt'
pattern = '<oid>${group}(?<number>${number})</oid>'
"#;
    let config: Configuration = toml::from_str(text).unwrap();
    assert_eq!(config.stable.as_deref(), Some("upstream"));
    let profile = &config.profiles["oids"];
    assert_eq!(profile.files, ["registry/**/*.txt"]);
    assert_eq!(profile.references["src"].files, ["src/**/*.rs"]);
    let rules = profile.reference_rules("oids").unwrap();
    assert_eq!(
        rules.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
        ["oids.config", "oids.src"]
    );
    let mapping = Mapping {
        registry: "registry/oids.txt".into(),
        group: "1.2.".into(),
        name: Some("name".into()),
        old: 10,
        new: 12,
        old_spelling: "10".into(),
        new_spelling: "12".into(),
    };
    let out = rewrite_references(
        "\"1.2.10\" <oid>1.2.10</oid>",
        std::slice::from_ref(&(1..=1)),
        &rules,
        &[mapping],
    )
    .unwrap();
    assert_eq!(out.content, "\"1.2.12\" <oid>1.2.12</oid>");
}

/// Keep pattern-only configurations valid and reject unknown or malformed reference settings.
#[test]
fn optional_fields_and_invalid_reference_settings() {
    let config: Configuration = toml::from_str("[profiles.x]\npattern='x'\n").unwrap();
    assert!(config.stable.is_none());
    assert!(config.commit);
    assert!(!config.dry_run);
    assert_eq!(config.verbose, 0);
    for value in [true, false] {
        let config: Configuration =
            toml::from_str(&format!("commit={value}\n[profiles.x]\npattern=\"x\"\n")).unwrap();
        assert_eq!(config.commit, value);
    }
    assert!(
        toml::from_str::<Configuration>("commit=\"true\"\n[profiles.x]\npattern=\"x\"\n").is_err()
    );
    assert!(toml::from_str::<Configuration>("dry_run=true\n[profiles.x]\npattern='x'\n").is_err());
    assert!(config.profiles["x"].files.is_empty());
    assert!(
        config.profiles["x"]
            .reference_rules("x")
            .unwrap()
            .is_empty()
    );
    for field in ["filez=['x']", "files='x'", "pattern=1", "registry=1"] {
        let text = format!("[profiles.x]\npattern='x'\n[profiles.x.references.src]\n{field}\n");
        assert!(toml::from_str::<Configuration>(&text).is_err());
    }
    for fields in [
        "files=[]\nregistry='oids'\npattern='(?<number>${number})'",
        "files=['']\nregistry='oids'\npattern='(?<number>${number})'",
        "files=['src/*']\nregistry='../oids'\npattern='(?<number>${number})'",
        "files=['src/*']\nregistry='oids'\npattern='('",
        "files=['src/*']\nregistry='oids'\npattern='${number}'",
    ] {
        let text = format!("[profiles.x]\npattern='x'\n[profiles.x.references.src]\n{fields}\n");
        let config: Configuration = toml::from_str(&text).unwrap();
        let error = config.profiles["x"].reference_rules("x").unwrap_err();
        assert!(error.contains("x.src"), "{error}");
    }
    let config: Configuration = toml::from_str("[profiles.x]\nfiles=['']\npattern='x'\n").unwrap();
    assert!(config.profiles["x"].reference_rules("x").is_err());
}

/// Reject a backslash in a reference rule's registry path on every platform.
#[test]
fn reference_registry_paths_require_forward_slashes() {
    let text = r#"
[profiles.oids]
pattern = 'x'
[profiles.oids.references.src]
files = ['src/**/*.rs']
registry = 'registry\oids.txt'
pattern = '"${group}(?<number>${number})"'
"#;
    let config: Configuration = toml::from_str(text).unwrap();
    let error = config.profiles["oids"].reference_rules("oids").unwrap_err();
    assert_eq!(
        error,
        "rule \"oids.src\": use forward slashes (/) in the registry path"
    );
}
