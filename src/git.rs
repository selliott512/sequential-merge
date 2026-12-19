//! Git snapshot discovery, local line eligibility, and commits of selected updates.

// Imports

use std::{
    ffi::OsString,
    ops::RangeInclusive,
    path::{Component, Path, PathBuf},
    process::{Command, Output},
};

// Types and implementations

/// A discovered working-tree repository accessed through Git without shell interpolation.
#[derive(Debug)]
pub struct GitRepository {
    root: PathBuf,
}

// Discover snapshots and derive eligible lines without changing repository state.
impl GitRepository {
    /// Read the attached local branch name, leaving detached HEAD unnamed.
    pub fn branch(&self) -> Result<Option<String>, String> {
        let output = self
            .command()
            .args(["symbolic-ref", "--quiet", "--short", "HEAD"])
            .output()
            .map_err(|e| e.to_string())?;
        match output.status.code() {
            Some(0) => Ok(Some(
                String::from_utf8(output.stdout)
                    .map_err(|e| e.to_string())?
                    .trim_end()
                    .to_owned(),
            )),
            Some(1) => Ok(None),
            _ => Err(format!(
                "read local branch: {}",
                String::from_utf8_lossy(&output.stderr)
            )),
        }
    }

    /// Read changed local-side line ranges relative to base for one literal repository path.
    pub fn changed_local_lines(
        &self,
        revisions: &GitRevisions,
        path: &Path,
    ) -> Result<Vec<RangeInclusive<usize>>, String> {
        validate_commit(&revisions.base)?;
        validate_commit(&revisions.local)?;
        validate_path(path)?;
        // Read the snapshots first to reject unsupported file types and encodings.
        self.read_file_at_commit(&revisions.base, path)?;
        let Some(local) = self.read_file_at_commit(&revisions.local, path)? else {
            return Ok(vec![]);
        };

        // Request a zero-context diff from base to local with color and external diff tools disabled.
        let output = run(self
            .command()
            .args([
                "diff",
                "--patch",
                "--text",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--no-renames",
                "--unified=0",
                "--inter-hunk-context=0",
                "--diff-algorithm=myers",
                "--no-indent-heuristic",
            ])
            .arg(&revisions.base)
            .arg(&revisions.local)
            .arg("--")
            .arg(path))?;
        let local_line_count = local.split_inclusive('\n').count();
        let mut ranges = Vec::new();

        // Read the local line range from each hunk header, skipping deletion-only hunks.
        for line in output
            .stdout
            .split(|b| *b == b'\n')
            .filter(|line| line.starts_with(b"@@ "))
        {
            let fields: Vec<_> = line.split(|b| b.is_ascii_whitespace()).take(4).collect();
            if fields.len() != 4 || fields[3] != b"@@" {
                return Err("unexpected Git diff hunk header".into());
            }
            let local_range = std::str::from_utf8(fields[2])
                .map_err(|e| e.to_string())?
                .strip_prefix('+')
                .ok_or("missing local range in Git diff hunk")?;
            let (start, count) = local_range.split_once(',').unwrap_or((local_range, "1"));
            let start = start.parse::<usize>().map_err(|e| e.to_string())?;
            let count = count.parse::<usize>().map_err(|e| e.to_string())?;
            if count == 0 {
                continue;
            }
            let end = start
                .checked_add(count - 1)
                .ok_or("Git diff line range overflow")?;
            if start == 0 || end > local_line_count {
                return Err("Git diff range exceeds local file contents".into());
            }
            ranges.push(start..=end);
        }
        Ok(ranges)
    }

    /// List snapshot changes with NUL-delimited paths, retaining both sides of detected renames.
    pub fn changes(&self, base: &str, other: &str) -> Result<Vec<(String, PathBuf)>, String> {
        validate_commit(base)?;
        validate_commit(other)?;
        let output = run(self
            .command()
            .args([
                "diff",
                "--name-status",
                "--no-color",
                "-z",
                "--find-renames",
                "--no-ext-diff",
                "--no-textconv",
            ])
            .arg(base)
            .arg(other)
            .arg("--"))?;
        let fields: Vec<_> = output
            .stdout
            .split(|b| *b == 0)
            .filter(|s| !s.is_empty())
            .collect();
        let mut changes = Vec::new();
        let mut cursor = 0;
        while cursor < fields.len() {
            let status = std::str::from_utf8(fields[cursor]).map_err(|e| e.to_string())?;
            let paths = if status.starts_with('R') { 2 } else { 1 };
            if cursor + paths >= fields.len() {
                return Err("unexpected Git change-list output".into());
            }
            for path in &fields[cursor + 1..=cursor + paths] {
                changes.push((
                    status.to_owned(),
                    PathBuf::from(path_string(path.to_vec())?),
                ));
            }
            cursor += paths + 1;
        }
        Ok(changes)
    }

    /// Require a clean working tree and index and no Git operation in progress.
    pub fn check_clean(&self) -> Result<(), String> {
        let status = run(self.command().args([
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ]))?;
        if !status.stdout.is_empty() {
            return Err(
                "working tree and index must be clean, including untracked files; \
                 commit or discard changes before running merge"
                    .into(),
            );
        }
        self.check_idle()
    }

