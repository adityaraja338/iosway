//! The few OS calls the CLI needs: the console, process checks, detached
//! processes (the window and the tunnel helper) and ending a process. Each has
//! a Unix version too: the CLI runs on Linux and macOS, where `view` starts the
//! winit window and the tunnel helper runs (Linux e2e).

use std::ffi::OsStr;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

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
/// On Unix: `/proc/<pid>` (a zombie counts as gone), else `kill -0 <pid>`.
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
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    if Path::new("/proc/self").exists() {
        return match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => !stat
                .rsplit_once(')')
                .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z')),
            Err(_) => false,
        };
    }
    quiet(Command::new("kill").args(["-0", &pid.to_string()]))
        .status()
        .is_ok_and(|s| s.success())
}

/// A command with no stdio.
fn quiet(cmd: &mut Command) -> &mut Command {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

/// Starts `exe` with `args`, detached from this console (DETACHED_PROCESS and a
/// new process group) with no stdio, and doesn't wait: Node's
/// `spawn(exe, args, { detached: true, stdio: 'ignore' }).unref()`. On Unix: its
/// own session (`setsid`) and null stdio. `cwd`: its working
/// folder (else this one's). Gives its pid.
pub fn spawn_detached(
    exe: &Path,
    args: &[impl AsRef<OsStr>],
    cwd: Option<&Path>,
) -> io::Result<u32> {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    detach(quiet(&mut cmd))
}

#[cfg(windows)]
fn detach(cmd: &mut Command) -> io::Result<u32> {
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};
    keep_std_handles_to_ourselves();
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(|c| c.id())
}

/// Clears the inherit flag on this process's stdin, stdout and stderr.
///
/// `CreateProcess` runs with handle inheritance on (std needs it for the
/// child's own null stdio), so every *inheritable* handle of this process goes
/// to the child too. A shell or test harness usually hands us inheritable pipe
/// handles, and a detached helper holding a copy of our stdout pipe keeps the
/// reader from ever seeing its end: `devbridge run ios | more` (or a test that
/// reads the output to the end) would hang for as long as the tunnel helper
/// runs. std's `Stdio::inherit` duplicates the handle as inheritable when it
/// is used, so later children that should share our console still get it.
#[cfg(windows)]
fn keep_std_handles_to_ourselves() {
    use windows_sys::Win32::Foundation::{SetHandleInformation, HANDLE_FLAG_INHERIT};
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for which in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: GetStdHandle has no preconditions; a null or invalid handle
        // just makes SetHandleInformation fail, which is ignored.
        unsafe {
            let h = GetStdHandle(which);
            if !h.is_null() {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

#[cfg(not(windows))]
fn detach(cmd: &mut Command) -> io::Result<u32> {
    use std::os::unix::process::CommandExt;
    extern "C" {
        fn setsid() -> i32;
    }
    // Its own session: no controlling terminal, so closing the terminal (SIGHUP)
    // doesn't take the window or the tunnel helper with it.
    // SAFETY: setsid is async-signal-safe, as pre_exec requires.
    unsafe {
        cmd.pre_exec(|| {
            if setsid() < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut child = cmd.spawn()?;
    let pid = child.id();
    // Reaps it if it exits while this process still runs, so it doesn't stay
    // a zombie (which `pid_alive` would count as gone anyway).
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pid)
}

/// Ends a process (`devbridge tunnel stop`, after the helper ignored `stop`
/// for 3 s): TerminateProcess on Windows, SIGTERM on Unix.
#[cfg(windows)]
pub fn kill(pid: u32) -> io::Result<()> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    // SAFETY: the handle is checked and closed here.
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        let ok = TerminateProcess(h, 1) != 0;
        let err = io::Error::last_os_error();
        CloseHandle(h);
        if ok {
            Ok(())
        } else {
            Err(err)
        }
    }
}

#[cfg(not(windows))]
pub fn kill(pid: u32) -> io::Result<()> {
    let status = quiet(Command::new("kill").arg(pid.to_string())).status()?;
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("kill {pid} failed")))
    }
}

/// A `Command` for npx: `npx.cmd` on Windows (Rust runs .cmd files through
/// cmd.exe with safe quoting), `npx` elsewhere. Used by `run android`.
pub fn npx() -> Command {
    Command::new(if cfg!(windows) { "npx.cmd" } else { "npx" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_alive() {
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(0));
    }

    #[test]
    fn a_killed_process_is_gone() {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("ping");
            c.args(["-n", "30", "127.0.0.1"]);
            c
        } else {
            let mut c = Command::new("sleep");
            c.arg("30");
            c
        };
        let mut child = quiet(&mut cmd).spawn().unwrap();
        let pid = child.id();
        assert!(pid_alive(pid));
        kill(pid).unwrap();
        child.wait().unwrap();
        assert!(!pid_alive(pid));
    }
}
