//! Whole-file record recognition for merging and inspection.

// Imports

use crate::Profile;
use regex::{Captures, Regex};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Range,
};

// Types and implementations

/// A group-scoped key; content identity retains the number capture boundary.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Identity<'a> {
    Explicit(&'a str),
    Content { before: &'a str, after: &'a str },
}

/// A captured number with its original spelling and absolute byte span.
#[derive(Debug, Clone)]
pub struct Number<'a> {
    pub value: u64,
    pub spelling: &'a str,
    /// Absolute byte offsets within the original file.
    pub span: Range<usize>,
}

/// The original file text partitioned into recognized records and unmatched spans.
#[derive(Debug)]
pub struct ParsedFile<'a> {
    pub source: &'a str,
    pub records: Vec<Record<'a>>,
    /// Unmatched byte ranges, in source order; no source text is discarded.
    pub unmatched: Vec<Range<usize>>,
}

// Compile a configured profile into reusable record-recognition rules.
impl Profile {
    /// Compile whole-record rules using named semantic captures.
    pub fn record_pattern(&self) -> Result<RecordPattern, String> {
        RecordPattern::from_profile(self)
    }
}

/// A matched record with its source span, text, group, number, and identity.
#[derive(Debug, Clone)]
pub struct Record<'a> {
    pub span: Range<usize>,
    pub text: &'a str,
    pub group: &'a str,
    pub number: Option<Number<'a>>,
    pub identity: Identity<'a>,
    /// Number byte range relative to the start of this record.
    number_span_in_record: Option<Range<usize>>,
}

/// A compiled regex and the capture indices for its semantic fields.
pub struct RecordPattern {
    regex: Regex,
    group: Option<usize>,
    number: Option<usize>,
    name: Option<usize>,
}

// Compile record patterns, parse files, and validate number replacements.
impl RecordPattern {
    /// Compile the regex and locate its optional group, number, and name captures.
    pub fn from_profile(profile: &Profile) -> Result<Self, String> {
        let regex = Regex::new(&profile.pattern).map_err(|e| e.to_string())?;
        if regex.is_match("") {
            return Err("pattern must not match empty records".into());
        }
        // Reject retired names rather than silently treating numbered records as unnumbered.
        for (old, new) in [("identifier", "name"), ("sequence", "number")] {
            if regex.capture_names().flatten().any(|name| name == old) {
                return Err(format!("capture {old:?} has been renamed to {new:?}"));
            }
        }
        let capture_index = |name| regex.capture_names().position(|n| n == Some(name));
        let group = capture_index("group");
        let number = capture_index("number");
        let name = capture_index("name");
        Ok(Self {
            regex,
            group,
            number,
            name,
        })
    }

