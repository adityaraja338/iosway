// devbridge-view: native windows for the Mac's iOS Simulators, one device per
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
mod keys;
#[cfg(windows)]
mod win;

fn main() {
    let req = core::Request::from_args(std::env::args().skip(1));
    #[cfg(windows)]
    win::main(req);
    #[cfg(not(windows))]
    {
        let _ = req;
        eprintln!("devbridge-view: this platform's window isn't built yet");
        std::process::exit(1);
    }
}
