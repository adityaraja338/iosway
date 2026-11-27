#!/bin/sh
# devbridge client installer for macOS and Linux:
#
#   curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-client.sh | sh
#
# Downloads devbridge, its short name db, and the devbridge-view window for this
# computer, checks the archive's sha256, and puts them in ~/.local/bin. Safe to
# run again (it updates them). Windows uses install.ps1 instead.
#
# Environment:
#   DEVBRIDGE_BIN_DIR   where to put them (default ~/.local/bin)
#   DEVBRIDGE_VERSION   a release tag such as v0.8.0 (default: the latest)
#   DEVBRIDGE_BASE_URL  where the archives are (tests use a file:// folder)
set -eu

REPO=adityaraja338/devbridge
BIN_DIR="${DEVBRIDGE_BIN_DIR:-$HOME/.local/bin}"

die() { printf 'devbridge: %s\n' "$1" >&2; exit 1; }

case "$(uname -s)" in
  Darwin) os=macos ;;
  Linux) os=linux ;;
  *) die "this script is for macOS and Linux. On Windows, use install.ps1." ;;
esac
case "$(uname -m)" in
  arm64 | aarch64) arch=arm64 ;;
  x86_64 | amd64) arch=x64 ;;
  *) die "no build for $(uname -m)." ;;
esac
# An x64 shell under Rosetta still runs on Apple silicon: take the native build.
if [ "$os" = macos ] && [ "$(sysctl -n hw.optional.arm64 2>/dev/null || echo 0)" = 1 ]; then arch=arm64; fi
target="$os-$arch"
[ "$target" = linux-arm64 ] && die "no Linux arm64 build yet. Build it from source: cargo build --release -p devbridge-cli -p devbridge-view"

name="devbridge-$target.tar.gz"
if [ -n "${DEVBRIDGE_BASE_URL:-}" ]; then
  base="$DEVBRIDGE_BASE_URL"
elif [ -n "${DEVBRIDGE_VERSION:-}" ]; then
  base="https://github.com/$REPO/releases/download/$DEVBRIDGE_VERSION"
else
  base="https://github.com/$REPO/releases/latest/download"
fi

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
echo "Downloading $name"
curl -fsSL "$base/$name" -o "$tmp/$name" || die "couldn't download $base/$name"
curl -fsSL "$base/$name.sha256" -o "$tmp/$name.sha256" || die "couldn't download $name.sha256"

want="$(cut -d' ' -f1 < "$tmp/$name.sha256")"
if command -v sha256sum >/dev/null 2>&1; then
  got="$(sha256sum "$tmp/$name" | cut -d' ' -f1)"
else
  got="$(shasum -a 256 "$tmp/$name" | cut -d' ' -f1)"
fi
[ "$got" = "$want" ] || die "checksum mismatch for $name (expected $want, got $got). Nothing was installed."

tar -xzf "$tmp/$name" -C "$tmp"
mkdir -p "$BIN_DIR"
for f in devbridge devbridge-view; do
  # Through a temp name, so a running devbridge keeps its old file.
  cp "$tmp/devbridge-$target/$f" "$BIN_DIR/.$f.new"
  chmod 755 "$BIN_DIR/.$f.new"
  mv -f "$BIN_DIR/.$f.new" "$BIN_DIR/$f"
done
ln -sf devbridge "$BIN_DIR/db"

echo "Installed devbridge $("$BIN_DIR/devbridge" --version 2>/dev/null || true) in $BIN_DIR (devbridge, db, devbridge-view)."
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "Note: $BIN_DIR isn't on your PATH. Add this to your shell profile: export PATH=\"$BIN_DIR:\$PATH\"" ;;
esac
echo "Next, pair with your Mac: devbridge pair"
