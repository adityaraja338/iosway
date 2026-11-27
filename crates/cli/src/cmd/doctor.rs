//! `devbridge doctor [--metro-port <p>]` (`doctorCmd`): this PC's checks, then
//! the Mac's own (0.8 hosts).

use devbridge_core::config::ConfigStore;
use devbridge_core::doctor::{self, DoctorLine, DoctorOptions, Level};
use devbridge_core::version::Features;
use devbridge_core::{Client, Result, DEFAULT_METRO_PORT};

use crate::args::{self, value, Opt};
use crate::out;

const SPEC: &[Opt] = &[value("metro-port")];

/// Options: `--metro-port <p>` (default 8081); no positionals.
/// Runs `devbridge_core::doctor::doctor` with the current directory, printing
/// each line as it comes with `out::ok` / `out::bad` / `out::warn` and its
/// details dim. Exits 0 whatever the checks say (decision Q3). When paired,
/// `ensure_ready` runs first, so its notes come before the lines.
pub async fn run(args: Vec<String>) -> Result<i32> {
    let p = args::parse(&args, SPEC, false)?;
    let opts = DoctorOptions {
        metro_port: super::port_arg(p.value("metro-port"), "metro-port", DEFAULT_METRO_PORT)?,
        cwd: super::cwd()?,
    };
    let store = ConfigStore::from_env();
    // The usual checks of every command (a moved Mac, the shared-token swap,
    // waking the Mac); their failures are doctor's to report.
    if store
        .load()
        .is_some_and(|c| !c.host.is_empty() && !c.token.is_empty())
    {
        let _ = super::ready(&store).await;
    }
    report(&store, opts, &mut |item| match item {
        Item::Head(h) => println!("{h}"),
        Item::Line(l) => print(l),
    })
    .await?;
    Ok(0)
}

/// "This PC": the checks above. Then, when paired and the Mac answers, "The Mac
/// ({name})": its own checks from `GET /doctor`, or, for a host without the
/// `doctor` feature (0.7 and older), one dim line saying to update it.
async fn report(
    store: &ConfigStore,
    opts: DoctorOptions,
    emit: &mut dyn FnMut(Item),
) -> Result<()> {
    emit(Item::Head(out::bold("This PC")));
    doctor::doctor(store, opts, |l| emit(Item::Line(l))).await?;
    let Ok(cfg) = store.require() else {
        return Ok(());
    };
    let client = Client::new(cfg.clone());
    // doctor has said what's wrong when the Mac doesn't answer.
    let Ok(health) = client.health().await else {
        return Ok(());
    };
    let name = [&health.mac_name, &cfg.mac_name]
        .into_iter()
        .flatten()
        .find(|n| !n.is_empty())
        .unwrap_or(&cfg.host);
    emit(Item::Head(String::new()));
    emit(Item::Head(out::bold(format!("The Mac ({name})"))));
    if !Features::of(&health).host_doctor {
        emit(Item::Head(out::dim(format!(
            "The Mac runs devbridge-host {}, which can't report its checks. Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash",
            out::js_opt(&health.version).replace("null", "(an older version)")
        ))));
        return Ok(());
    }
    match doctor::host_checks(&client).await {
        Ok(host) => host.iter().for_each(|l| emit(Item::Line(l))),
        Err(e) => emit(Item::Line(&DoctorLine {
            level: Level::Bad,
            text: format!("Couldn't read the Mac's checks: {e}"),
            details: vec![],
        })),
    }
    Ok(())
}

/// What [`report`] gives out: a header line as is, or a check line.
enum Item<'a> {
    Head(String),
    Line(&'a DoctorLine),
}

fn print(line: &DoctorLine) {
    match line.level {
        Level::Ok => out::ok(&line.text),
        Level::Bad => out::bad(&line.text),
        Level::Warn => out::warn(&line.text),
    }
    for d in &line.details {
        println!("{}", out::dim(d));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A host that answers /health, /info and /doctor with canned JSON, and
    /// 404 for everything else. Gives its port.
    async fn mock_host(health: Value) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let health = health.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                    let (status, body) = match path.as_str() {
                        "/health" => (200, health),
                        "/info" => (
                            200,
                            json!({ "version": "0.8.0", "macos": "26.0", "arch": "arm64",
                            "xcode": "Xcode 26.0", "cocoapods": "1.16.2", "node": "v24",
                            "memoryGB": 16, "freeMemoryGB": 4, "freeDiskGB": 100 }),
                        ),
                        "/doctor" => (
                            200,
                            json!({ "checks": [
                                { "id": "xcode", "title": "Xcode", "status": "ok", "detail": "Xcode 26.0", "fix": null, "manual": null },
                                { "id": "idb", "title": "idb_companion", "status": "warn", "detail": "Not installed",
                                  "fix": { "commands": [["devbridge-host", "setup", "--only", "idb-companion"]] }, "manual": null },
                            ]}),
                        ),
                        _ => (404, json!({ "error": "Not found" })),
                    };
                    let body = body.to_string();
                    let resp = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                    let _ = sock.write_all(resp.as_bytes()).await;
                });
            }
        });
        port
    }

    async fn output(health: Value) -> String {
        let port = mock_host(health).await;
        let dir = tempfile::tempdir().unwrap();
        let store = ConfigStore::at(dir.path().join("pc"));
        let cfg: devbridge_core::Config = serde_json::from_value(json!({
            "host": "127.0.0.1", "port": port, "token": "t", "clientId": "c", "tokenKind": "pc"
        }))
        .unwrap();
        store.save(&cfg).unwrap();
        let closed = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let opts = DoctorOptions {
            metro_port: closed,
            cwd: dir.path().to_path_buf(),
        };
        let mut lines = vec![];
        report(&store, opts, &mut |item| match item {
            Item::Head(h) => lines.push(h),
            Item::Line(l) => {
                let mark = match l.level {
                    Level::Ok => "✓",
                    Level::Bad => "✗",
                    Level::Warn => "!",
                };
                lines.push(format!("{mark} {}", l.text));
                lines.extend(l.details.iter().cloned());
            }
        })
        .await
        .unwrap();
        lines.join("\n")
    }

    #[tokio::test]
    async fn both_machines() {
        let text = output(json!({ "ok": true, "version": "0.8.0", "protocol": 2,
            "macName": "Studio", "features": ["doctor"] }))
        .await;
        let pc = text.find("This PC").expect(&text);
        let paired = text.find("✓ Paired with 127.0.0.1").expect(&text);
        let mac = text.find("The Mac (Studio)").expect(&text);
        assert!(pc < paired && paired < mac, "{text}");
        assert!(text[mac..].contains("✓ Xcode: Xcode 26.0"), "{text}");
        assert!(
            text[mac..].contains(
                "! idb_companion: Not installed\n  Fix: devbridge-host setup --only idb-companion"
            ),
            "{text}"
        );
    }

    #[tokio::test]
    async fn an_older_host_says_to_update() {
        let text =
            output(json!({ "ok": true, "version": "0.7.2", "protocol": 2, "macName": "Studio" }))
                .await;
        let mac = text.find("The Mac (Studio)").expect(&text);
        assert_eq!(
            text[mac..].lines().nth(1),
            Some("The Mac runs devbridge-host 0.7.2, which can't report its checks. Update it on the Mac: curl -fsSL https://github.com/adityaraja338/devbridge/releases/latest/download/install-host.sh | bash"),
            "{text}"
        );
        assert_eq!(text[mac..].lines().count(), 2, "{text}");
    }
}
