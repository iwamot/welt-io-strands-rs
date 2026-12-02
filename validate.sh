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

# The example agent, a project of its own
(
  cd examples/agent
  cargo fmt
  cargo clippy --locked --all-targets -- -D warnings
)

# Shared lint tasks
mise run gha-lint
mise run shell-lint
mise run docker-lint examples/agent/Dockerfile

# Check for uncommitted changes
git diff --exit-code
