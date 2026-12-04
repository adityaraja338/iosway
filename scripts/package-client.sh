#!/usr/bin/env bash
# Packs the macOS or Linux client: iosway and the
# iosway-agent window, from target/release, into <out>/iosway-<target>.tar.gz
# (what install-client.sh downloads).
#   scripts/package-client.sh <macos-arm64|macos-x64|linux-x64> <out-dir> [release-dir]
set -euo pipefail
target="$1"
out="$2"
rel="${3:-target/release}"
stage="$(mktemp -d)/iosway-$target"
mkdir -p "$stage"
cp "$rel/iosway" "$rel/iosway-agent" LICENSE "$stage/"
"$stage/iosway" --version
tar -C "$(dirname "$stage")" -czf "$out/iosway-$target.tar.gz" "iosway-$target"
ls -l "$out/iosway-$target.tar.gz"
