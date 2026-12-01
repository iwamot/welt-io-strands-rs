#!/bin/bash
set -euo pipefail

# mise (rust only — a full `mise install` is not needed to build and test)
eval "$(mise activate bash)"
mise install rust

# CI (compatibility.yml) runs this once per supported Rust version — the
# rust-version floor upward — by setting MISE_RUST_VERSION.
# Locally: MISE_RUST_VERSION=1.96 ./compatibility.sh
cargo test --locked

# The same suite again, with every direct dependency dropped to the floor of
# its range, so the `>=` in Cargo.toml stays a tested claim. The floors are
# read from cargo's own view of the manifest rather than repeated here, and a
# requirement other than a single `>=` bound is reported and left alone
# rather than guessed at.
lock_backup=$(mktemp)
cp Cargo.lock "$lock_backup"
trap 'cp "$lock_backup" Cargo.lock; rm -f "$lock_backup"' EXIT

# Each floor is named with the version now locked for it, since another
# dependency may lock a second version under the same name. An assignment,
# not a process substitution, so that a failure here stops the script.
floors=$(
  cargo metadata --format-version 1 | python3 -c '
import json
import re
import sys

metadata = json.load(sys.stdin)
root = metadata["resolve"]["root"]
manifest = next(p for p in metadata["packages"] if p["id"] == root)
node = next(n for n in metadata["resolve"]["nodes"] if n["id"] == root)
locked = {}
for dep in node["deps"]:
    if any(kind["kind"] is None for kind in dep["dep_kinds"]):
        package = next(p for p in metadata["packages"] if p["id"] == dep["pkg"])
        locked[package["name"]] = package["version"]
for dep in manifest["dependencies"]:
    if dep["kind"] is not None:
        continue
    name, req = dep["name"], dep["req"]
    match = re.fullmatch(r">=\s*(\d+\.\d+\.\d+)", req)
    if match is None:
        print(f"skipping {name}: {req} is not a single >= bound", file=sys.stderr)
        continue
    print(f"{name}@{locked[name]} {match.group(1)}")
'
)
if [[ -z "$floors" ]]; then
  echo "No dependency floors were read from Cargo.toml." >&2
  exit 1
fi
while read -r spec floor; do
  echo "floor: $spec -> $floor"
  cargo update --package "$spec" --precise "$floor"
done <<<"$floors"
cargo test --locked
