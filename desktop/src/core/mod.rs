// The OS-free part of the window: shared by the Win32 window (win/) and the
// winit + wgpu window (gpu/).

pub mod config;
// The Win32 window still has its own input code (win/viewer.rs) until it moves to gpu/.
#[cfg_attr(windows, allow(dead_code))]
pub mod input;
// Parts of layout and video only the Win32 window uses.
#[cfg_attr(not(windows), allow(dead_code))]
pub mod layout;
pub mod net;
pub mod ui;
#[cfg_attr(not(windows), allow(dead_code))]
pub mod video;

// What a launch asks for. `action` decides what happens when the device isn't
// open yet but other windows are: "new" (new window), "replace" (switch the
// most recently used window), or none (ask in a popup).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub device: Option<String>,
    pub quality: Option<String>,
    pub action: Option<String>,
}

impl Request {
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Request {
        let mut req = Request::default();
        let mut it = args.into_iter();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--device" | "-d" => req.device = it.next(),
                "--quality" | "-q" => req.quality = it.next(),
                "--action" => req.action = it.next(),
                _ => {}
            }
        }
        req
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "device": self.device, "quality": self.quality, "action": self.action })
    }

    pub fn from_json(v: &serde_json::Value) -> Request {
        let s = |k: &str| v[k].as_str().map(str::to_string);
        Request { device: s("device"), quality: s("quality"), action: s("action") }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trips() {
        let r = Request::from_args(["-d", "iPad", "--quality", "sharp", "--action", "new", "--junk"].map(String::from));
        assert_eq!(r, Request { device: Some("iPad".into()), quality: Some("sharp".into()), action: Some("new".into()) });
        assert_eq!(Request::from_json(&r.to_json()), r);
    }
}
