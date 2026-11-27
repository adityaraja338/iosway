// The few things the window needs from the OS that winit doesn't cover: the
// clipboard, the Downloads folder, the local time for file names, and (on
// Linux, where winit often can't tell) whether the desktop is dark.
// ponytail: the clipboard goes through the OS's own command-line tools
// (pbcopy, wl-copy, xclip, xsel); a clipboard crate if one of them proves flaky.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn run_with_input(cmd: &str, args: &[&str], input: &str) -> bool {
    let Ok(mut child) = Command::new(cmd).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() else { return false };
    let wrote = child.stdin.take().is_some_and(|mut s| s.write_all(input.as_bytes()).is_ok());
    wrote && child.wait().is_ok_and(|s| s.success())
}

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

// Primary modifier names for tooltips.
#[cfg(target_os = "macos")]
pub const SHORTCUT: (&str, &str) = ("⌘", "⇧");
#[cfg(not(target_os = "macos"))]
pub const SHORTCUT: (&str, &str) = ("Ctrl+", "Shift+");
