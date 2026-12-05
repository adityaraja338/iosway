// The few things the window needs from the OS that winit doesn't cover: the
// clipboard, the Downloads folder, the local time for file names, whether the
// desktop is dark (when winit can't tell), and an error box for startup.
// ponytail: on macOS and Linux the clipboard goes through the OS's own
// command-line tools (pbcopy, wl-copy, xclip, xsel); a clipboard crate if one
// of them proves flaky. Windows uses Win32.

#[cfg(unix)]
use std::io::Write;
#[cfg(unix)]
use std::path::PathBuf;
#[cfg(unix)]
use std::process::{Command, Stdio};

#[cfg(unix)]
fn run_with_input(cmd: &str, args: &[&str], input: &str) -> bool {
    let Ok(mut child) = Command::new(cmd).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let wrote = child.stdin.take().is_some_and(|mut s| s.write_all(input.as_bytes()).is_ok());
    wrote && child.wait().is_ok_and(|s| s.success())
}

#[cfg(unix)]
fn output(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(target_os = "macos")]
const SET: &[(&str, &[&str])] = &[("pbcopy", &[])];
#[cfg(target_os = "macos")]
const GET: &[(&str, &[&str])] = &[("pbpaste", &[])];
#[cfg(all(unix, not(target_os = "macos")))]
const SET: &[(&str, &[&str])] = &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"]), ("xsel", &["--clipboard", "--input"])];
#[cfg(all(unix, not(target_os = "macos")))]
const GET: &[(&str, &[&str])] = &[("wl-paste", &["--no-newline"]), ("xclip", &["-selection", "clipboard", "-o"]), ("xsel", &["--clipboard", "--output"])];

#[cfg(unix)]
pub fn set_clipboard(text: &str) -> bool {
    SET.iter().any(|(cmd, args)| run_with_input(cmd, args, text))
}

#[cfg(unix)]
pub fn clipboard() -> Option<String> {
    GET.iter().find_map(|(cmd, args)| output(cmd, args))
}

#[cfg(unix)]
pub fn downloads_dir() -> PathBuf {
    #[cfg(all(unix, not(target_os = "macos")))]
    if let Some(p) = output("xdg-user-dir", &["DOWNLOAD"]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        return p.into();
    }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from).unwrap_or_else(|| ".".into());
    home.join("Downloads")
}

// "2026-11-27 at 16.04.05", the style macOS uses for screenshots.
#[cfg(unix)]
pub fn timestamp() -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as libc_time::time_t;
    let mut tm = libc_time::Tm::default();
    unsafe { libc_time::localtime_r(&now, &mut tm) };
    format!("{:04}-{:02}-{:02} at {:02}.{:02}.{:02}", tm.year + 1900, tm.mon + 1, tm.mday, tm.hour, tm.min, tm.sec)
}

// Just what `timestamp` needs from libc, without the crate.
#[cfg(unix)]
mod libc_time {
    #[allow(non_camel_case_types)]
    pub type time_t = i64;
    #[repr(C)]
    #[derive(Default)]
    pub struct Tm {
        pub sec: i32,
        pub min: i32,
        pub hour: i32,
        pub mday: i32,
        pub mon: i32,
        pub year: i32,
        wday: i32,
        yday: i32,
        isdst: i32,
        gmtoff: i64,
        zone: usize,
    }
    extern "C" {
        pub fn localtime_r(t: *const time_t, out: *mut Tm) -> *mut Tm;
    }
}

// Whether the desktop prefers dark, when winit can't say (Linux).
#[cfg(all(unix, not(target_os = "macos")))]
pub fn desktop_dark() -> bool {
    if std::env::var("GTK_THEME").is_ok_and(|t| t.to_lowercase().contains("dark")) {
        return true;
    }
    output("gsettings", &["get", "org.gnome.desktop.interface", "color-scheme"]).is_some_and(|s| s.contains("dark"))
        || output("gsettings", &["get", "org.gnome.desktop.interface", "gtk-theme"]).is_some_and(|s| s.to_lowercase().contains("dark"))
}

