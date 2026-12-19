# sequential-merge

When multiple people maintain an ordered list in a text file, they often append
items on separate Git branches, causing merge conflicts. If the items are
sequentially numbered, independent additions can also receive the same number.
Resolving these collisions requires renumbering items and updating references
to them in other files. sequential-merge helps prepare these changes for merging
by combining additions, assigning sequential numbers to local additions, and
updating their references.
sequential-merge aims to be [safe](#safety) and [secure](#security).

![Stable additions 4–6 are merged into Local, renumbering local additions from 4–6 to 7–9.](docs/images/sequential-merge.svg)

## Terminology

- **Base:** the common ancestor of the local and stable revisions, used to
  determine what changed on each side.
- **Group:** a set of records in a registry with its own numbering. If no group
  is captured, all records in the file belong to one group.
- **Local:** the current Git revision (`HEAD`), whose added records may need
  renumbering to reconcile them with stable.
- **Merge:** this tool's record-aware reconciliation of local and stable changes,
  including renumbering and reference updates. Merging the Git branches remains
  a separate step.
- **Name:** a record's optional identity, unique within its group in a registry.
  It allows the tool to match the same record even when its number changes.
- **Number:** an optional decimal integer assigned to a record within its group.
- **Record:** one complete entry matched by the configured pattern, including
  any captured group, name, and number, plus associated text. A record can span
  multiple lines.
- **Reference:** text that refers to a record, usually in another file. Configured
  patterns identify references to update when a record is renumbered.
- **Registry:** a file containing records recognized by a configured pattern.
- **Stable:** the Git revision whose established numbers are preserved, typically
  a shared main branch.

## Usage

Use `merge` for the normal repository workflow. The file commands are mainly
for setting up record patterns and troubleshooting merges. Use `inspect-file`
to see what a pattern recognizes and `merge-file` to see how three snapshots
merge in isolation. Both commands read the configuration and supplied files,
write results to standard output, and run without Git. They leave the files
intact.

Start with `sequential-merge merge --dry-run` to preview the changes, then run
`sequential-merge merge` to apply and commit them. By default, both require a clean
working tree and index. The stable revision and file patterns come from your
configuration. Merging or rebasing the Git branches remains a separate step.

Run `sequential-merge --help` for this command summary.

```
Usage:
    sequential-merge COMMAND [OPTIONS]
    Place common and command-specific options after COMMAND.

  Common options:
      -c, --config    PATH  Config file; default: .sequential-merge.toml
                              Default: repository root for merge; current directory otherwise
                            Explicit paths are relative to the current directory
      -h, --help            Show help; use COMMAND --help for command-specific help
      -p, --profile   NAME  Profile to use; required for file commands, defaults to all for merge
      -v, --verbose         Set verbosity for merge; repeat to include diffs

  Repository commands:
    sequential-merge merge [OPTIONS]  Merge records in locally changed registry files

  Additional merge command options:
      -f, --force           Allow unrelated working-tree and index changes
      -F, --no-force        Require a clean working tree and index
      -g, --git-commit      Create a Git commit; overrides configuration
      -G, --no-git-commit   Leave changes unstaged; overrides configuration
                              Default: config's commit value, or true if omitted
      -n, --dry-run         Preview without making changes
      -r, --git-fetch       Update remote refs with git fetch, except in dry runs
      -R, --no-git-fetch    Skip fetching
      -s, --stable    REV   Stable revision; required here or in config's stable value

  File commands (use the common options above):
    sequential-merge inspect-file [OPTIONS] FILE  Inspect records in one file
    sequential-merge merge-file [OPTIONS] BASE LOCAL STABLE  Merge one file to stdout without changing any files

  Positional parameters:
    BASE    File containing the common ancestor
    FILE    Registry file to inspect
    LOCAL   File containing local records, eligible for renumbering
    STABLE  File containing stable records, preserving their numbers

Exit status: 0 success, 1 operation failed, 2 incorrect invocation.
```

## Build and install

Build sequential-merge with Cargo, or use the prebuilt binaries described in the
next section, [Prepared release builds](#prepared-release-builds).

Building from source requires Rust 1.88 or newer (edition 2024). `cargo install`
builds an optimized executable and installs it as `sequential-merge`
(`sequential-merge.exe` on Windows).

The tool targets Linux, macOS, and Windows; verification so far has been on
Linux. Other operating systems may work but are untested. The repository command
`merge` requires Git on `PATH` and a working-tree repository. The `-file` commands
do not require Git.

From the project directory, install to the default location, normally
`~/.cargo/bin` (`%USERPROFILE%\.cargo\bin` on Windows):

```sh
cargo install --path . --locked
```

To use another installation root, specify `--root`. For example, the following
installs to `/usr/local/bin`, provided you have write access:

```sh
cargo install --path . --locked --root /usr/local
```

Ensure the resulting `bin` directory is on your `PATH`.

The examples below assume `sequential-merge` is on your `PATH`. To run from source
without installing, replace `sequential-merge` with `cargo run --locked --`.
Run Cargo from this project's directory, or use its `--manifest-path` option to
point to this project's `Cargo.toml` when working in another repository.

## Prepared release builds

Prebuilt downloads are provided for the platforms below. Each OS and CPU
combination has its own download, with no Rust installation required.

| OS | Rust targets | Compatibility approach |
|---|---|---|
| Linux | `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` | Static musl; no destination glibc requirement |
| Windows | `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc` | Static C runtime; Windows system DLLs remain required |
| macOS | `x86_64-apple-darwin`, `aarch64-apple-darwin` | Deployment targets 10.12 (Intel) and 11.0 (Apple Silicon) |

Choose the ZIP matching your OS and CPU. The filename includes the version and
Rust target from the table. Each ZIP contains one directory named after the
archive, with the executable alongside `README.md`, `Cargo.lock`, `LICENSE`,
`docs/`, and `examples/`. Verify the archive as shown below, then extract it and
place the executable in a directory on your `PATH`. Repository operations still
require Git.

These build settings aim for broad compatibility; not every older OS version
has been tested.

Releases are immutable and include release and build attestations. Verification
checks that your downloaded archive matches a published release asset and has
provenance from this project's release workflow on a GitHub-hosted runner,
using the expected source tag. For example, download and verify the Linux x86-64
archive with a recent GitHub CLI:

```sh
version=v0.1.0
archive=sequential-merge-${version}-x86_64-unknown-linux-musl.zip

gh release download "$version" -R selliott512/sequential-merge -p "$archive" &&
gh release verify-asset "$version" "$archive" -R selliott512/sequential-merge &&
gh attestation verify "$archive" -R selliott512/sequential-merge \
  --deny-self-hosted-runners \
  --source-ref "refs/tags/$version" \
  --signer-workflow "selliott512/sequential-merge/.github/workflows/release.yml"
```

Adjust the version and archive name for your release and platform. If all three
commands succeed, you can be confident that the downloaded archive matches the
release and has the expected build provenance. See
[GitHub artifact attestations](https://docs.github.com/en/actions/concepts/security/artifact-attestations)
for more information.

## Build integration

A project's build can provide a dedicated `sequential-merge` target. The
executable must be available before that target runs, either:

- Installed on the user's `PATH`.
- Bundled with the project for the appropriate OS and CPU, and invoked by path.
- Built from source by the build system using Cargo, then invoked from its build
  output directory (or through `cargo run --locked --`).

The target should normally invoke `sequential-merge merge` from the project's
Git working tree. For example, a Makefile target using an installed executable:

```makefile
.PHONY: sequential-merge
sequential-merge:
	sequential-merge merge
```

Create and commit a configuration file at the repository root, normally
`.sequential-merge.toml`. Define the stable revision, record profiles and file
patterns, and any reference rules as described in the configuration sections
below. By default, the target requires a clean working tree and index and creates
a commit. Add `--dry-run` to preview the changes.

## Commands

### merge

Reconcile committed local changes with the stable revision, update references,
and create an ordinary Git commit. Preview first:

```sh
sequential-merge merge --dry-run
sequential-merge merge
```

Local is `HEAD`; Stable comes from configuration or `--stable`. Both revisions
must have a unique common ancestor. If Stable is a remote-tracking branch
such as `origin/master`, use `--git-fetch` to refresh it before the merge.
Fetching is off by default. Dry runs use the locally available refs and report
when they skip a requested fetch.

Both modes require a clean working tree and index by default, including no
untracked files. `--force` allows unrelated changes. Files selected for update
must still match HEAD in the working tree and index. A CRLF checkout of a file
stored with LF endings is supported and keeps its CRLF endings. An unfinished
Git operation always blocks the merge.

Only registries added or modified locally are considered. Local-only changes
remain unchanged; files changed on both sides are reconciled record by record.
During record reconciliation, stable numbering is preserved. Numbered additions
found only in Local receive consecutive numbers within their group, starting
one above the highest number in Base or Stable (or at 1 for a new group).
For example, if the highest number in Base or Stable is 2, the first local-only
addition receives 3 even if its original number was 20 and was unused in Stable.

Stable-only files and local file deletions are left to Git. References are
updated only on lines added or modified locally relative to Base; all matching
references on those lines are eligible.

Set `verbose` in the configuration, or use `-v` for Git information and per-file
counts and `-vv` (or `-v -v`) to include diffs. Any CLI verbosity flag replaces
the configured level. File commands accept the flag and use their usual output.
`--no-git-commit` leaves updates unstaged. A run with no changes creates no
commit. Merging or rebasing the Git branches remains a separate step and can
still require conflict resolution.

For a disposable Git repository demonstrating the workflow, see the
[repository demo](examples/README.md#repository-demo). Detailed merge rules and
recovery procedures are in [Merge behavior and recovery](docs/merge-details.md).

### inspect-file

Inspect how a profile recognizes records in one file, without changing it:

```sh
sequential-merge inspect-file --config examples/config.toml --profile oids examples/snippets.txt
```

The table shows UTF-8 byte offsets, group, number, name, and escaped record text.
Offsets start at zero; the end offset is exclusive. Missing fields are blank,
and a note explains content-derived identity when no name is captured. The
summary counts matched records and unmatched text spans separately.

Use this command to check a pattern before merging. Successful inspection
validates the matches, but a pattern matching zero records may still be wrong.

### merge-file

Merge three explicitly supplied file snapshots without changing any files:

```sh
sequential-merge merge-file --config examples/config.toml --profile oids \
  examples/oids/base.txt examples/oids/local.txt examples/oids/stable.txt
```

The inputs are Base, Local (eligible for renumbering), and Stable (preserves its
numbers). These roles are independent of Git's `ours` and `theirs` labels.
The complete merged result goes to stdout; number mappings and errors go to
stderr. Conflicts produce no merged output. To save the result, redirect stdout
to a new file, not an input file. This command requires no Git repository and
does not apply reference fixups.

[examples/](examples/README.md) contains persistent OID, message, and multiline
XML scenarios, including their expected results.

## Configuration

Create `.sequential-merge.toml` at the repository root, or use `--config PATH`.
Explicit config paths are relative to the current directory. The `-file`
commands look for the default config in the current directory instead.

Define at least one profile describing a record format and its files. `merge`
uses all profiles unless `--profile NAME` selects one; the file commands require
an explicit profile and use the supplied files instead of file selectors.

### Configuration parameters

| Parameter | Meaning |
|---|---|
| `commit` | Whether `merge` creates a commit; defaults to `true`. `--git-commit` and `--no-git-commit` override it and cannot be combined. |
| `fetch` | Whether to run `git fetch` before planning an actual merge. Defaults to `false`. `--git-fetch` and `--no-git-fetch` override it. |
| `force` | Whether to allow unrelated working-tree and index changes. Defaults to `false`. `--force` and `--no-force` override it. |
| `stable` | Stable Git revision. Required for `merge` unless supplied with `--stable`; no implicit branch default. |
| `verbose` | Reporting level for `merge`: `0` for summaries (default), `1` for Git information and per-file counts, or `2` to include diffs. CLI verbosity flags override this value. |
| `profiles.NAME.files` | List of registry file selectors; nonempty for `merge`, optional for file commands. |
| `profiles.NAME.pattern` | Required regex matching a complete record, including associated text and any comments or continuation lines. |
| `profiles.NAME.references.RULE.files` | Required nonempty list of selectors for files containing references. |
| `profiles.NAME.references.RULE.pattern` | Required regex template identifying references and the number to replace. |
| `profiles.NAME.references.RULE.registry` | Required repository-relative path of the registry whose numbers the rule refers to; it must be selected by the parent profile. |

`NAME` and `RULE` are names you choose. Reference rules are optional; without
them, no references are changed. Unknown configuration keys are rejected.
A file cannot belong to two record profiles or be both a registry and a
referencing file.

Record patterns use three optional named captures:

| Capture | Meaning when present | When omitted |
|---|---|---|
| `group` | Groups records into independently numbered lists. | One group for the entire file. |
| `name` | Identifies a record within its group and registry. | Record text excluding the number is used as its identity; if there is no number, the entire record is used. |
| `number` | ASCII decimal integer eligible for renumbering. | Records are merged without number allocation. |

Captures must be nonempty and nonoverlapping. Numbers must fit in `u64`;
original zero padding is preserved. Names and numbers must be unique within
each group, and the last record in each group must have its highest number.
The full match defines the record; unmatched text is retained. Include any
associated comments or continuation lines in the pattern. Take care not to
capture a file-header comment as part of the first record.

Reference templates substitute `${group}`, `${number}`, and optional `${name}`
with escaped literal values from a renumbering mapping. `${name}` requires an
explicit record name. `${number}` is required, and a named `number` capture
must select exactly that original number. For example,
`"${group}(?<number>${number})"` matches a quoted OID and replaces only its number.
Reference matches stay within one physical line. Multiple references are
supported, and replacements use original text so they do not cascade.

File selectors are case-sensitive and relative to the repository root. `*`
matches within a path component, `?` matches one non-separator Unicode character,
and `**` spans path components, including zero directories in `**/`. `**` must
occupy an entire component. Use forward slashes; other characters, including
brackets, are literal. The reference rule's registry path requires forward
slashes and forbids `.` and `..` components.

### Configuration example

This profile recognizes dotted OIDs followed by `--` and a name, and fixes
quoted references in Rust source files:

```toml
stable = 'origin/master'
commit = true

[profiles.oids]
files = ['registry/*.txt']
pattern = '''
(?mx)
^(?<group>(?:[0-9]+\.)+)(?<number>[0-9]+)
[\x20\t]+--[\x20\t]+(?<name>[A-Za-z0-9_-]+)[\x20\t]*(?:\r?\n|\z)
'''

[profiles.oids.references.src]
files = ['src/**/*.rs']
registry = 'registry/oids.txt'
pattern = '"${group}(?<number>${number})"'
```

TOML literal strings preserve backslashes. This example uses verbose regex mode
`(?x)`, where whitespace is ignored and `#` starts a comment; `\x20` and `\t`
match literal spaces and tabs. Other regex styles can be used.

See [examples/config.toml](examples/config.toml) for message and multiline XML
profiles. The XML example matches a specific text layout, not arbitrary XML.

## Safety

- **Conservative file updates:** merge requires a clean working tree and index by default,
  computes and validates a complete plan, checks original bytes, and updates only
  selected record files and eligible references. `--dry-run` previews changes
  without applying them.
- **Rollback:** if a file replacement fails, the tool restores earlier updates
  from backups. If restoration fails or would overwrite unexpected edits, it
  retains the backups and reports their paths. A crash or power loss can leave
  partial updates; recovery in that case is manual.
- **Abort on conflict:** conflicting record changes or ambiguous inputs cause
  the tool to stop before updating any files. It reports the problem rather
  than guessing how to resolve it.

Rollback covers file-update failures. If the later Git commit fails, applied
changes remain available for review.

## Security

The project aims to make its behavior and release origins inspectable. These
safeguards reduce specific risks; they are not a guarantee that software has no
bugs or vulnerabilities.

- **Limited dependencies:** the direct dependencies are `regex`, `serde`, and
  `toml`; Cargo.lock pins transitive versions. Familiarity is not a security
  audit. Release builds use `--locked` and a pinned Rust compiler.
- **Dependency advisories:** A manual RustSec database review on 2026-10-10
  found no applicable published advisories for the locked dependency versions.
- **External programs:** `--git-fetch` or `fetch = true` invokes Git's fetch operation,
  which may contact the configured remote. The tool invokes Git and respects configured hooks,
  signing tools, filters, and helpers, which may execute other programs or access
  the network. Building from source also executes dependency build-time code.
- **Signed tags:** going forward, maintainer tags used for releases will be
  GPG-signed by Steven Elliott (`selliott512@gmail.com`) with fingerprint
  `90BB 5F79 7B0E D14D 310F 90BE 39B3 786A 18C9 3DAD`.
- **GitHub Attestations** Attestations are used so that, if checked, you know that
  downloaded binaries match the release and commit indicated, and that the binary
  was built on a GitHub runner.

## Development

The project's coding standard is described in [AGENTS.md](AGENTS.md). Before
submitting code changes, run these formatting, lint, and test checks:

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

When reading the code by command, start with `inspect-file` for record parsing,
then read `merge-file` for three-way merging and `merge` for the Git workflow.

`src/main.rs` handles arguments and output. `src/lib.rs` exposes modules and
shared configuration. `src/records.rs` recognizes whole records;
`src/merge.rs` performs pure three-way record merges without filesystem I/O.
`src/references.rs` rewrites references using explicit mappings and line ranges.
`src/git.rs` provides snapshot access and selected-file commits; `src/repository.rs`
selects files and builds a complete merge plan. `src/apply.rs` validates and
applies that plan with staged writes and rollback. The full test suite
requires Git on PATH and uses disposable repositories for Git integration tests.
CLI integration tests use standard-library temporary directories and check
that all persistent examples produce their exact expected output.

## License

sequential-merge is licensed under the [MIT License](LICENSE).
