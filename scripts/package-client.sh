#!/usr/bin/env bash
# Packs the macOS or Linux client: devbridge, its short name db, and the
# devbridge-view window, from target/release, into <out>/devbridge-<target>.tar.gz
# (what install-client.sh downloads).
#   scripts/package-client.sh <macos-arm64|macos-x64|linux-x64> <out-dir> [release-dir]
set -euo pipefail
target="$1"
out="$2"
rel="${3:-target/release}"
stage="$(mktemp -d)/devbridge-$target"
mkdir -p "$stage"
cp "$rel/devbridge" "$rel/devbridge-view" LICENSE "$stage/"
ln -s devbridge "$stage/db"
"$stage/devbridge" --version
tar -C "$(dirname "$stage")" -czf "$out/devbridge-$target.tar.gz" "devbridge-$target"
ls -l "$out/devbridge-$target.tar.gz"