#[cfg(target_os = "macos")]
pub fn desktop_dark() -> bool {
    output("defaults", &["read", "-g", "AppleInterfaceStyle"]).is_some_and(|s| s.contains("Dark"))
}

// A startup problem the user must see. The Windows exe has no console
// (windows_subsystem = "windows"), so stderr would be lost there.
#[cfg(unix)]
pub fn error_box(msg: &str) {
    eprintln!("{msg}");
}

// Starts `exe` with `args` on its own, with no stdio, and doesn't wait; its pid.
// Unix: its own session (setsid), so closing the terminal doesn't take it along,
// and reaped when it exits, so `pid_alive` doesn't see a zombie.
// Windows: no console and its own process group.
pub fn spawn_detached(exe: &std::path::Path, args: &[&str], cwd: Option<&std::path::Path>) -> std::io::Result<u32> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        extern "C" {
            fn setsid() -> i32;
        }
        // SAFETY: setsid is async-signal-safe, as pre_exec requires.
        unsafe {
            cmd.pre_exec(|| {
                if setsid() < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};
        cmd.creation_flags((DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP).0);
    }
    let child = cmd.spawn()?;
    let pid = child.id();
    #[cfg(unix)]
    std::thread::spawn(move || {
        let mut child = child;
        child.wait()
    });
    Ok(pid)
}

// Whether process `pid` is running (the tunnel helper's lock and pid file).
#[cfg(unix)]
pub fn pid_alive(pid: u32) -> bool {
    use std::process::{Command, Stdio};
    pid != 0 && Command::new("kill").args(["-0", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    if pid == 0 {
        return false;
    }
    // SAFETY: the handle is checked and closed here.
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code).is_ok();
        let _ = CloseHandle(h);
        ok && code == STILL_ACTIVE.0 as u32
    }
}

// The iosway CLI next to this exe (the installers put both in one folder; a
// dev build needs both built). The app runs its tunnel helper.
pub fn cli_exe() -> Result<std::path::PathBuf, String> {
    let me = std::env::current_exe().map_err(|e| format!("Couldn't find the iosway app's own path: {e}"))?;
    let cli = me.with_file_name(if cfg!(windows) { "iosway.exe" } else { "iosway" });
    match cli.is_file() {
        true => Ok(cli),
        false => Err(format!("The iosway command isn't next to the app: {} is missing.", cli.display())),
    }
}

// The tunnel helper for a session's Metro: `iosway tunnel serve --mac <id>`,
// the same helper `iosway run ios` starts, so the two never replace each other's tunnel.
pub struct AppHelpers;

impl iosway_core::tunnel_files::HelperProcess for AppHelpers {
    fn alive(&self, pid: u32) -> bool {
        pid_alive(pid)
    }

    fn spawn(&self, store: &iosway_core::ConfigStore, agent_id: &str) -> std::io::Result<u32> {
        let exe = cli_exe().map_err(|e| std::io::Error::new(std::io::ErrorKind::NotFound, e))?;
        spawn_detached(&exe, &["tunnel", "serve", "--mac", agent_id], Some(store.dir()))
    }
}

#[cfg(windows)]
pub use win32::*;

