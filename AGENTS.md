# sequential-merge

Rust tool for merging sequential records such as OIDs and messages. Records are
recognized with multiline regexes and named `group`, `number`, and `name`
captures. Preserve stable numbering and renumber local additions conservatively;
report ambiguity rather than silently discarding content.

Read README.md for usage and docs/merge-details.md for merge/recovery behavior.
Commands are `inspect-file`, `merge-file`, and `merge` (optional `--dry-run`).
Both merge modes require a clean working tree and index by default. Force mode
allows unrelated changes while validating planned paths and Git operation state.
Fetching is opt-in and is skipped during dry runs.
Process only locally added or modified record files; skip local deletions and
stable-only files. Reference fixups affect locally changed lines.
Merge creates an ordinary commit by default; top-level `commit` and
`--git-commit`/`--no-git-commit` control this. Dry-run previews changes and commits.
Writes use backups and rollback; crash recovery is manual. There is no Git
merge-driver integration.
`main.rs` handles the CLI; `apply.rs` applies plans with rollback; `records.rs`
parses records; `merge.rs` is the in-memory merge engine; `references.rs` rewrites
references; `git.rs` reads snapshots and creates commits; `repository.rs` plans
operations; `lib.rs` exposes modules and shared configuration.

## Organization and style

- Use Rust's snake_case for variables and functions; command-related names should
  correspond to command names, e.g. `inspect_file` for `inspect-file`.
- Begin each source and test file with a short `//!` module introduction.
- Introduce every top-level declaration and function/method with a brief
  one-sentence comment. Use `///` for documentation, placed before attributes
  such as `#[derive(...)]`; use `//` to introduce implementation blocks.
- Use simple section headers: `// Imports`, `// Constants`,
  `// Types and implementations`, and `// Functions`. Omit empty sections.
  Split public and private free functions into separate sections when useful.
- Alphabetize types and aliases together; keep implementation blocks with their
  corresponding types. Alphabetize functions within each section, including
  `main()` without a special exception, and methods within implementation blocks.
- Add short comments introducing meaningful stages inside longer functions.
  Keep long strings readable in source while preserving their output exactly.
- Keep CLI and filesystem handling separate from the in-memory record engine.
  Prefer minimal dependencies and standard-library temporary-file helpers.

## Errors and validation

Use exit codes 0 for success/help, 1 for operation failures, and 2 for incorrect
invocation. Report errors to stderr as `sequential-merge: <message>`; reserve
stdout for results or help. Input/validation conflicts must not emit a partial
merged result or modify input files. See docs/merge-details.md for details.

For code changes, run `cargo fmt --check`,
`cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked`.
Keep examples/ working; file-command tests compare outputs with expected.txt
and verify inputs remain unchanged. Repository tests cover application and commits. No new tests are
needed for comment-only or ordering-only edits; check formatting and compilation
as appropriate. Keep Cargo.lock and avoid unrelated changes.
