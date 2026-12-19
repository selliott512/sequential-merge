//! Pure, record-aware three-way merging of one file; no filesystem writes.

// Imports

use crate::records::{Identity, ParsedFile, Record, RecordPattern};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

// Types and implementations

/// A source-relative span replacement applied to stable file contents.
struct Edit {
    span: Range<usize>,
    text: String,
}

/// Unmatched text and intervening records between shared base anchors.
struct Gap<'a> {
    text: String,
    /// One range before, between, and after intervening records, including empty slots.
    spans: Vec<Range<usize>>,
    region: Range<usize>,
    intervening_records: Vec<Key<'a>>,
}

// Compare unmatched text and its placement for merging.
impl Gap<'_> {
    /// Compare text and, when intervening records align, the lengths of corresponding slots.
    fn matches_for_merge(&self, other: &Self) -> bool {
        self.text == other.text
            && (self.intervening_records != other.intervening_records
                || self
                    .spans
                    .iter()
                    .map(|span| span.len())
                    .eq(other.spans.iter().map(|span| span.len())))
    }
}

/// An index mapping group-scoped identities to records in an input file.
type Index<'r, 'a> = BTreeMap<Key<'a>, &'r Record<'a>>;

/// A record identity paired with its group for matching across versions.
type Key<'a> = (&'a str, Identity<'a>);

/// A local-to-merged number change scoped by registry file and group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    pub registry: String,
    pub group: String,
    pub name: Option<String>,
    pub old: u64,
    pub new: u64,
    pub old_spelling: String,
    pub new_spelling: String,
}

/// The complete merged file contents and resulting number mappings.
#[derive(Debug, PartialEq, Eq)]
pub struct MergedFile {
    pub content: String,
    pub mappings: Vec<Mapping>,
}

/// The base, local, and stable text snapshots supplied to the merge engine.
#[derive(Debug, Clone, Copy)]
pub struct RecordInputs<'a> {
    pub base: &'a str,
    pub local: &'a str,
    pub stable: &'a str,
}

// Public functions

/// Merge a file using semantic local/stable roles and conservative text merging.
pub fn merge_records(
    registry: &str,
    pattern: &RecordPattern,
    inputs: RecordInputs<'_>,
) -> Result<MergedFile, String> {
    merge_inner(registry, pattern, inputs).map_err(|e| format!("{registry}: {e}"))
}

// Private functions

/// Apply nonoverlapping source-relative edits without rescanning replacement text.
fn apply_edits(source: &str, mut edits: Vec<Edit>) -> Result<String, String> {
    edits.sort_by_key(|e| (e.span.start, e.span.end));
    let mut output = String::new();
    let mut cursor = 0;
    for edit in edits {
        if edit.span.start < cursor {
            return Err("record/text edits overlap; output placement is ambiguous".into());
        }
        output.push_str(&source[cursor..edit.span.start]);
        output.push_str(&edit.text);
        cursor = edit.span.end;
    }
    output.push_str(&source[cursor..]);
    Ok(output)
}

/// Collect shared base anchors, rejecting record reorderings that make text placement ambiguous.
fn common_anchors<'a>(
    base: &ParsedFile<'a>,
    local: &ParsedFile<'a>,
    stable: &ParsedFile<'a>,
) -> Result<Vec<Key<'a>>, String> {
    let local_by_identity = records_by_identity(local);
    let stable_by_identity = records_by_identity(stable);

    // Use record keys present in all three snapshots as anchors, in base order.
    let anchors: Vec<_> = base
        .records
        .iter()
        .map(key)
        .filter(|k| local_by_identity.contains_key(k) && stable_by_identity.contains_key(k))
        .collect();

    // Check that local and stable preserve the base order of the shared anchors.
    let set: BTreeSet<_> = anchors.iter().cloned().collect();
    for (side, file) in [("local", local), ("stable", stable)] {
        let order: Vec<_> = file
            .records
            .iter()
            .map(key)
            .filter(|k| set.contains(k))
            .collect();
        if order != anchors {
            return Err(format!(
                "{side}: reordered base records make text placement ambiguous"
            ));
        }
    }
    Ok(anchors)
}

/// Partition unmatched text at shared record anchors without assigning text to new records.
fn gaps<'a>(file: &ParsedFile<'a>, anchors: &BTreeSet<Key<'a>>) -> Vec<Gap<'a>> {
    let mut gaps = Vec::new();
    let mut gap = Gap {
        text: String::new(),
        spans: vec![],
        region: 0..0,
        intervening_records: vec![],
    };
    let mut cursor = 0;
    for record in &file.records {
        gap.text.push_str(&file.source[cursor..record.span.start]);
        gap.spans.push(cursor..record.span.start);
        let record_key = key(record);
        if anchors.contains(&record_key) {
            gap.region.end = record.span.start;
            gaps.push(gap);
            gap = Gap {
                text: String::new(),
                spans: vec![],
                region: record.span.end..record.span.end,
                intervening_records: vec![],
            };
        } else {
            gap.intervening_records.push(record_key);
        }
        cursor = record.span.end;
    }
    gap.text.push_str(&file.source[cursor..]);
    gap.spans.push(cursor..file.source.len());
    gap.region.end = file.source.len();
    gaps.push(gap);
    gaps
}

