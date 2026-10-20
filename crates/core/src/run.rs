//! `POST /run`: build, install and launch on the Mac, streamed back as NDJSON
//! events (`runCmd` in cli.js, `runClaimed` in src/agent/server.js).

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::Result;

/// The `/run` body with Node's keys:
/// `{ project, device, metroUrl, rebuild, clean, cng, showUI }`. `device: None`
/// is left out, as `JSON.stringify` drops `undefined`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRequest {
    pub project: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    /// `http://<--metro-host, or metro::local_address_to>:<metro port>`
    pub metro_url: String,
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
        todo!()
    }
}

/// Node's `IMPORTANT` filter, `/\berror\b|\*\* BUILD|\[!\]|fatal|❌/i`, by hand:
/// "error" as a whole word (JS `\b`: between `[A-Za-z0-9_]` and anything else),
/// "** BUILD", "[!]", "fatal", or "❌", all ASCII-case-insensitive (JS `/i` without
/// `/u` folds only simple cases; ASCII is what matters here).
pub fn is_important(line: &str) -> bool {
    todo!()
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
        todo!()
    }

    /// The last `n` lines, oldest first (`recent.slice(-n)`).
    pub fn last(&self, n: usize) -> Vec<String> {
        todo!()
    }
}

impl Default for Recent {
    fn default() -> Recent {
        Recent::new(RECENT_LINES)
    }
}
