//! Tests for record recognition, named captures, byte spans, and validation.

use sequential_merge::{
    Profile,
    records::{Identity, ParsedFile, RecordPattern},
};

/// An OID record pattern capturing its dotted group, number, and name.
const OIDS: &str = concat!(
    r"(?m)^(?<group>(?:[0-9]+\.)+)(?<number>[0-9]+)",
    r"[\x20\t]+--[\x20\t]+(?<name>[A-Za-z0-9_-]+)[\x20\t]*(?:\r?\n|\z)"
);

/// A message record pattern including preceding comments and continuation lines.
const MESSAGES: &str = r"(?mx)
(?: ^[\x20\t]*\r?\n | ^[\x20\t]*\#[^\r\n]*\r?\n )*
^(?<name>[A-Z][A-Z0-9_]*?)_(?<number>[0-9]+)=
(?:[^\r\n]*\\\r?\n)*
(?:[^\r\n]*[^\\\r\n])?(?:\r?\n|\z)
";

/// Compile a named-capture profile using only named semantic captures.
fn pattern(text: &str) -> RecordPattern {
    Profile {
        pattern: text.into(),
        ..Default::default()
    }
    .record_pattern()
    .unwrap()
}

/// Verify that record spans and unmatched spans partition the original bytes.
fn assert_partition(file: &ParsedFile<'_>) {
    let mut spans: Vec<_> = file
        .records
        .iter()
        .map(|r| r.span.clone())
        .chain(file.unmatched.iter().cloned())
        .collect();
    spans.sort_by_key(|s| s.start);
    let mut cursor = 0;
    let mut rebuilt = String::new();
    for span in spans {
        assert_eq!(span.start, cursor);
        rebuilt.push_str(&file.source[span.clone()]);
        cursor = span.end;
    }
    assert_eq!(cursor, file.source.len());
    assert_eq!(rebuilt, file.source);
}

/// Reject retired capture names instead of silently losing record names or numbering.
#[test]
fn legacy_capture_names_report_their_replacements() {
    for (old, new) in [("identifier", "name"), ("sequence", "number")] {
        let error = Profile {
            pattern: format!("(?<{old}>[a-z0-9]+)"),
            ..Default::default()
        }
        .record_pattern()
        .err()
        .unwrap();
        assert_eq!(
            error,
            format!("capture {old:?} has been renamed to {new:?}")
        );
    }
}

/// Recognize both real OID groups while leaving headings and comments untouched.
#[test]
fn oid_examples_have_scoped_names_and_exact_spans() {
    let parser = pattern(OIDS);
    let source = include_str!("../examples/snippets.txt");
    let file = parser.parse(source).unwrap();
    assert_eq!(file.records.len(), 4);
    assert_eq!(file.records[0].group, "11.22.33.44.1.");
    assert_eq!(file.records[2].group, "11.22.33.44.2.");
    assert_eq!(file.records[0].identity, Identity::Explicit("some-oid"));
    let number = file.records[0].number.as_ref().unwrap();
    assert_eq!(&source[number.span.clone()], "10");
    assert_partition(&file);
}

/// Keep continuations, blank prefixes, and comments with their message records.
#[test]
fn message_examples_are_complete_blocks() {
    let parser = pattern(MESSAGES);
    let file = parser
        .parse(include_str!("../examples/snippets.txt"))
        .unwrap();
    assert_eq!(file.records.len(), 3);
    assert_eq!(
        file.records[0].identity,
        Identity::Explicit("MULTI_LINE_MESSAGE")
    );
    assert!(
        file.records[0]
            .text
            .ends_with(" Heres another line in it.\n")
    );
    assert!(
        file.records[2]
            .text
            .starts_with("\n# A comment\nCOMMENT_MSG_12=")
    );
    let updated = parser.renumber(&file.records[2], 15).unwrap();
    assert_eq!(
        updated,
        file.records[2]
            .text
            .replacen("COMMENT_MSG_12", "COMMENT_MSG_15", 1)
    );
    assert_partition(&file);
}

/// Preserve all associated physical lines and original CRLF bytes during renumbering.
#[test]
fn variable_length_records_preserve_crlf_and_padding() {
    let parser = pattern(MESSAGES);
    let source = format!(
        "unrelated header\r\n\r\n# first\r\n# second\r\nMESSAGE_001=start \\\r\n{}last\r\nfooter",
        "more \\\r\n".repeat(30)
    );
    let file = parser.parse(&source).unwrap();
    assert_eq!(file.records.len(), 1);
    assert!(
        file.records[0]
            .text
            .starts_with("\r\n# first\r\n# second\r\n")
    );
    assert_eq!(
        parser.renumber(&file.records[0], 8).unwrap(),
        file.records[0].text.replacen("001", "008", 1)
    );
    assert_partition(&file);
}

/// Match XML records across arbitrary line breaks and preserve unrelated header comments.
#[test]
fn multiline_xml_and_named_captures() {
    let parser = pattern(concat!(
        r"(?mx)(?:^\#[^\r\n]*\r?\n)*<oid>\s*(?<group>(?:[0-9]+\.)+)",
        r"(?<number>[0-9]+)\s*</oid>\s*<id>(?<name>[^<]+)</id>",
    ));
    let source =
        "# header\n\n# My favorite OID\n<oid>\n  1.2.3.4.10\n</oid>\n<id>some-oid</id>\nfooter\n";
    let file = parser.parse(source).unwrap();
    assert_eq!(file.records.len(), 1);
    assert_eq!(file.records[0].group, "1.2.3.4.");
    assert!(file.records[0].text.starts_with("# My favorite OID"));
    assert_eq!(
        parser.renumber(&file.records[0], 12).unwrap(),
        file.records[0].text.replace("4.10", "4.12")
    );
    assert_partition(&file);
}

/// Permit internal disorder but reject duplicate keys, duplicate numbers, and misplaced maxima.
#[test]
fn group_validation_uses_final_maximum() {
    let parser = pattern(OIDS);
    assert!(parser.parse("1.3 -- a\n1.1 -- b\n1.4 -- c\n").is_ok());
    assert!(parser.parse("1.1 -- same\n2.1 -- same\n").is_ok());
    for source in [
        "1.1 -- same\n1.2 -- same\n",
        "1.1 -- a\n1.01 -- b\n",
        "1.3 -- a\n1.1 -- b\n",
    ] {
        assert!(parser.parse(source).is_err(), "{source}");
    }
}

/// Support grouped, flat, numbered, and unnumbered lists with content-derived fallback keys.
#[test]
fn optional_named_captures_and_fallback_identity() {
    for (regex, source, count) in [
        (r"(?m)^(?<number>[0-9]+) .+$", "1 a\n2 b\n", 2),
        (r"(?m)^(?<group>[ab]): .+$", "a: same\nb: same\n", 2),
        (r"(?m)^item .+$", "item a\nitem b\n", 2),
    ] {
        let file = pattern(regex).parse(source).unwrap();
        assert_eq!(file.records.len(), count);
        assert_partition(&file);
    }
    let parser = pattern(r"(?m)^(?<group>[ab])-(?<number>[0-9]+)-.+$");
    let file = parser.parse("a-1-name\n").unwrap();
    assert_eq!(file.records[0].group, "a");
    assert_eq!(parser.renumber(&file.records[0], 2).unwrap(), "a-2-name");
    assert_eq!(
        file.records[0].identity,
        pattern(r"(?m)^(?<group>[ab])-(?<number>[0-9]+)-.+$")
            .parse("a-2-name\n")
            .unwrap()
            .records[0]
            .identity
    );
    assert!(
        pattern(r"(?m)^item .+$")
            .parse("item same\nitem same\n")
            .is_err()
    );
}

/// Reject invalid captures, zero-width records, overlaps, and number values outside u64.
#[test]
fn malformed_patterns_and_records_are_errors() {
    for regex in ["(", ".*"] {
        let profile = Profile {
            pattern: regex.into(),
            ..Default::default()
        };
        assert!(profile.record_pattern().is_err(), "{regex}");
    }
    for (regex, source) in [
        (r"\b", "text"),
        (r"^(?<group>a)?(?<number>[0-9]+)$", "1"),
        (r"^(?<name>a*)b$", "b"),
        (r"^(?<group>(?<number>[0-9]+))$", "1"),
        (r"^(?<number>(?<name>[0-9]+))$", "1"),
        (r"^(?<number>\d+)$", "١"),
        (r"^(?<number>[0-9]+)$", "18446744073709551616"),
    ] {
        assert!(pattern(regex).parse(source).is_err(), "{regex}: {source}");
    }
    let parser = pattern(r"^(?<number>[12]) (?<name>.+)$");
    let file = parser.parse("1 name").unwrap();
    assert!(parser.renumber(&file.records[0], 3).is_err());
}

/// Keep absolute UTF-8 byte offsets and unmatched contents when no records are recognized.
#[test]
fn unicode_offsets_and_empty_inputs() {
    let parser = pattern(OIDS);
    let source = "é header\n1.10 -- name\n";
    let file = parser.parse(source).unwrap();
    assert_eq!(file.records[0].span.start, "é header\n".len());
    assert_partition(&file);
    assert_partition(&parser.parse("").unwrap());
    assert_partition(&parser.parse("only unmatched text").unwrap());
}

/// Ensure the documented verbose OID pattern recognizes space-separated real examples.
#[test]
fn example_oid_configuration_recognizes_real_records() {
    let config: sequential_merge::Configuration =
        toml::from_str(include_str!("../examples/config.toml")).unwrap();
    let parser = config.profiles["oids"].record_pattern().unwrap();
    let parsed = parser
        .parse(include_str!("../examples/snippets.txt"))
        .unwrap();
    assert_eq!(parsed.records.len(), 4);
    assert_eq!(parsed.records[0].identity, Identity::Explicit("some-oid"));
}

/// Reject removed capture assignments and driver switches rather than silently ignoring them.
#[test]
fn configuration_rejects_removed_driver_fields_and_typos() {
    for field in [
        "section = 1",
        "sequence = 2",
        "number = 2",
        "resolve = false",
        "patern = 'x'",
    ] {
        let config = format!("[profiles.example]\npattern = 'x'\n{field}\n");
        assert!(
            toml::from_str::<sequential_merge::Configuration>(&config).is_err(),
            "{field}"
        );
    }
    let config: sequential_merge::Configuration =
        toml::from_str("[profiles.example]\npattern = '(?<group>a)(?<number>[0-9]+)(?<name>b)'\n")
            .unwrap();
    assert!(config.profiles["example"].record_pattern().is_ok());
}
