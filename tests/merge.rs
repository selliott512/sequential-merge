//! Tests for three-way record merging, renumbering, and conflict detection.

use sequential_merge::{
    Profile,
    merge::{MergedFile, RecordInputs, merge_records},
    records::RecordPattern,
};

/// A grouped numbered-record pattern used by the three-way merge fixtures.
const RECORDS: &str =
    r"(?m)^(?<group>[ab])-(?<number>[0-9]+)-(?<name>[A-Za-z_]+)=[^\r\n]*(?:\r?\n|\z)";

/// Compile record recognition rules using only named semantic captures.
fn pattern(regex: &str) -> RecordPattern {
    Profile {
        pattern: regex.into(),
        ..Default::default()
    }
    .record_pattern()
    .unwrap()
}

/// Merge a fixture file with semantic base, local, and stable inputs.
fn merge(base: &str, local: &str, stable: &str) -> Result<MergedFile, String> {
    merge_records(
        "registry.txt",
        &pattern(RECORDS),
        RecordInputs {
            base,
            local,
            stable,
        },
    )
}

/// Merge overlapping additions independently within each group and return scoped mappings.
#[test]
fn appends_are_numbered_by_group_with_explicit_roles() {
    let out = merge(
        "a-1-base=x\nb-1-base=x\n",
        "a-1-base=x\na-2-local=x\nb-1-base=x\nb-2-local=x\n",
        "a-1-base=x\na-2-stable=x\na-3-more=x\nb-1-base=x\nb-2-stable=x\n",
    )
    .unwrap();
    assert_eq!(
        out.content,
        "a-1-base=x\na-2-stable=x\na-3-more=x\na-4-local=x\nb-1-base=x\nb-2-stable=x\nb-3-local=x\n"
    );
    assert_eq!(out.mappings.len(), 2);
    assert_eq!(out.mappings[0].registry, "registry.txt");
    assert_eq!(out.mappings[0].group, "a");
    assert_eq!(out.mappings[0].name.as_deref(), Some("local"));
    assert_eq!((out.mappings[0].old, out.mappings[0].new), (2, 4));
}

/// Exercise every existing-record edit/deletion combination while both files differ.
#[test]
fn three_way_existing_record_decision_table() {
    let original = "a-1-target=original\n";
    let edited = "a-1-target=changed\n";
    let differently = "a-1-target=other\n";
    for (left, right, expected) in [
        (original, original, Some(original)),
        (edited, original, Some(edited)),
        (original, edited, Some(edited)),
        (edited, edited, Some(edited)),
        (edited, differently, None),
        ("", original, Some("")),
        (original, "", Some("")),
        ("", "", Some("")),
        ("", edited, None),
        (edited, "", None),
    ] {
        // Distinct additions force record-aware processing even for identical target states.
        let out = merge(
            original,
            &(left.to_owned() + "b-1-local=x\n"),
            &(right.to_owned() + "b-1-stable=x\n"),
        );
        if let Some(record) = expected {
            assert_eq!(
                out.unwrap().content,
                format!("{record}b-1-stable=x\nb-2-local=x\n"),
                "local={left:?}, stable={right:?}"
            );
        } else {
            assert!(out.unwrap_err().contains("conflicting edits"));
        }
    }
}

/// Deduplicate equal new identities using stable's number, and reject differing associated text.
#[test]
fn shared_additions_require_equal_content_except_number() {
    let out = merge(
        "",
        "a-1-shared=x\na-2-local=x\n",
        "a-1-stable=x\na-2-shared=x\n",
    )
    .unwrap();
    assert_eq!(out.content, "a-1-stable=x\na-2-shared=x\na-3-local=x\n");
    assert_eq!((out.mappings[0].old, out.mappings[0].new), (1, 2));
    assert!(
        merge("", "a-1-shared=left\n", "a-2-shared=right\n")
            .unwrap_err()
            .contains("different content")
    );
}

/// Preserve one-sided files and identical results without imposing two-sided validation.
#[test]
fn one_sided_and_identical_files_are_shortcuts() {
    for (base, local, stable, expected) in [
        ("base", "local", "base", "local"),
        ("base", "base", "stable", "stable"),
        ("base", "same", "same", "same"),
    ] {
        let out = merge(base, local, stable).unwrap();
        assert_eq!(out.content, expected);
        assert!(out.mappings.is_empty());
    }
}

