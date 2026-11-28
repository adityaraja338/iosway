#!/bin/sh
# simcast client installer for macOS and Linux:
#
#   curl -fsSL https://github.com/adityaraja338/simcast/releases/latest/download/install-client.sh | sh
#
# Downloads simcast and the simcast-view window for this
# computer, checks the archive's sha256, and puts them in ~/.local/bin. Safe to
# run again (it updates them). Windows uses install.ps1 instead.
#
# Environment:
#   SIMCAST_BIN_DIR   where to put them (default ~/.local/bin)
#   SIMCAST_VERSION   a release tag such as v0.9.0 (default: the latest)
#   SIMCAST_BASE_URL  where the archives are (tests use a file:// folder)
set -eu

REPO=adityaraja338/simcast
BIN_DIR="${SIMCAST_BIN_DIR:-$HOME/.local/bin}"

die() { printf 'simcast: %s\n' "$1" >&2; exit 1; }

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
[ "$target" = linux-arm64 ] && die "no Linux arm64 build yet. Build it from source: cargo build --release -p simcast-cli -p simcast-view"

name="simcast-$target.tar.gz"
if [ -n "${SIMCAST_BASE_URL:-}" ]; then
  base="$SIMCAST_BASE_URL"
elif [ -n "${SIMCAST_VERSION:-}" ]; then
  base="https://github.com/$REPO/releases/download/$SIMCAST_VERSION"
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
for f in simcast simcast-view; do
  # Through a temp name, so a running simcast keeps its old file.
  cp "$tmp/simcast-$target/$f" "$BIN_DIR/.$f.new"
  chmod 755 "$BIN_DIR/.$f.new"
  mv -f "$BIN_DIR/.$f.new" "$BIN_DIR/$f"
done

echo "Installed simcast $("$BIN_DIR/simcast" --version 2>/dev/null || true) in $BIN_DIR (simcast, simcast-view)."
case ":$PATH:" in
  *":$BIN_DIR:"*) ;;
  *) echo "Note: $BIN_DIR isn't on your PATH. Add this to your shell profile: export PATH=\"$BIN_DIR:\$PATH\"" ;;
esac
echo "Next, pair with your Mac: simcast pair"
