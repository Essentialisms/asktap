#!/bin/sh
# Builds one release archive: scripts/package.sh TARGET OUT_DIR
set -eu
target=$1
out=$2
cargo build --release --locked --target "$target" -p asktap
mkdir -p "$out"
tar -czf "$out/asktap-$target.tar.gz" -C "${CARGO_TARGET_DIR:-target}/$target/release" asktap
cd "$out"
if command -v sha256sum >/dev/null 2>&1; then sha256sum asktap-*.tar.gz; else shasum -a 256 asktap-*.tar.gz; fi > SHA256SUMS
cat SHA256SUMS
