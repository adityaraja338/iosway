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
    use windows_sys::Win32::System::Threading::{
        CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS,
    };
    keep_std_handles_to_ourselves();
    let flags = DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP;
    // Out of the caller's job object too: whatever waits for that job (WSL
    // interop, `Start-Process -Wait`, CI runners) would otherwise wait for the
    // helper. A job that forbids breakaway refuses with access denied (5);
    // then the helper stays in the job.
    match cmd
        .creation_flags(flags | CREATE_BREAKAWAY_FROM_JOB)
        .spawn()
    {
        Err(e) if e.raw_os_error() == Some(5) => cmd.creation_flags(flags).spawn().map(|c| c.id()),
        r => r.map(|c| c.id()),
    }
}

/// Clears the inherit flag on this process's stdin, stdout and stderr.
///
/// `CreateProcess` runs with handle inheritance on (std needs it for the
/// child's own null stdio), so every *inheritable* handle of this process goes
/// to the child too. A shell or test harness usually hands us inheritable pipe
/// handles, and a detached helper holding a copy of our stdout pipe keeps the
/// reader from ever seeing its end: `iosway run ios | more` (or a test that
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
    let child = detach_child(cmd)?;
    let pid = child.id();
    reap(child);
    Ok(pid)
}

// Reaps it if it exits while this process still runs, so it doesn't stay
// a zombie (which `pid_alive` would count as gone anyway).
#[cfg(not(windows))]
fn reap(mut child: std::process::Child) {
    std::thread::spawn(move || {
        let _ = child.wait();
    });
}

/// Like `spawn_detached`, but its stderr goes to `log` and it is watched for
/// `wait`: if it exits with an error by then, gives its last stderr line (or
/// its exit status), so a window that couldn't start (no display, no GPU) is
/// reported instead of silently gone. Unix only (Windows' window shows its
/// own error box).
#[cfg(not(windows))]
pub fn spawn_watched(
    exe: &Path,
    args: &[impl AsRef<OsStr>],
    log: &Path,
    wait: std::time::Duration,
) -> io::Result<Option<String>> {
    let mut cmd = Command::new(exe);
    cmd.args(args);
    quiet(&mut cmd);
    if let Ok(f) = std::fs::File::create(log) {
        cmd.stderr(f);
    }
    let mut child = detach_child(&mut cmd)?;
    let until = std::time::Instant::now() + wait;
    while std::time::Instant::now() < until {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                return Ok(None);
            }
            let text = std::fs::read_to_string(log).unwrap_or_default();
            let last = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .map(|l| l.trim().to_string());
            return Ok(Some(
                last.unwrap_or_else(|| format!("it exited ({status})")),
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    reap(child);
    Ok(None)
}

#[cfg(not(windows))]
fn detach_child(cmd: &mut Command) -> io::Result<std::process::Child> {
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
    cmd.spawn()
}

/// Ends a process (`iosway tunnel stop`, after the helper ignored `stop`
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

/// A started process and everything it starts, ended together by [`Tree::kill`]
/// (`npx.cmd` → `node` on Windows, `npx` → `node` elsewhere): a job object
/// that ends the tree when closed (also when this process dies) on Windows,
/// its own process group on Unix.
pub struct Tree {
    pub child: std::process::Child,
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(not(windows))]
    ended: bool,
}

// SAFETY: the job handle is only used through &mut self or on drop.
#[cfg(windows)]
unsafe impl Send for Tree {}

/// Starts `cmd` as a [`Tree`].
#[cfg(windows)]
pub fn spawn_tree(cmd: &mut Command) -> io::Result<Tree> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    // SAFETY: plain Win32 calls on handles checked and owned here; the struct
    // is plain data, zeroed then filled.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set = SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        if set == 0 {
            let err = io::Error::last_os_error();
            CloseHandle(job);
            return Err(err);
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                CloseHandle(job);
                return Err(e);
            }
        };
        // ponytail: assigned right after spawn, not CREATE_SUSPENDED; npx.cmd
        // takes far longer than this to start node.
        if AssignProcessToJobObject(job, child.as_raw_handle()) == 0 {
            let err = io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            CloseHandle(job);
            return Err(err);
        }
        Ok(Tree { child, job })
    }
}

/// Starts `cmd` as a [`Tree`].
#[cfg(not(windows))]
pub fn spawn_tree(cmd: &mut Command) -> io::Result<Tree> {
    use std::os::unix::process::CommandExt;
    Ok(Tree {
        child: cmd.process_group(0).spawn()?,
        ended: false,
    })
}

impl Tree {
    /// Ends the whole tree and waits for the first process.
    #[cfg(windows)]
    pub fn kill(&mut self) {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        if !self.job.is_null() {
            // SAFETY: the handle is open until closed here, once.
            unsafe {
                TerminateJobObject(self.job, 1);
                CloseHandle(self.job);
            }
            self.job = std::ptr::null_mut();
        }
        let _ = self.child.wait();
    }

    /// Ends the whole tree and waits for the first process: SIGTERM to the
    /// group, up to 3 s for the first process to exit, then SIGKILL to
    /// whatever is left in the group.
    #[cfg(not(windows))]
    pub fn kill(&mut self) {
        if std::mem::replace(&mut self.ended, true) {
            return;
        }
        let group = self.child.id() as libc::pid_t;
        if self.child.try_wait().ok().flatten().is_none() {
            // SAFETY: plain signal calls on the group this child leads.
            unsafe { libc::killpg(group, libc::SIGTERM) };
            let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while self.child.try_wait().ok().flatten().is_none()
                && std::time::Instant::now() < until
            {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        // SAFETY: as above; an empty group just fails with ESRCH.
        unsafe { libc::killpg(group, libc::SIGKILL) };
        let _ = self.child.wait();
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        self.kill();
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

    // A window that dies at start (no display, no GPU) says why instead of the
    // CLI claiming it opened.
    #[cfg(unix)]
    #[test]
    fn an_early_exit_is_reported_with_its_stderr() {
        let dir = std::env::temp_dir().join(format!("iosway-watch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("view.log");
        let sh = Path::new("/bin/sh");
        let wait = std::time::Duration::from_secs(2);
        let failed = spawn_watched(sh, &["-c", "echo no display >&2; exit 1"], &log, wait).unwrap();
        assert_eq!(failed.as_deref(), Some("no display"));
        assert_eq!(
            spawn_watched(sh, &["-c", "exit 0"], &log, wait).unwrap(),
            None
        );
        let t = std::time::Instant::now();
        assert_eq!(
            spawn_watched(
                sh,
                &["-c", "sleep 5"],
                &log,
                std::time::Duration::from_millis(300)
            )
            .unwrap(),
            None
        );
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
