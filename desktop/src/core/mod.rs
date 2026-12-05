// The OS-free part of the window (gpu/ draws it).

pub mod config;
pub mod input;
pub mod layout;
pub mod net;
pub mod ui;
pub mod video;

// A session (one Mac plus one simulator) in the app; plan 3's list_sessions shows it.
#[allow(dead_code)] // used from plan 2 Task 6 on
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SessionId(pub u64);

// What a launch asks for: a simulator to show and its quality. `start`: the
// first word was `start` (`iwa start`), so the app detaches from the terminal
// (gpu::start); it isn't handed on to a running app.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Request {
    pub device: Option<String>,
    pub quality: Option<String>,
    pub start: bool,
}

impl Request {
    pub fn from_args(args: impl IntoIterator<Item = String>) -> Request {
        let mut req = Request::default();
        let mut it = args.into_iter().peekable();
        req.start = it.next_if(|a| a == "start").is_some();
        while let Some(a) = it.next() {
            match a.as_str() {
                "--device" | "-d" => req.device = it.next(),
                "--quality" | "-q" => req.quality = it.next(),
                _ => {}
            }
        }
        req
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({ "device": self.device, "quality": self.quality })
    }

    pub fn from_json(v: &serde_json::Value) -> Request {
        let s = |k: &str| v[k].as_str().map(str::to_string);
        Request { device: s("device"), quality: s("quality"), start: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_reads_start() {
        let r = Request::from_args(["start", "-d", "iPad", "--quality", "sharp", "--junk"].map(String::from));
        assert_eq!(r, Request { device: Some("iPad".into()), quality: Some("sharp".into()), start: true });
        assert_eq!(Request::from_json(&r.to_json()), Request { start: false, ..r });
        // Only as the first word.
        assert!(!Request::from_args(["-d", "start"].map(String::from)).start);
    }
}
