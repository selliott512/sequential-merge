//! Tests for scoped reference fixups, changed-line eligibility, and safe replacement planning.

// The API deliberately accepts ranges rather than lists of individual line numbers.
#![allow(clippy::single_range_in_vec_init)]

// Imports

use sequential_merge::{
    merge::Mapping,
    references::{ReferenceRule, rewrite_references},
};

// Constants

/// A quoted OID reference template replacing only the number portion.
const QUOTED: &str = r#""${group}(?<number>${number})""#;

// Functions

/// Construct an explicit registry/group mapping with ordinary decimal spellings.
fn mapping(registry: &str, group: &str, old: u64, new: u64) -> Mapping {
    Mapping {
        registry: registry.into(),
        group: group.into(),
        name: None,
        old,
        new,
        old_spelling: old.to_string(),
        new_spelling: new.to_string(),
    }
}

/// Construct a named rule bound to one registry, without selecting files or accessing Git.
fn rule(name: &str, registry: &str, pattern: &str) -> ReferenceRule {
    ReferenceRule {
        name: name.into(),
        registry: registry.into(),
        pattern: pattern.into(),
    }
}

// Tests

/// Change original references exactly once even when replacement values are other mapping keys.
#[test]
fn chained_mappings_and_multiple_references_do_not_cascade() {
    let input = r#"All OIDs: "1.2.10", "1.2.11", "1.2.10"."#;
    let out = rewrite_references(
        input,
        &[1..=1],
        &[rule("src", "oids", QUOTED)],
        &[
            mapping("oids", "1.2.", 10, 11),
            mapping("oids", "1.2.", 11, 12),
        ],
    )
    .unwrap();
    assert_eq!(out.content, r#"All OIDs: "1.2.11", "1.2.12", "1.2.11"."#);
    assert_eq!(out.edits.len(), 3);
    for edit in &out.edits {
        assert_eq!(&input[edit.span.clone()], edit.original);
        assert_eq!(edit.line, 1);
        assert_eq!(edit.registry, "oids");
    }
}

/// Detect incompatible replacements and overlapping number spans before returning any result.
#[test]
fn conflicting_mappings_and_overlapping_rules_are_errors() {
    let input = "123";
    let first = rule("first", "one", r"(?<number>${number})3");
    let second = rule("second", "two", r"1(?<number>${number})");
    let error = rewrite_references(
        input,
        &[1..=1],
        &[first, second],
        &[mapping("one", "", 12, 45), mapping("two", "", 23, 67)],
    )
    .unwrap_err();
    assert!(error.contains("overlapping"));
    assert!(error.contains("first"));
    assert!(error.contains("second"));
    let maps = [mapping("oids", "", 10, 11), mapping("oids", "", 10, 12)];
    assert!(
        rewrite_references(
            "10",
            &[1..=1],
            &[rule("src", "oids", r"(?<number>${number})")],
            &maps
        )
        .is_err()
    );
    // A no-op mapping must not hide an ambiguous alternative meaning.
    let maps = [mapping("oids", "", 10, 10), mapping("oids", "", 10, 12)];
    assert!(
        rewrite_references(
            "10",
            &[1..=1],
            &[rule("src", "oids", r"(?<number>${number})")],
            &maps
        )
        .is_err()
    );
}

/// Preserve untouched lines and allow every reference on a changed line to be rewritten.
#[test]
fn eligibility_preserves_line_endings_and_unterminated_last_line() {
    let input = "existing \"1.2.10\"\r\nchanged \"1.2.10\" and \"1.2.10\"\r\nlast \"1.2.10\"";
    let out = rewrite_references(
        input,
        &[2..=3],
        &[rule("src", "oids", QUOTED)],
        &[mapping("oids", "1.2.", 10, 14)],
    )
    .unwrap();
    assert_eq!(
        out.content,
        "existing \"1.2.10\"\r\nchanged \"1.2.14\" and \"1.2.14\"\r\nlast \"1.2.14\""
    );
    assert_eq!(
        out.edits.iter().map(|e| e.line).collect::<Vec<_>>(),
        [2, 2, 3]
    );
}

/// Scope identical numeric references by registry and group while supporting multiple rules.
#[test]
fn explicit_registry_and_group_scope_select_correct_mappings() {
    let input = r#""1.2.10" "2.3.10" <oid>1.2.10</oid>"#;
    let rules = [
        rule("src", "oids", QUOTED),
        rule("xml", "other", r"<oid>${group}(?<number>${number})</oid>"),
    ];
    let maps = [
        mapping("oids", "1.2.", 10, 11),
        mapping("oids", "2.3.", 10, 12),
        mapping("other", "1.2.", 10, 99),
        mapping("ignored", "1.2.", 10, 77),
    ];
    let out = rewrite_references(input, &[1..=1], &rules, &maps).unwrap();
    assert_eq!(out.content, r#""1.2.11" "2.3.12" <oid>1.2.99</oid>"#);
    assert_eq!(out.edits.len(), 3);
}

/// Coalesce identical rule matches and return no edit for an unchanged allocation.
#[test]
fn identical_matches_are_coalesced_and_noops_are_omitted() {
    let input = "\"1.2.10\"";
    let rules = [
        rule("first", "oids", QUOTED),
        rule("second", "oids", QUOTED),
    ];
    let map = mapping("oids", "1.2.", 10, 12);
    let out = rewrite_references(input, &[1..=1], &rules, &[map.clone(), map]).unwrap();
    assert_eq!(out.content, "\"1.2.12\"");
    assert_eq!(out.edits.len(), 1);
    let out =
        rewrite_references(input, &[1..=1], &rules, &[mapping("oids", "1.2.", 10, 10)]).unwrap();
    assert_eq!(out.content, input);
    assert!(out.edits.is_empty());
}

/// Reject invalid templates, empty or missing captures, and incorrect captured number values.
#[test]
fn invalid_patterns_fail_conservatively() {
    let map = mapping("oids", "", 10, 12);
    for template in [
        r"(${number}",
        r"${unknown}(?<number>${number})",
        r"${identifier}(?<number>${number})",
        r"${sequence}(?<number>${number})",
        r"(?<sequence>${number})",
        r"${number",
        r"${number}",
        r"(?<number>[0-9]+)",
        r"(?<number>${number})?",
    ] {
        assert!(
            rewrite_references(
                "110",
                &[1..=1],
                &[rule("bad", "oids", template)],
                std::slice::from_ref(&map)
            )
            .is_err(),
            "{template}"
        );
    }
    for template in [r"(?<number>[0-9])${number}", r"(?<number>x)?${number}"] {
        assert!(
            rewrite_references(
                "110",
                &[1..=1],
                &[rule("bad", "oids", template)],
                std::slice::from_ref(&map)
            )
            .is_err(),
            "{template}"
        );
    }
    // Invalid templates are still rejected when there are no mappings or changed lines.
    assert!(rewrite_references("", &[], &[rule("bad", "oids", "(")], &[]).is_err());
}

/// Reject zero, reversed, or out-of-file ranges while normalizing valid overlap and ordering.
#[test]
fn line_ranges_are_validated_and_normalized() {
    let rules = [rule("src", "oids", QUOTED)];
    let maps = [mapping("oids", "1.2.", 10, 12)];
    let input = "\"1.2.10\"\n\"1.2.10\"\n\"1.2.10\"\n";
    let out = rewrite_references(input, &[3..=3, 1..=2, 2..=3], &rules, &maps).unwrap();
    assert_eq!(out.edits.len(), 3);
    assert_eq!(out.content, "\"1.2.12\"\n\"1.2.12\"\n\"1.2.12\"\n");
    for range in [0..=1, 4..=4, std::ops::RangeInclusive::new(3, 2)] {
        assert!(rewrite_references(input, &[range], &rules, &maps).is_err());
    }
    assert!(rewrite_references("", &[1..=1], &rules, &maps).is_err());
}

/// Apply merge mappings to changed reference lines and preserve existing references.
#[test]
fn merge_engine_mappings_drive_reference_fixups() {
    let config: sequential_merge::Configuration =
        toml::from_str(include_str!("../examples/config.toml")).unwrap();
    let merged = sequential_merge::merge::merge_records(
        "registry/oids.txt",
        &config.profiles["oids"].record_pattern().unwrap(),
        sequential_merge::merge::RecordInputs {
            base: include_str!("../examples/oids/base.txt"),
            local: include_str!("../examples/oids/local.txt"),
            stable: include_str!("../examples/oids/stable.txt"),
        },
    )
    .unwrap();
    let input =
        "existing \"11.22.33.44.1.12\"\nlocal \"11.22.33.44.1.12\" and \"11.22.33.44.2.12\"\n";
    let out = rewrite_references(
        input,
        &[2..=2],
        &[rule("oids.src", "registry/oids.txt", QUOTED)],
        &merged.mappings,
    )
    .unwrap();
    assert_eq!(
        out.content,
        "existing \"11.22.33.44.1.12\"\nlocal \"11.22.33.44.1.14\" and \"11.22.33.44.2.13\"\n"
    );
    assert_eq!(out.edits.len(), 2);
}

/// Support flat groups and explicit name constraints without interpreting them as regex code.
#[test]
fn name_literals_and_flat_groups_are_supported() {
    let mut map = mapping("messages", "", 10, 14);
    map.name = Some("name[one]+".into());
    let rule = rule("messages", "messages", r"${name}_(?<number>${number})\b");
    let out = rewrite_references("name[one]+_10 other_10", &[1..=1], &[rule], &[map]).unwrap();
    assert_eq!(out.content, "name[one]+_14 other_10");
    assert_eq!(out.edits[0].name.as_deref(), Some("name[one]+"));
    let error = rewrite_references(
        "other_10",
        &[1..=1],
        &[self::rule(
            "messages",
            "messages",
            r"${name}_(?<number>${number})",
        )],
        &[mapping("messages", "", 10, 14)],
    )
    .unwrap_err();
    assert!(error.contains("explicit record name"));
}

/// Return original text unchanged when there are no eligible lines, rules, mappings, or matches.
#[test]
fn no_work_preserves_original_content() {
    let rules = [rule("src", "oids", QUOTED)];
    let maps = [mapping("oids", "1.2.", 10, 12)];
    let input = "\"1.2.10\"\n";
    for (lines, rules, maps) in [
        (vec![], rules.as_slice(), maps.as_slice()),
        (vec![1..=1], [].as_slice(), maps.as_slice()),
        (vec![1..=1], rules.as_slice(), [].as_slice()),
    ] {
        let out = rewrite_references(input, &lines, rules, maps).unwrap();
        assert_eq!(out.content, input);
        assert!(out.edits.is_empty());
    }
    let out = rewrite_references("other text", &[1..=1], &rules, &maps).unwrap();
    assert_eq!(out.content, "other text");
    assert!(out.edits.is_empty());
    assert_eq!(rewrite_references("", &[], &[], &[]).unwrap().content, "");
}

/// Keep original number padding and reject malformed public mapping values.
#[test]
fn number_spellings_are_preserved_and_validated() {
    let mut map = mapping("oids", "1.2.", 10, 12);
    map.old_spelling = "0010".into();
    map.new_spelling = "0012".into();
    let out = rewrite_references(
        "\"1.2.0010\" \"1.2.10\"",
        &[1..=1],
        &[rule("src", "oids", QUOTED)],
        std::slice::from_ref(&map),
    )
    .unwrap();
    assert_eq!(out.content, "\"1.2.0012\" \"1.2.10\"");
    for spelling in ["", "13", "١٢", "18446744073709551616", "x"] {
        map.new_spelling = spelling.into();
        assert!(
            rewrite_references(
                "\"1.2.0010\"",
                &[1..=1],
                &[rule("src", "oids", QUOTED)],
                std::slice::from_ref(&map)
            )
            .is_err()
        );
    }
}

/// Substitute mapping placeholders only once even when literal values contain token-like text.
#[test]
fn placeholder_values_are_escaped_without_recursive_expansion() {
    let map = mapping("oids", "x[.]${number}.", 10, 12);
    let input = "\"x[.]${number}.10\" \"xAx10\"";
    let out = rewrite_references(input, &[1..=1], &[rule("src", "oids", QUOTED)], &[map]).unwrap();
    assert_eq!(out.content, "\"x[.]${number}.12\" \"xAx10\"");
}

/// Reuse consumed boundary characters so adjacent references on one line are all found.
#[test]
fn shared_delimiter_boundaries_do_not_skip_adjacent_references() {
    let rule = rule(
        "list",
        "oids",
        r"(?:\A|[^0-9.])${group}(?<number>${number})(?:[^0-9.]|\z)",
    );
    let input = "1.2.10,1.2.10,1.2.10; not 1.2.100 or 91.2.10";
    let out =
        rewrite_references(input, &[1..=1], &[rule], &[mapping("oids", "1.2.", 10, 12)]).unwrap();
    assert_eq!(out.content, "1.2.12,1.2.12,1.2.12; not 1.2.100 or 91.2.10");
    assert_eq!(out.edits.len(), 3);
}

/// Keep Unicode source offsets in bytes and prevent reference patterns from consuming other lines.
#[test]
fn unicode_offsets_and_line_boundaries_are_preserved() {
    let input = "é \"1.2.10\"\n\"1.2.10\"\n";
    let out = rewrite_references(
        input,
        &[1..=1],
        &[rule("src", "oids", QUOTED)],
        &[mapping("oids", "1.2.", 10, 12)],
    )
    .unwrap();
    assert_eq!(out.edits[0].span, 8..10);
    assert_eq!(&input[out.edits[0].span.clone()], "10");
    assert_eq!(out.content, "é \"1.2.12\"\n\"1.2.10\"\n");
    let rule = rule(
        "multiline",
        "oids",
        r#"(?s)${group}(?<number>${number})"\n""#,
    );
    let out =
        rewrite_references(input, &[1..=2], &[rule], &[mapping("oids", "1.2.", 10, 12)]).unwrap();
    assert_eq!(out.content, input);
}

/// Keep whitespace in expanded group and name placeholders literal under verbose regex mode.
#[test]
fn verbose_templates_preserve_placeholder_whitespace() {
    let template = rule(
        "src",
        "oids",
        r"(?x) \[\[\$ ${group} (?<number>${number}) \x20 ${name} \]\]",
    );
    for (group, name) in [("Team\t", "Red Fox"), ("Team ", "Red\u{a0}Fox")] {
        let mut renamed = mapping("oids", group, 2, 3);
        renamed.name = Some(name.into());
        let unchanged = format!("[[$Team2 {name}]] [[${group}2 RedFox]]");
        let input = format!("[[${group}2 {name}]] {unchanged}");
        let output = rewrite_references(
            &input,
            &[1..=1],
            std::slice::from_ref(&template),
            &[renamed],
        )
        .unwrap();
        assert_eq!(output.content, format!("[[${group}3 {name}]] {unchanged}"));
        assert_eq!(output.edits.len(), 1);
    }
}
