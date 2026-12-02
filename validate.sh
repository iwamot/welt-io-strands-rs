#!/bin/bash
set -e

# mise
eval "$(mise activate bash)"
mise fmt
mise install

# Rust
cargo fmt
cargo clippy --locked --all-targets -- -D warnings
cargo deny --locked check
if [[ -n "$CI" ]]; then
  cargo llvm-cov --locked --lcov --output-path lcov.info
else
  cargo llvm-cov --locked
fi
# --allow-dirty: the pre-commit hook runs this with the commit's changes staged.
cargo publish --locked --dry-run --allow-dirty

# The example agents, each a project of its own
for example in examples/agent examples/harness; do
  (
    cd "$example"
    cargo fmt
    cargo clippy --locked --all-targets -- -D warnings
  )
done

# Shared lint tasks
mise run gha-lint
mise run shell-lint
mise run docker-lint examples/agent/Dockerfile examples/harness/Dockerfile

# Check for uncommitted changes
git diff --exit-code
