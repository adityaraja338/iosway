#!/usr/bin/env bash
# simcast host installer: makes this Mac a simcast host.
#
#   curl -fsSL https://github.com/adityaraja338/simcast/releases/latest/download/install-host.sh | bash
#
# Installs Node.js if it's missing (with Homebrew when you have it, else the
# official installer from nodejs.org: one admin password prompt), then
# `npm i -g simcast-host`, runs `simcast-host setup` (which also starts the
# agent at every login) and shows a pairing code for your computer. Safe to run again.
#
# Options:
#   --dry-run           print the steps, change nothing
# Environment:
#   SIMCAST_NODE_MAJOR  Node.js major to install when missing (default 24, an LTS)
#   SIMCAST_NO_SETUP    set to 1 to skip `simcast-host setup`
#   SIMCAST_NO_BREW     set to 1 to ignore Homebrew (Node then comes from nodejs.org)
#   SIMCAST_PACKAGE     what npm installs (default simcast-host; CI passes a packed .tgz)
set -euo pipefail

NODE_MAJOR="${SIMCAST_NODE_MAJOR:-24}"
PACKAGE="${SIMCAST_PACKAGE:-simcast-host}"
MIN_NODE=20
DRY_RUN=0
[ "${1:-}" = "--dry-run" ] && DRY_RUN=1

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  BOLD=$'\033[1m'; GREEN=$'\033[32m'; YELLOW=$'\033[33m'; RED=$'\033[31m'; RESET=$'\033[0m'
else
  BOLD=''; GREEN=''; YELLOW=''; RED=''; RESET=''
fi

step() { printf '\n%s==> %s%s\n' "$BOLD" "$1" "$RESET"; }
ok()   { printf '%s✓%s %s\n' "$GREEN" "$RESET" "$1"; }
warn() { printf '%s!%s %s\n' "$YELLOW" "$RESET" "$1" >&2; }
die()  { printf '%s✗ %s%s\n' "$RED" "$1" "$RESET" >&2; exit 1; }
# Runs a command, or only prints it with --dry-run.
run()  { if [ "$DRY_RUN" = 1 ]; then printf '  $ %s\n' "$*"; else "$@"; fi; }

# True when a terminal is available for prompts, even when this script itself
# arrives on stdin through `curl | bash`.
have_tty() { [ "$DRY_RUN" = 0 ] && (exec </dev/tty) 2>/dev/null; }

load_brew() {
  [ "${SIMCAST_NO_BREW:-}" = "1" ] && return 1
  local b
  for b in /opt/homebrew/bin/brew /usr/local/bin/brew; do
    if [ -x "$b" ]; then
      eval "$("$b" shellenv)"
      return 0
    fi
  done
  command -v brew >/dev/null 2>&1
}

node_ok() {
  command -v node >/dev/null 2>&1 || return 1
  local major
  major="$(node -p 'process.versions.node.split(".")[0]' 2>/dev/null || echo 0)"
  [ "$major" -ge "$MIN_NODE" ]
}

# The official macOS .pkg of the newest Node $NODE_MAJOR, checked against nodejs.org's SHASUMS256.txt.
install_node_pkg() {
  local base="https://nodejs.org/dist/latest-v${NODE_MAJOR}.x"
  if [ "$DRY_RUN" = 1 ]; then
    run curl -fsSL "$base/node-v${NODE_MAJOR}.x.pkg"
    run sudo installer -pkg node.pkg -target /
    return
  fi
  local sums line sum file tmp
  sums="$(curl -fsSL "$base/SHASUMS256.txt")" || die "Couldn't reach nodejs.org. Check your internet connection and try again."
  line="$(printf '%s\n' "$sums" | grep '\.pkg$' | head -n 1)"
  [ -n "$line" ] || die "No macOS installer listed at $base."
  sum="${line%% *}"
  file="${line##* }"
  tmp="$(mktemp -d)"
  curl -fsSL -o "$tmp/$file" "$base/$file" || die "Couldn't download $base/$file."
  [ "$(shasum -a 256 "$tmp/$file" | cut -d' ' -f1)" = "$sum" ] || die "The Node.js download's checksum doesn't match nodejs.org's; nothing was installed."
  echo "The Node.js installer needs your admin password once."
  # The redirect is for sudo's password prompt (stdin is curl's pipe), not for installer.
  # shellcheck disable=SC2024
  sudo installer -pkg "$tmp/$file" -target / </dev/tty
  rm -rf "$tmp"
  export PATH="/usr/local/bin:$PATH"
}

main() {
  if [ "$DRY_RUN" = 0 ]; then
    [ "$(uname -s)" = "Darwin" ] || die "The simcast host runs on macOS only. On your Windows or Linux machine, install the simcast client instead."
    [ "$(id -u)" -ne 0 ] || die "Don't run this as root or with sudo. Run it as your normal user; it asks for your password when it needs to."
  fi

  step "Node.js"
  load_brew || true
  if node_ok; then
    ok "Node.js $(node --version) is installed"
  else
    echo "Installing Node.js (simcast-host needs Node $MIN_NODE or later)"
    if [ "${SIMCAST_NO_BREW:-}" != "1" ] && command -v brew >/dev/null 2>&1; then
      run brew install node </dev/null
    else
      install_node_pkg
    fi
    [ "$DRY_RUN" = 1 ] || node_ok || die "Node.js was installed but isn't on PATH. Open a new terminal and run this again."
  fi

  step "simcast-host"
  # The .pkg's global folder (/usr/local) belongs to root; Homebrew's is yours.
  if [ "$DRY_RUN" = 0 ] && [ ! -w "$(npm prefix -g)/lib" ]; then
    run sudo npm i -g "$PACKAGE"
  else
    run npm i -g "$PACKAGE"
  fi
  [ "$DRY_RUN" = 1 ] || command -v simcast-host >/dev/null 2>&1 || die "simcast-host isn't on PATH after installing. Check: npm prefix -g"

  if [ "${SIMCAST_NO_SETUP:-}" = "1" ]; then
    step "Setup (skipped: SIMCAST_NO_SETUP=1)"
  else
    step "Setting up this Mac (simcast-host setup)"
    local code=0
    if have_tty; then
      simcast-host setup </dev/tty || code=$?
    else
      [ "$DRY_RUN" = 1 ] || warn "No terminal for questions, so setup only checks. Run 'simcast-host setup' yourself later."
      run simcast-host setup </dev/null || code=$?
    fi
    [ "$DRY_RUN" = 1 ] && code=-1
    case "$code" in
      -1) ;;
      0) ok "This Mac is ready" ;;
      2) warn "Setup needs you to finish some steps (see above). Run 'simcast-host setup' again afterwards." ;;
      *) warn "Some setup steps failed (see above). Run 'simcast-host setup' again, or 'simcast-host doctor' for details." ;;
    esac
  fi

  step "Pairing"
  # `pair` waits until a PC pairs, so it only runs where someone can type the
  # code and stop it (not under CI, or `curl | bash` without a terminal).
  if have_tty; then
    echo "Type the code below into 'simcast pair' on your PC. Ctrl+C stops waiting; pair later with 'simcast-host pair'."
    simcast-host pair </dev/tty || true
  elif [ "$DRY_RUN" = 1 ]; then
    run simcast-host pair
  else
    echo "No terminal here, so no pairing code now. To pair your PC, run 'simcast-host pair' on this Mac, then 'simcast pair' on the PC."
  fi
}

# Everything runs from main, called on the last line, so bash has read the whole
# script before anything runs (stdin is the script itself under `curl | bash`).
main "$@"
