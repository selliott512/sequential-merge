//! Read-only repository orchestration combining record merges and local reference fixups.

// Imports

use crate::{
    Configuration,
    git::{GitRepository, GitRevisions, validate_path},
    merge::{Mapping, RecordInputs, merge_records},
    references::{ReferenceEdit, ReferenceRule, rewrite_references},
};
use regex::bytes::Regex;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

// Types and implementations

/// The purpose of a proposed file change in the repository plan.
#[derive(Debug, PartialEq, Eq)]
pub enum FileKind {
    Record,
    Reference,
}

/// Compiled root-relative wildcard selectors, without external glob dependencies.
pub struct FileSelector {
    patterns: Vec<Regex>,
}

// Match tracked Git paths using a small, explicit portable wildcard grammar.
impl FileSelector {
    /// Match a repository-relative path, including native Unix filename bytes.
    pub fn matches(&self, path: &Path) -> bool {
        #[cfg(windows)]
        let path = path.as_os_str().to_string_lossy().replace('\\', "/");
        #[cfg(windows)]
        let bytes = path.as_bytes();
        #[cfg(not(windows))]
        let bytes = path.as_os_str().as_encoded_bytes();
        self.patterns.iter().any(|pattern| pattern.is_match(bytes))
    }

    /// Compile nonempty selectors supporting *, ?, and whole-component ** wildcards.
    pub fn new(patterns: &[String]) -> Result<Self, String> {
        if patterns.is_empty() {
            return Err("at least one file selector is required".into());
        }
        Ok(Self {
            patterns: patterns
                .iter()
                .map(|pattern| glob_regex(pattern))
                .collect::<Result<_, _>>()?,
        })
    }
}

/// A complete proposed file result relative to the original local commit.
#[derive(Debug)]
pub struct PlannedChange {
    pub path: PathBuf,
    pub kind: FileKind,
    pub original: Option<String>,
    pub content: String,
    pub reference_edits: Vec<ReferenceEdit>,
    pub updated_records: usize,
}

/// A fully validated repository plan; constructing it never changes repository state.
#[derive(Debug)]
pub struct RepositoryPlan {
    pub revisions: GitRevisions,
    pub local_branch: Option<String>,
    pub stable_name: String,
    pub changes: Vec<PlannedChange>,
    pub mappings: Vec<Mapping>,
    pub record_files: usize,
    pub reference_files: usize,
}

// Public functions

