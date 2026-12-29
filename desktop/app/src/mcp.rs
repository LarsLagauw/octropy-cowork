//! `cowork mcp`: the running app's MCP endpoint over stdin and stdout, for agents that start a
//! program rather than call an address. One JSON-RPC message per line.

use std::io::{BufRead, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::{Value, json};

fn running(data: &Path) -> Option<(u16, String)> {
    let port: u16 = std::fs::read_to_string(data.join("port")).ok()?.trim().parse().ok()?;
    let token = std::fs::read_to_string(data.join("mcp-token")).ok()?.trim().to_owned();
    TcpStream::connect(("127.0.0.1", port)).ok()?;
    Some((port, token))
}

/// The app's address and token, opening the app in the background when it is not running.
fn app(data: &Path) -> Result<(u16, String)> {
    if let Some(found) = running(data) {
        return Ok(found);
    }
    let _ = std::process::Command::new("/usr/bin/open")
        .args(["-g", "-b", "com.octropy.cowork"])
        .status();
    let asked = Instant::now();
    loop {
        if let Some(found) = running(data) {
            return Ok(found);
        }
        if asked.elapsed() > Duration::from_secs(20) {
            anyhow::bail!("Octropy Cowork is not running");
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

/// The body of the answer, `None` when the message needed none.
fn post(port: u16, token: &str, message: &str) -> Result<Option<String>> {
    let mut stream = TcpStream::connect(("127.0.0.1", port))?;
    stream.set_read_timeout(Some(Duration::from_secs(120)))?;
    write!(
        stream,
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{message}",
        message.len()
    )?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer)?;
    let (head, body) = answer.split_once("\r\n\r\n").context("not an HTTP answer")?;
    let status = head.split_whitespace().nth(1).unwrap_or_default();
    match status {
        "200" => Ok(Some(body.to_owned()).filter(|b| !b.is_empty())),
        "202" => Ok(None),
        other => anyhow::bail!("the app answered {other}"),
    }
}

pub fn stdio(data: &Path) -> Result<()> {
    let mut out = std::io::stdout();
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let answer = app(data).and_then(|(port, token)| post(port, &token, &line));
        let reply = match answer {
            Ok(body) => body,
            Err(e) => {
                let id = serde_json::from_str::<Value>(&line).ok().and_then(|m| m.get("id").cloned());
                id.map(|id| {
                    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": e.to_string() } })
                        .to_string()
                })
            }
        };
        if let Some(reply) = reply {
            writeln!(out, "{reply}")?;
            out.flush()?;
        }
    }
    Ok(())
}
