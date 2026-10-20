# Contributing to devbridge

Thanks for your interest. devbridge lets you work on an iOS app from a Windows PC while a Mac on your network does the native builds and runs the iOS Simulator. A Node agent runs on the Mac, and a Node CLI plus a native simulator window run on Windows.

Expo is the only supported framework today. The project is young, so bug reports with clear steps are as useful as code.

## Repo layout

| Path | What's there |
|---|---|
| `src/agent/` | The Mac agent: HTTP and WebSocket server, sync, native builds, simulator control, live view |
| `src/agent/cli.js` | The `devbridge-agent` command. Its subcommands live next to it: `setup.js` (setup and doctor), `checks.js` (what they check), `service.js` (`install`/`uninstall`), `clean.js`, `awake.js` (keep-awake), `paths.js`, `runtime.js` (the status file) and `macinfo.js` |
| `src/client/` | The Windows side: pairing config, sync, the local viewer server and the browser fallback window |
| `src/cli.js`, `bin/devbridge.js` | The `devbridge` command on Windows |
| `bin/devbridge-agent.js` | The `devbridge-agent` command on the Mac |
| `desktop/` | The native Windows simulator window, in Rust |
| `proto/` | `idb.proto`, copied from Meta's idb, for talking to idb_companion |
| `packaging/` | The Homebrew formula template, `packaging/homebrew/devbridge-agent.rb.tmpl` |
| `scripts/` | `test.mjs` (runs the tests) and `render-formula.mjs` (fills the formula template for a release) |
| `install.sh` | The one-line Mac installer: Homebrew, the formula, setup, the service, pairing |
| `docs/` | Protocol and design docs |

## Development setup

- Node.js 20 or newer, then `npm install` at the repo root.
- To work on `desktop/`: [Rust](https://rustup.rs) and the Visual Studio C++ Build Tools, then `cargo build --release` inside `desktop/`.
- For end-to-end checks you need a Mac with Xcode and an iOS simulator runtime. See the Requirements section of the README.

To try your changes on Windows, run `npm install -g .` from your checkout, or run `node bin/devbridge.js` directly.

On the Mac, run the agent from your checkout in a terminal:

```bash
node bin/devbridge-agent.js serve
```

Or run it at login from your checkout with `node bin/devbridge-agent.js install` (`uninstall` removes it). Stop a Homebrew-installed agent first (`brew services stop devbridge-agent`); only one agent runs at a time, and `install` refuses while Homebrew manages the agent.

## Running tests

```bash
npm test
```

`npm test` runs `scripts/test.mjs`, which finds every `test/*.test.js` and runs them with `node --test`. Extra arguments are passed on, for example `npm test -- --test-name-pattern=clean`.

The tests replace Xcode, simctl, CocoaPods, brew, launchctl, pmset and the other Mac tools with fake Node scripts in `test/fakes/`, so they run on Windows, Linux or macOS without a real Mac. `DEVBRIDGE_FAKE_TOOLS` points the agent at that folder, and `DEVBRIDGE_FAKE_STATE` names a JSON file the fakes read and write, so a test can start from a Mac that isn't set up yet and see a fix take effect. [`test/fakes/_lib.js`](test/fakes/_lib.js) explains the state keys and their defaults (a fully set-up Mac).

To see what a command prints on a fresh Mac, run it with the fakes and temporary folders:

```bash
mkdir -p /tmp/db
echo '{"xcodeSelected":false,"license":false,"podInstalled":false}' > /tmp/db/s.json
DEVBRIDGE_FAKE_TOOLS=$PWD/test/fakes DEVBRIDGE_FAKE_STATE=/tmp/db/s.json \
  DEVBRIDGE_HOME=/tmp/db/h HOME=/tmp/db USERPROFILE=/tmp/db \
  node bin/devbridge-agent.js setup --check
```

The fakes don't replace testing on a real Mac when your change touches builds, the simulator, the live view or the service.

## Testing the Homebrew formula on a Mac

Build the package and install it from a local tap:

```bash
npm pack                                   # writes devbridge-<version>.tgz
brew tap-new local/devbridge
node scripts/render-formula.mjs "file://$PWD/devbridge-0.5.0.tgz" devbridge-0.5.0.tgz \
  "$(brew --repository local/devbridge)/Formula/devbridge-agent.rb"
brew install local/devbridge/devbridge-agent
devbridge-agent --version
```

Use the version from `package.json` in the file names. Remove it afterwards with `brew uninstall devbridge-agent` and `brew untap local/devbridge`.

## Releasing

1. Bump the version in `package.json` and `VERSION` in `src/common.js`. They must match.
2. Commit, then tag and push the tag: `git tag vX.Y.Z && git push origin vX.Y.Z`.
3. `.github/workflows/release.yml` checks that the tag matches the version, runs the tests, packs the tgz, creates the GitHub release with the tgz and `install.sh`, and renders the formula. If the `TAP_TOKEN` secret is set, it commits the formula to `adityaraja338/homebrew-devbridge`. Without it, the formula is attached to the workflow run as an artifact to copy into the tap by hand.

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