/// Plan selected record merges and reference edits using committed inputs only.
pub fn plan_merge(
    repo: &GitRepository,
    config: &Configuration,
    stable: &str,
    profile_name: Option<&str>,
) -> Result<RepositoryPlan, String> {
    let revisions = repo.revisions(stable)?;
    let profiles: Vec<_> = match profile_name {
        Some(name) => vec![(
            name,
            config
                .profiles
                .get(name)
                .ok_or_else(|| format!("unknown profile: {name}"))?,
        )],
        None => config
            .profiles
            .iter()
            .map(|(name, profile)| (name.as_str(), profile))
            .collect(),
    };
    if profiles.is_empty() {
        return Err("no profiles configured".into());
    }

    // Collect every tracked path present in any of the three snapshots.
    let mut paths = BTreeSet::new();
    for commit in [&revisions.base, &revisions.local, &revisions.stable] {
        paths.extend(repo.paths(commit)?);
    }

    // Index each side's Git change statuses by path, using base as the starting point.
    let local_path_to_status: BTreeMap<_, _> = repo
        .changes(&revisions.base, &revisions.local)?
        .into_iter()
        .map(|(s, p)| (p, s))
        .collect();
    let stable_path_to_status: BTreeMap<_, _> = repo
        .changes(&revisions.base, &revisions.stable)?
        .into_iter()
        .map(|(s, p)| (p, s))
        .collect();

    let mut registry_to_profile_name = BTreeMap::new();
    let mut profile_name_to_record_pattern = BTreeMap::new();
    let mut path_to_reference_rules: BTreeMap<PathBuf, Vec<ReferenceRule>> = BTreeMap::new();

    // Select and validate every profile before computing any output.
    for (name, profile) in &profiles {
        let context = |e| format!("profile {name:?}: {e}");
        let selector = FileSelector::new(&profile.files).map_err(context)?;
        profile_name_to_record_pattern.insert(*name, profile.record_pattern().map_err(context)?);
        let rules = profile.reference_rules(name)?;
        for path in paths.iter().filter(|path| selector.matches(path)) {
            if let Some(previous) = registry_to_profile_name.insert(path.clone(), *name) {
                return Err(format!(
                    "{path:?}: record file selected by both profiles {previous:?} and {name:?}"
                ));
            }
        }
        for rule in rules {
            let registry = Path::new(&rule.registry);
            if !selector.matches(registry) || !paths.contains(registry) {
                return Err(format!(
                    "rule {:?}: registry {:?} must be a record file selected by its profile",
                    rule.name, rule.registry
                ));
            }
            let short_name = rule.name.strip_prefix(&format!("{name}.")).unwrap();
            let reference_selector =
                FileSelector::new(&profile.references[short_name].files).map_err(context)?;
            for path in paths.iter().filter(|path| reference_selector.matches(path)) {
                path_to_reference_rules
                    .entry(path.clone())
                    .or_default()
                    .push(rule.clone());
            }
        }
    }
    for path in path_to_reference_rules.keys() {
        if registry_to_profile_name.contains_key(path) {
            return Err(format!(
                "{path:?}: a file cannot be selected as both records and references"
            ));
        }
    }

    // Limit record processing to local changes, leaving local deletions to Git.
    registry_to_profile_name.retain(|path, _| {
        local_path_to_status
            .get(path)
            .is_some_and(|status| status != "D")
    });

    // Preserve local-only changes and merge only divergent committed record snapshots.
    let mut changes = BTreeMap::new();
    let mut mappings = Vec::new();
    for (path, owner) in &registry_to_profile_name {
        // Accept only adds and modifications on either side. Local deletions are already skipped.
        validate_path_statuses(
            path,
            "selected whole-file deletion, rename, or type change",
            &["A", "M"],
            [
                local_path_to_status.get(path),
                stable_path_to_status.get(path),
            ],
        )?;

        // Read the three committed snapshots and merge them with the engine used by merge-file.
        let base_contents = repo.read_file_at_commit(&revisions.base, path)?;
        let local_contents = repo.read_file_at_commit(&revisions.local, path)?;
        let stable_contents = repo.read_file_at_commit(&revisions.stable, path)?;
        let registry = path
            .to_str()
            .ok_or_else(|| format!("{path:?}: record registry paths must be UTF-8"))?;
        let merged = merge_records(
            registry,
            &profile_name_to_record_pattern[owner],
            RecordInputs {
                base: base_contents.as_deref().unwrap_or(""),
                local: local_contents.as_deref().unwrap_or(""),
                stable: stable_contents.as_deref().unwrap_or(""),
            },
        )?;

        // Keep renumbering mappings for the reference pass, even if the registry needs no edit.
        mappings.extend(merged.mappings);
        if local_contents.as_deref() != Some(merged.content.as_str()) {
            // Count proposed records whose exact text is not retained from Local.
            let pattern = &profile_name_to_record_pattern[owner];
            let original = pattern.parse(local_contents.as_deref().unwrap_or(""))?;
            let proposed = pattern.parse(&merged.content)?;
            let mut remaining_record_counts = BTreeMap::new();
            for record in original.records {
                *remaining_record_counts
                    .entry(record.text)
                    .or_insert(0_usize) += 1;
            }
            let updated_records = proposed
                .records
                .iter()
                .filter(|record| {
                    let count = remaining_record_counts.entry(record.text).or_default();
                    if *count > 0 {
                        *count -= 1;
                        false
                    } else {
                        true
                    }
                })
                .count();
            changes.insert(
                path.clone(),
                PlannedChange {
                    path: path.clone(),
                    kind: FileKind::Record,
                    original: local_contents,
                    content: merged.content,
                    reference_edits: vec![],
                    updated_records,
                },
            );
        }
    }

    // Reference eligibility comes from base-to-local changes, never stable edits or dirty files.
    for (path, rules) in &path_to_reference_rules {
        let local_status = local_path_to_status.get(path);
        validate_path_statuses(
            path,
            "selected referencing-file rename or type change",
            &["A", "M", "D"],
            [local_status, stable_path_to_status.get(path)],
        )?;
        if !matches!(local_status.map(String::as_str), Some("A" | "M")) {
            continue;
        }
        let Some(source) = repo.read_file_at_commit(&revisions.local, path)? else {
            continue;
        };
        let lines = repo.changed_local_lines(&revisions, path)?;
        let rewritten = rewrite_references(&source, &lines, rules, &mappings)
            .map_err(|e| format!("{path:?}: {e}"))?;
        if rewritten.content != source {
            changes.insert(
                path.clone(),
                PlannedChange {
                    path: path.clone(),
                    kind: FileKind::Reference,
                    original: Some(source),
                    content: rewritten.content,
                    reference_edits: rewritten.edits,
                    updated_records: 0,
                },
            );
        }
    }
    Ok(RepositoryPlan {
        local_branch: repo.branch()?,
        stable_name: stable.to_owned(),
        revisions,
        changes: changes.into_values().collect(),
        mappings,
        record_files: registry_to_profile_name.len(),
        reference_files: path_to_reference_rules.len(),
    })
}

// Private functions

/// Translate the documented wildcard grammar into an anchored byte regex for Git paths.
fn glob_regex(pattern: &str) -> Result<Regex, String> {
    validate_path(Path::new(pattern))
        .map_err(|e| format!("invalid file selector {pattern:?}: {e}"))?;
    let parts: Vec<_> = pattern.split('/').collect();
    let mut regex = String::from("(?s-u)\\A");
    for (index, part) in parts.iter().enumerate() {
        if *part == "**" {
            if index + 1 == parts.len() {
                regex.push_str(".*");
            } else {
                regex.push_str("(?:[^/]+/)*");
            }
            continue;
        }
        if part.contains("**") {
            return Err(format!(
                "selector {pattern:?}: ** must occupy a complete path component"
            ));
        }
        for c in part.chars() {
            match c {
                '*' => regex.push_str("[^/]*"),
                '?' => regex.push_str("(?u:[^/])"),
                c => regex.push_str(&regex::escape(&c.to_string())),
            }
        }
        if index + 1 < parts.len() {
            regex.push('/');
        }
    }
    regex.push_str("\\z");
    Regex::new(&regex).map_err(|e| format!("invalid file selector {pattern:?}: {e}"))
}

/// Validate the reported change status on either side, ignoring unchanged paths.
fn validate_path_statuses(
    path: &Path,
    context: &str,
    allowed: &[&str],
    statuses: [Option<&String>; 2],
) -> Result<(), String> {
    for status in statuses.into_iter().flatten() {
        if !allowed.contains(&status.as_str()) {
            return Err(format!("{path:?}: {context} is unsupported ({status})"));
        }
    }
    Ok(())
}
