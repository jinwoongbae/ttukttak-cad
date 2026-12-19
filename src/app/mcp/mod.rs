//! An MCP (Model Context Protocol) server on stdin/stdout: `ttukttak-cad --mcp`.
//!
//! AI assistants draw with it the way a person types at the command line:
//! one drawing is open for the life of the process, commands go in as
//! text, and pictures of the result come back to look at.
//!
//! Messages are JSON-RPC 2.0, one per line.

mod tools;

use serde_json::{Value, json};
use std::io::{BufRead, Write};

/// Versions of the protocol this server speaks, newest first.
const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

const INSTRUCTIONS: &str = "뚝딱캐드(무료 2D/3D CAD)로 도면을 그리고 고치는 서버입니다. \
도면 하나가 열려 있고, run_commands로 명령줄에 치듯 명령을 넣습니다. \
그린 뒤에는 render로 그림을 받아 눈으로 확인하고, 필요하면 고치세요. \
객체 번호는 list_entities에 나오는 번호이며, 지우거나 옮기기 전에 select로 고릅니다. \
끝나면 save_drawing으로 DXF 파일에 저장합니다.";

pub fn serve() -> Result<(), String> {
    let mut server = tools::Server::new();
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(Value::Array(batch)) => {
                let r: Vec<Value> = batch.iter().filter_map(|m| handle(&mut server, m)).collect();
                (!r.is_empty()).then_some(Value::Array(r))
            }
            Ok(m) => handle(&mut server, &m),
            Err(e) => Some(json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("JSON이 아닙니다: {e}")}})),
        };
        if let Some(r) = reply {
            writeln!(out, "{r}").map_err(|e| e.to_string())?;
            out.flush().map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// The answer to one message; none for a notification.
fn handle(server: &mut tools::Server, msg: &Value) -> Option<Value> {
    let id = msg.get("id")?.clone();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let result = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or(VERSIONS[0]);
            let version = VERSIONS.iter().find(|v| **v == asked).copied().unwrap_or(VERSIONS[0]);
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "ttukttak-cad", "title": "뚝딱캐드", "version": env!("CARGO_PKG_VERSION")},
                "instructions": INSTRUCTIONS,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools::list()})),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match server.call(name, &args) {
                Some(r) => Ok(r),
                None => Err((-32602, format!("알 수 없는 도구: {name}"))),
            }
        }
        _ => Err((-32601, format!("지원하지 않는 메서드: {method}"))),
    };
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    })
}

/// Standard base64, for pictures.
fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for k in 0..4 {
            if k <= c.len() {
                s.push(T[(n >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[cfg(test)]
mod tests;
