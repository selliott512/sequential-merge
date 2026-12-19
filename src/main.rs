//! Command-line parsing, inspection, and repository or single-file merge execution.

// Imports

use sequential_merge::{
    Configuration,
    apply::{apply_plan_with_force, validate_plan_with_force},
    git::GitRepository,
    merge::{RecordInputs, merge_records},
    records::{Identity, ParsedFile, RecordPattern},
    repository::{FileKind, RepositoryPlan, plan_merge},
};
use std::{
    env,
    ffi::OsStr,
    fs,
    path::PathBuf,
    process::{Command as ProcessCommand, ExitCode},
};

// Constants

/// The ordinary commit message used for repository updates, wrapped within 50/72 columns.
const COMMIT_MESSAGE: &str = "Update sequential records with sequential-merge\n\n\
Merge stable records, renumber local additions, and update\n\
configured references on locally changed lines.\n";

/// Options accepted after any command.
const COMMON_USAGE: &str = "\
      -c, --config    PATH  Config file; default: .sequential-merge.toml
                              Default: repository root for merge; current directory otherwise
                            Explicit paths are relative to the current directory
      -h, --help            Show help; use COMMAND --help for command-specific help
      -p, --profile   NAME  Profile to use; required for file commands, defaults to all for merge
      -v, --verbose         Set verbosity for merge; repeat to include diffs";

/// Help text for inspecting a single file without changing it.
const INSPECT_FILE_USAGE: &str = "\
    sequential-merge inspect-file [OPTIONS] FILE  Inspect records in one file";

/// Usage synopsis for merging three explicit snapshots onto stdout.
const MERGE_FILE_USAGE: &str = "sequential-merge merge-file [OPTIONS] BASE LOCAL STABLE  \
    Merge one file to stdout without changing any files";

/// Options accepted only by repository merge.
const MERGE_OPTIONS: &str = "\
      -f, --force           Allow unrelated working-tree and index changes
      -F, --no-force        Require a clean working tree and index
      -g, --git-commit      Create a Git commit; overrides configuration
      -G, --no-git-commit   Leave changes unstaged; overrides configuration
                              Default: config's commit value, or true if omitted
      -n, --dry-run         Preview without making changes
      -r, --git-fetch       Update remote refs with git fetch, except in dry runs
      -R, --no-git-fetch    Skip fetching
      -s, --stable    REV   Stable revision; required here or in config's stable value";

/// Usage synopsis for repository merging.
const MERGE_USAGE: &str =
    "sequential-merge merge [OPTIONS]  Merge records in locally changed registry files";

// Types and implementations

/// Distinguish incorrect CLI usage from failures while performing an operation.
enum CliError {
    Usage(String),
    Operation(String),
}

// Construct usage errors with the shared command-line help text.
impl CliError {
    /// Attach usage guidance to an invalid command or argument diagnostic.
    fn usage(message: impl std::fmt::Display) -> Self {
        Self::Usage(format!("{message}\n{}", usage(None)))
    }
}

// Convert string errors from library operations into CLI operation failures.
impl From<String> for CliError {
    /// Treat library and input failures as operation errors unless explicitly classified otherwise.
    fn from(message: String) -> Self {
        Self::Operation(message)
    }
}

/// An implemented CLI operation; each invocation selects exactly one variant.
#[derive(PartialEq, Eq)]
enum Command {
    InspectFile,
    Merge,
    MergeFile,
}

// Parse command names and validate command-specific options.
impl Command {
    /// Resolve a CLI command name or report incorrect usage.
    fn from_name(name: &OsStr) -> Result<Self, CliError> {
        let spelling = name.to_str();
        [Self::InspectFile, Self::Merge, Self::MergeFile]
            .into_iter()
            .find(|command| Some(command.name()) == spelling)
            .ok_or_else(|| CliError::usage(format!("unknown command: {}", name.to_string_lossy())))
    }

    /// Return the command's spelling on the CLI.
    fn name(&self) -> &'static str {
        match self {
            Self::InspectFile => "inspect-file",
            Self::Merge => "merge",
            Self::MergeFile => "merge-file",
        }
    }

    /// Reject an option that is available only to the repository merge command.
    fn require_merge(&self, option: &str) -> Result<(), CliError> {
        if *self != Self::Merge {
            return Err(CliError::usage(format!(
                "{option} is only supported by merge"
            )));
        }
        Ok(())
    }
}

// Functions

