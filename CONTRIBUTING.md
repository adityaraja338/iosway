# Contributing to devbridge

Thanks for your interest. devbridge lets you work on an iOS app from a Windows, Linux or Mac computer while a Mac on your network does the native builds and runs the iOS Simulator. The host on the Mac, `devbridge-host`, is written in Node. The client, `devbridge`, and the simulator window are written in Rust. The user docs are in [`docs/guide/`](docs/guide/).

Expo is the only supported framework today. The project is young, so bug reports with clear steps are as useful as code.

## Repo layout

| Path | What's there |
|---|---|
| `src/agent/` | The Mac agent: HTTP and WebSocket server, sync, native builds, simulator control, live view. Since 0.7 also `clients.js` (the paired PCs and their tokens), `pairing.js` (the pairing code), `admin.js` (the Mac-local admin API), `tunnel.js` (the tunnel) and `bonjour.js` (advertising with `dns-sd`) |
| `src/agent/cli.js` | The `devbridge-host` command. Its subcommands live next to it: `setup.js` (setup and doctor), `checks.js` (what they check), `service.js` (`install`/`uninstall`), `clean.js`, `awake.js` (keep-awake), `paths.js`, `runtime.js` (the status file) and `macinfo.js` |
| `bin/devbridge-host.js` | The `devbridge-host` (and `dbh`) command on the Mac. `bin/devbridge-agent.js` is the deprecated `devbridge-agent` name for it |
| `Cargo.toml`, `Cargo.lock` | The Rust workspace: `crates/core`, `crates/cli` and `desktop`. Builds go to `target/` |
| `crates/core/` | `devbridge-core`: the Rust client (config, pairing, doctor, session, sync, run, devices, discovery, netif, wake, tunnel and tunnel_files). No OS-only code |
| `crates/cli/` | `devbridge-cli`, which builds `devbridge` (`devbridge.exe` on Windows; `db` is its short alias): pairing, `doctor`, `run`, `reverse`, `tunnel`, `wake`, the interactive session and the rest |
| `desktop/` | `devbridge-view`, the simulator window for Windows, macOS and Linux, built on the core. `src/core/` is shared; Windows uses its Win32 + Direct3D 11 renderer in `src/win/`, macOS and Linux use winit + wgpu in `src/gpu/` |
| `proto/` | `idb.proto`, copied from Meta's idb, for talking to idb_companion |
| `packaging/` | The Homebrew formula template (`packaging/homebrew/devbridge-host.rb.tmpl`), and the Windows installer and zip README (`packaging/windows/install.ps1`, `README.txt`) |
| `scripts/` | `test.mjs` (runs the tests), `render-formula.mjs` (fills the formula template for a release) and `client-golden.mjs` (what `test/client/sync.js` sees, for the Rust golden tests) |
| `test/client/` | The old Node client's pairing config, HTTP, session and sync. Only a test driver now: the host's npm tests use it as a PC, and its sync is the reference for the Rust golden tests |
| `install-host.sh` | The one-line Mac installer: Node if missing, `npm i -g devbridge-host`, setup (which starts the agent at login), pairing. `install.sh` is the same file, for old links |
| `docs/` | Protocol and design docs |

## Development setup