/// Reserve deleted maxima during allocation and reject invalid final ordering after deletion.
#[test]
fn deletion_does_not_reuse_numbers_and_output_is_revalidated() {
    let out = merge(
        "a-1-first=x\na-5-last=x\n",
        "a-1-first=x\na-6-local=x\n",
        "a-1-first=edited\na-5-last=x\n",
    )
    .unwrap();
    assert_eq!(out.content, "a-1-first=edited\na-6-local=x\n");
    let out = merge(
        "a-3-first=x\na-1-second=x\na-5-last=x\n",
        "a-3-first=x\na-1-second=x\nb-1-local=x\n",
        "a-3-first=changed\na-1-second=x\na-5-last=x\n",
    );
    assert!(out.unwrap_err().contains("final record"));
}

/// Reject append positions that move a local addition across a section heading.
#[test]
fn local_additions_cannot_move_across_unmatched_text() {
    let base = "a-1-base=x\n# Next section\n";
    let stable = "a-1-base=stable\n# Next section\n";
    let local = "a-1-base=x\n# Next section\na-2-local=x\n";
    assert!(
        merge(base, local, stable)
            .unwrap_err()
            .contains("no unambiguous insertion point around unmatched text")
    );

    let local = "a-1-base=x\na-2-local=x\n# Next section\n";
    let merged = merge(base, local, stable).unwrap();
    assert_eq!(
        merged.content,
        "a-1-base=stable\na-2-local=x\n# Next section\n"
    );

    // An addition may cross a shared record when the intervening text has no content.
    let base = "a-1-base=x\nb-1-other=x\n";
    let stable = "a-1-base=stable\nb-1-other=x\n";
    let local = "a-1-base=x\nb-1-other=x\na-2-local=x\n";
    let merged = merge(base, local, stable).unwrap();
    assert_eq!(
        merged.content,
        "a-1-base=stable\na-2-local=x\nb-1-other=x\n"
    );

    let base = "a-1-base=x\n# Other section\nb-1-other=x\n";
    let stable = "a-1-base=stable\n# Other section\nb-1-other=x\n";
    let local = "a-1-base=x\n# Other section\nb-1-other=x\na-2-local=x\n";
    assert!(
        merge(base, local, stable)
            .unwrap_err()
            .contains("no unambiguous insertion point around unmatched text")
    );
}

/// Reject equal unmatched text placed in different slots around the same added records.
#[test]
fn shared_additions_cannot_disagree_on_unmatched_text_placement() {
    let first = "a-1-first=x\n";
    let last = "a-4-last=x\n";
    let added = "a-2-added=x\n";
    let second = "a-3-second=x\n";
    for (base_gap, local_gap, stable_gap) in [
        (
            "X\nY\nZ\n",
            format!("X\nY\n{added}Z\n"),
            format!("X\n{added}Y\nZ\n"),
        ),
        ("X\n", format!("{added}X\n"), format!("X\n{added}")),
        (
            "X\nY\n",
            format!("X\n{added}Y\n{second}"),
            format!("X\n{added}{second}Y\n"),
        ),
    ] {
        let error = merge(
            &format!("{first}{base_gap}{last}"),
            &format!("{first}{local_gap}{last}"),
            &format!("{first}{stable_gap}{last}"),
        )
        .unwrap_err();
        assert!(error.contains("conflicting placement around intervening records"));
    }

    // A different number spelling shifts source offsets but leaves the slots unchanged.
    let stable = format!("{first}X\na-02-added=x\n{last}");
    let out = merge(
        &format!("{first}X\n{last}"),
        &format!("{first}X\n{added}{last}"),
        &stable,
    )
    .unwrap();
    assert_eq!(out.content, stable);
}

