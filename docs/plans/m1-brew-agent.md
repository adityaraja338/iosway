# M1 plan: Mac agent as a brew CLI (`devbridge-agent`)

Scope: TODO.md section "M1. Mac agent as a brew CLI". The agent stays Node. The Windows Node CLI stays until M4, with only minimal changes in M1.

## Layout and release
- One repo, one root package.json with two bins (`devbridge`, `devbridge-agent`), a `files` whitelist (`bin/ src/ proto/ LICENSE README.md`), and one version, 0.5.0 (package.json and `common.js` VERSION). No npm publish in M1.
- The formula installs the `npm pack` tgz from a GitHub release. The template is `packaging/homebrew/devbridge-agent.rb.tmpl`, filled by `scripts/render-formula.mjs <url> <tgz>`.
- `.github/workflows/release.yml` runs on tag `v*`:
  1. Check the tag matches the version.
  2. `npm test`.
  3. `npm pack` and the sha256.
  4. Create the GitHub release with the tgz and `install.sh`.
  5. Render the formula and push it to `adityaraja338/homebrew-devbridge` using the `TAP_TOKEN` secret.
- Formula:
  - depends on `node`, `cocoapods` and `facebook/fb/idb-companion` (see decisions), `npm install *std_npm_args`, and links only `bin/devbridge-agent`
  - `service` block: runs node by its full path with `.../bin/devbridge-agent.js serve`, `keep_alive successful_exit: false`, `process_type :interactive`, `environment_variables PATH: std_service_path_env, LANG`, log and error log at `~/Library/Logs/devbridge-agent.log`
  - caveats: run `setup`, then `pair`
  - test: `--version`
- Line endings: `.gitattributes` sets `*.sh` and `bin/*` to eol=lf. Mark `bin/devbridge-agent.js` executable (`git update-index --chmod=+x`).

## `devbridge-agent` CLI
Global flags are `--help`, `--version` and `--json`, and `NO_COLOR` is honoured. Commands refuse to run off macOS unless `DEVBRIDGE_FAKE_TOOLS` is set. `setup` and `clean` refuse to run as root. Usage errors exit 64.
- `serve [--port]`: the foreground agent (`startAgent`).
  - If another devbridge agent is running (live pid in `agent-status.json` and `/health` answers, or EADDRINUSE and `/health` says devbridge-agent), it prints which one and exits 0. A port held by anything else exits 1.
  - Under launchd (`XPC_SERVICE_NAME` set) it rotates the log when it's over 10 MB (copy to `.1`, then truncate).