- Node.js 20 or newer, then `npm install` at the repo root.
- To work on the Rust code: [Rust](https://rustup.rs) and, on Windows, the Visual Studio C++ Build Tools. Run cargo at the repo root (see "Rust" below).
- For end-to-end checks you need a Mac with Xcode and an iOS simulator runtime. See the Requirements section of the README.

To try client changes, build with `cargo build --release -p devbridge-cli -p devbridge-view` and run `target\release\devbridge.exe` on Windows, or `target/release/devbridge` on macOS and Linux. `devbridge view` looks for `devbridge-view` next to `devbridge` (or at `DEVBRIDGE_VIEW_EXE`), so build both. The client works the same on a Mac, so you can try it against a host on the same Mac or another one.

On the Mac, run the host from your checkout in a terminal:

```bash
node bin/devbridge-host.js serve
```

Only one agent runs at a time: a second `serve` exits when one already answers on the port, so stop an installed one first (`devbridge-host uninstall`), or pass `--port`. Or run it at login from your checkout with `node bin/devbridge-host.js install` (`uninstall` removes it). That writes the LaunchAgent `com.devbridge.agent` for your checkout, replacing the installed one, and stops an agent `brew services` runs (0.7 and before) itself.

## Running tests

```bash
npm test
```

`npm test` runs `scripts/test.mjs`, which finds every `test/*.test.js` and runs them with `node --test`. Extra arguments are passed on, for example `npm test -- --test-name-pattern=clean`.

The tests replace Xcode, simctl, CocoaPods, brew, launchctl, pmset and the other Mac tools with fake Node scripts in `test/fakes/`, so they run on Windows, Linux or macOS without a real Mac. `DEVBRIDGE_FAKE_TOOLS` points the agent at that folder, and `DEVBRIDGE_FAKE_STATE` names a JSON file the fakes read and write, so a test can start from a Mac that isn't set up yet and see a fix take effect. [`test/fakes/_lib.js`](test/fakes/_lib.js) explains the state keys and their defaults (a fully set-up Mac). `DEVBRIDGE_FAKE_LOG` names a file where each fake records its call, and `DEVBRIDGE_FAKE_FAIL` lists fakes that should fail.

Two fakes came with 0.7:

- `test/fakes/dns-sd.js` stands in for Bonjour. It prints what the real `dns-sd -R` prints ("Registering Service …", then "Name now registered and active") and runs until it's killed or its parent is gone. It records its calls in the fake state (`dnssd`), not in `DEVBRIDGE_FAKE_LOG`, because every agent starts it right after listening and a late line would upset tests that check the exact call log. With `DEVBRIDGE_FAKE_MDNS_PORT` set it also answers mDNS queries for its registration on UDP `127.0.0.1:<port>`, so discovery can be tested end to end. The state's `dnssdConflict` makes it report a name conflict.
- `test/fakes/scutil.js` answers `scutil --get ComputerName` with `Test Mac` (the state's `computerName` changes it).

### Test seams

These environment variables exist for tests. Don't rely on them in real use.

| Variable | Read by | What it does |
|---|---|---|
| `DEVBRIDGE_MDNS_TARGET` | Rust core (`discovery.rs`) | `<ip:port>` sends the Bonjour queries there, unicast, instead of to the network; `off` (or any value that isn't an address) turns discovery off |
| `DEVBRIDGE_FAKE_MDNS_PORT` | `test/fakes/dns-sd.js` | The UDP port on `127.0.0.1` where the fake answers mDNS queries |
| `DEVBRIDGE_FAKE_DNSSD_MAX_MS` | `test/fakes/dns-sd.js` | How long the fake runs at most (default 30 minutes), so it's never left behind |
| `DEVBRIDGE_WAKE_TARGET` | Rust core (`wake.rs`) | `<ip:port>` sends the Wake-on-LAN packets there instead of broadcasting; `off` (or any value that isn't an address) sends nothing |
| `DEVBRIDGE_NETWORK` | Rust CLI (`run ios`, `doctor`) | `direct` or `tunnel`. `direct` makes `run ios` connect directly, as `--direct` does. `tunnel` doesn't override `--direct` or `--metro-host`. Also for users |
| `DEVBRIDGE_TUNNEL_PORT_OFFSET` | Agent (`tunnel.js`), Rust CLI (`reverse`) | The Mac listens on the PC's port plus this offset, so the PC side and the Mac side of a tunnel can run on one machine. Only with it may `reverse <port>:<pc-port>` use two different ports |
| `DEVBRIDGE_TUNNEL_PENDING_MS` | Agent (`tunnel.js`) | How long an accepted connection waits for the PC's data stream (default 5000) |
| `DEVBRIDGE_TUNNEL_GRACE_MS` | Agent (`tunnel.js`) | How long the tunnel's listeners stay up after the PC's control connection is lost (default 10000) |
| `DEVBRIDGE_PAIRING_MS` | Agent (`pairing.js`) | How long a pairing code lasts, in ms (default 2 minutes) |
| `DEVBRIDGE_FAKE_PROTOCOL` | Agent (`server.js`, `bonjour.js`) | `1` makes the agent speak protocol 1 only, like a 0.6 agent |
| `DEVBRIDGE_BONJOUR` | Agent (`bonjour.js`) | `0` (or `false`, `off`, `no`) turns Bonjour off, like agent.json `"bonjour": false`. Also for users |
| `DEVBRIDGE_HOME` | Agent | The agent's data folder instead of `~/.devbridge` |
| `DEVBRIDGE_CLIENT_HOME` | Rust core, `test/client/` | The PC's config folder instead of `%APPDATA%\devbridge` (Windows) or `~/.config/devbridge` |
| `DEVBRIDGE_ASSUME_TTY` | Agent (`setup`, `clean`) | `1` makes them ask questions as on a terminal |

**Tests never touch the real network, and e2e never browses it.** Every test that runs discovery sets `DEVBRIDGE_MDNS_TARGET` (to an in-test responder or the fake `dns-sd`, or `off`), and every test that may send Wake-on-LAN sets `DEVBRIDGE_WAKE_TARGET`. The e2e harness (`crates/cli/tests/e2e.rs`) runs every Rust command with `DEVBRIDGE_MDNS_TARGET=off`, `DEVBRIDGE_WAKE_TARGET=off` and `DEVBRIDGE_NETWORK=direct` (a test that needs discovery or the tunnel overrides them with `World::run_env`), gives every agent its own `DEVBRIDGE_TUNNEL_PORT_OFFSET` (it can be negative, as an ephemeral port plus 20000 can pass 65535), and stops every tunnel helper in teardown (`devbridge tunnel stop`, then a kill of any pid left in `tunnel-state.json`). That way a test never finds a real Mac on your network (the maintainer's, say), never pairs with it, and never broadcasts on it. Keep it so when you add a test. The one test that browses the real network, `real_network` in `crates/core/tests/discovery.rs`, is `#[ignore]`d and only runs by hand. Tests that run agents on one machine set `DEVBRIDGE_TUNNEL_PORT_OFFSET`, so the Mac side of a tunnel doesn't collide with the PC side's port.

To see what a command prints on a fresh Mac, run it with the fakes and temporary folders:

```bash
mkdir -p /tmp/db
echo '{"xcodeSelected":false,"license":false,"podInstalled":false}' > /tmp/db/s.json
DEVBRIDGE_FAKE_TOOLS=$PWD/test/fakes DEVBRIDGE_FAKE_STATE=/tmp/db/s.json \
  DEVBRIDGE_HOME=/tmp/db/h HOME=/tmp/db USERPROFILE=/tmp/db \
  node bin/devbridge-host.js setup --check
```

The fakes don't replace testing on a real Mac when your change touches builds, the simulator, the live view or the service.

### Rust

Run these at the repo root. On Windows, run cargo from PowerShell, not Git Bash: in Git Bash the window's build script (embed-resource) can't find `rc.exe`.

```powershell
cargo test -p devbridge-core -p devbridge-cli
cargo check -p devbridge-view
```

The window crate builds on Windows, macOS and Linux.

The golden tests (`crates/core/tests/golden.rs`) check that the Rust sync sees a project exactly as `test/client/sync.js` does (through `scripts/client-golden.mjs`), and the end-to-end tests (`crates/cli/tests/e2e.rs`) run the Rust CLI against the Node host with the fake Mac tools and check what it prints. Both run Node code, so run `npm ci` first. Without `node` or `node_modules` they skip with a message; set `DEVBRIDGE_E2E=1` to make that a failure, as CI does. To read the transcripts the end-to-end tests compare, set `DEVBRIDGE_E2E_DUMP` to a folder.

`devbridge run ios` and `devbridge reverse` start a background helper, `devbridge tunnel serve`, that outlives the command. A test that starts one must stop it when it ends: `devbridge tunnel stop` with the same `DEVBRIDGE_CLIENT_HOME`, or kill the pid in `tunnel-state.json` in that folder.

CI runs `cargo fmt --check` and `cargo clippy` on `devbridge-core` and `devbridge-cli` only. Never run `cargo fmt` on the desktop crate as a whole: it has hand-formatted code. Match the formatting around your change instead.

## Testing the Homebrew formula on a Mac

Build the package and install it from a local tap:

```bash
npm pack                                   # writes devbridge-<version>.tgz
brew tap-new local/devbridge
node scripts/render-formula.mjs "file://$PWD/devbridge-0.5.0.tgz" devbridge-0.5.0.tgz \
  "$(brew --repository local/devbridge)/Formula/devbridge-host.rb"
brew install local/devbridge/devbridge-host
devbridge-host --version
```

Use the version from `package.json` in the file names. Remove it afterwards with `brew uninstall devbridge-host` and `brew untap local/devbridge`.

## Releasing

1. Bump the version in `package.json`, `VERSION` in `src/common.js` and `version` under `[workspace.package]` in `Cargo.toml`. They must match. Run `cargo check` so `Cargo.lock` picks up the new version (CI builds with `--locked`).
2. Commit, then tag and push the tag: `git tag vX.Y.Z && git push origin vX.Y.Z`.
3. `.github/workflows/release.yml` checks that the tag matches the versions. On Windows it builds `devbridge.exe` and `devbridge-view.exe` and zips them with `LICENSE`, `packaging/windows/README.txt` and `install.ps1` into `devbridge-windows-x64.zip`, plus its `.sha256`. Then it runs the tests, packs the tgz, creates the GitHub release with the tgz, `install.sh`, the zip, its `.sha256` and `install.ps1`, and renders the formula. If the `TAP_TOKEN` secret is set, it commits the formula to `adityaraja338/homebrew-devbridge`. Without it, the formula is attached to the workflow run as an artifact to copy into the tap by hand.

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

Support for frameworks other than Expo is coming through "recipes": one file per framework under `src/agent/recipes/`, describing how to install, build and launch that kind of project. The contract a recipe implements, and what the agent passes to it, is documented at the top of [`src/agent/recipes/index.js`](src/agent/recipes/index.js), which also holds the list of recipes. [`kit.js`](src/agent/recipes/kit.js) has the shared building blocks (lockfile installs, hashing, `pod install`, `xcodebuild`, reading `Info.plist`), and [`expo.js`](src/agent/recipes/expo.js) is the reference recipe. A full guide to writing one comes later.

If you'd like support for a framework, open a "Support for <framework>" issue using the framework request form. Describe how you build and run it for iOS today, so we can discuss what the recipe needs before anyone writes code.

## Security

Please don't report security problems in public issues. See [SECURITY.md](SECURITY.md).

## Code of conduct

This project follows the [Contributor Covenant](CODE_OF_CONDUCT.md). By taking part you agree to follow it.