/// Treat text moved around a base record as a change on either side of the merge.
#[test]
fn text_placement_changes_count_against_base() {
    let base = "a-1-first=x\nnote\na-2-middle=x\na-3-last=x\n";
    let moved = "a-1-first=x\na-2-middle=x\nnote\na-3-last=x\n";
    let edited = "a-1-first=x\nedited note\na-3-last=x\n";

    for (local, stable) in [(moved, edited), (edited, moved)] {
        let error = merge(base, local, stable).unwrap_err();
        assert!(error.contains("unmatched text region 1: conflicting edits"));
    }
}

/// Keep stable and local unmatched edits in separate anchored regions without losing prose.
#[test]
fn unrelated_text_changes_are_preserved() {
    let out = merge(
        "header\na-1-base=x\nfooter\n",
        "local header\na-1-base=x\na-2-local=x\nfooter\n",
        "header\na-1-base=x\na-2-stable=x\nstable footer\n",
    )
    .unwrap();
    assert_eq!(
        out.content,
        "local header\na-1-base=x\na-2-stable=x\na-3-local=x\nstable footer\n"
    );
    let out = merge(
        "a-1-base=x\nnote\na-3-last=x\n",
        "a-1-base=x\nedited note\na-3-last=x\n",
        "a-1-base=x\nnote\na-2-stable=x\na-3-last=x\n",
    )
    .unwrap();
    assert_eq!(
        out.content,
        "a-1-base=x\nedited note\na-2-stable=x\na-3-last=x\n"
    );
    assert!(
        merge(
            "header\na-1-base=x\n",
            "local header\na-1-base=x\n",
            "stable header\na-1-base=x\n"
        )
        .unwrap_err()
        .contains("unmatched text")
    );
}

/// Refuse unsupported existing allocation changes even when the name matches base.
#[test]
fn existing_numbers_cannot_be_migrated_as_text_edits() {
    let error = merge(
        "a-1-base=x\n",
        "a-2-base=x\nb-1-local=x\n",
        "a-1-base=changed\n",
    )
    .unwrap_err();
    assert!(error.contains("registry.txt"));
    assert!(error.contains("existing record changed"));
}

/// Append new groups only when the existing stream offers an unambiguous location.
#[test]
fn new_groups_and_emptied_group_anchors() {
    assert_eq!(
        merge(
            "a-1-base=x\n",
            "a-1-base=x\nb-1-new=x\n",
            "a-1-base=changed\n"
        )
        .unwrap()
        .content,
        "a-1-base=changed\nb-1-new=x\n"
    );
    assert_eq!(
        merge("a-1-base=x\n", "a-2-new=x\n", "a-1-base=x\nb-1-stable=x\n")
            .unwrap()
            .content,
        "a-2-new=x\nb-1-stable=x\n"
    );
    assert!(
        merge(
            "header\na-1-base=x\nfooter\n",
            "header\na-1-base=x\nb-1-local=x\nfooter\n",
            "header\na-1-base=changed\nfooter\n"
        )
        .unwrap_err()
        .contains("insertion point")
    );
}

/// Support fallback and unnumbered lists while refusing ambiguous fallback edits or deletions.
#[test]
fn fallback_and_unnumbered_records() {
    let parser = pattern(r"(?m)^(?<number>[0-9]+) [^\r\n]+\n");
    let out = merge_records(
        "flat",
        &parser,
        RecordInputs {
            base: "1 base\n",
            local: "1 base\n2 local\n",
            stable: "1 base\n2 stable\n",
        },
    )
    .unwrap();
    assert_eq!(out.content, "1 base\n2 stable\n3 local\n");
    assert!(
        merge_records(
            "flat",
            &parser,
            RecordInputs {
                base: "1 base\n",
                local: "1 edited\n",
                stable: "1 base\n2 stable\n"
            }
        )
        .unwrap_err()
        .contains("without an explicit name")
    );
    let parser = pattern(r"(?m)^(?<name>[a-z]+)=[^\r\n]+\n");
    let out = merge_records(
        "flat",
        &parser,
        RecordInputs {
            base: "base=old\n",
            local: "base=edited\nlocal=x\n",
            stable: "base=old\nstable=x\n",
        },
    )
    .unwrap();
    assert_eq!(out.content, "base=edited\nstable=x\nlocal=x\n");
    assert!(out.mappings.is_empty());
    let parser = pattern(r"(?m)^item [^\r\n]+\n");
    let out = merge_records(
        "flat",
        &parser,
        RecordInputs {
            base: "item base\n",
            local: "item base\nitem local\n",
            stable: "item base\nitem stable\n",
        },
    )
    .unwrap();
    assert_eq!(out.content, "item base\nitem stable\nitem local\n");
}

