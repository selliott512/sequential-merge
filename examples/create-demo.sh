#!/usr/bin/env bash
# Create a persistent, disposable Git repository for previewing and applying sequential merges.
set -euo pipefail

if (( $# > 1 )); then
    echo "Usage: bash examples/create-demo.sh [NEW_DIRECTORY]" >&2
    exit 2
fi
project_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
if (( $# == 1 )); then
    mkdir -- "$1"
    demo_dir=$(cd -- "$1" && pwd)
else
    demo_dir=$(mktemp -d "${TMPDIR:-/tmp}/sequential-merge-demo.XXXXXX")
fi

# All commits and configuration below belong only to the newly created demo.
git init -q --template= -b local "$demo_dir"
git -C "$demo_dir" config user.name 'Sequential Merge Demo'
git -C "$demo_dir" config user.email 'demo@example.invalid'
git -C "$demo_dir" config commit.gpgsign false
git -C "$demo_dir" config core.autocrlf false
mkdir -p "$demo_dir/registry" "$demo_dir/src"
cat > "$demo_dir/.sequential-merge.toml" <<'TOML'
stable = 'stable'

[profiles.oids]
files = ['registry/*.txt']
pattern = '(?m)^(?<group>1\.)(?<number>[0-9]+) -- (?<name>[^\n]+)\n'

[profiles.oids.references.src]
files = ['src/**/*.rs']
registry = 'registry/oids.txt'
pattern = '"${group}(?<number>${number})"'
TOML
printf '1.1 -- base\n' > "$demo_dir/registry/oids.txt"
printf 'let existing = "1.1";\n' > "$demo_dir/src/references.rs"
# Save a short entry point so the long cargo invocation need not be copied.
{
    printf '#!/usr/bin/env bash\nset -euo pipefail\ncd -- "$(dirname -- "$0")"\n'
    printf 'exec cargo run --locked --manifest-path %q -- merge "$@"\n' "$project_root/Cargo.toml"
} > "$demo_dir/run-demo.sh"
chmod +x "$demo_dir/run-demo.sh"
cat > "$demo_dir/README.md" <<'MARKDOWN'
# Sequential merge demo

First preview the changes with full diffs:

```sh
./run-demo.sh -v -v --dry-run
```

Then apply those changes:

```sh
./run-demo.sh -v -v
```

Updates are committed by default. Review with `git show`. To leave changes
unstaged instead, add `--no-git-commit` and review with `git diff`.
MARKDOWN

git -C "$demo_dir" add .
git -C "$demo_dir" commit -q -m 'Demo BASE'

git -C "$demo_dir" checkout -q -b stable
printf '1.1 -- base\n1.2 -- stable\n1.3 -- more-stable\n' > "$demo_dir/registry/oids.txt"
printf '1.1 -- stable-only\n' > "$demo_dir/registry/stable-only.txt"
git -C "$demo_dir" add .
git -C "$demo_dir" commit -q -m 'Demo stable additions'

git -C "$demo_dir" checkout -q local
printf '1.1 -- base\n1.2 -- local\n' > "$demo_dir/registry/oids.txt"
printf 'let existing = "1.1";\nlet added = ("1.2", "1.2");\n' > "$demo_dir/src/references.rs"
git -C "$demo_dir" add .
git -C "$demo_dir" commit -q -m 'Demo local additions and references'

printf 'Demo repository: %s\nRun the dry-run preview with:\n  %q -v -v --dry-run\n' "$demo_dir" "$demo_dir/run-demo.sh"
printf 'Expected: local 1.2 becomes 1.4, both new references become 1.4, and the stable-only record file is left to Git.\n'