/// Describe the proposed or created commit with optional subject and body details.
fn commit_report(hash: Option<&str>, verbosity: u8) -> String {
    let mut output = match hash {
        Some(hash) => format!("Creating commit {hash}\n"),
        None => "Would create commit\n".into(),
    };
    if verbosity > 0 {
        for line in COMMIT_MESSAGE
            .lines()
            .take(if verbosity > 1 { usize::MAX } else { 1 })
        {
            output.push_str(&format!("  {line}\n"));
        }
    }
    output
}

/// Parse arguments and execute repository merging or a low-level file command.
fn execute() -> Result<(), CliError> {
    // Identify the requested command.
    let mut args = env::args_os().skip(1);
    let command_name = args
        .next()
        .ok_or_else(|| CliError::usage("a command is required"))?;
    let command = Command::from_name(&command_name)?;

    // Parse the options and input paths shared by the file commands.
    let mut config_path = PathBuf::from(".sequential-merge.toml");
    let mut config_explicit = false;
    let mut dry_run = false;
    let mut commit_override = None;
    let mut fetch_override = None;
    let mut force_override = None;
    let mut profile_name = None;
    let mut stable_revision = None;
    let mut verbose_override: Option<u8> = None;
    let mut paths = Vec::new();
    while let Some(arg) = args.next() {
        // Non-UTF-8 arguments fall through with their original OS spelling.
        match arg.to_str().unwrap_or_default() {
            "--" => {
                paths.extend(args.map(PathBuf::from));
                break;
            }
            "--help" | "-h" => {
                print!("{}", usage(Some(&command)));
                return Ok(());
            }
            "--config" | "-c" => {
                config_explicit = true;
                config_path = args
                    .next()
                    .ok_or_else(|| CliError::usage("--config needs a path"))?
                    .into();
            }
            option @ ("--git-commit" | "-g" | "--no-git-commit" | "-G") => {
                command.require_merge(option)?;
                let requested = matches!(option, "--git-commit" | "-g");
                set_toggle(
                    &mut commit_override,
                    requested,
                    "--git-commit",
                    "--no-git-commit",
                )?;
            }
            option @ ("--force" | "-f" | "--no-force" | "-F") => {
                command.require_merge(option)?;
                let requested = matches!(option, "--force" | "-f");
                set_toggle(&mut force_override, requested, "--force", "--no-force")?;
            }
            option @ ("--git-fetch" | "-r" | "--no-git-fetch" | "-R") => {
                command.require_merge(option)?;
                let requested = matches!(option, "--git-fetch" | "-r");
                set_toggle(
                    &mut fetch_override,
                    requested,
                    "--git-fetch",
                    "--no-git-fetch",
                )?;
            }
            option @ ("--dry-run" | "-n") => {
                command.require_merge(option)?;
                dry_run = true;
            }
            option @ ("-v" | "--verbose" | "-vv") => {
                let level = verbose_override.unwrap_or(0) + if option == "-vv" { 2 } else { 1 };
                verbose_override = Some(level.min(2));
            }
            option @ ("--stable" | "-s") => {
                command.require_merge(option)?;
                stable_revision = Some(
                    args.next()
                        .ok_or_else(|| CliError::usage("--stable needs a revision"))?
                        .into_string()
                        .map_err(|_| CliError::usage("stable revision must be UTF-8"))?,
                );
            }
            "--profile" | "-p" => {
                profile_name = Some(
                    args.next()
                        .ok_or_else(|| CliError::usage("--profile needs a name"))?
                        .into_string()
                        .map_err(|_| CliError::usage("profile name must be UTF-8"))?,
                );
            }
            _ if arg.to_string_lossy().starts_with('-') => {
                return Err(CliError::usage(format!(
                    "unknown option: {}",
                    arg.to_string_lossy()
                )));
            }
            _ => paths.push(PathBuf::from(arg)),
        }
    }

    // Validate the required arguments for the selected command.
    let expected_path_count = match command {
        Command::InspectFile => 1,
        Command::Merge => 0,
        Command::MergeFile => 3,
    };
    if paths.len() != expected_path_count {
        return Err(CliError::usage(format!(
            "expected {expected_path_count} input file(s), got {}",
            paths.len()
        )));
    }
    if command != Command::Merge && profile_name.is_none() {
        return Err(CliError::usage("--profile is required"));
    }

    // Repository defaults are root-relative; an explicit config path is relative to the caller.
    let repository = if command == Command::Merge {
        let current_dir = env::current_dir().map_err(|e| e.to_string())?;
        let repository = GitRepository::discover(&current_dir)?;
        if !config_explicit {
            config_path = repository.root().join(config_path);
        }
        Some(repository)
    } else {
        None
    };

    // Load and validate the configuration, then apply CLI overrides.
    let config = {
        let config_text = fs::read_to_string(&config_path)
            .map_err(|e| format!("{}: {e}", config_path.display()))?;
        let mut config: Configuration = toml::from_str(&config_text).map_err(|e| e.to_string())?;
        if config.verbose > 2 {
            return Err("configuration verbose must be 0, 1, or 2".to_owned().into());
        }
        config.commit = commit_override.unwrap_or(config.commit);
        config.dry_run = dry_run;
        config.fetch = fetch_override.unwrap_or(config.fetch);
        config.force = force_override.unwrap_or(config.force);
        config.stable = stable_revision.or(config.stable);
        config.verbose = verbose_override.unwrap_or(config.verbose);
        config
    };
    match command {
        Command::InspectFile => {
            let record_pattern =
                file_record_pattern(&config, profile_name.as_deref().unwrap(), &command)?;
            // Read one file and display the records recognized by its pattern.
            let source = fs::read_to_string(&paths[0])
                .map_err(|e| format!("{}: {e}", paths[0].display()))?;
            let parsed = record_pattern
                .parse(&source)
                .map_err(|e| format!("{}: {e}", paths[0].display()))?;
            print!("{}", inspection_table(&parsed));
        }
        Command::Merge => {
            let repository = repository.as_ref().unwrap();
            if config.force {
                repository.check_idle()?;
            } else {
                repository.check_clean()?;
            }
            let stable = config.stable.as_deref().ok_or_else(|| {
                CliError::usage("merge requires --stable or stable in the configuration")
            })?;
            if config.fetch && !config.dry_run {
                repository.fetch()?;
            }
            let plan = plan_merge(repository, &config, stable, profile_name.as_deref())?;
            validate_plan_with_force(repository, &plan, config.force)?;
            let mut report = repository_report(&plan, &config)?;
            if !config.dry_run {
                apply_plan_with_force(repository, &plan, config.force)?;
            }
            if config.commit && !plan.changes.is_empty() {
                let hash = if config.dry_run {
                    None
                } else {
                    let paths = plan
                        .changes
                        .iter()
                        .map(|change| change.path.clone())
                        .collect::<Vec<_>>();
                    let hash = repository
                        .commit_paths_with_force(
                            &plan.revisions.local,
                            &paths,
                            COMMIT_MESSAGE,
                            config.force,
                        )
                        .map_err(|e| {
                            format!(
                                "file updates succeeded, but commit failed; \
                                 applied changes remain for review: {e}"
                            )
                        })?;
                    Some(hash)
                };
                report.push_str(&commit_report(hash.as_deref(), config.verbose));
            }
            print!("{report}");
        }
        Command::MergeFile => {
            let record_pattern =
                file_record_pattern(&config, profile_name.as_deref().unwrap(), &command)?;

            // Read the Base, Local, and Stable snapshots in argument order.
            let sources = paths
                .iter()
                .map(|path| {
                    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
                })
                .collect::<Result<Vec<_>, _>>()?;

            // Merge the snapshots before printing any result or number mappings.
            let merged = merge_records(
                &paths[1].to_string_lossy(),
                &record_pattern,
                RecordInputs {
                    base: &sources[0],
                    local: &sources[1],
                    stable: &sources[2],
                },
            )?;
            for mapping in &merged.mappings {
                eprintln!(
                    "sequential-merge: group {:?}, name {:?}: {} -> {} (references are unchanged)",
                    mapping.group, mapping.name, mapping.old_spelling, mapping.new_spelling
                );
            }
            print!("{}", merged.content);
        }
    }
    Ok(())
}

