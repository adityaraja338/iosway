//! `POST /run`: build, install and launch on the Mac, streamed back as NDJSON
//! events (`runCmd` in cli.js, `runClaimed` in src/agent/server.js).

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::{Error, Result};

/// The `/run` body with Node's keys:
/// `{ project, device, devServerUrl, rebuild, clean, cng, showUI }`. `device: None`
/// is left out, as `JSON.stringify` drops `undefined`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    pub project: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// `http://<--metro-host, or metro::local_address_to>:<metro port>`
    pub dev_server_url: String,
    pub rebuild: bool,
    pub clean: bool,
    pub cng: bool,
    #[serde(rename = "showUI")]
    pub show_ui: bool,
}

/// The final event: `{ t: "done", ok, ms, logFile, error?, tail? }`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunDone {
    pub ok: bool,
    #[serde(default)]
    pub ms: f64,
    /// The full log on the Mac ("Full log on the Mac: …").
    #[serde(default)]
    pub log_file: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    /// The build's own last lines; when empty the CLI prints the last 25 of [`Recent`].
    #[serde(default)]
    pub tail: Vec<String>,
}

impl RunDone {
    /// Read leniently, as Node reads the event's fields: a missing or odd `ok`
    /// counts as false (only `true` is success), odd fields count as missing.
    fn from_value(v: &Value) -> RunDone {
        RunDone {
            ok: v["ok"].as_bool().unwrap_or(false),
            ms: v["ms"].as_f64().unwrap_or(0.0),
            log_file: v["logFile"].as_str().map(str::to_string),
            error: v["error"].as_str().map(str::to_string),
            tail: v["tail"]
                .as_array()
                .map(|a| a.iter().map(js_string).collect())
                .unwrap_or_default(),
        }
    }
}

/// One line of the stream, by its `t`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub enum RunEvent {
    /// `{t:"step", msg}`: CLI prints cyan "▸ {msg}".
    Step(String),
    /// `{t:"info", msg}`: dim "  {msg}".
    Info(String),
    /// `{t:"warn", msg}`: yellow "  ! {msg}".
    Warn(String),
    /// `{t:"log", line, stream}`: a build output line (`stream` is "stdout"/"stderr").
    /// Verbose: dim "    {line}"; else only [`is_important`] lines, plain "    {line}".
    Log {
        line: String,
        stream: Option<String>,
    },
    Done(RunDone),
    /// Any other `t`, kept for newer agents; the CLI ignores it.
    Unknown(Value),
}

impl RunEvent {
    /// The event for one parsed line. Anything that isn't a known `t` (including
    /// a line that isn't an object) is [`RunEvent::Unknown`].
    pub fn from_value(v: Value) -> RunEvent {
        match v["t"].as_str() {
            Some("step") => RunEvent::Step(js_string(&v["msg"])),
            Some("info") => RunEvent::Info(js_string(&v["msg"])),
            Some("warn") => RunEvent::Warn(js_string(&v["msg"])),
            Some("log") => RunEvent::Log {
                line: js_string(&v["line"]),
                stream: v["stream"].as_str().map(str::to_string),
            },
            Some("done") => RunEvent::Done(RunDone::from_value(&v)),
            _ => RunEvent::Unknown(v),
        }
    }
}

/// A field as a JS template string prints it: strings as they are, a missing
/// field as "undefined", anything else as JSON.
fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "undefined".into(),
        other => other.to_string(),
    }
}

/// The event stream of a `/run` response.
pub struct RunStream {
    resp: reqwest::Response,
    buf: Vec<u8>,
    done: bool,
}

impl RunStream {
    /// Wraps a `/run` response whose status was already checked.
    pub fn new(resp: reqwest::Response) -> RunStream {
        RunStream {
            resp,
            buf: Vec::new(),
            done: false,
        }
    }

    /// The next event. Lines are split on "\n" (a trailing "\r" is fine); blank
    /// lines are skipped; a line that isn't JSON is `Error::Json` (Node's
    /// `JSON.parse` throws). At the end of the body: `Ok(None)` once a `done` was
    /// seen, else `Error::RunLost`. A read error is also `Error::RunLost`.
    pub async fn next(&mut self) -> Result<Option<RunEvent>> {
        let mut eof = false;
        loop {
            if let Some(line) = take_line(&mut self.buf, eof) {
                if let Some(ev) = self.parse(&line)? {
                    return Ok(Some(ev));
                }
                continue;
            }
            if eof {
                return if self.done {
                    Ok(None)
                } else {
                    Err(Error::RunLost)
                };
            }
            match self.resp.chunk().await {
                Ok(Some(chunk)) => self.buf.extend_from_slice(&chunk),
                Ok(None) => eof = true,
                Err(_) if self.done => eof = true,
                Err(_) => return Err(Error::RunLost),
            }
        }
    }

