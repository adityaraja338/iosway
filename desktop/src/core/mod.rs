// The OS-free part of the window (gpu/ draws it).

pub mod config;
pub mod input;
pub mod layout;
pub mod net;
pub mod ui;
pub mod video;

// What a launch asks for. `action` decides what happens when the device isn't
// open yet but other windows are: "new" (new window), "replace" (switch the
// most recently used window), or none (ask in a popup). `link`: started by
// the server (plain `iosway`), which talks to it over stdin/stdout (gpu/link.rs).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub device: Option<String>,
    pub quality: Option<String>,
    pub action: Option<String>,
    pub link: bool,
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
                "--link" => req.link = true,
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
        // `link` stays home: a linked launch never hands its request on.
        Request { device: s("device"), quality: s("quality"), action: s("action"), link: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_round_trips() {
        let r = Request::from_args(["-d", "iPad", "--quality", "sharp", "--action", "new", "--junk"].map(String::from));
        assert_eq!(r, Request { device: Some("iPad".into()), quality: Some("sharp".into()), action: Some("new".into()), link: false });
        assert_eq!(Request::from_json(&r.to_json()), r);
    }

    #[test]
    fn request_reads_link() {
        assert!(Request::from_args(["--link", "--action", "new"].map(String::from)).link);
        assert!(!Request::from_args(["--action", "new"].map(String::from)).link);
    }
}