#[cfg(windows)]
mod win32 {
    use std::ffi::c_void;
    use std::path::PathBuf;

    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{GlobalFree, COLORREF, HANDLE, HGLOBAL, HWND};
    use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR};
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData};
    use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    use windows::Win32::System::SystemInformation::GetLocalTime;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, FOLDERID_Downloads, KF_FLAG_DEFAULT};
    use windows::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};

    use crate::core::layout::Rgb;

    const CF_UNICODETEXT: u32 = 13;

    pub fn error_box(msg: &str) {
        unsafe {
            MessageBoxW(None, &HSTRING::from(msg), w!("iosway"), MB_OK | MB_ICONERROR);
        }
    }

    pub fn set_clipboard(text: &str) -> bool {
        let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            if OpenClipboard(None).is_err() {
                return false;
            }
            let ok = (|| {
                EmptyClipboard().ok()?;
                let g = GlobalAlloc(GMEM_MOVEABLE, units.len() * 2).ok()?;
                let p = GlobalLock(g) as *mut u16;
                if p.is_null() {
                    let _ = GlobalFree(g);
                    return None;
                }
                std::ptr::copy_nonoverlapping(units.as_ptr(), p, units.len());
                let _ = GlobalUnlock(g);
                // The clipboard owns the memory once this succeeds.
                if SetClipboardData(CF_UNICODETEXT, HANDLE(g.0)).is_err() {
                    let _ = GlobalFree(g);
                    return None;
                }
                Some(())
            })()
            .is_some();
            let _ = CloseClipboard();
            ok
        }
    }

    pub fn clipboard() -> Option<String> {
        unsafe {
            OpenClipboard(None).ok()?;
            let text = (|| {
                let h = GetClipboardData(CF_UNICODETEXT).ok()?;
                let g = HGLOBAL(h.0);
                let p = GlobalLock(g) as *const u16;
                if p.is_null() {
                    return None;
                }
                let s = PCWSTR(p).to_string().ok();
                let _ = GlobalUnlock(g);
                s
            })();
            let _ = CloseClipboard();
            text
        }
    }

    pub fn downloads_dir() -> PathBuf {
        unsafe {
            if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_Downloads, KF_FLAG_DEFAULT, None) {
                let s = p.to_string().unwrap_or_default();
                CoTaskMemFree(Some(p.0 as *const c_void));
                if !s.is_empty() {
                    return s.into();
                }
            }
        }
        std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Downloads")).unwrap_or_else(|| ".".into())
    }

    pub fn timestamp() -> String {
        let t = unsafe { GetLocalTime() };
        format!("{:04}-{:02}-{:02} at {:02}.{:02}.{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    }

    // The title bar takes the toolbar's colour so the two read as one bar
    // (Windows 11; earlier versions ignore it). winit makes it dark or light.
    pub fn title_bar(window: &winit::window::Window, bar: Rgb, text: Rgb) {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let Ok(h) = window.window_handle() else { return };
        let RawWindowHandle::Win32(h) = h.as_raw() else { return };
        let hwnd = HWND(h.hwnd.get() as *mut c_void);
        for (attr, c) in [(DWMWA_CAPTION_COLOR, bar), (DWMWA_TEXT_COLOR, text)] {
            let c = COLORREF(c.colorref());
            unsafe {
                let _ = DwmSetWindowAttribute(hwnd, attr, &c as *const COLORREF as *const c_void, std::mem::size_of::<COLORREF>() as u32);
            }
        }
    }

    pub fn desktop_dark() -> bool {
        let mut value = 1u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        let r = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut value as *mut u32 as *mut c_void),
                Some(&mut size),
            )
        };
        r.is_ok() && value == 0
    }

    // The monitor's work area (without the taskbar) in physical pixels: x, y, width, height.
    pub fn work_area(m: &winit::monitor::MonitorHandle) -> Option<(i32, i32, i32, i32)> {
        use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, HMONITOR, MONITORINFO};
        use winit::platform::windows::MonitorHandleExtWindows;
        let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let ok = unsafe { GetMonitorInfoW(HMONITOR(m.hmonitor() as *mut c_void), &mut info) }.as_bool();
        let r = info.rcWork;
        ok.then_some((r.left, r.top, r.right - r.left, r.bottom - r.top))
    }
}

// Primary modifier names for tooltips.
#[cfg(target_os = "macos")]
pub const SHORTCUT: (&str, &str) = ("⌘", "⇧");
#[cfg(not(target_os = "macos"))]
pub const SHORTCUT: (&str, &str) = ("Ctrl+", "Shift+");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_is_alive() {
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(0));
    }

    #[test]
    fn cli_exe_is_next_to_the_app() {
        // Test binaries sit in target/<profile>/deps, where no iosway exe is.
        let want = std::env::current_exe().unwrap().with_file_name(if cfg!(windows) { "iosway.exe" } else { "iosway" });
        let err = cli_exe().unwrap_err();
        assert!(err.contains(&want.display().to_string()), "{err}");
    }
}
