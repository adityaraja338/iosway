//! The few Windows calls the CLI needs, with stand-ins elsewhere (the CLI builds
//! and tests on Linux, where `view` says the window is Windows-only).

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::Command;

/// Turns on ANSI escape processing for stdout and stderr, so colours work in
/// conhost and older terminals. Harmless when they aren't consoles. Elsewhere a no-op.
#[cfg(windows)]
pub fn enable_vt() {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::System::Console::{
        GetConsoleMode, GetStdHandle, SetConsoleMode, ENABLE_VIRTUAL_TERMINAL_PROCESSING,
        STD_ERROR_HANDLE, STD_OUTPUT_HANDLE,
    };
    for which in [STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: plain Win32 calls on this process's standard handles.
        unsafe {
            let h = GetStdHandle(which);
            if h.is_null() || h == INVALID_HANDLE_VALUE {
                continue;
            }
            let mut mode = 0;
            if GetConsoleMode(h, &mut mode) != 0 {
                SetConsoleMode(h, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING);
            }
        }
    }
}

#[cfg(not(windows))]
pub fn enable_vt() {}

/// Whether a process with this id is running (Node's `process.kill(pid, 0)` in
/// `openWindows`): OpenProcess, then GetExitCodeProcess == STILL_ACTIVE.
/// Off Windows: false (no window to find).
#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    if pid == 0 {
        return false;
    }
    // SAFETY: the handle is checked and closed here.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == STILL_ACTIVE as u32
    }
}

#[cfg(not(windows))]
pub fn pid_alive(_pid: u32) -> bool {
    false
}

/// Starts `exe` with `args`, detached from this console (DETACHED_PROCESS and a
/// new process group) with no stdio, and doesn't wait: Node's
/// `spawn(exe, args, { detached: true, stdio: 'ignore' }).unref()`.
/// Off Windows: `io::ErrorKind::Unsupported`.
#[cfg(windows)]
pub fn spawn_detached(exe: &Path, args: &[impl AsRef<OsStr>]) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};
    Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(drop)
}

#[cfg(not(windows))]
pub fn spawn_detached(_exe: &Path, _args: &[impl AsRef<OsStr>]) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "the simulator window is Windows-only",
    ))
}

/// Ends a process (`devbridge tunnel stop`, after the helper ignored `stop`
/// for 3 s): TerminateProcess on Windows, SIGTERM on Unix. M3 also adds Unix
/// versions of `spawn_detached` (`process_group(0)`, null stdio) and
/// `pid_alive` (`/proc/<pid>`, else `kill -0`) for the helper (W5).
#[allow(dead_code)] // W0 skeleton; `tunnel stop` (W5) uses it.
pub fn kill(pid: u32) -> io::Result<()> {
    let _ = pid;
    todo!("W5")
}

/// A `Command` for npx: `npx.cmd` on Windows (Rust runs .cmd files through
/// cmd.exe with safe quoting), `npx` elsewhere. Used by `run android`.
pub fn npx() -> Command {
    Command::new(if cfg!(windows) { "npx.cmd" } else { "npx" })
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use super::*;

    #[test]
    #[cfg(windows)]
    fn this_process_is_alive() {
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(0));
    }
}