/// Produce a group-scoped record key borrowing only the original source text.
fn key<'a>(record: &Record<'a>) -> Key<'a> {
    (record.group, record.identity.clone())
}

/// Record a local-to-output allocation change, including its exact numeric spelling.
fn mapping(
    registry: &str,
    record: &Record<'_>,
    target: Option<(u64, &str)>,
    mappings: &mut Vec<Mapping>,
) {
    if let (Some(old), Some((new, spelling))) = (&record.number, target)
        && (old.value != new || old.spelling != spelling)
    {
        mappings.push(Mapping {
            registry: registry.into(),
            group: record.group.into(),
            name: match &record.identity {
                Identity::Explicit(id) => Some((*id).into()),
                _ => None,
            },
            old: old.value,
            new,
            old_spelling: old.spelling.into(),
            new_spelling: spelling.into(),
        });
    }
}

/// Merge one-sided or identical file changes directly, otherwise reconcile records.
fn merge_inner(
    registry: &str,
    pattern: &RecordPattern,
    inputs: RecordInputs<'_>,
) -> Result<MergedFile, String> {
    // Keep local text when both sides agree or stable matches base.
    if inputs.local == inputs.stable || inputs.stable == inputs.base {
        return Ok(MergedFile {
            content: inputs.local.into(),
            mappings: vec![],
        });
    }

    // Keep stable text when local matches base.
    if inputs.local == inputs.base {
        return Ok(MergedFile {
            content: inputs.stable.into(),
            mappings: vec![],
        });
    }

    // Parse and validate all three snapshots before reconciling their records.
    let base = pattern
        .parse(inputs.base)
        .map_err(|e| format!("base: {e}"))?;
    let local = pattern
        .parse(inputs.local)
        .map_err(|e| format!("local: {e}"))?;
    let stable = pattern
        .parse(inputs.stable)
        .map_err(|e| format!("stable: {e}"))?;

    // Index each snapshot by group and record identity to compare corresponding records.
    let base_by_identity = records_by_identity(&base);
    let local_by_identity = records_by_identity(&local);
    let stable_by_identity = records_by_identity(&stable);

    let mut key_to_record_decision = BTreeMap::new();
    for (key, base_record) in &base_by_identity {
        let (group, identity) = key;
        let local_record = local_by_identity.get(key).copied();
        let stable_record = stable_by_identity.get(key).copied();

        // A missing content-derived identity may indicate either an edit or a deletion.
        if matches!(identity, Identity::Content { .. })
            && (local_record.is_none() || stable_record.is_none())
        {
            return Err(format!(
                "group {group:?}, name {identity:?}: \
                 cannot identify an edit/deletion without an explicit name"
            ));
        }

        // Reject changes to an existing record's number spelling on either side.
        for (side, record) in [("local", local_record), ("stable", stable_record)] {
            if let Some(record) = record
                && record.number.as_ref().map(|n| n.spelling)
                    != base_record.number.as_ref().map(|n| n.spelling)
            {
                return Err(format!(
                    "{side}, group {group:?}, name {identity:?}: number of an existing record changed"
                ));
            }
        }

        // Accept agreement or a one-sided change, including deletion. Reject divergent changes.
        let chosen_record =
            if same(local_record, stable_record) || same(local_record, Some(base_record)) {
                stable_record
            } else if same(stable_record, Some(base_record)) {
                local_record
            } else {
                return Err(format!(
                    "group {group:?}, name {identity:?}: conflicting edits or deletion versus edit"
                ));
            };

        // Save the chosen record, or None for an accepted deletion.
        key_to_record_decision.insert(key.clone(), chosen_record);
    }

    // Keep records added in stable at their existing positions.
    for (key, record) in &stable_by_identity {
        if !base_by_identity.contains_key(key) {
            key_to_record_decision.insert(key.clone(), Some(*record));
        }
    }

    // Plan edits and append positions in stable, and track the records expected in the output.
    let anchor_keys: BTreeSet<_> = common_anchors(&base, &local, &stable)?
        .into_iter()
        .collect();
    let local_gaps = gaps(&local, &anchor_keys);
    let mut edits = unmatched_text_edits(
        &gaps(&base, &anchor_keys),
        &local_gaps,
        &gaps(&stable, &anchor_keys),
    )?;
    let mut key_to_expected_text = BTreeMap::new();
    let mut group_to_last_kept_record_end = BTreeMap::new();
    let mut group_to_last_stable_record_end = BTreeMap::new();
    for record in &stable.records {
        let key = key(record);
        group_to_last_stable_record_end.insert(record.group, record.span.end);
        if let Some(keep) = key_to_record_decision.get(&key).copied().flatten() {
            group_to_last_kept_record_end.insert(record.group, record.span.end);
            key_to_expected_text.insert(key, keep.text.to_owned());
            if keep.text != record.text {
                edits.push(Edit {
                    span: record.span.clone(),
                    text: keep.text.into(),
                });
            }
        } else {
            edits.push(Edit {
                span: record.span.clone(),
                text: String::new(),
            });
        }
    }

    // Start allocation above each group's maximum in base or stable to avoid reusing numbers
    // deleted since base.
    let mut group_to_maximum_number = BTreeMap::new();
    for record in base.records.iter().chain(&stable.records) {
        if let Some(number) = &record.number {
            let maximum = group_to_maximum_number.entry(record.group).or_insert(0u64);
            *maximum = (*maximum).max(number.value);
        }
    }

    let mut mappings = Vec::new();
    let mut append_order = Vec::new();
    let mut additions: BTreeMap<&str, String> = BTreeMap::new();
    let mut local_additions = Vec::new();

    // Reconcile records introduced in local and collect any that need to be appended.
    for record in &local.records {
        let key = key(record);
        if base_by_identity.contains_key(&key) {
            continue;
        }

        // For a shared addition, require matching content apart from the number and map the
        // local number to stable's.
        if let Some(existing) = stable_by_identity.get(&key) {
            if without_number(record) != without_number(existing) {
                return Err(format!(
                    "group {:?}, name {:?}: independently added records have different content",
                    record.group, record.identity
                ));
            }
            mapping(
                registry,
                record,
                existing.number.as_ref().map(|n| (n.value, n.spelling)),
                &mut mappings,
            );
            continue;
        }

        // Allocate the next number for a numbered local-only addition.
        let text = if record.number.is_some() {
            let next_number = group_to_maximum_number
                .get(record.group)
                .copied()
                .unwrap_or(0)
                .checked_add(1)
                .ok_or_else(|| {
                    format!("group {:?}: number allocation exceeds u64", record.group)
                })?;
            let text = pattern.renumber(record, next_number)?;
            let parsed = pattern.parse(&text)?;
            mapping(
                registry,
                record,
                parsed.records[0]
                    .number
                    .as_ref()
                    .map(|n| (n.value, n.spelling)),
                &mut mappings,
            );
            group_to_maximum_number.insert(record.group, next_number);
            text
        } else {
            record.text.to_owned()
        };
        key_to_expected_text.insert(key, text.clone());
        local_additions.push(record);
        if !additions.contains_key(record.group) {
            append_order.push(record.group);
        }
        additions.entry(record.group).or_default().push_str(&text);
    }

    // Turn each group's appended records into one insertion edit.
    for group in append_order {
        let position = group_to_last_kept_record_end
            .get(group)
            .or_else(|| group_to_last_stable_record_end.get(group))
            .copied()
            .or_else(|| {
                // A record-only stream has an unambiguous EOF append position.
                if stable
                    .unmatched
                    .iter()
                    .all(|span| stable.source[span.clone()].trim().is_empty())
                {
                    Some(stable.source.len())
                } else {
                    None
                }
            })
            .ok_or_else(|| {
                format!("group {group:?}: no unambiguous insertion point for new records")
            })?;
        edits.push(Edit {
            span: position..position,
            text: additions.remove(group).unwrap(),
        });
    }

    // Apply edits to the stable text and verify that reparsing preserves the expected records.
    let content = apply_edits(stable.source, edits)?;
    let output = pattern
        .parse(&content)
        .map_err(|e| format!("merged output: {e}"))?;
    if output.records.len() != key_to_expected_text.len()
        || output.records.iter().any(|record| {
            key_to_expected_text.get(&key(record)).map(String::as_str) != Some(record.text)
        })
    {
        return Err("merged output changes record boundaries or loses record content".into());
    }
    if !local_additions.is_empty() {
        validate_addition_placement(
            &local,
            &local_gaps,
            &output,
            &gaps(&output, &anchor_keys),
            &local_additions,
        )?;
    }
    Ok(MergedFile { content, mappings })
}

