# Contributing to devbridge

Thanks for your interest. devbridge lets you work on an iOS app from a Windows PC while a Mac on your network does the native builds and runs the iOS Simulator. A Node agent runs on the Mac, and a Node CLI plus a native simulator window run on Windows.

Expo is the only supported framework today. The project is young, so bug reports with clear steps are as useful as code.

## Repo layout

| Path | What's there |
|---|---|
| `src/agent/` | The Mac agent: HTTP and WebSocket server, sync, native builds, simulator control, live view |
| `src/client/` | The Windows side: pairing config, sync, the local viewer server and the browser fallback window |
| `src/cli.js`, `bin/` | The `devbridge` command, used on both machines |
| `desktop/` | The native Windows simulator window, in Rust |
| `proto/` | `idb.proto`, copied from Meta's idb, for talking to idb_companion |
| `docs/` | Protocol and design docs |

## Development setup

- Node.js 20 or newer, then `npm install` at the repo root.
- To work on `desktop/`: [Rust](https://rustup.rs) and the Visual Studio C++ Build Tools, then `cargo build --release` inside `desktop/`.
- For end-to-end checks you need a Mac with Xcode and an iOS simulator runtime. See the Requirements section of the README.

To try your changes, run `npm install -g .` from your checkout on each machine, or run `node bin/devbridge.js` directly.

## Running tests

```bash
npm test
```

The test suite is new and still growing. It replaces Xcode, simctl, CocoaPods and the other Mac tools with fakes, so it runs on Windows, Linux or macOS without a real Mac. They don't replace testing on a real Mac when your change touches builds, the simulator or the live view.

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
