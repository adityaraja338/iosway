# The simulator window

```bash
iosway view
iosway view --device "iPhone 16e"
iosway view --quality sharp
```

Or type `iosway` (see [Daily use](daily-use.md)), which opens the iosway app. `iosway view` opens the app too, on a simulator of the Mac in use: the default one, or the one `--device` names. A session that already has that simulator is brought forward instead of starting another.

Each session in the app shows one simulator, in the app's main window or in its own pop-out window. Inside a phone frame it has working hardware buttons, and buttons for Home, rotation, dark mode, screenshots and screen recording. The app, `iosway-agent`, is a native app on Windows, macOS and Linux, with the same look on each. The client installers include it. Sessions, tabs and pop-outs are described in [The app](daily-use.md#the-app).

Sessions on the same Mac share one connection to it. The terminal isn't needed once the app is open.

**Close Device Hub (Xcode 27) or Simulator (Xcode 26) on the Mac while you use the window.** When either app shows a simulator, it takes that simulator's screen and the window gets no picture. The window tells you when it sees one of them open. `iosway run ios` doesn't open them; add `--show-mac` if you want it to.

## Using it

The modifier key is Ctrl on Windows and Linux, and ⌘ on macOS. Below, "Mod" means that key.

| On your computer | In the simulator |
|---|---|
| Click | Tap |
| Click and hold | Long press |
| Drag | A finger that follows your mouse live (scrolling, sliders, maps, swipe-back) |
| Mouse wheel or touchpad scroll | A short scroll gesture |
| Typing | Hardware keyboard input, including Shift, Backspace, Enter, Tab and arrows |
| Mod + key | Command + key in iOS (Mod+A select all, Mod+C copy, Mod+Z undo) |
| Mod+V | Pastes your computer's clipboard text in iOS |
| Mod+Shift+H | Home |
| Mod+S | Screenshot to your Downloads folder |
| Rotate button | Turns the device left; right-click turns it right |
| Record button | Records the screen; click again to stop and save an MP4 to your Downloads folder |
| Left edge of the frame | Volume up and down |
| Right edge of the frame | Side button (hold for Siri) |

The clipboard works both ways. Mod+V puts your clipboard on the simulator's pasteboard and types it in, so iOS doesn't ask "Allow Paste?". Text a US keyboard can't type (accents, emoji, other scripts) is pasted with ⌘V instead, and iOS asks first: tap Allow Paste. Text you copy in iOS (Mod+C, Mod+X, or iOS's own Copy menu) is on your clipboard by the time you switch to another app. Only new iOS copies come across, so whatever you copy on your computer meanwhile isn't overwritten.

A recording is made on the Mac and saved on your computer when you stop it. One left running stops by itself after 15 minutes. Stopping the session or quitting the app stops and saves it. Closing a pop-out with Back to the app doesn't: the session keeps recording in its tab.

The footer shows the mode (Live or Fallback), the frame rate and the decode time, and the recording time while you record.

Quality presets trade sharpness for bandwidth and Mac load: `sharp` is full resolution at about 14 Mbit/s, `balanced` (the default) is 75% resolution at about 8 Mbit/s, and `light` is half resolution at about 4 Mbit/s for Wi-Fi or a busy Mac.

A session's tab and its pop-out share one stream. A session in a background tab keeps its connection, and the Mac stops sending it video until it's shown again. The Mac stops streaming 30 seconds after the session stops, so it doesn't use the Mac's resources when you're not looking. If the host booted the simulator for the window, it shuts it down then too (unless a sync or run is going on); a simulator that was already running is left alone.

## When an AI agent uses it

An AI agent working through `iosway mcp` uses one of the app's sessions (see [AI agents](ai-agents.md)). Then:

- while the agent is attached, the session's tab and its row in the left panel show an **AI** badge;
- while the agent is acting (from the start of one of its tool calls until 3 s after it ends, so quick calls don't flicker it), a banner over the simulator, in the main window and in a pop-out, reads "claude-code is using this session" (or "… and 1 other agent are using this session"), with a **Stop** button;
- a dot fades where the agent taps, long-presses or starts a swipe, for about 1.5 s.

You can keep using the simulator: clicks outside the banner reach it as usual. **Stop** on the banner tells the agent to stop: its call in flight returns at once (a sync or build already running on the Mac finishes in the output panel), and its next call tells it you pressed Stop, so it checks with you before carrying on. The banner hides at once; the agent stays attached (the badge stays), and its next call that acts shows the banner again. The session and its simulator keep running. The badge goes when the agent closes its server.

Current limits in live mode: pinch and other two-finger gestures aren't supported yet, and typing uses a US keyboard layout.

## Video decoding

The Mac sends the screen as H.264 video, and the window decodes it with what your system has:

- **Windows:** Windows' own hardware decoder (Media Foundation).
- **macOS:** the Mac's hardware decoder (VideoToolbox).
- **Linux:** FFmpeg's `libavcodec` when it's installed (most desktop distributions have it). Otherwise the window downloads Cisco's openh264 decoder once, into `~/.local/share/iosway/`, and checks its checksum, as Firefox does. iosway doesn't ship an H.264 decoder itself, because only Cisco's own build is covered by its patent licence.

If none of these works, the window uses fallback mode and says why.

## Fallback mode

If the live video can't start, the window switches to a fallback mode automatically and says why. It shows simctl screenshots, a few frames per second, and drags are sent as one swipe when you release the mouse. Touch and typing in that mode still go through idb_companion on the Mac, so without idb_companion the window is view-only.

## Building it yourself

With [Rust](https://rustup.rs) installed, from the root of a checkout:

```bash
cargo build --release -p iosway-agent
```

On Windows this also needs the Visual Studio C++ Build Tools. The program lands in `target/release`. `iosway` looks for the window next to itself, or at the path in `IOSWAY_AGENT_EXE`.

How the live view works is in [Architecture](architecture.md#the-live-view).