    /// Require that no unfinished Git operation can affect this merge.
    pub fn check_idle(&self) -> Result<(), String> {
        for state in [
            "MERGE_HEAD",
            "CHERRY_PICK_HEAD",
            "REVERT_HEAD",
            "rebase-merge",
            "rebase-apply",
            "sequencer",
        ] {
            let output = run(self.command().args(["rev-parse", "--git-path", state]))?;
            let path = PathBuf::from(path_string(
                output
                    .stdout
                    .strip_suffix(b"\n")
                    .unwrap_or(&output.stdout)
                    .to_vec(),
            )?);
            let path = if path.is_absolute() {
                path
            } else {
                self.root.join(path)
            };
            if path.exists() {
                return Err(format!(
                    "Git operation in progress ({state}); finish or abort it before running merge"
                ));
            }
        }
        Ok(())
    }

    /// Require the selected paths to have no staged changes relative to HEAD.
    pub(crate) fn check_index_paths(&self, paths: &[PathBuf]) -> Result<(), String> {
        self.check_paths(
            ["diff", "--cached", "--quiet", "--exit-code", "--"],
            paths,
            "index",
        )
    }

    /// Check for Git differences in a nonempty set of literal paths.
    fn check_paths<const N: usize>(
        &self,
        args: [&str; N],
        paths: &[PathBuf],
        location: &str,
    ) -> Result<(), String> {
        if paths.is_empty() {
            return Ok(());
        }
        for path in paths {
            validate_path(path)?;
        }
        let output = self
            .command()
            .args(args)
            .args(paths)
            .output()
            .map_err(|e| format!("cannot run Git: {e}"))?;
        match output.status.code() {
            Some(0) => Ok(()),
            Some(1) => Err(format!(
                "planned merge paths have changes in the {location}"
            )),
            _ => Err(git_error(&output)),
        }
    }

    /// Require the selected paths to match the index, including tracked file modes.
    pub(crate) fn check_worktree_paths(&self, paths: &[PathBuf]) -> Result<(), String> {
        self.check_paths(
            ["diff", "--quiet", "--exit-code", "--"],
            paths,
            "working tree",
        )
    }

    /// Construct a Git invocation with literal pathspecs and optional locking disabled.
    fn command(&self) -> Command {
        let mut command = Command::new("git");
        command
            .arg("--literal-pathspecs")
            .arg("-C")
            .arg(&self.root)
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_NO_LAZY_FETCH", "1");
        command
    }

    /// Commit only the applied paths using normal hooks, identity, and signing settings.
    pub fn commit_paths(
        &self,
        expected_head: &str,
        paths: &[PathBuf],
        message: &str,
    ) -> Result<String, String> {
        self.commit_paths_with_force(expected_head, paths, message, false)
    }

    /// Commit only the applied paths, optionally preserving unrelated staged changes.
    pub fn commit_paths_with_force(
        &self,
        expected_head: &str,
        paths: &[PathBuf],
        message: &str,
        force: bool,
    ) -> Result<String, String> {
        if self.head()? != expected_head {
            return Err("HEAD changed before committing the applied changes".into());
        }
        self.check_idle()?;
        self.check_index_paths(paths)?;
        if !force {
            run(self
                .command()
                .args(["diff", "--cached", "--quiet", "--exit-code"]))?;
        }
        run(self
            .command()
            .args(["commit", "--only", "--message", message, "--"])
            .args(paths))?;
        self.head()
    }

