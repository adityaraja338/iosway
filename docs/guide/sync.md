# Sync and builds

## What gets synced

Your project folder is mirrored one way, from your computer to the Mac, and only changed files are sent. These are never synced: `node_modules`, `.git`, `.expo`, `Pods`, and the root `android/`, `dist/` and `web-build/` folders. Dependencies are installed on the Mac from your lockfile (npm, yarn or pnpm, when the lockfile changes), because native binaries built on Windows or Linux don't work on macOS.

To skip more files, add a `.devbridgeignore` file at the project root with one pattern per line (`*.mp4`, `/scripts/large-data`, `docs/`).

`devbridge sync` syncs without building. Every run syncs first.

## When it builds

How a project is built on the Mac comes from a recipe for its framework. Expo is the first one; more can be added (see [Architecture](architecture.md#frameworks)).

For an Expo project, every run computes a fingerprint of everything that affects the native binary, using Expo's `@expo/fingerprint` from your project when it's installed. If the fingerprint matches a cached build, the app is reinstalled in seconds with no Xcode work. Adding a native package, changing a config plugin or upgrading the Expo SDK changes the fingerprint and triggers a build. JS changes never need a build: Fast Refresh pushes them from Metro on your computer.

The `ios/` folder is handled in one of two ways:

- **Prebuild mode** (the usual Expo setup): if your project has no `ios/` folder, or `ios/` is in `.gitignore`, the Mac generates it with `expo prebuild`.
- **Synced mode**: if your project has an `ios/` folder that you commit, it's synced from your computer and prebuild is skipped.

The Mac keeps the last three builds per project. `devbridge-host clean` on the Mac frees more space (see [Set up the Mac](install-host.md#mac-commands)).

`devbridge run ios --rebuild` forces a build, and `--clean` regenerates `ios/` and wipes the Xcode build folder.

## When a build fails

The full log of every run is saved on the Mac, and its path is printed at the end of a failed run, along with the last lines of the build output. `--verbose` shows the whole build output as it happens.
