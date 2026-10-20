//! `devbridge stream-test [-d <device>] [--seconds <n>]` (`streamTestCmd`).

use std::time::{Duration, Instant};

use devbridge_core::config::ConfigStore;
use devbridge_core::doctor::js_number;
use devbridge_core::mjpeg::{jpeg_size, JpegSize, PartParser};
use devbridge_core::session::Session;
use devbridge_core::types::StreamInfo;
use devbridge_core::{Client, Error, Result};

use crate::args::{self, value, Opt};
use crate::out;

const SPEC: &[Opt] = &[value("device").short('d'), value("seconds")];

/// Options: `-d/--device <d>`, `--seconds <n>` (default 10); no positionals.
/// Holds a session, then, with the Node wording:
/// 1. `client.screen(device)`: "✓ Device: {name} ({runtime}, {state})"; "✓ AXe {v} found on the Mac"
///    or "✗ AXe not found on the Mac; the stream will use slower simctl screenshots"
/// 2. `client.stream(device, 30)`: "✓ The Mac answered the stream request in {ms} ms",
///    dim "  Watching for {n}s…"; count frames with `mjpeg::PartParser` (first frame's
///    time and `jpeg_size`) for n seconds, then drop the stream
/// 3. "✓ Received {count} frames ({fps:.1} fps), first after {ms} ms[, {w}x{h}]" or
///    "✗ No frames arrived in {n}s ({bytes} bytes received)."
/// 4. `client.screen` again; dim "  Mac stream mode: {mode}, frames produced: {frames}" and
///    "  Last message from the Mac: {lastError}" when present
/// 5. no frames: the two dim AXe hints from cli.js, exit 1
pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, SPEC, false)?;
    let cfg = ConfigStore::from_env().require()?;
    let seconds = seconds_arg(p.value("seconds"))?;
    let device = p.value("device").map(str::to_string);
    let mut session = Session::hold(&cfg).await?;
    let client = Client::new(cfg.clone());
    let device = device.as_deref();

    let work = async {
        let before = client.screen(device).await?;
        let d = &before.device;
        out::ok(format!("Device: {} ({}, {})", d.name, d.runtime, d.state));
        match before.axe.as_deref().filter(|a| !a.is_empty()) {
            Some(axe) => out::ok(format!("AXe {axe} found on the Mac")),
            None => {
                out::bad("AXe not found on the Mac; the stream will use slower simctl screenshots")
            }
        }

        let started = Instant::now();
        let mut resp = client
            .stream(device, 30)
            .await
            .map_err(super::without_tail)?;
        out::ok(format!(
            "The Mac answered the stream request in {} ms",
            started.elapsed().as_millis()
        ));
        println!(
            "{}",
            out::dim(format!("  Watching for {}s…", js_number(seconds)))
        );
        let mut watch = Watch::default();
        let deadline = tokio::time::Instant::now() + Duration::from_secs_f64(seconds);
        loop {
            match tokio::time::timeout_at(deadline, resp.chunk()).await {
                Err(_) => break,
                Ok(Ok(Some(chunk))) => watch.push(&chunk, started.elapsed()),
                // The stream ended early: wait out the time anyway, as Node does.
                Ok(_) => {
                    tokio::time::sleep_until(deadline).await;
                    break;
                }
            }
        }
        drop(resp);
        if watch.count > 0 {
            out::ok(watch.received(seconds));
        } else {
            out::bad(format!(
                "No frames arrived in {}s ({} bytes received).",
                js_number(seconds),
                watch.bytes
            ));
        }

        let after = client.screen(device).await?;
        Ok((before, after, watch.count))
    };
    let Some((before, after, count)) = super::while_connected(&session, &cfg, None, work).await?
    else {
        return Ok(1);
    };
    session.close();
    if let Some(stream) = &after.stream {
        for line in stream_lines(stream) {
            println!("{}", out::dim(line));
        }
    }
    if count == 0 {
        println!(
            "{}",
            out::dim(
                "  On the Mac, check ~/Library/Logs/devbridge-agent.log, and try AXe by hand:"
            )
        );
        println!(
            "{}",
            out::dim(format!(
                "  axe stream-video --udid {} --fps 5 --format mjpeg | head -c 300000 | wc -c",
                before.device.udid
            ))
        );
        return Ok(1);
    }
    Ok(0)
}

