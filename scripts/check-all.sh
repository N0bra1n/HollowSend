#!/usr/bin/env bash
set -euo pipefail

echo "==> Checking Rust formatting"
cargo fmt --check

echo "==> Running Rust workspace tests"
cargo test --workspace

echo "==> Running Rust clippy"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> Building Desktop frontend"
(cd desktop && pnpm build)

echo "==> Building and testing Android :app"
./gradlew :app:assembleDebug :app:testDebugUnitTest