    /// Scan the original file once and validate records without losing unmatched text.
    pub fn parse<'a>(&self, source: &'a str) -> Result<ParsedFile<'a>, String> {
        let mut records = Vec::new();
        let mut unmatched = Vec::new();
        let mut cursor = 0;

        // Visit each whole-record match in source order.
        for captures in self.regex.captures_iter(source) {
            let full = captures.get(0).unwrap();
            let location = || format!("record at byte {}", full.start());
            if full.is_empty() {
                return Err(format!("{}: empty record match", location()));
            }

            // Extract nonempty matches for the captures defined by the pattern.
            let group_match = required_capture(&captures, self.group, "group")?;
            let number_match = required_capture(&captures, self.number, "number")?;
            let name_match = required_capture(&captures, self.name, "name")?;

            // Collect the present captures and check each pair for overlap.
            let semantic: Vec<_> = [group_match, number_match, name_match]
                .into_iter()
                .flatten()
                .collect();
            for (i, a) in semantic.iter().enumerate() {
                for b in &semantic[i + 1..] {
                    if a.start() < b.end() && b.start() < a.end() {
                        return Err(format!("{}: semantic captures overlap", location()));
                    }
                }
            }

            // Parse the number and retain its spelling and file-relative span.
            let number = number_match
                .map(|m| {
                    if !m.as_str().bytes().all(|c| c.is_ascii_digit()) {
                        return Err(format!(
                            "{}: number must contain ASCII decimal digits",
                            location()
                        ));
                    }
                    let value = m
                        .as_str()
                        .parse::<u64>()
                        .map_err(|_| format!("{}: number exceeds u64", location()))?;
                    Ok(Number {
                        value,
                        spelling: m.as_str(),
                        span: m.range(),
                    })
                })
                .transpose()?;

            // Convert the number's file-relative span to offsets into the record text.
            let number_span_in_record = number
                .as_ref()
                .map(|n| n.span.start - full.start()..n.span.end - full.start());

            // Use the captured name when available, otherwise use the text outside the number.
            // An unnumbered record uses its entire text as the fallback identity.
            let identity = match name_match {
                Some(m) => Identity::Explicit(m.as_str()),
                None => match &number_span_in_record {
                    Some(number_span) => Identity::Content {
                        before: &full.as_str()[..number_span.start],
                        after: &full.as_str()[number_span.end..],
                    },
                    None => Identity::Content {
                        before: full.as_str(),
                        after: "",
                    },
                },
            };

            // Save any unmatched text before this record, including a leading gap.
            if cursor < full.start() {
                unmatched.push(cursor..full.start());
            }
            cursor = full.end();

            records.push(Record {
                span: full.range(),
                text: full.as_str(),
                group: group_match.map_or("", |m| m.as_str()),
                number,
                identity,
                number_span_in_record,
            });
        }

        // Save trailing unmatched text, or the entire file if no records matched.
        if cursor < source.len() {
            unmatched.push(cursor..source.len());
        }

        validate(&records)?;
        Ok(ParsedFile {
            source,
            records,
            unmatched,
        })
    }

    /// Replace only a record's number and check the resulting grammar and identity.
    pub fn renumber(&self, record: &Record<'_>, value: u64) -> Result<String, String> {
        let number = record
            .number
            .as_ref()
            .ok_or("record has no number capture")?;
        let number_span = record.number_span_in_record.clone().unwrap();
        let replacement = if number.spelling.len() > 1 && number.spelling.starts_with('0') {
            format!("{value:0width$}", width = number.spelling.len())
        } else {
            value.to_string()
        };
        let mut output = record.text.to_owned();
        output.replace_range(number_span, &replacement);
        let parsed = self.parse(&output)?;
        let new = parsed
            .records
            .first()
            .ok_or("replacement no longer matches record pattern")?;
        if parsed.records.len() != 1
            || new.span != (0..output.len())
            || new.group != record.group
            || new.identity != record.identity
            || new.number.as_ref().map(|s| s.value) != Some(value)
        {
            return Err("replacement changes record boundaries, group, or identity".into());
        }
        Ok(output)
    }
}

// Functions

/// Require every configured semantic capture to participate with nonempty content.
fn required_capture<'a>(
    captures: &Captures<'a>,
    slot: Option<usize>,
    name: &str,
) -> Result<Option<regex::Match<'a>>, String> {
    slot.map(|i| {
        captures.get(i).filter(|m| !m.is_empty()).ok_or_else(|| {
            format!(
                "record at byte {}: missing or empty {name} capture",
                captures.get(0).unwrap().start()
            )
        })
    })
    .transpose()
}

/// Enforce group-scoped uniqueness and require the final number to be the maximum.
fn validate(records: &[Record<'_>]) -> Result<(), String> {
    // Group records while preserving their source order within each group.
    let mut groups: BTreeMap<&str, Vec<&Record<'_>>> = BTreeMap::new();
    for record in records {
        groups.entry(record.group).or_default().push(record);
    }

    // Reject duplicate identities or numeric values within each group.
    for (group, records) in groups {
        let mut identities = BTreeSet::new();
        let mut numbers = BTreeSet::new();
        for record in &records {
            if !identities.insert(&record.identity) {
                return Err(format!(
                    "group {group:?}, byte {}: duplicate name {:?}",
                    record.span.start, record.identity
                ));
            }
            if let Some(number) = &record.number
                && !numbers.insert(number.value)
            {
                return Err(format!(
                    "group {group:?}, byte {}: duplicate number {}",
                    record.span.start, number.value
                ));
            }
        }

        // In a numbered group, require its final record to carry the set's largest value.
        if let Some(maximum) = numbers.last() {
            let last = records.last().unwrap();
            if last.number.as_ref().map(|s| s.value) != Some(*maximum) {
                return Err(format!(
                    "group {group:?}, byte {}: final record must have highest number {maximum}",
                    last.span.start
                ));
            }
        }
    }
    Ok(())
}
