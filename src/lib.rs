//! Shared configuration and the standalone record parsing and merge engines.
use serde::Deserialize;
use std::collections::BTreeMap;

/// Validated working-tree application with staged writes and rollback.
pub mod apply;

/// Git snapshots, local changed-line ranges, and commits of selected files.
pub mod git;

/// Record-aware three-way merging and number mappings.
pub mod merge;

/// Whole-record recognition, extraction, and validation.
pub mod records;

/// Pure reference rewriting using explicit mappings and eligible local lines.
pub mod references;

/// Read-only repository planning and root-relative file selectors.
pub mod repository;

/// The settings and named record profiles loaded from a TOML configuration file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configuration {
    #[serde(default = "default_commit")]
    pub commit: bool,
    #[serde(skip)]
    pub dry_run: bool,
    #[serde(default)]
    pub fetch: bool,
    #[serde(default)]
    pub force: bool,
    pub profiles: BTreeMap<String, Profile>,
    pub stable: Option<String>,
    #[serde(default)]
    pub verbose: u8,
}

/// A record pattern, optional record-file selectors, and named reference configurations.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    #[serde(default)]
    pub files: Vec<String>,
    pub pattern: String,
    #[serde(default)]
    pub references: BTreeMap<String, ReferenceConfig>,
}

/// File selectors and a pattern for one named reference rule and source registry.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReferenceConfig {
    pub files: Vec<String>,
    pub pattern: String,
    pub registry: String,
}

// Functions

/// Enable repository commits when the configuration omits the commit setting.
fn default_commit() -> bool {
    true
}