/// Compile a file command's record pattern and validate its configured reference rules.
fn file_record_pattern(
    config: &Configuration,
    profile_name: &str,
    command: &Command,
) -> Result<RecordPattern, String> {
    let profile = config
        .profiles
        .get(profile_name)
        .ok_or_else(|| format!("unknown profile: {profile_name}"))?;
    let record_pattern = profile.record_pattern()?;
    let reference_rules = profile.reference_rules(profile_name)?;

    // Explicit file commands do not discover or update configured referencing files.
    if !reference_rules.is_empty() {
        eprintln!(
            "sequential-merge: {:?} processes only the supplied record file; \
             reference rules are not applied",
            command.name()
        );
    }
    Ok(record_pattern)
}

/// Escape control characters so every table cell stays on one physical line.
fn inspection_cell(text: &str) -> String {
    text.chars().flat_map(char::escape_debug).collect()
}

/// Render byte spans and extracted fields as an aligned table with a separate summary.
fn inspection_table(parsed: &ParsedFile<'_>) -> String {
    let headers = [
        "Byte Start",
        "Byte End",
        "Group",
        "Number",
        "Name",
        "Record",
    ];

    // Start the row vector with the header array converted to owned strings.
    let mut rows = vec![headers.map(String::from)];

    // Leave Name blank for content-derived identities and remember to explain those blanks.
    let mut content_identity = false;
    for record in &parsed.records {
        let name = match &record.identity {
            Identity::Explicit(value) => inspection_cell(value),
            Identity::Content { .. } => {
                content_identity = true;
                String::new()
            }
        };
        rows.push([
            record.span.start.to_string(),
            record.span.end.to_string(),
            inspection_cell(record.group),
            record
                .number
                .as_ref()
                .map_or_else(String::new, |s| s.spelling.into()),
            name,
            inspection_cell(record.text),
        ]);
    }

    // Measure the first five columns in characters, including the headers.
    let widths: [usize; 5] = std::array::from_fn(|column| {
        rows.iter()
            .map(|row| row[column].chars().count())
            .max()
            .unwrap()
    });

    // Insert a separator with one hyphen per character in each ASCII header.
    rows.insert(1, headers.map(|header| "-".repeat(header.len())));

    // Separate cells with two spaces. Right-align the byte offsets, left-align the next
    // three columns, and leave the final Record column unpadded.
    let mut output = String::new();
    for row in rows {
        for (column, value) in row.iter().enumerate() {
            if column > 0 {
                output.push_str("  ");
            }
            if column < widths.len() {
                let width = widths[column];
                if column < 2 {
                    output.push_str(&format!("{value:>width$}"));
                } else {
                    output.push_str(&format!("{value:<width$}"));
                }
            } else {
                output.push_str(value);
            }
        }
        output.push('\n');
    }

    // Report the record and unmatched-span counts, then explain blank Name cells if needed.
    output.push_str(&format!(
        "\nMatched records:  {}\nUnmatched spans:  {}\n",
        parsed.records.len(),
        parsed.unmatched.len()
    ));
    if content_identity {
        output.push_str("\nNote: blank Name cells use content-derived identity.\n");
    }

    output
}

