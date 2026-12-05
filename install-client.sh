#!/bin/sh
# iosway client installer for macOS and Linux:
#
#   curl -fsSL https://github.com/adityaraja338/iosway/releases/latest/download/install-client.sh | sh
#
# Downloads iosway and the iosway-agent window for this computer, checks the
# archive's sha256, and puts them in ~/.local/bin, with iwa as a short name for
# iosway. Safe to run again (it updates them). Windows uses install.ps1 instead.
#
# Environment:
#   IOSWAY_BIN_DIR   where to put them (default ~/.local/bin)
#   IOSWAY_VERSION   a release tag such as v0.9.0 (default: the latest)
#   IOSWAY_BASE_URL  where the archives are (tests use a file:// folder)
set -eu

REPO=adityaraja338/iosway
BIN_DIR="${IOSWAY_BIN_DIR:-$HOME/.local/bin}"

die() { printf 'iosway: %s\n' "$1" >&2; exit 1; }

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
[ "$target" = linux-arm64 ] && die "no Linux arm64 build yet. Build it from source: cargo build --release -p iosway-cli -p iosway-agent"

name="iosway-$target.tar.gz"
if [ -n "${IOSWAY_BASE_URL:-}" ]; then
  base="$IOSWAY_BASE_URL"
elif [ -n "${IOSWAY_VERSION:-}" ]; then
  base="https://github.com/$REPO/releases/download/$IOSWAY_VERSION"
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
for f in iosway iosway-agent; do
  # Through a temp name, so a running iosway keeps its old file.
  cp "$tmp/iosway-$target/$f" "$BIN_DIR/.$f.new"
  chmod 755 "$BIN_DIR/.$f.new"
  mv -f "$BIN_DIR/.$f.new" "$BIN_DIR/$f"
done
# iwa: a short name for iosway. Left alone if some other iwa is there.
if [ ! -e "$BIN_DIR/iwa" ] || [ -L "$BIN_DIR/iwa" ]; then ln -sf iosway "$BIN_DIR/iwa"; fi

echo "Installed iosway $("$BIN_DIR/iosway" --version 2>/dev/null || true) in $BIN_DIR (iosway, iosway-agent; iwa is short for iosway)."
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "Note: $BIN_DIR isn't on your PATH. Add this to your shell profile: export PATH=\"$BIN_DIR:\$PATH\"" ;;
esac
echo "Next, pair with your Mac: iosway pair"
