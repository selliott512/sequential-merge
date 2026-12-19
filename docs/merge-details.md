# Merge behavior and recovery

These details supplement the [commands](../README.md#commands) and
[configuration](../README.md#configuration) sections of the README.

## Record merging

These are file-merge engine rules. Repository `merge` first limits processing
to locally added or modified registries; it skips local file deletions and
stable-only files. Selected files must be regular UTF-8 text. Detected renames
and unsupported file-type changes are rejected. A registry modified locally but
deleted in Stable requires manual resolution.

Files changed only on one side use that side unchanged; identical local and
stable files also pass through unchanged. Other files are parsed and validated.
Existing identified records use a three-way comparison: accept one-sided edits,
accept identical edits on both sides, and reject differing edits. Delete a
record when one side deletes it and the other leaves it unchanged, or both
delete it. A deletion versus an edit is a conflict. Changing the number of
an existing record is currently unsupported. Without an explicit name,
missing base records are rejected because edits cannot be distinguished from
deletions reliably.

Stable's layout is the foundation. New local records append within their groups.
If the append position would move a local addition across meaningful unmatched
text, such as a section heading, the merge reports ambiguous placement.
Equal additions retain stable's number; different contents under the same
name conflict. Associated comments and continuation lines are part of
that comparison. Allocation uses base and stable maxima so a deletion does not
immediately recycle a number. Explicit zero padding is retained. The entire
result is reparsed and checked for record preservation and valid final numbering.
Numbers deleted before base cannot be reserved without additional allocation
history. Deleting a record does not remove or validate references to it; dangling
reference detection remains a separate future feature. Changing a name
or group changes its matching key and is not inferred to be a rename.

Text outside records is reconciled between shared base record anchors. One-sided
changes and identical changes are retained. The engine conservatively
rejects differing edits within the same unmatched region, even if a finer text
merge could resolve them. When two snapshots contain the same intervening
records in the same order, the comparison also considers where unmatched text
appears around those records, including when checking for changes from base.
Reordered base anchors, ambiguous text
placement, and new groups without a safe insertion point also fail. A new group
can append at EOF in a record-only stream; files with ordinary trailing text
may need a more explicit placement convention.

## Reference updates

Reference matching uses original local text and Base-to-Local added/modified
line ranges. The planner reads only locally added or modified reference files,
which must be UTF-8. Deleted lines do not qualify; new files qualify in full. All
matching references on a changed line are eligible, including references in
parts of the line the user did not edit. Matches cannot cross physical lines.

Each mapping is scoped to its registry file and group. Replacements preserve
untouched bytes, LF/CRLF endings, and missing final newlines. Identical edits
are coalesced; conflicting or overlapping edits abort the operation. The tool
does not remove references when records or registry files are deleted.

## Application and recovery

The complete plan and report are computed before file replacement. Both modes
validate HEAD and verify affected working files match their committed local
bytes. A working file that differs only by a full LF-to-CRLF checkout conversion
is accepted and its replacement is written with CRLF endings. Symlink paths
and other checkout differences are rejected. Force mode
allows unrelated working-tree and index changes. It rejects staged or tracked
working-tree changes on paths the plan would update, and still rejects
unfinished Git operations.

Application stages synced copies of the original working-file bytes and the
proposed replacement in temporary
`.sequential-merge-*` directories beside each destination, retaining permissions.
On Unix, these directories and the temporary directories used for verbose
diffs are created with owner-only permissions.
All destinations and HEAD are rechecked before replacements begin. If a file
replacement fails, earlier replacements are rolled back. Rollback refuses to
overwrite a file whose contents changed unexpectedly; failures report retained
backup paths for manual recovery. No unrelated stable-branch files are imported.

Replacement is atomic per file, not across all files. A process crash or power
loss can leave partial updates and staging directories. Automatic crash recovery
is not implemented: retained directories contain `recovery.txt` identifying the
destination, plus `original` and (until installed) `proposed` snapshots. Review
the files before restoring backups or discarding changes with Git, then remove
the staging directories. Do not edit the repository concurrently with merge.

## Commits

Repository `merge` commits updates by default. Set top-level `commit = false`
to leave changes unstaged by default, or `commit = true` to make the default
explicit. `--git-commit` and `--no-git-commit` override configuration; supplying both
is an invocation error. These options do not apply to the low-level file commands.

```toml
stable = 'origin/master'
commit = true
# Profile tables follow these top-level settings.
```

Only files updated by the tool are included. Force mode preserves unrelated staged changes. Git identity, hooks, and signing
settings are respected. The hard-coded message uses a subject within 50 columns
and body lines within 72 columns:

```text
Update sequential records with sequential-merge

Merge stable records, renumber local additions, and update
configured references on locally changed lines.
```

The report ends with `Creating commit <hash>`, or `Would create commit` during
a dry run (the eventual hash is not known). At `-v` the subject follows, and at
`-vv` the full message follows. This section is omitted when commits are disabled
or no files change. Dry runs do not execute commit hooks or signing, so those
can still fail during an actual run. If committing fails, an operation error
explains that file updates succeeded; applied changes remain for review. A normal
Git commit failure leaves those changes unstaged. Hook side effects are not
rolled back.

This creates an **ordinary commit**, not a Git merge commit; it does not record
Stable as a second parent. A later Git merge or rebase is a separate step and
can still report conflicts, including competing end-of-file additions even when
the tool's result contains Stable's records. Review such conflicts and keep the
tool's updated record contents where appropriate. Rebasing earlier local commits
may also require manual conflict resolution.