/// `Number(--seconds || 10)`. Where Node would go on with NaN, this is a usage error.
fn seconds_arg(v: Option<&str>) -> Result<f64> {
    match v {
        None | Some("") => Ok(10.0),
        Some(s) => s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|n| n.is_finite() && *n >= 0.0 && *n <= 86_400.0)
            .ok_or_else(|| {
                Error::Usage(format!(
                    "Invalid --seconds \"{s}\". Use a number of seconds, like 10."
                ))
            }),
    }
}

/// What came in while watching.
#[derive(Debug, Default)]
struct Watch {
    parser: PartParser,
    count: u64,
    bytes: u64,
    /// When the first frame arrived, since the request.
    first_ms: Option<u128>,
    size: Option<JpegSize>,
}

impl Watch {
    fn push(&mut self, chunk: &[u8], since_start: Duration) {
        self.bytes += chunk.len() as u64;
        for frame in self.parser.push(chunk) {
            self.count += 1;
            if self.first_ms.is_none() {
                self.first_ms = Some(since_start.as_millis());
                self.size = jpeg_size(&frame);
            }
        }
    }

    /// "Received {count} frames ({fps} fps), first after {ms} ms[, {w}x{h}]"
    fn received(&self, seconds: f64) -> String {
        let size = self
            .size
            .map_or_else(String::new, |s| format!(", {}x{}", s.width, s.height));
        format!(
            "Received {} frames ({} fps), first after {} ms{size}",
            self.count,
            fps(self.count, seconds),
            self.first_ms.unwrap_or(0),
        )
    }
}

/// `(count / seconds).toFixed(1)`, with JS's Infinity and NaN for 0 seconds.
fn fps(count: u64, seconds: f64) -> String {
    let f = count as f64 / seconds;
    if f.is_finite() {
        out::to_fixed(f, 1)
    } else {
        js_number(f)
    }
}

/// The Mac's view of the stream, as Node prints it under the result.
fn stream_lines(s: &StreamInfo) -> Vec<String> {
    let mut lines = vec![format!(
        "  Mac stream mode: {}, frames produced: {}",
        s.mode.as_deref().unwrap_or("undefined"),
        s.frames
    )];
    if let Some(e) = s.last_error.as_deref().filter(|e| !e.is_empty()) {
        lines.push(format!("  Last message from the Mac: {e}"));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny JPEG head with a SOF0 of 1179x2556.
    fn jpeg() -> Vec<u8> {
        let mut j = vec![0xff, 0xd8, 0xff, 0xc0, 0x00, 0x11, 0x08];
        j.extend_from_slice(&2556u16.to_be_bytes());
        j.extend_from_slice(&1179u16.to_be_bytes());
        j.extend_from_slice(&[0; 12]);
        j
    }

    fn part(body: &[u8]) -> Vec<u8> {
        let mut p = format!(
            "--devbridgeframe\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        p.extend_from_slice(body);
        p.extend_from_slice(b"\r\n");
        p
    }

    #[test]
    fn counts_frames_across_chunks() {
        let mut w = Watch::default();
        let mut all = part(&jpeg());
        all.extend(part(&jpeg()));
        let (a, b) = all.split_at(30);
        w.push(a, Duration::from_millis(120));
        assert_eq!(w.count, 0);
        w.push(b, Duration::from_millis(150));
        assert_eq!((w.count, w.first_ms), (2, Some(150)));
        assert_eq!(w.bytes, all.len() as u64);
        assert_eq!(
            w.received(4.0),
            "Received 2 frames (0.5 fps), first after 150 ms, 1179x2556"
        );
        w.size = None;
        assert_eq!(
            w.received(8.0),
            "Received 2 frames (0.3 fps), first after 150 ms"
        );
    }

    #[test]
    fn seconds_and_fps() {
        assert_eq!(seconds_arg(None).unwrap(), 10.0);
        assert_eq!(seconds_arg(Some("2.5")).unwrap(), 2.5);
        assert!(matches!(seconds_arg(Some("x")), Err(Error::Usage(_))));
        assert!(seconds_arg(Some("-1")).is_err());
        assert_eq!(fps(25, 10.0), "2.5");
        assert_eq!(fps(3, 0.0), "Infinity");
    }

    #[test]
    fn mac_stream_lines() {
        let mut s = StreamInfo {
            mode: Some("axe".into()),
            frames: 42,
            ..StreamInfo::default()
        };
        assert_eq!(
            stream_lines(&s),
            ["  Mac stream mode: axe, frames produced: 42"]
        );
        s.last_error = Some("axe exited".into());
        s.mode = None;
        assert_eq!(
            stream_lines(&s),
            [
                "  Mac stream mode: undefined, frames produced: 42",
                "  Last message from the Mac: axe exited"
            ]
        );
    }
}
