// Recipes: one file per framework, telling the agent how to install, build and
// launch that kind of project. Everything else (sync, the build cache, the
// simulator, installing the .app, logs) is shared and lives outside recipes.
//
// A recipe is a module (or object) with:
//
//   id                 Short name clients can ask for, e.g. 'expo'.
//   name               Shown to the user, e.g. 'Expo' ("Expo project").
//   detect(src)        True if the synced project at src is this kind of project.
//                      Synchronous and cheap: look at files, don't run tools.
//   deps?(ctx)         Optional. Installs JS or other dependencies on the Mac.
//                      Returns true if it installed something, false if they
//                      were already up to date.
//   fingerprint(ctx)   Hash of everything that affects the native binary, as
//                      { hash, source }. source says how it was computed and is
//                      shown to the user. Same hash = reuse the cached .app.
//   build(ctx)         Builds a Debug .app for the simulator and returns its path.
//                      Only called when the fingerprint has no cached build.
//   launch(ctx, app)   Starts the installed app, app = { udid, appPath, meta };
//                      meta is { bundleId, executable, urlSchemes } from the
//                      app's Info.plist. Connect it to the dev server here.
//
// ctx, the same object for every call in one run:
//
//   src        Absolute path of the project's mirror on the Mac.
//   derived    Folder for xcodebuild's derived data (kept between runs).
//   state      The project's saved state; the agent saves it after deps().
//   options    { cng, clean, devServerUrl } from the client:
//              cng           true when native folders are generated on the Mac
//                            (Expo prebuild) rather than synced from the PC.
//              clean         the user asked for a clean build.
//              devServerUrl  where the PC's dev server (Metro etc.) is, or undefined.
//   sim        The simulator helpers (src/agent/sim.js): openUrl, launch, ...
//   tunnel     { listening(port) }: whether the PC's tunnel listens on that Mac
//              port, so a localhost dev server URL reaches the PC.
//   onLine     (line, stream) => void, pass to commands so their output reaches the user.
//   step(msg)  Starts a new phase, e.g. step('Installing CocoaPods').
//   info(msg)  Detail for the current phase.
//   warn(msg)  Something the user should fix; the run goes on.
//
// Throw an Error to fail the run; its message is shown to the user.
//
// kit.js has the building blocks (lockfile installs, hashing, pod install,
// xcodebuild, Info.plist, checking Metro); expo.js is the reference recipe.
// An optional `session` for interactive dev loops (e.g. Flutter's hot reload)
// is planned but not part of the contract yet.
import * as expo from './expo.js';

// Checked in order; the first recipe whose detect() matches wins.
export const recipes = [expo];

export function pickRecipe(src, id) {
  if (id) {
    const recipe = recipes.find((r) => r.id === id);
    if (!recipe) throw new Error(`Unknown recipe "${id}". Available: ${recipes.map((r) => r.id).join(', ')}.`);
    return recipe;
  }
  const recipe = recipes.find((r) => r.detect(src));
  if (!recipe) {
    throw new Error(
      `devbridge doesn't recognize this project. Supported frameworks: ${recipes.map((r) => r.name).join(', ')}. `
      + 'To add one, see "Adding support for a framework" in CONTRIBUTING.md.',
    );
  }
  return recipe;
}
