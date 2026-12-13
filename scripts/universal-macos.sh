#!/usr/bin/env bash
# Builds hedgerow for both Mac architectures and joins them into one universal binary at
# target/release/hedgerow, where cargo-packager looks for it (before-packaging-command).
# Needs both Rust targets (rustup target add aarch64-apple-darwin x86_64-apple-darwin) and
# Xcode's lipo. Run from anywhere on a Mac: scripts/universal-macos.sh
set -euo pipefail
cd "$(dirname "$0")/.."

for target in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --locked -p hedgerow --target "$target"
done

mkdir -p target/release
lipo -create \
  target/aarch64-apple-darwin/release/hedgerow \
  target/x86_64-apple-darwin/release/hedgerow \
  -output target/release/hedgerow
lipo -info target/release/hedgerow
