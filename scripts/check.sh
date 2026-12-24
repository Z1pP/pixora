#!/usr/bin/env sh
# Local CI equivalent: formatting, clippy, tests and docs.
set -eu

echo "==> cargo fmt --check"
cargo fmt --all -- --check

echo "==> UI assets lint"
node scripts/check-ui.mjs

echo "==> cargo clippy -D warnings"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> cargo test"
cargo test --workspace --all-targets --locked

echo "==> cargo doc"
cargo doc --workspace --no-deps --locked

echo "All checks passed."