/// Show help or translate the merge outcome into a process exit status.
fn main() -> ExitCode {
    // Handle top-level help without requiring configuration or input files.
    if env::args_os()
        .nth(1)
        .is_some_and(|a| a == "--help" || a == "-h")
    {
        print!("{}", usage(None));
        return ExitCode::SUCCESS;
    }

    // Run the command and report any failure with a nonzero exit status.
    match execute() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let (message, code) = match error {
                CliError::Usage(message) => (message, 2),
                CliError::Operation(message) => (message, 1),
            };
            eprintln!(
                "sequential-merge: {}",
                message.trim_end_matches(['\r', '\n'])
            );
            ExitCode::from(code)
        }
    }
}

/// Render a compact unified diff using Git and isolated temporary input files.
fn repository_diff(original: &str, proposed: &str) -> Result<String, String> {
    // Reserve a unique directory atomically without changing repository files.
    let directory_builder = {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.recursive(false);
        builder
    };
    let mut attempt = 0_u64;
    let directory = loop {
        let candidate = env::temp_dir().join(format!(
            "sequential-merge-diff-{}-{attempt}",
            std::process::id()
        ));
        match directory_builder.create(&candidate) {
            Ok(()) => break candidate,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => attempt += 1,
            Err(error) => return Err(format!("create temporary diff directory: {error}")),
        }
    };
    // Collect all output before reporting, then remove the temporary snapshots.
    let diff_result = (|| {
        let before = directory.join("local");
        let after = directory.join("proposed");
        fs::write(&before, original).map_err(|e| e.to_string())?;
        fs::write(&after, proposed).map_err(|e| e.to_string())?;
        let output = ProcessCommand::new("git")
            .args([
                "diff",
                "--no-index",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--text",
                "--unified=3",
                "--",
            ])
            .arg(&before)
            .arg(&after)
            .output()
            .map_err(|e| e.to_string())?;
        if !matches!(output.status.code(), Some(0 | 1)) {
            return Err(format!(
                "render diff: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        let diff = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
        // File paths are already reported; retain only the unified diff hunks.
        Ok(diff
            .find("@@ ")
            .map_or_else(String::new, |start| diff[start..].to_owned()))
    })();
    let cleanup =
        fs::remove_dir_all(&directory).map_err(|e| format!("remove temporary diff directory: {e}"));
    let diff = diff_result?;
    cleanup?;
    Ok(diff)
}

/// Group proposed updates by file purpose and add details at the requested verbosity.
fn repository_report(plan: &RepositoryPlan, config: &Configuration) -> Result<String, String> {
    let mut output = String::new();
    if config.fetch && config.dry_run {
        output.push_str("Skipping git fetch in dry run; using locally available refs\n");
    }
    let verbosity = config.verbose;
    let action = if config.dry_run {
        "Would update"
    } else {
        "Updating"
    };
    if verbosity > 0 {
        let local_name = plan.local_branch.as_ref().map_or_else(String::new, |name| {
            format!(" for branch {}", inspection_cell(name))
        });
        output.push_str(&format!(
            "Git Information\n  Base   : {}\n  Local  : {}{}\n  Stable : {} for revision {}\n\n",
            plan.revisions.base,
            plan.revisions.local,
            local_name,
            plan.revisions.stable,
            inspection_cell(&plan.stable_name),
        ));
    }
    for (kind, label, item) in [
        (FileKind::Record, "record", "records"),
        (FileKind::Reference, "reference", "references"),
    ] {
        let changes: Vec<_> = plan
            .changes
            .iter()
            .filter(|change| change.kind == kind)
            .collect();
        output.push_str(&format!("{action} {} {label} files\n", changes.len()));
        if verbosity > 0 {
            for change in changes {
                let count = if kind == FileKind::Record {
                    change.updated_records
                } else {
                    change.reference_edits.len()
                };
                output.push_str(&format!(
                    "  {} : {count} {item}\n",
                    inspection_cell(&change.path.to_string_lossy())
                ));
                if verbosity > 1 {
                    let diff =
                        repository_diff(change.original.as_deref().unwrap_or(""), &change.content)?;
                    for line in diff.lines() {
                        output.push_str(&format!("    {line}\n"));
                    }
                }
            }
            output.push('\n');
        }
    }
    output.push_str(&format!("{action} {} files total\n", plan.changes.len()));
    Ok(output)
}

/// Record a toggle and reject a conflicting spelling in the same invocation.
fn set_toggle(
    value: &mut Option<bool>,
    requested: bool,
    enable: &str,
    disable: &str,
) -> Result<(), CliError> {
    if value.is_some_and(|previous| previous != requested) {
        return Err(CliError::usage(format!(
            "{enable} and {disable} cannot be combined"
        )));
    }
    *value = Some(requested);
    Ok(())
}

/// Render shared option descriptions for either all commands or one selected command.
fn usage(command: Option<&Command>) -> String {
    let commands = if let Some(command) = command {
        let synopsis = match command {
            Command::InspectFile => INSPECT_FILE_USAGE,
            Command::Merge => MERGE_USAGE,
            Command::MergeFile => MERGE_FILE_USAGE,
        };
        let mut help = format!(
            "    {synopsis}

  Common options:
      {COMMON_USAGE}"
        );
        if *command == Command::Merge {
            help.push_str(&format!(
                "\n\n  Additional merge command options:
      {MERGE_OPTIONS}"
            ));
        }
        help
    } else {
        format!(
            "    sequential-merge COMMAND [OPTIONS]
    Place common and command-specific options after COMMAND.

  Common options:
      {COMMON_USAGE}

  Repository commands:
    {MERGE_USAGE}

  Additional merge command options:
      {MERGE_OPTIONS}

  File commands (use the common options above):
    {INSPECT_FILE_USAGE}
    {MERGE_FILE_USAGE}"
        )
    };
    format!(
        "Usage:
{commands}{}

Exit status: 0 success, 1 operation failed, 2 incorrect invocation.\n",
        usage_parameters(command)
    )
}

/// Describe the applicable positional file paths in alphabetical order.
fn usage_parameters(command: Option<&Command>) -> String {
    let parameters = [
        ("BASE", "File containing the common ancestor"),
        ("FILE", "Registry file to inspect"),
        (
            "LOCAL",
            "File containing local records, eligible for renumbering",
        ),
        (
            "STABLE",
            "File containing stable records, preserving their numbers",
        ),
    ];
    if command == Some(&Command::Merge) {
        return String::new();
    }
    let mut output = "\n\n  Positional parameters:\n".to_owned();
    for (name, description) in parameters {
        if command == Some(&Command::InspectFile) && name != "FILE"
            || command == Some(&Command::MergeFile) && name == "FILE"
        {
            continue;
        }
        output.push_str(&format!("    {name:<8}{description}\n"));
    }
    output.pop();
    output
}
