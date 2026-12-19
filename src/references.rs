//! Pure reference fixups using explicit allocation mappings and eligible local lines.

// Imports

use crate::{Profile, merge::Mapping};
use regex::Regex;
use std::{
    fmt::Write,
    ops::{Range, RangeInclusive},
};

// Types and implementations

/// An expanded rule bound to one allocation mapping and its compiled search regex.
struct CompiledRule<'a> {
    mapping: &'a Mapping,
    regex: Regex,
    rule: &'a ReferenceRule,
    number_capture: usize,
}

// Compile a profile's named reference tables into source-scoped runtime rules.
impl Profile {
    /// Validate named rule settings and return reference rules qualified by profile name.
    pub fn reference_rules(&self, profile_name: &str) -> Result<Vec<ReferenceRule>, String> {
        let mut rules = Vec::new();
        if self.files.iter().any(|path| path.trim().is_empty()) {
            return Err(format!(
                "profile {profile_name:?}: record file selectors must not be empty"
            ));
        }
        for (name, config) in &self.references {
            let rule_name = format!("{profile_name}.{name}");
            if name.is_empty()
                || config.files.is_empty()
                || config.files.iter().any(|path| path.trim().is_empty())
            {
                return Err(format!(
                    "rule {rule_name:?}: a name and nonempty file selectors are required"
                ));
            }
            if config.registry.contains('\\') {
                return Err(format!(
                    "rule {rule_name:?}: use forward slashes (/) in the registry path"
                ));
            }
            crate::git::validate_path(std::path::Path::new(&config.registry))
                .map_err(|e| format!("rule {rule_name:?}: invalid registry path: {e}"))?;
            rules.push(ReferenceRule {
                name: rule_name,
                registry: config.registry.clone(),
                pattern: config.pattern.clone(),
            });
        }
        compile_rules(&rules, &[])?;
        Ok(rules)
    }
}

/// One proposed replacement, with original byte offsets and its mapping provenance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceEdit {
    pub span: Range<usize>,
    pub line: usize,
    pub original: String,
    pub replacement: String,
    pub rule: String,
    pub registry: String,
    pub group: String,
    pub name: Option<String>,
}

/// A named reference-pattern template explicitly scoped to a source registry file.
#[derive(Debug, Clone)]
pub struct ReferenceRule {
    pub name: String,
    pub registry: String,
    pub pattern: String,
}

/// The rewritten text and source-relative replacements, without filesystem side effects.
#[derive(Debug, PartialEq, Eq)]
pub struct RewrittenFile {
    pub content: String,
    pub edits: Vec<ReferenceEdit>,
}

// Public functions

/// Rewrite all matching references on the given one-based inclusive local line ranges.
pub fn rewrite_references(
    source: &str,
    eligible_lines: &[RangeInclusive<usize>],
    rules: &[ReferenceRule],
    mappings: &[Mapping],
) -> Result<RewrittenFile, String> {
    // Validate all ranges and compile rules before producing any output.
    let ranges = validate_ranges(eligible_lines, source.split_inclusive('\n').count())?;
    let compiled = compile_rules(rules, mappings)?;
    let mut edits = Vec::new();
    let mut offset = 0;
    let mut range_index = 0;

    // Search only original eligible line bodies, retaining original file byte offsets.
    for (index, line) in source.split_inclusive('\n').enumerate() {
        let line_number = index + 1;
        // This apparently linear search is efficient because both "source" and "ranges" are sorted
        // by line number, and because "range_index" does not restart with each search.
        while range_index < ranges.len() && ranges[range_index].end <= line_number {
            range_index += 1;
        }
        if range_index < ranges.len() && ranges[range_index].contains(&line_number) {
            // Strip all EOL chars fom "line" to produce "body".
            let body = line.strip_suffix('\n').unwrap_or(line);
            let body = body.strip_suffix('\r').unwrap_or(body);
            for compiled in &compiled {
                let mut start = 0;
                while let Some(captures) = compiled.regex.captures_at(body, start) {
                    let full = captures.get(0).unwrap();
                    let number = captures
                        .get(compiled.number_capture)
                        .filter(|m| !m.is_empty())
                        .ok_or_else(|| {
                            format!(
                                "rule {:?}, line {line_number}: missing or empty number capture",
                                compiled.rule.name
                            )
                        })?;
                    if full.is_empty() || number.as_str() != compiled.mapping.old_spelling {
                        return Err(format!(
                            "rule {:?}, line {line_number}: number capture must equal \
                             original number {:?}",
                            compiled.rule.name, compiled.mapping.old_spelling
                        ));
                    }
                    edits.push(ReferenceEdit {
                        span: offset + number.start()..offset + number.end(),
                        line: line_number,
                        original: number.as_str().into(),
                        replacement: compiled.mapping.new_spelling.clone(),
                        rule: compiled.rule.name.clone(),
                        registry: compiled.mapping.registry.clone(),
                        group: compiled.mapping.group.clone(),
                        name: compiled.mapping.name.clone(),
                    });
                    // A trailing boundary may also be the next reference's leading boundary.
                    start = number.end();
                }
            }
        }
        offset += line.len();
    }

    // Resolve duplicate matches and check every edit before building the result.
    let edits = validate_edits(edits)?;
    let mut content = String::new();
    let mut cursor = 0;
    for edit in &edits {
        content.push_str(&source[cursor..edit.span.start]);
        content.push_str(&edit.replacement);
        cursor = edit.span.end;
    }
    content.push_str(&source[cursor..]);
    Ok(RewrittenFile { content, edits })
}

// Private functions

