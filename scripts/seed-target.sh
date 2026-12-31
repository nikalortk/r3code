#!/usr/bin/env bash
# Gives a new worktree a copy of the main checkout's build, so that its first
# build doesn't compile every dependency again. Does nothing if it can't help.
set -euo pipefail

here=$(git rev-parse --show-toplevel)
main=$(dirname "$(git rev-parse --path-format=absolute --git-common-dir)")
source="$main/target"

skip() {
  echo "Not copying a build: $1."
  exit 0
}

[[ "$here" != "$main" ]] || skip "this is the main checkout"
[[ ! -e "$here/target" ]] || skip "this worktree already has one"
[[ -d "$source" ]] || skip "$main has none, so run 'cargo build --profile fast' there"

# Cargo locks these files while it builds. Holding them keeps it from changing
# the build during the copy.
while IFS= read -r -d '' lock; do
  exec {fd}<"$lock"
  flock --shared --nonblock "$fd" || skip "$main is building right now"
done < <(find "$source" -maxdepth 3 -name '.cargo*lock' -print0)

# Copied under another name first, so an interrupted copy is never used. On
# btrfs and XFS the copy shares its disk space with the original.
partial=$(mktemp -d "$here/target.partial.XXXXXX")
trap 'rm -rf "$partial"' EXIT
cp -a --reflink=auto "$source" "$partial/target"

# Cargo goes by file dates, so it could take the main checkout's R3 Code for
# this worktree's. Forgetting our own crates makes it compile them again.
find "$partial/target" \( -path '*/.fingerprint/r3code*' -o -path '*/build/r3code*' \) \
  -prune -exec rm -rf {} +

mv -T "$partial/target" "$here/target"
echo "Copied the build from $source."
