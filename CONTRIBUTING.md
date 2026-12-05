# Contributing to iosway

Thanks for your interest. iosway lets you work on an iOS app from a Windows, Linux or Mac computer while a Mac on your network does the native builds and runs the iOS Simulator. The host on the Mac, `iosway-host`, is written in Node. The client, `iosway`, and the simulator window are written in Rust. The user docs are in [`docs/guide/`](docs/guide/).

Expo is the only supported framework today. The project is young, so bug reports with clear steps are as useful as code.

## Repo layout

| Path | What's there |
|---|---|
| `src/agent/` | The Mac host: HTTP and WebSocket server, sync, native builds, simulator control, live view. Also `clients.js` (the paired PCs and their tokens), `pairing.js` (the pairing code), `admin.js` (the Mac-local admin API), `tunnel.js` (the tunnel) and `bonjour.js` (advertising with `dns-sd`) |
| `src/agent/cli.js` | The `iosway-host` command. Its subcommands live next to it: `setup.js` (setup and doctor), `checks.js` (what they check), `service.js` (`install`/`uninstall`), `clean.js`, `awake.js` (keep-awake), `paths.js`, `runtime.js` (the status file) and `macinfo.js` |
| `bin/iosway-host.js` | The `iosway-host` command on the Mac. |
| `Cargo.toml`, `Cargo.lock` | The Rust workspace: `crates/core`, `crates/cli` and `desktop`. Builds go to `target/` |
| `crates/core/` | `iosway-core`: the Rust client (config, pairing, doctor, session, sync, run, devices, discovery, netif, wake, tunnel and tunnel_files). No OS-only code |
| `crates/cli/` | `iosway-cli`, which builds `iosway` (`iosway.exe` on Windows): pairing, `doctor`, `run`, `reverse`, `tunnel`, `wake`, the interactive session and the rest |
| `desktop/` | `iosway-agent`, the simulator window for Windows, macOS and Linux, built on the core. `src/core/` is shared; every OS uses the winit + wgpu window in `src/gpu/` |
| `proto/` | `idb.proto`, copied from Meta's idb, for talking to idb_companion |
| `packaging/` | The Windows installer and zip README (`packaging/windows/install.ps1`, `README.txt`) |
| `scripts/` | `test.mjs` (runs the tests) and `client-golden.mjs` (what `test/client/sync.js` sees, for the Rust golden tests) |
| `test/client/` | The old Node client's pairing config, HTTP, session and sync. Only a test driver now: the host's npm tests use it as a PC, and its sync is the reference for the Rust golden tests |
| `install-host.sh` | The one-line Mac installer: Node if missing, `npm i -g iosway-host`, setup (which starts the host at login), pairing. |
| `docs/` | Protocol and design docs |

## Development setup