/// Compile each reference rule against only the mappings from its selected registry.
fn compile_rules<'a>(
    rules: &'a [ReferenceRule],
    mappings: &'a [Mapping],
) -> Result<Vec<CompiledRule<'a>>, String> {
    let mut compiled = Vec::new();
    for rule in rules {
        if rule.name.is_empty() || rule.registry.is_empty() {
            return Err("reference rules require a nonempty name and registry".into());
        }
        // Validate the template even when the registry has no allocation mappings.
        let example = Mapping {
            registry: rule.registry.clone(),
            group: "example.".into(),
            name: Some("example".into()),
            old: 1,
            new: 2,
            old_spelling: "1".into(),
            new_spelling: "2".into(),
        };
        compile_template(rule, &example)?;
        for mapping in mappings.iter().filter(|m| m.registry == rule.registry) {
            validate_mapping(mapping)?;
            let regex = compile_template(rule, mapping)?;
            let number_capture = regex
                .capture_names()
                .position(|name| name == Some("number"))
                .unwrap();
            compiled.push(CompiledRule {
                mapping,
                regex,
                rule,
                number_capture,
            });
        }
    }
    Ok(compiled)
}

/// Compile one expanded template and require a nonempty match with a named number capture.
fn compile_template(rule: &ReferenceRule, mapping: &Mapping) -> Result<Regex, String> {
    let expanded =
        expand_pattern(&rule.pattern, mapping).map_err(|e| format!("rule {:?}: {e}", rule.name))?;
    let regex = Regex::new(&expanded).map_err(|e| format!("rule {:?}: {e}", rule.name))?;
    if regex.is_match("") {
        return Err(format!(
            "rule {:?}: pattern must not match empty text",
            rule.name
        ));
    }
    if !regex.capture_names().any(|name| name == Some("number")) {
        return Err(format!(
            "rule {:?}: pattern requires a named number capture",
            rule.name
        ));
    }
    Ok(regex)
}

/// Expand placeholders once with escaped literal mapping values, never as regex syntax.
fn expand_pattern(template: &str, mapping: &Mapping) -> Result<String, String> {
    let mut remaining = template;
    let mut expanded = String::new();
    let mut has_number = false;
    while let Some(start) = remaining.find("${") {
        expanded.push_str(&remaining[..start]);
        let token = &remaining[start + 2..];
        let end = token
            .find('}')
            .ok_or("unterminated reference placeholder")?;
        let value = match &token[..end] {
            "group" => mapping.group.as_str(),
            "name" => mapping
                .name
                .as_deref()
                .ok_or("name placeholder requires an explicit record name")?,
            "number" => {
                has_number = true;
                &mapping.old_spelling
            }
            name => return Err(format!("unknown reference placeholder: {name}")),
        };
        // Verbose regex mode ignores bare whitespace, so encode it explicitly.
        for character in regex::escape(value).chars() {
            if character.is_whitespace() {
                write!(expanded, "\\x{{{:x}}}", u32::from(character)).unwrap();
            } else {
                expanded.push(character);
            }
        }
        remaining = &token[end + 1..];
    }
    expanded.push_str(remaining);
    if !has_number {
        return Err("reference pattern requires a ${number} placeholder".into());
    }
    Ok(expanded)
}

/// Coalesce identical replacements and reject overlapping or contradictory matches.
fn validate_edits(mut edits: Vec<ReferenceEdit>) -> Result<Vec<ReferenceEdit>, String> {
    edits.sort_by_key(|edit| (edit.span.start, edit.span.end));
    let mut unique: Vec<ReferenceEdit> = Vec::new();
    for edit in edits {
        if let Some(previous) = unique.last() {
            if previous.span == edit.span && previous.replacement == edit.replacement {
                continue;
            }
            if edit.span.start < previous.span.end {
                return Err(format!(
                    "rules {:?} and {:?}, byte {}: overlapping or contradictory \
                     reference replacements",
                    previous.rule, edit.rule, edit.span.start
                ));
            }
        }
        unique.push(edit);
    }
    unique.retain(|edit| edit.original != edit.replacement);
    Ok(unique)
}

/// Check that each mapping's original and replacement spellings represent its numeric values.
fn validate_mapping(mapping: &Mapping) -> Result<(), String> {
    for (spelling, value) in [
        (&mapping.old_spelling, mapping.old),
        (&mapping.new_spelling, mapping.new),
    ] {
        if spelling.is_empty()
            || !spelling.bytes().all(|b| b.is_ascii_digit())
            || spelling.parse::<u64>() != Ok(value)
        {
            return Err(format!(
                "registry {:?}, group {:?}: invalid number spelling {spelling:?}",
                mapping.registry, mapping.group
            ));
        }
    }
    Ok(())
}

/// Validate, sort, and merge one-based inclusive line ranges without allocating a per-line mask.
fn validate_ranges(
    ranges: &[RangeInclusive<usize>],
    line_count: usize,
) -> Result<Vec<Range<usize>>, String> {
    let mut normalized = Vec::new();
    for range in ranges {
        if range.is_empty() || *range.start() == 0 || *range.end() > line_count {
            return Err(format!(
                "invalid eligible line range {range:?} for {line_count} lines"
            ));
        }
        let end = range
            .end()
            .checked_add(1)
            .ok_or("eligible line range overflow")?;
        normalized.push(*range.start()..end);
    }
    normalized.sort_by_key(|range| range.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for range in normalized {
        if let Some(previous) = merged.last_mut()
            && range.start <= previous.end
        {
            previous.end = previous.end.max(range.end);
            continue;
        }
        merged.push(range);
    }
    Ok(merged)
}