- `token [--json]`: today's `tokenCmd`. JSON is `{token, port, addresses[], pairedPC}`.
- `pair [--json]`: checks `/health` on 127.0.0.1 (exits 2 if the agent isn't running), then prints "On your PC run: devbridge pair <ip> <token>" and the current PC. M3 replaces the body but keeps the name.
- `setup [--check] [--yes] [--only ids] [--skip ids] [--json]`: exits 0 when all ok, 1 when a fix failed, 2 when the user still needs to act or `--check` found work.
- `doctor [--json]`: all checks, no fixes. Exits 0 with no fails (warnings allowed), 1 otherwise.
- `status [--json]`: running vs installed version, port, pid, uptime, manager (brew/launchd/foreground/none), log path, paired PC, connected, busy, keep-awake. Exits 0 when running, 3 when not.
- `clean [--yes] [--dry-run] [--keep-builds 1] [--idle-days 14] [--projects] [--xcode-derived-data] [--force] [--json]`
- `install` / `uninstall [--port]`: a non-brew LaunchAgent `com.devbridge.agent`. Refuses when the agent runs from a brew Cellar or the `homebrew.mxcl.devbridge-agent` plist exists. Plist: `serve`, `KeepAlive {SuccessfulExit:false}`, and `DEVBRIDGE_EXTRA_PATH` carried over from the calling shell.
- `logs [-f] [-n]`: optional.

Check JSON: `{ version, ok, checks: [{ id, title, status: ok|warn|fail|skipped, detail, fix: {commands, sudo}|null, manual|null }] }`.

## Checks (`src/agent/checks.js`): data-driven
Each check is `{ id, title, in:['setup','doctor'], needs:[ids], level:'fail'|'warn', check(ctx)→{ok,detail,data}, fix?:{ sudo, slow?, confirm?, commands(ctx,result)→[[cmd,...args]], manual? } }`. `runChecks({scope, only, skip, ctx})` runs them; a check whose `needs` failed is skipped.

`setup` (in `src/agent/setup.js`):
1. Run the checks and list the fixes, marking sudo and slow ones.
2. Ask once in a TTY (`--yes` skips the question; no TTY and no `--yes` means check-only).
3. Run `sudo -v` once if any fix needs sudo.
4. Run each fix with `runInteractive`, then re-check that item.

It's idempotent.

Checks:
- `macos`
- `node` (>=20)
- `xcode-app` (manual)
- `xcode-select` (sudo `xcode-select -s` with the newest Xcode)
- `xcode-license` (sudo `xcodebuild -license accept`)
- `xcode-first-launch` (sudo `-runFirstLaunch`)
- `ios-runtime` (`xcodebuild -downloadPlatform iOS`, slow, asks first)
- `cocoapods` (`brew install cocoapods`)
- `idb-companion` (warn; `brew install facebook/fb/idb-companion`)
- `default-simulator` (`simctl create` with the newest iPhone and runtime)
- `legacy-agent` (warn; boot out and delete `com.devbridge.agent` when brew manages the agent)
- `service` (`/health` and `launchctl print gui/<uid>/<label>`; fix `brew services start` or `install`)
- `agent-version` (doctor)
- `wake-for-network` (`pmset womp`, sudo, asks)
- `autorestart` (doctor, warn)
- `reboot-login` (doctor, warn: FileVault on, or no `autoLoginUser`; manual only)
- `disk` (< 25 GB, warn, hint: clean)
- `host-app` (doctor, warn)

Setup covers xcode-select through `service`, plus `wake-for-network`.

## Keep-awake (`src/agent/awake.js`)
- `hold(reason)` returns `release()` (calling it twice is harmless). `awakeStatus()` returns `{held, reasons, since}`.
- The first hold spawns `caffeinate -i -w <agent pid>` through `spawnTool`. After the last release there's a 2-minute grace (`DEVBRIDGE_AWAKE_GRACE_MS`), then SIGTERM.
- Does nothing off darwin unless fakes are on.
- Hooks: `clients.addSession` holds for each session. `server.js` `claim(label)` returns a `release` that clears `busy` and releases the hold; use it in `syncManifest`, `syncUpload` and `runIos`.
- `awake` is added to `/info` and to the status file.

## Clean (`src/agent/clean.js`)
- `planClean(opts)` returns `[{kind, path?, command?, bytes, reason}]`, and `applyClean(plan)` runs it.
- Removes:
  - per-project builds beyond the newest N
  - DerivedData of projects idle more than N days (`state.lastRun.at`)
  - opt-in: whole idle projects, and `~/Library/Developer/Xcode/DerivedData`
  - `simctl delete unavailable`
- Shows sizes and `df` before and after. Refuses while the agent is busy unless `--force`. A TTY asks `[y/N]`; no TTY and no `--yes` means dry run.

## Logs, migration, one agent at a time
- Log at `~/Library/Logs/devbridge-agent.log` (`LOG_FILE` in `paths.js`, `DEVBRIDGE_LOG_FILE` overrides). `~/.devbridge` doesn't change, so the token, pairing and caches survive.
- The legacy plist is removed by the `legacy-agent` check for brew users, or overwritten by `install`.
- Only one agent runs: `install` refuses when brew manages the agent, `serve` checks the pid and the port, and both plists use `SuccessfulExit:false`.

## PATH
`agentEnv()` puts these first, in order: `DEVBRIDGE_EXTRA_PATH`, `agent.json` `extraPath`, `/opt/homebrew/bin`, `/usr/local/bin`, `dirname(execPath)`. Duplicates are removed, keeping the first. `LANG` and `LC_ALL` are kept. `which()` replaces `/bin/sh -c command -v` in `live.findCompanion`.

## Shared interfaces (wave 1)
- `exec.js`: `spawnTool` (spawn with `fakeTool`), `runInteractive` (stdio inherit, faked), `which(cmd)` (scans the fakes dir first, then `agentEnv().PATH`), `agentEnv` as above.
- `paths.js`: `LOG_FILE`, `STATUS_FILE` (`agentHome/agent-status.json`), `LAUNCH_AGENTS_DIR`, `LEGACY_LABEL`, `BREW_LABEL`, `uid()` (`process.getuid?.() ?? 501`), `isMac()`, `installedViaBrew()`.
- `runtime.js`: `readStatus`, `writeStatus(patch)` (atomic, debounced), `clearStatus`, `pidAlive`.
- `macinfo.js` (out of `server.js` `info()`): `probe`, `xcodeVersion`, `developerDir`, `freeDiskGB`, `macosVersion`.
- Command modules export `xxxCmd(args) → exitCode`. `src/agent/cli.js` exports `main(argv) → exitCode`.
- Fakes: `DEVBRIDGE_FAKE_STATE` points to a JSON state file that fakes read and write, e.g. `{"xcodeSelected":false,"license":false,"firstLaunch":false,"runtime":false,"womp":0,"fileVault":"On","autoLogin":null,"devices":[...]}`.
- New test files: `test/agent-cli.test.js`, `service.test.js`, `setup.test.js`, `clean.test.js`, `awake.test.js`, `version.test.js`. Tests spawn `bin/devbridge-agent.js` as a child with env set, because `agentHome` is read at import time.

## Waves
- **Wave 1 (parallel):**
  - **W1 Foundations:** `exec.js`, `state.js` (extraPath), `paths.js`, `runtime.js`, `macinfo.js`, `live.js` `findCompanion`.
  - **W2 Fakes:** `test/fakes/**`. New fakes: pmset, fdesetup, defaults, caffeinate, xcode-select, sw_vers, df, sudo, launchctl, brew. Extend xcodebuild and simctl; add a state helper.
  - **W3 Packaging and release:** `package.json`, the `common.js` VERSION line, `packaging/`, `scripts/render-formula.mjs`, `install.sh`, `.gitattributes`, `release.yml`, `test/version.test.js`.
- **Wave 2 (parallel):**
  - **W4 Agent CLI and service:** `bin/devbridge-agent.js`, `src/agent/cli.js`, `src/agent/service.js` (deletes `launchd.js`).
  - **W5 Checks, setup, doctor:** `checks.js`, `setup.js`.
  - **W6 Clean:** `clean.js`.
  - **W7 Server and keep-awake:** `server.js`, `clients.js`, `awake.js`.
  - **W8 Windows CLI deprecation:** `src/cli.js`, `client/http.js`, `client/session.js`, the one `net.rs` hint string.
- **Wave 3:**
  - **W9 CI:** a macos-agent job that installs from a local tap of the packed tgz, checks setup and doctor, and starts brew services; shellcheck for `install.sh`.
  - **W10 Docs:** README, CONTRIBUTING, protocol.md, TODO.
- **Wave 4 (user-gated):** create the tap repo, add `TAP_TOKEN`, tag v0.5.0, then the Mac checklist.

## Risks and cuts
- **idb-companion as a hard dependency:** it can break `brew install`; setup and doctor keep it at warn level.
- **`std_npm_args` layout:** must be checked in CI.
- **Running brew services over SSH:** can land in the wrong launchd domain; the `service` check catches it.
- **`sudo brew services`:** puts `Dir.home` in root's home; the docs say not to use sudo with it.
- **Cut or moved later:** Xcode install automation (M4 or later), configuring auto-login (warn only), unpair and token rotation (M3), deleting old runtimes, npm publish (M4).

## Mac checklist (M1 sign-off)
1. Install with the one-liner or brew; the token stays the same.
2. `setup --check`, then `setup`: one sudo prompt at most, and a second run changes nothing.
3. Only the brew service (`sh.brew.devbridge-agent`; `homebrew.mxcl.devbridge-agent` in older Homebrew) is loaded, and the PC still connects without pairing again.
4. `status` and `doctor` look right.
5. `run ios` and `view` from the PC: the caffeinate assertion is held, then released about 2 minutes after closing.
6. After a reboot and login, the agent is back and the PC's `doctor` passes.
7. `clean`: the dry run looks right, and `--yes` frees space.
8. A second `serve` exits saying another agent is running; `install` refuses with a brew hint.
9. `devbridge agent` from the old package prints the deprecation and still serves.

## Decisions (user)
- M0 committed on its own; user's README/chrome.rs/viewer.rs edits stay uncommitted.
- idb_companion: not a formula dependency; `setup` installs it (`brew install facebook/fb/idb-companion`), warn-level in doctor.
- Tap updates: release workflow commits directly to adityaraja338/homebrew-devbridge with a fine-grained `TAP_TOKEN` (user creates repo + token in wave 4).
- npm: no publishing and no name reservation in M1.
- Defaults taken for the rest: one version 0.5.0; log at ~/Library/Logs/devbridge-agent.log; setup asks before wake-for-network and the iOS runtime download (`--yes` still asks for the ~8 GB download unless `--yes --download`); default simulator = newest non-Pro/Max iPhone; clean keeps 1 build, 14 idle days, never Xcode's global DerivedData unless asked; caffeinate -i with 2 min grace; macOS packaging job on PRs touching packaging/, src/agent/, install.sh, and on main; remove `devbridge agent` forwarding in 0.6.
