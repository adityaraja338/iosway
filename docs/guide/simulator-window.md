# The simulator window

```bash
iosway view
iosway view --device "iPhone 16e"
iosway view --quality sharp
```

Or type `iosway` (see [Daily use](daily-use.md)), which opens it with a small server in the terminal, or press `v` there for another window. `iosway view` opens it on its own, without the server.

This opens the simulator in its own window on your computer, inside a phone frame with working hardware buttons, a device picker, and buttons for Home, rotation, dark mode, screenshots and screen recording. The window, `iosway-agent`, is a native app on Windows, macOS and Linux, with the same look on each. The client installers include it. The Macs button in the toolbar goes back to the list of Macs (see [The window](daily-use.md#the-window)).

Each window shows one simulator, and all windows share one connection to the Mac. The terminal isn't needed once a window is open.

- `iosway view` brings your most recently used window to the front, or opens one.
- `iosway view --device "iPhone 16e"` brings that device's window to the front if it's open. If not, it asks whether to switch your most recent window to it (which shuts that window's simulator down on the Mac) or open a new window. `--new-window` and `--replace` answer for you.
- Picking a different device in a window's device list asks the same question in a popup. Picking one that's already open in another window brings that window forward.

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

The clipboard works both ways. Mod+V puts your clipboard on the simulator's pasteboard and pastes it, so any text works, not just what a US keyboard can type. Text you copy in iOS (Mod+C, Mod+X, or iOS's own Copy menu) is on your clipboard by the time you switch to another app. Only new iOS copies come across, so whatever you copy on your computer meanwhile isn't overwritten.

A recording is made on the Mac and saved on your computer when you stop it. One left running stops by itself after 15 minutes. Closing the window or switching it to another device stops and saves it, unless it was the last window.

The footer shows the mode (Live or Fallback), the frame rate and the decode time, and the recording time while you record.

Quality presets trade sharpness for bandwidth and Mac load: `sharp` is full resolution at about 14 Mbit/s, `balanced` (the default) is 75% resolution at about 8 Mbit/s, and `light` is half resolution at about 4 Mbit/s for Wi-Fi or a busy Mac.

Several windows can watch the same simulator; they share one stream. The Mac stops streaming 30 seconds after the last window closes, so it doesn't use the Mac's resources when you're not looking. If the host booted the simulator for the window, it shuts it down then too (unless a sync or run is going on); a simulator that was already running is left alone.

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