    /// None for a blank line.
    fn parse(&mut self, line: &[u8]) -> Result<Option<RunEvent>> {
        let text = String::from_utf8_lossy(line);
        if text.trim().is_empty() {
            return Ok(None);
        }
        let ev = RunEvent::from_value(serde_json::from_str(&text)?);
        if matches!(ev, RunEvent::Done(_)) {
            self.done = true;
        }
        Ok(Some(ev))
    }
}

/// The next whole line in `buf` (without "\n" or "\r\n"), removed from it. At
/// the end of the body the rest counts as a line.
fn take_line(buf: &mut Vec<u8>, eof: bool) -> Option<Vec<u8>> {
    let line = match buf.iter().position(|&b| b == b'\n') {
        Some(i) => {
            let mut line: Vec<u8> = buf.drain(..=i).collect();
            line.pop();
            line
        }
        None if eof && !buf.is_empty() => std::mem::take(buf),
        None => return None,
    };
    let mut line = line;
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    Some(line)
}

/// Node's `IMPORTANT` filter, `/\berror\b|\*\* BUILD|\[!\]|fatal|❌/i`, by hand:
/// "error" as a whole word (JS `\b`: between `[A-Za-z0-9_]` and anything else),
/// "** BUILD", "[!]", "fatal", or "❌", all ASCII-case-insensitive (JS `/i` without
/// `/u` folds only simple cases; ASCII is what matters here).
///
/// Except CocoaPods' routine `[!] <pod> has added N script phases` warnings and
/// its "close any current Xcode sessions" hint, which are noise here (they stay
/// in the run log and in `--verbose`).
pub fn is_important(line: &str) -> bool {
    // Without /u, JS /i never folds a non-ASCII character onto an ASCII one, and
    // \w is ASCII only, so ASCII folding over the UTF-8 bytes is exact: bytes of
    // non-ASCII characters are >= 0x80 and are never word characters.
    let lower = line.as_bytes().to_ascii_lowercase();
    let has = |needle: &[u8]| lower.windows(needle.len()).any(|w| w == needle);
    if (has(b"has added") && has(b"script phase")) || has(b"close any current xcode sessions") {
        return false;
    }
    if has(b"** build") || has(b"[!]") || has(b"fatal") || has("❌".as_bytes()) {
        return true;
    }
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    lower.windows(5).enumerate().any(|(i, w)| {
        w == b"error"
            && (i == 0 || !word(lower[i - 1]))
            && lower.get(i + 5).is_none_or(|&b| !word(b))
    })
}

/// How many log lines the CLI keeps for a failure without a tail.
pub const RECENT_LINES: usize = 40;
/// How many of those it prints.
pub const RECENT_SHOWN: usize = 25;

/// The last N log lines (Node's `recent` array: push, shift past 40).
#[derive(Clone, Debug)]
pub struct Recent {
    cap: usize,
    lines: VecDeque<String>,
}

impl Recent {
    pub fn new(cap: usize) -> Recent {
        Recent {
            cap,
            lines: VecDeque::with_capacity(cap),
        }
    }

    pub fn push(&mut self, line: String) {
        self.lines.push_back(line);
        while self.lines.len() > self.cap {
            self.lines.pop_front();
        }
    }

    /// The last `n` lines, oldest first (`recent.slice(-n)`).
    pub fn last(&self, n: usize) -> Vec<String> {
        let skip = self.lines.len().saturating_sub(n);
        self.lines.iter().skip(skip).cloned().collect()
    }
}

