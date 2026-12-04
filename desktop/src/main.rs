// iosway-agent: native windows for the Mac's iOS Simulators, one device per
// window. One process runs at a time and holds the connection to the Mac;
// starting it again hands the request (device, quality, what to do) to the
// running process.
//
// core/ is the OS-free part (layout, the connection, input gestures); win/ is
// the Win32 + Direct3D window; gpu/ is the winit + wgpu window used on macOS
// and Linux.

#![windows_subsystem = "windows"]

mod core;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod decode;
#[cfg(not(windows))]
mod gpu;
mod keys;
#[cfg(windows)]
mod win;

fn main() {
    if matches!(std::env::args().nth(1).as_deref(), Some("--version" | "-V")) {
        println!("iosway-agent {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let req = core::Request::from_args(std::env::args().skip(1));
    #[cfg(windows)]
    win::main(req);
    #[cfg(not(windows))]
    gpu::main(req);
}