/// Map each group-scoped identity to its validated record.
fn records_by_identity<'r, 'a>(file: &'r ParsedFile<'a>) -> Index<'r, 'a> {
    file.records.iter().map(|r| (key(r), r)).collect()
}

/// Compare presence and complete record text for the existing-record decision table.
fn same(a: Option<&Record<'_>>, b: Option<&Record<'_>>) -> bool {
    a.map(|r| r.text) == b.map(|r| r.text)
}

/// Collect unmatched text before and after a record within the given gaps.
fn unmatched_text_around(
    file: &ParsedFile<'_>,
    gaps: &[Gap<'_>],
    position: usize,
) -> (String, String) {
    let mut before = String::new();
    let mut after = String::new();
    let region_start = gaps[0].region.start;
    let region_end = gaps.last().unwrap().region.end;
    let first = file
        .unmatched
        .partition_point(|span| span.end <= region_start);
    for span in file.unmatched[first..]
        .iter()
        .take_while(|span| span.start < region_end)
    {
        if span.end <= position {
            before.push_str(&file.source[span.clone()]);
        } else {
            after.push_str(&file.source[span.clone()]);
        }
    }
    (before, after)
}

/// Plan edits to unmatched text in stable, rejecting conflicts and ambiguous placement.
fn unmatched_text_edits(
    base_gaps: &[Gap<'_>],
    local_gaps: &[Gap<'_>],
    stable_gaps: &[Gap<'_>],
) -> Result<Vec<Edit>, String> {
    let mut edits = Vec::new();

    // The shared anchor order lets zip line up corresponding gaps across the snapshots.
    for (i, ((base_gap, local_gap), stable_gap)) in base_gaps
        .iter()
        .zip(local_gaps)
        .zip(stable_gaps)
        .enumerate()
    {
        // Keep stable on agreement or when local matches base. Use local if only it changed.
        let merged = if local_gap.matches_for_merge(stable_gap) {
            continue;
        } else if local_gap.text == stable_gap.text {
            return Err(format!(
                "unmatched text region {i}: conflicting placement around intervening records"
            ));
        } else if local_gap.matches_for_merge(base_gap) {
            continue;
        } else if stable_gap.matches_for_merge(base_gap) {
            &local_gap.text
        } else {
            return Err(format!("unmatched text region {i}: conflicting edits"));
        };

        // Replace the sole nonempty span in stable, or insert into a gap with an empty region.
        let mut nonempty_spans = stable_gap.spans.iter().filter(|span| !span.is_empty());
        let span = match (nonempty_spans.next(), nonempty_spans.next()) {
            (Some(span), None) => span.clone(),
            (None, None) if stable_gap.region.is_empty() => stable_gap.region.clone(),
            _ => {
                return Err(format!(
                    "unmatched text region {i}: no unambiguous placement across record boundaries"
                ));
            }
        };

        edits.push(Edit {
            span,
            text: merged.clone(),
        });
    }
    Ok(edits)
}

/// Require local additions to stay on the same side of meaningful unmatched text.
fn validate_addition_placement(
    local: &ParsedFile<'_>,
    local_gaps: &[Gap<'_>],
    output: &ParsedFile<'_>,
    output_gaps: &[Gap<'_>],
    additions: &[&Record<'_>],
) -> Result<(), String> {
    let output_by_identity = records_by_identity(output);
    for addition in additions {
        // Compare the interval covering both placements, using the same shared anchors.
        let local_start = addition.span.start;
        let output_start = output_by_identity[&key(addition)].span.start;
        let local_index = local_gaps.partition_point(|gap| gap.region.end < local_start);
        let output_index = output_gaps.partition_point(|gap| gap.region.end < output_start);
        let interval = local_index.min(output_index)..=local_index.max(output_index);
        let local_region = &local_gaps[interval.clone()];
        let output_region = &output_gaps[interval];
        if local_region.iter().all(|gap| gap.text.trim().is_empty())
            || output_region.iter().all(|gap| gap.text.trim().is_empty())
        {
            continue;
        }
        let (local_before, local_after) = unmatched_text_around(local, local_region, local_start);
        let (output_before, output_after) =
            unmatched_text_around(output, output_region, output_start);
        let local_partition = (local_before.trim(), local_after.trim());
        let output_partition = (output_before.trim(), output_after.trim());
        // Either edge has a clear position even if the unmatched text itself changed.
        let before_all_text = local_partition.0.is_empty() && output_partition.0.is_empty();
        let after_all_text = local_partition.1.is_empty() && output_partition.1.is_empty();
        if local_partition != output_partition && !before_all_text && !after_all_text {
            return Err(format!(
                "group {:?}, name {:?}: no unambiguous insertion point around unmatched text",
                addition.group, addition.identity
            ));
        }
    }
    Ok(())
}

/// Compare full associated content while excluding the number and retaining its boundary.
fn without_number<'a>(record: &Record<'a>) -> (&'a str, &'a str) {
    match &record.number {
        Some(n) => (
            &record.text[..n.span.start - record.span.start],
            &record.text[n.span.end - record.span.start..],
        ),
        None => (record.text, ""),
    }
}