impl Default for Recent {
    fn default() -> Recent {
        Recent::new(RECENT_LINES)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn important_lines_match_the_js_regex() {
        // (line, /\berror\b|\*\* BUILD|\[!\]|fatal|❌/i.test(line))
        let table: &[(&str, bool)] = &[
            ("error", true),
            ("Error: something", true),
            ("ERROR", true),
            ("eRrOr", true),
            ("src/App.tsx:3:1: error: expected ';'", true),
            ("x error y", true),
            ("(error)", true),
            ("error.", true),
            ("-error-", true),
            ("1 error generated.", true),
            ("errors", false),
            ("Errors: 3", false),
            ("errored", false),
            ("terror", false),
            ("error_code", false),
            ("_error", false),
            ("error1", false),
            ("9error", false),
            ("errors and error", true),
            ("errorerror", false),
            ("éerror", true),
            ("erroré", true),
            ("ﬀerror", true),
            ("warning: unused variable", false),
            ("** BUILD FAILED **", true),
            ("** build succeeded **", true),
            ("**BUILD", false),
            ("* BUILD", false),
            ("[!] CocoaPods could not find", true),
            (
                "[!] `React-Core` has added 1 script phases. Please inspect before executing a build.",
                false,
            ),
            ("[!] `hermes-engine` has added 2 script phases.", false),
            (
                "[!] Please close any current Xcode sessions and use `App.xcworkspace` for this project from now on.",
                false,
            ),
            ("[ !]", false),
            ("fatal: not a git repository", true),
            ("FATAL", true),
            ("Fatally", true),
            ("nonfatal", true),
            ("❌ Build failed", true),
            ("✗ nope", false),
            ("", false),
            ("err or", false),
            ("ＥＲＲＯＲ", false),
        ];
        for (line, want) in table {
            assert_eq!(is_important(line), *want, "{line:?}");
        }
    }

    #[test]
    fn run_request_uses_node_keys() {
        let req = RunRequest {
            project: "app-1a2b3c4d".into(),
            device: None,
            dev_server_url: "http://192.168.1.5:8081".into(),
            rebuild: false,
            clean: true,
            cng: true,
            show_ui: false,
        };
        assert_eq!(
            serde_json::to_value(&req).unwrap(),
            json!({ "project": "app-1a2b3c4d", "devServerUrl": "http://192.168.1.5:8081", "rebuild": false, "clean": true, "cng": true, "showUI": false })
        );
        let with_device = RunRequest {
            device: Some("iPhone 16".into()),
            ..req
        };
        let v = serde_json::to_value(&with_device).unwrap();
        assert_eq!(v["device"], "iPhone 16");
        assert_eq!(v.as_object().unwrap().len(), 7);
    }

    #[test]
    fn events_from_lines() {
        assert_eq!(
            RunEvent::from_value(json!({ "t": "step", "msg": "Launching" })),
            RunEvent::Step("Launching".into())
        );
        assert_eq!(
            RunEvent::from_value(json!({ "t": "info" })),
            RunEvent::Info("undefined".into())
        );
        assert_eq!(
            RunEvent::from_value(json!({ "t": "log", "line": "x", "stream": "stderr" })),
            RunEvent::Log {
                line: "x".into(),
                stream: Some("stderr".into())
            }
        );
        assert_eq!(
            RunEvent::from_value(
                json!({ "t": "done", "ok": false, "ms": 1500, "logFile": "/l", "error": "Build failed", "tail": ["a", "b"] })
            ),
            RunEvent::Done(RunDone {
                ok: false,
                ms: 1500.0,
                log_file: Some("/l".into()),
                error: Some("Build failed".into()),
                tail: vec!["a".into(), "b".into()],
            })
        );
        assert_eq!(
            RunEvent::from_value(json!({ "t": "done", "ok": true, "tail": null })),
            RunEvent::Done(RunDone {
                ok: true,
                ..RunDone::default()
            })
        );
        let odd = json!({ "t": "progress", "pct": 50 });
        assert_eq!(RunEvent::from_value(odd.clone()), RunEvent::Unknown(odd));
        assert_eq!(RunEvent::from_value(json!(5)), RunEvent::Unknown(json!(5)));
    }

    #[test]
    fn lines() {
        let mut buf = b"a\r\nb\n\nc".to_vec();
        assert_eq!(take_line(&mut buf, false), Some(b"a".to_vec()));
        assert_eq!(take_line(&mut buf, false), Some(b"b".to_vec()));
        assert_eq!(take_line(&mut buf, false), Some(b"".to_vec()));
        assert_eq!(take_line(&mut buf, false), None);
        assert_eq!(take_line(&mut buf, true), Some(b"c".to_vec()));
        assert_eq!(take_line(&mut buf, true), None);
    }

    #[test]
    fn recent_keeps_the_last_lines() {
        let mut r = Recent::default();
        for i in 0..45 {
            r.push(i.to_string());
        }
        let all = r.last(100);
        assert_eq!(all.len(), 40);
        assert_eq!(all[0], "5");
        let shown = r.last(RECENT_SHOWN);
        assert_eq!(shown.len(), 25);
        assert_eq!(shown[0], "20");
        assert_eq!(shown[24], "44");
        assert!(Recent::new(3).last(5).is_empty());
    }
}
