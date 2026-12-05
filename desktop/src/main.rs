// iosway-agent: the iosway app, native windows for the Mac's iOS Simulators.
// One process runs at a time and holds the connection to the Mac; starting it
// again hands the request (device, quality) to the running process.
// `iosway-agent start` (`iwa start`) returns at once and leaves the app running.
//
// core/ is the OS-free part (layout, the connection, input gestures); gpu/ is
// the winit + wgpu window, used on every OS.

#![windows_subsystem = "windows"]

mod core;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod decode;
mod gpu;
mod keys;

fn main() {
    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!("iosway-agent {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let req = core::Request::from_args(std::env::args().skip(1));
    if req.start {
        gpu::start(req);
    } else {
        gpu::main(req);
    }
}
