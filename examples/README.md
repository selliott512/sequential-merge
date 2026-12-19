# Persistent examples

Run these commands from the repository root. Each scenario contains:

- `base.txt`: the common ancestor.
- `local.txt`: local work whose additions may be renumbered.
- `stable.txt`: stable work whose numbers are preserved.
- `expected.txt`: the exact expected merged result.

All scenarios use [config.toml](config.toml). The commands print merged content
to stdout and mappings to stderr; they do not modify the input files. These
single-file scenarios need no temporary files or separate Git repositories.

## OIDs: independently numbered groups

```sh
cargo run --locked -- merge-file --config examples/config.toml --profile oids examples/oids/base.txt examples/oids/local.txt examples/oids/stable.txt
```

Local record 12 becomes 14 in group `11.22.33.44.1.` and 13 in group
`11.22.33.44.2.`. Stable's additions and both group headings are preserved.

Append `| diff -u examples/oids/expected.txt -` to the command to compare its
output with the expected result. An exact match produces no diff output.
Allocation messages still appear on stderr.

## Messages: comments and continuation lines

```sh
cargo run --locked -- merge-file --config examples/config.toml --profile messages examples/messages/base.txt examples/messages/local.txt examples/messages/stable.txt
```

`COMMENT_MSG_12` becomes `COMMENT_MSG_14`. Its preceding blank line, comment,
and continuation line travel with it. The existing multiline message remains
unchanged.

## Multiline OID elements

```sh
cargo run --locked -- merge-file --config examples/config.toml --profile xml_oids examples/xml-oids/base.txt examples/xml-oids/local.txt examples/xml-oids/stable.txt
```

The local OID ends in 12 instead of 11. Its comment, tags, name, and
indentation are preserved. This demonstrates matching XML-shaped text; the
profile is not a general XML parser.

The XML pattern includes the record's trailing newline, so appending another
record preserves the separation between elements.

## Inspect the original snippets

The [snippets file](snippets.txt) contains both OIDs and messages. Inspect
either format independently:

```sh
cargo run --locked -- inspect-file --config examples/config.toml --profile oids examples/snippets.txt
cargo run --locked -- inspect-file --config examples/config.toml --profile messages examples/snippets.txt
```

These commands validate and describe records without merging or writing files.
The integration tests run all three merge scenarios and compare their complete
outputs against `expected.txt` so these examples stay usable as the tool evolves.

## Repository demo

Create a new persistent demo repository, separate from this project:

```sh
./examples/create-demo.sh
```

The generator prints the directory and a preview command. To choose a location
yourself, pass a directory that does not yet exist:

```sh
./examples/create-demo.sh /tmp/my-sequential-merge-demo
cd /tmp/my-sequential-merge-demo
./run-demo.sh -v -v --dry-run
./run-demo.sh -v -v
```

The generator creates local and stable branches, record snapshots, reference
files, and `.sequential-merge.toml`. The executable `run-demo.sh` and a tiny
README with these instructions are tracked in `Demo BASE`, so newly generated
demos start with a clean working tree. The runner invokes `merge` from the demo
root using this project's Cargo manifest and forwards all supplied options.

The preview proposes two file changes: the local OID `1.2` becomes `1.4`, and
both references on the added local line become `1.4`. The stable-only record
file is left for a later Git merge. `--dry-run` leaves files untouched; omitting
it applies the changes and creates an ordinary commit; review with `git show`.
Add `--no-git-commit` to leave changes unstaged instead; then commit or discard them
before running again. Neither command performs a Git branch merge
or accesses a remote.
