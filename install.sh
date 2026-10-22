#!/usr/bin/env bash
# devbridge Mac agent installer.
#
#   curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install.sh | bash
#
# Installs Homebrew (if missing) and the devbridge-agent formula, runs
# `devbridge-agent setup`, starts the agent as a brew service and shows how to
# pair your PC. Safe to run again: steps that are already done are skipped.
#
# Environment:
#   DEVBRIDGE_FORMULA   formula to install (default adityaraja338/devbridge/devbridge-agent)
#   DEVBRIDGE_NO_SETUP  set to 1 to skip `devbridge-agent setup`
set -euo pipefail

FORMULA="${DEVBRIDGE_FORMULA:-adityaraja338/devbridge/devbridge-agent}"
SERVICE="${FORMULA##*/}"

if [ -t 1 ] && [ -z "${NO_COLOR:-}" ]; then
  BOLD=$'\033[1m'; GREEN=$'\033[32m'; YELLOW=$'\033[33m'; RED=$'\033[31m'; RESET=$'\033[0m'
else
  BOLD=''; GREEN=''; YELLOW=''; RED=''; RESET=''
fi

step() { printf '\n%s==> %s%s\n' "$BOLD" "$1" "$RESET"; }
ok()   { printf '%s✓%s %s\n' "$GREEN" "$RESET" "$1"; }
warn() { printf '%s!%s %s\n' "$YELLOW" "$RESET" "$1" >&2; }
die()  { printf '%s✗ %s%s\n' "$RED" "$1" "$RESET" >&2; exit 1; }

# True when a terminal is available for prompts, even when this script itself
# arrives on stdin through `curl | bash`.
have_tty() { (exec </dev/tty) 2>/dev/null; }

load_brew() {
  local b
  for b in /opt/homebrew/bin/brew /usr/local/bin/brew; do
    if [ -x "$b" ]; then
      eval "$("$b" shellenv)"
      return 0
    fi
  done
  command -v brew >/dev/null 2>&1
}

main() {
  [ "$(uname -s)" = "Darwin" ] || die "The devbridge agent runs on macOS only. On your Windows PC, install the devbridge CLI instead."
  [ "$(id -u)" -ne 0 ] || die "Don't run this as root or with sudo. Run it as your normal user; it asks for your password when it needs to."

  step "Homebrew"
  if load_brew; then
    ok "Homebrew is installed ($(command -v brew))"
  else
    echo "Installing Homebrew with the official installer..."
    local installer
    installer="$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)" \
      || die "Couldn't download the Homebrew installer. Check your internet connection and try again."
    if have_tty; then
      /bin/bash -c "$installer" </dev/tty
    else
      NONINTERACTIVE=1 /bin/bash -c "$installer" </dev/null
    fi
    load_brew || die "Homebrew was installed but brew isn't in /opt/homebrew or /usr/local. Open a new terminal and run this again."
    ok "Homebrew installed"
  fi

  step "devbridge-agent"
  if brew list --formula "$SERVICE" >/dev/null 2>&1; then
    ok "$SERVICE is already installed ($(devbridge-agent --version 2>/dev/null || echo 'unknown version')). To update: brew upgrade $SERVICE"
  else
    brew install "$FORMULA" </dev/null
    ok "$SERVICE installed"
  fi
  command -v devbridge-agent >/dev/null 2>&1 || die "devbridge-agent isn't on PATH after installing. Try: brew link $SERVICE"

  if [ "${DEVBRIDGE_NO_SETUP:-}" = "1" ]; then
    step "Setup (skipped: DEVBRIDGE_NO_SETUP=1)"
  else
    step "Setting up this Mac (devbridge-agent setup)"
    local code=0
    if have_tty; then
      devbridge-agent setup </dev/tty || code=$?
    else
      warn "No terminal for questions, so setup only checks. Run 'devbridge-agent setup' yourself later."
      devbridge-agent setup </dev/null || code=$?
    fi
    case "$code" in
      0) ok "This Mac is ready" ;;
      2) warn "Setup needs you to finish some steps (see above). Run 'devbridge-agent setup' again afterwards." ;;
      *) warn "Some setup steps failed (see above). Run 'devbridge-agent setup' again, or 'devbridge-agent doctor' for details." ;;
    esac
  fi

  step "Starting the agent (brew services)"
  if brew services list 2>/dev/null | awk -v s="$SERVICE" '$1 == s && $2 == "started" { found = 1 } END { exit !found }'; then
    ok "The agent service is already running"
  else
    brew services start "$SERVICE" </dev/null
    ok "The agent service is started and starts again at every login"
  fi

  step "Pairing"
  # `status` only asks the agent; `pair` would open a pairing window and wait.
  local up=0
  for _ in $(seq 1 20); do
    if devbridge-agent status --json >/dev/null 2>&1; then
      up=1
      break
    fi
    sleep 1
  done
  if [ "$up" != 1 ]; then
    warn "The agent didn't answer yet. Check 'devbridge-agent status' and ~/Library/Logs/devbridge-agent.log, then run 'devbridge-agent pair'."
    return 1
  fi
  ok "The agent is running"
  # `pair` waits until a PC pairs, so it only runs where someone can type the
  # code and stop it (not under CI, or `curl | bash` without a terminal).
  if have_tty; then
    echo "Type the code below into 'devbridge pair' on your Windows PC. Ctrl+C stops waiting; pair later with 'devbridge-agent pair'."
    devbridge-agent pair </dev/tty || true
  else
    echo "No terminal here, so no pairing code now. To pair your PC, run 'devbridge-agent pair' on this Mac, then 'devbridge pair' on the PC."
  fi
}

# Everything runs from main, called on the last line, so bash has read the whole
# script before anything runs (stdin is the script itself under `curl | bash`).
main "$@"