    /// Discover the working-tree root from a directory without fetching or modifying Git state.
    pub fn discover(directory: &Path) -> Result<Self, String> {
        let output = run(Command::new("git")
            .arg("-C")
            .arg(directory)
            .args(["rev-parse", "--show-toplevel"]))?;
        let mut bytes = output.stdout;
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
        }
        if cfg!(windows) && bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
        Ok(Self {
            root: PathBuf::from(path_string(bytes)?),
        })
    }

    /// Fetch updated refs using Git's configured default remote.
    pub fn fetch(&self) -> Result<(), String> {
        run(self.command().arg("fetch")).map(|_| ())
    }

    /// Resolve the current HEAD commit for application-time consistency checks.
    pub fn head(&self) -> Result<String, String> {
        self.resolve("HEAD")
    }

    /// List all tracked leaf paths in a committed snapshot without consulting the live index.
    pub fn paths(&self, commit: &str) -> Result<Vec<PathBuf>, String> {
        validate_commit(commit)?;
        let output = run(self
            .command()
            .args(["ls-tree", "-r", "-z", "--name-only", commit]))?;
        output
            .stdout
            .split(|b| *b == 0)
            .filter(|path| !path.is_empty())
            .map(|path| path_string(path.to_vec()).map(PathBuf::from))
            .collect()
    }

    /// Read a regular UTF-8 file from a commit, keeping an absent path distinct from an empty file.
    pub fn read_file_at_commit(&self, commit: &str, path: &Path) -> Result<Option<String>, String> {
        validate_commit(commit)?;
        validate_path(path)?;
        let output = run(self
            .command()
            .args(["ls-tree", "-z", "--full-tree"])
            .arg(commit)
            .arg("--")
            .arg(path))?;
        if output.stdout.is_empty() {
            return Ok(None);
        }
        let entries: Vec<_> = output
            .stdout
            .split(|b| *b == 0)
            .filter(|entry| !entry.is_empty())
            .collect();
        if entries.len() != 1 {
            return Err(format!(
                "{}: expected one literal file path",
                path.display()
            ));
        }
        let header = entries[0].split(|b| *b == b'\t').next().unwrap();
        let fields: Vec<_> = header.split(|b| *b == b' ').collect();
        if fields.len() != 3
            || ![b"100644".as_slice(), b"100755".as_slice()].contains(&fields[0])
            || fields[1] != b"blob"
        {
            return Err(format!(
                "{}: snapshot path must be a regular file",
                path.display()
            ));
        }
        let blob = std::str::from_utf8(fields[2]).map_err(|e| e.to_string())?;
        let content = run(self.command().args(["cat-file", "blob", blob]))?;
        String::from_utf8(content.stdout)
            .map(Some)
            .map_err(|e| format!("{} at {commit}: {e}", path.display()))
    }

    /// Resolve a revision to a full commit ID while preventing option interpretation.
    fn resolve(&self, revision: &str) -> Result<String, String> {
        if revision.is_empty() {
            return Err("stable revision must not be empty".into());
        }
        let output = run(self
            .command()
            .args(["rev-parse", "--verify", "--end-of-options"])
            .arg(format!("{revision}^{{commit}}")))?;
        let id = String::from_utf8(output.stdout)
            .map_err(|e| e.to_string())?
            .trim()
            .to_owned();
        validate_commit(&id)?;
        Ok(id)
    }

    /// Resolve HEAD and stable once and require a unique best common ancestor.
    pub fn revisions(&self, stable: &str) -> Result<GitRevisions, String> {
        // Resolve local HEAD and the stable revision to validated commit IDs.
        let local = self.resolve("HEAD")?;
        let stable = self.resolve(stable)?;

        // Find all best common ancestors so an ambiguous base can be rejected.
        let output = self
            .command()
            .args(["merge-base", "--all", &local, &stable])
            .output()
            .map_err(|e| e.to_string())?;
        if output.status.code() == Some(1) && output.stdout.is_empty() {
            return Err("local and stable have no merge base; check repository history".into());
        }
        if !output.status.success() {
            return Err(git_error(&output));
        }
        let bases = String::from_utf8(output.stdout).map_err(|e| e.to_string())?;
        let bases: Vec<_> = bases.lines().collect();
        if bases.len() != 1 {
            return Err(format!("expected one merge base, found {}", bases.len()));
        }

        // Validate the merge-base ID before returning it alongside local and stable.
        let base = bases[0];
        validate_commit(base)?;
        Ok(GitRevisions {
            base: base.into(),
            local,
            stable,
        })
    }

    /// Return the discovered working-tree root for resolving repository-relative configuration.
    pub fn root(&self) -> &Path {
        &self.root
    }
}

/// Immutable commit IDs identifying base, local HEAD, and the stable revision.
#[derive(Debug)]
pub struct GitRevisions {
    pub base: String,
    pub local: String,
    pub stable: String,
}

// Private functions

/// Describe a failed Git command without discarding its diagnostic output.
fn git_error(output: &Output) -> String {
    format!(
        "Git command failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    )
}

/// Decode a Git path using native Unix bytes or UTF-8 on other platforms.
fn path_string(bytes: Vec<u8>) -> Result<OsString, String> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Ok(OsString::from_vec(bytes))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(bytes)
            .map(OsString::from)
            .map_err(|e| e.to_string())
    }
}

/// Run Git and return stdout only when the command exits successfully.
fn run(command: &mut Command) -> Result<Output, String> {
    let output = command
        .output()
        .map_err(|e| format!("cannot run Git: {e}"))?;
    if !output.status.success() {
        return Err(git_error(&output));
    }
    Ok(output)
}

/// Require resolved SHA-1 or SHA-256 commit IDs before inserting revision arguments.
fn validate_commit(commit: &str) -> Result<(), String> {
    if ![40, 64].contains(&commit.len()) || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("expected a resolved commit ID".into());
    }
    Ok(())
}

/// Require a nonempty repository-relative path without parent traversal or normalization aliases.
pub(crate) fn validate_path(path: &Path) -> Result<(), String> {
    if path.as_os_str().is_empty()
        || path
            .as_os_str()
            .as_encoded_bytes()
            .split(|b| *b == b'/' || (cfg!(windows) && *b == b'\\'))
            .any(|part| part.is_empty() || part == b"." || part == b"..")
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(
            "expected a nonempty repository-relative file path without . or .. components".into(),
        );
    }
    Ok(())
}
