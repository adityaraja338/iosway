#!/usr/bin/env bash
# Packs the macOS or Linux client: simcast and the
# simcast-view window, from target/release, into <out>/simcast-<target>.tar.gz
# (what install-client.sh downloads).
#   scripts/package-client.sh <macos-arm64|macos-x64|linux-x64> <out-dir> [release-dir]
set -euo pipefail
target="$1"
out="$2"
rel="${3:-target/release}"
stage="$(mktemp -d)/simcast-$target"
mkdir -p "$stage"
cp "$rel/simcast" "$rel/simcast-view" LICENSE "$stage/"
"$stage/simcast" --version
tar -C "$(dirname "$stage")" -czf "$out/simcast-$target.tar.gz" "simcast-$target"
ls -l "$out/simcast-$target.tar.gz"