- Node.js 20 or newer, then `npm install` at the repo root.
- To work on the Rust code: [Rust](https://rustup.rs) and, on Windows, the Visual Studio C++ Build Tools. Run cargo at the repo root (see "Rust" below).
- For end-to-end checks you need a Mac with Xcode and an iOS simulator runtime. See the Requirements section of the README.

To try client changes, build with `cargo build --release -p iosway-cli -p iosway-agent` and run `target\release\iosway.exe` on Windows, or `target/release/iosway` on macOS and Linux. `iosway view` looks for `iosway-agent` next to `iosway` (or at `IOSWAY_AGENT_EXE`), so build both. The client works the same on a Mac, so you can try it against a host on the same Mac or another one.

On the Mac, run the host from your checkout in a terminal:

```bash
node bin/iosway-host.js serve
```

Only one host runs at a time: a second `serve` exits when one already answers on the port, so stop an installed one first (`iosway-host uninstall`), or pass `--port`. Or run it at login from your checkout with `node bin/iosway-host.js install` (`uninstall` removes it). That writes the LaunchAgent `com.iosway.host` for your checkout, replacing the installed one.

## Running tests

```bash
npm test
```

`npm test` runs `scripts/test.mjs`, which finds every `test/*.test.js` and runs them with `node --test`. Extra arguments are passed on, for example `npm test -- --test-name-pattern=clean`.

The tests replace Xcode, simctl, CocoaPods, brew, launchctl, pmset and the other Mac tools with fake Node scripts in `test/fakes/`, so they run on Windows, Linux or macOS without a real Mac. `IOSWAY_FAKE_TOOLS` points the host at that folder, and `IOSWAY_FAKE_STATE` names a JSON file the fakes read and write, so a test can start from a Mac that isn't set up yet and see a fix take effect. [`test/fakes/_lib.js`](test/fakes/_lib.js) explains the state keys and their defaults (a fully set-up Mac). `IOSWAY_FAKE_LOG` names a file where each fake records its call, and `IOSWAY_FAKE_FAIL` lists fakes that should fail.

Two fakes need a word more:

- `test/fakes/dns-sd.js` stands in for Bonjour. It prints what the real `dns-sd -R` prints ("Registering Service …", then "Name now registered and active") and runs until it's killed or its parent is gone. It records its calls in the fake state (`dnssd`), not in `IOSWAY_FAKE_LOG`, because every host starts it right after listening and a late line would upset tests that check the exact call log. With `IOSWAY_FAKE_MDNS_PORT` set it also answers mDNS queries for its registration on UDP `127.0.0.1:<port>`, so discovery can be tested end to end. The state's `dnssdConflict` makes it report a name conflict.
- `test/fakes/scutil.js` answers `scutil --get ComputerName` with `Test Mac` (the state's `computerName` changes it).

### Test seams

These environment variables exist for tests. Don't rely on them in real use.

| Variable | Read by | What it does |
|---|---|---|
| `IOSWAY_MDNS_TARGET` | Rust core (`discovery.rs`) | `<ip:port>` sends the Bonjour queries there, unicast, instead of to the network; `off` (or any value that isn't an address) turns discovery off |
| `IOSWAY_FAKE_MDNS_PORT` | `test/fakes/dns-sd.js` | The UDP port on `127.0.0.1` where the fake answers mDNS queries |
| `IOSWAY_FAKE_DNSSD_MAX_MS` | `test/fakes/dns-sd.js` | How long the fake runs at most (default 30 minutes), so it's never left behind |
| `IOSWAY_WAKE_TARGET` | Rust core (`wake.rs`) | `<ip:port>` sends the Wake-on-LAN packets there instead of broadcasting; `off` (or any value that isn't an address) sends nothing |
| `IOSWAY_NETWORK` | Rust CLI (`run ios`, `doctor`) | `direct` or `tunnel`. `direct` makes `run ios` connect directly, as `--direct` does. `tunnel` doesn't override `--direct` or `--metro-host`. Also for users |
| `IOSWAY_TUNNEL_PORT_OFFSET` | Host (`tunnel.js`), Rust CLI (`reverse`) | A reverse port listens on the Mac on the PC's port plus this offset, so the PC side and the Mac side of a tunnel can run on one machine. Only with it may `reverse <port>:<pc-port>` use two different ports |
| `IOSWAY_TUNNEL_METRO_BASE` | Host (`tunnel.js`) | Where the Metro ports' range starts on the Mac (default 18081, 100 ports), so test hosts don't take the real 18081 |
| `IOSWAY_TUNNEL_PENDING_MS` | Host (`tunnel.js`) | How long an accepted connection waits for the PC's data stream (default 5000) |
| `IOSWAY_TUNNEL_GRACE_MS` | Host (`tunnel.js`) | How long the tunnel's listeners stay up after the PC's control connection is lost (default 10000) |
| `IOSWAY_PAIRING_MS` | Host (`pairing.js`) | How long a pairing code lasts, in ms (default 2 minutes) |
| `IOSWAY_BONJOUR` | Host (`bonjour.js`) | `0` (or `false`, `off`, `no`) turns Bonjour off, like agent.json `"bonjour": false`. Also for users |
| `IOSWAY_HOME` | Host | The host's data folder instead of `~/.iosway` |
| `IOSWAY_CLIENT_HOME` | Rust core, `test/client/` | The PC's config folder instead of `%APPDATA%\iosway` (Windows) or `~/.config/iosway` |
| `IOSWAY_ASSUME_TTY` | Host (`setup`, `clean`) | `1` makes them ask questions as on a terminal |

**Tests never touch the real network, and e2e never browses it.** Every test that runs discovery sets `IOSWAY_MDNS_TARGET` (to an in-test responder or the fake `dns-sd`, or `off`), and every test that may send Wake-on-LAN sets `IOSWAY_WAKE_TARGET`. The e2e harness (`crates/cli/tests/e2e.rs`) runs every Rust command with `IOSWAY_MDNS_TARGET=off`, `IOSWAY_WAKE_TARGET=off` and `IOSWAY_NETWORK=direct` (a test that needs discovery or the tunnel overrides them with `World::run_env`), gives every host its own `IOSWAY_TUNNEL_PORT_OFFSET` (it can be negative, as an ephemeral port plus 20000 can pass 65535), and stops every tunnel helper in teardown (`iosway tunnel stop`, then a kill of any pid left in `tunnel-state.json`). That way a test never finds a real Mac on your network (the maintainer's, say), never pairs with it, and never broadcasts on it. Keep it so when you add a test. The one test that browses the real network, `real_network` in `crates/core/tests/discovery.rs`, is `#[ignore]`d and only runs by hand. Tests that run hosts on one machine set `IOSWAY_TUNNEL_PORT_OFFSET`, so the Mac side of a tunnel doesn't collide with the PC side's port.

To see what a command prints on a fresh Mac, run it with the fakes and temporary folders:

```bash
mkdir -p /tmp/db
echo '{"xcodeSelected":false,"license":false,"podInstalled":false}' > /tmp/db/s.json
IOSWAY_FAKE_TOOLS=$PWD/test/fakes IOSWAY_FAKE_STATE=/tmp/db/s.json \
  IOSWAY_HOME=/tmp/db/h HOME=/tmp/db USERPROFILE=/tmp/db \
  node bin/iosway-host.js setup --check
```

The fakes don't replace testing on a real Mac when your change touches builds, the simulator, the live view or the service.

### Rust

Run these at the repo root. On Windows, run cargo from PowerShell, not Git Bash: in Git Bash the window's build script (embed-resource) can't find `rc.exe`.

```powershell
cargo test -p iosway-core -p iosway-cli
cargo check -p iosway-agent
```

The window crate builds on Windows, macOS and Linux.

The golden tests (`crates/core/tests/golden.rs`) check that the Rust sync sees a project exactly as `test/client/sync.js` does (through `scripts/client-golden.mjs`), and the end-to-end tests (`crates/cli/tests/e2e.rs`) run the Rust CLI against the Node host with the fake Mac tools and check what it prints. Both run Node code, so run `npm ci` first. Without `node` or `node_modules` they skip with a message; set `IOSWAY_E2E=1` to make that a failure, as CI does. To read the transcripts the end-to-end tests compare, set `IOSWAY_E2E_DUMP` to a folder.

`iosway run ios` and `iosway reverse` start a background helper, `iosway tunnel serve`, that outlives the command. A test that starts one must stop it when it ends: `iosway tunnel stop` with the same `IOSWAY_CLIENT_HOME`, or kill the pid in `tunnel-state.json` in that folder.

CI runs `cargo fmt --check` and `cargo clippy` on `iosway-core` and `iosway-cli` only. Never run `cargo fmt` on the desktop crate as a whole: it has hand-formatted code. Match the formatting around your change instead.

## Releasing

1. Bump the version in `package.json`, `VERSION` in `src/common.js` and `version` under `[workspace.package]` in `Cargo.toml`. They must match. Run `cargo check` so `Cargo.lock` picks up the new version (CI builds with `--locked`).
2. Commit, then tag and push the tag: `git tag vX.Y.Z && git push origin vX.Y.Z`.
3. `.github/workflows/release.yml` checks that the tag matches the versions. On Windows it builds `iosway.exe` and `iosway-agent.exe` and zips them with `LICENSE`, `packaging/windows/README.txt` and `install.ps1` into `iosway-windows-x64.zip`, plus its `.sha256`. Then it runs the tests, packs the tgz, creates the GitHub release with the tgz, `install-host.sh`, the zip, its `.sha256` and `install.ps1`.

## Making a change

- Keep pull requests small and focused on one thing. For anything large, open an issue first so we can agree on the approach.
- In the pull request, say how you tested it: which tests you ran, whether you tried it on a real Mac (and which macOS and Xcode version), and whether you tried it on Windows.
- Update the README when you change how something is used.
- If you change the messages or HTTP and WebSocket routes between the PC and the Mac, update `docs/protocol.md` in the same pull request.

## Code style

- Match the code around your change.
- JavaScript uses ES modules (`import`/`export`) and no build step.
- Keep comments few; use them to explain why, not what.
- Error messages are for the user: say what went wrong and what to do about it.

## Adding support for a framework

Support for frameworks other than Expo is coming through "recipes": one file per framework under `src/agent/recipes/`, describing how to install, build and launch that kind of project. The contract a recipe implements, and what the host passes to it, is documented at the top of [`src/agent/recipes/index.js`](src/agent/recipes/index.js), which also holds the list of recipes. [`kit.js`](src/agent/recipes/kit.js) has the shared building blocks (lockfile installs, hashing, `pod install`, `xcodebuild`, reading `Info.plist`), and [`expo.js`](src/agent/recipes/expo.js) is the reference recipe. A full guide to writing one comes later.

If you'd like support for a framework, open a "Support for <framework>" issue using the framework request form. Describe how you build and run it for iOS today, so we can discuss what the recipe needs before anyone writes code.

## Security

Please don't report security problems in public issues. See [SECURITY.md](SECURITY.md).

## Code of conduct

This project follows the [Contributor Covenant](CODE_OF_CONDUCT.md). By taking part you agree to follow it.
