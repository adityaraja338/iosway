// iosway-agent: native windows for the Mac's iOS Simulators, one device per
// window. One process runs at a time and holds the connection to the Mac;
// starting it again hands the request (device, quality, what to do) to the
// running process.
//
// core/ is the OS-free part (layout, the connection, input gestures); gpu/ is
// the winit + wgpu window used everywhere; win/ is the old Win32 + Direct3D
// window, kept building but unused until it's deleted.

#![windows_subsystem = "windows"]

mod core;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod decode;
mod gpu;
mod keys;
#[cfg(windows)]
#[allow(dead_code)]
mod win;

fn main() {
    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!("iosway-agent {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let req = core::Request::from_args(std::env::args().skip(1));
    gpu::main(req);
}