/// Retain multiline associated content and numeric spelling when creating allocation mappings.
#[test]
fn message_blocks_and_padding_remain_intact() {
    let config: sequential_merge::Configuration =
        toml::from_str(include_str!("../examples/config.toml")).unwrap();
    let parser = config.profiles["messages"].record_pattern().unwrap();
    let out = merge_records(
        "messages",
        &parser,
        RecordInputs {
            base: "BASE_001=base\r\n",
            local: "BASE_001=base\r\n\r\n# attached\r\nLOCAL_002=first \\\r\n next\r\n",
            stable: "BASE_001=base\r\nSTABLE_002=new\r\n",
        },
    )
    .unwrap();
    assert_eq!(
        out.content,
        "BASE_001=base\r\nSTABLE_002=new\r\n\r\n# attached\r\nLOCAL_003=first \\\r\n next\r\n"
    );
    assert_eq!(out.mappings[0].old_spelling, "002");
    assert_eq!(out.mappings[0].new_spelling, "003");
}

/// Fail safely for exhausted numbers, invalid input, or ambiguous base record reorderings.
#[test]
fn unsafe_inputs_return_errors_without_partial_results() {
    assert!(
        merge("", "a-1-local=x\n", "a-18446744073709551615-stable=x\n")
            .unwrap_err()
            .contains("exceeds u64")
    );
    assert!(
        merge("", "a-1-local=x\na-1-other=x\n", "a-1-stable=x\n")
            .unwrap_err()
            .contains("local")
    );
    assert!(
        merge(
            "a-1-first=x\na-2-second=x\na-3-last=x\n",
            "a-2-second=x\na-1-first=x\na-3-last=x\n",
            "a-1-first=changed\na-2-second=x\na-3-last=x\n"
        )
        .unwrap_err()
        .contains("reordered")
    );
}

/// Verify merging does not allocate already-merged additions again on unchanged inputs.
#[test]
fn recomputing_from_merged_content_is_idempotent() {
    let base = "a-1-base=x\n";
    let stable = "a-1-base=x\na-2-stable=x\n";
    let first = merge(base, "a-1-base=x\na-2-local=x\na-3-other=x\n", stable).unwrap();
    let second = merge(base, &first.content, stable).unwrap();
    assert_eq!(first.content, second.content);
    assert!(second.mappings.is_empty());
}

/// Exercise varying append counts and verify conservation, numbering, and repeatability.
#[test]
fn generated_appends_preserve_every_record() {
    let parser = pattern(r"(?m)^(?<number>[0-9]+) (?<name>[a-z]+[0-9]+)\n");
    for base_count in 0..4 {
        for local_count in 1..5 {
            for stable_count in 1..5 {
                let base: String = (1..=base_count).map(|i| format!("{i} base{i}\n")).collect();
                let local = base.clone()
                    + &(1..=local_count)
                        .map(|i| format!("{} local{i}\n", base_count + i))
                        .collect::<String>();
                let stable = base.clone()
                    + &(1..=stable_count)
                        .map(|i| format!("{} stable{i}\n", base_count + i))
                        .collect::<String>();
                let out = merge_records(
                    "generated",
                    &parser,
                    RecordInputs {
                        base: &base,
                        local: &local,
                        stable: &stable,
                    },
                )
                .unwrap();
                let expected = stable.clone()
                    + &(1..=local_count)
                        .map(|i| format!("{} local{i}\n", base_count + stable_count + i))
                        .collect::<String>();
                assert_eq!(out.content, expected);
                assert_eq!(out.mappings.len(), local_count);
                let rerun = merge_records(
                    "generated",
                    &parser,
                    RecordInputs {
                        base: &base,
                        local: &out.content,
                        stable: &stable,
                    },
                )
                .unwrap();
                assert_eq!(rerun.content, out.content);
                assert!(rerun.mappings.is_empty());
            }
        }
    }
}
