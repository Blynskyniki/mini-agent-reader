use super::{Lease, header, reply};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::fmt::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use tiny_http::{Header, Request, Response};
use tungstenite::{
    Message, WebSocket,
    protocol::{Role, WebSocketConfig},
};

static VIEWERS: AtomicUsize = AtomicUsize::new(0);

pub fn html(req: Request) {
    let _=req.respond(Response::from_string(include_str!("view.html"))
        .with_header(Header::from_bytes("Content-Type","text/html; charset=utf-8").unwrap())
        .with_header(Header::from_bytes("Referrer-Policy","no-referrer").unwrap())
        .with_header(Header::from_bytes("Content-Security-Policy","default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self' ws: wss:; frame-src 'self'; img-src data:; font-src data:; frame-ancestors 'none'").unwrap()));
}

fn color<'a>(v: &'a Value, default: &'a str) -> &'a str {
    v.as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 32
                && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'#')
        })
        .unwrap_or(default)
}

fn rasterize(frame: &Value) -> Result<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let mut svg = String::from(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1280" height="800"><rect width="1280" height="800" fill="#ffffff"/>"##,
    );
    for n in frame["nodes"].as_array().into_iter().flatten().take(1000) {
        let coord = |k: &str| n[k].as_f64().unwrap_or_default().clamp(-100000., 100000.);
        let (x, y, w, h) = (coord("x"), coord("y"), coord("w"), coord("h"));
        if w <= 0. || h <= 0. {
            continue;
        }
        let field = matches!(
            n["tag"].as_str(),
            Some("button" | "input" | "textarea" | "select")
        );
        let bg = color(&n["bg"], if field { "#edf3ff" } else { "none" });
        let fg = color(&n["fg"], "#162235");
        let text = n["text"]
            .as_str()
            .unwrap_or("")
            .chars()
            .filter(|c| !c.is_control())
            .take(256)
            .collect::<String>()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        write!(
            svg,
            r#"<rect x="{x}" y="{y}" width="{w}" height="{h}" fill="{bg}"/><text x="{}" y="{}" fill="{fg}" font-size="16" font-family="sans-serif">{text}</text>"#,
            x + 4.,
            y + 18.
        )?;
    }
    svg.push_str("</svg>");
    let mut opt = usvg::Options::default();
    opt.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_str(&svg, &opt)?;
    let mut image = tiny_skia::Pixmap::new(1280, 800).unwrap();
    resvg::render(&tree, tiny_skia::Transform::default(), &mut image.as_mut());
    Ok(image.encode_png()?)
}
pub fn png(req: Request, frame: &Value) {
    match rasterize(frame) {
        Ok(bytes) => {
            let _ = req.respond(
                Response::from_data(bytes)
                    .with_header(Header::from_bytes("Content-Type", "image/png").unwrap())
                    .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap()),
            );
        }
        Err(e) => reply(req, 500, json!({"error":e.to_string()})),
    }
}

pub fn upgrade(req: Request, lease: Lease) {
    let origin = header(&req, "Origin").unwrap_or("");
    let host = header(&req, "Host").unwrap_or("");
    let protocol = header(&req, "Sec-WebSocket-Protocol")
        .unwrap_or("")
        .to_string();
    let key = header(&req, "Sec-WebSocket-Key").unwrap_or("");
    if header(&req, "Upgrade").is_none_or(|v| !v.eq_ignore_ascii_case("websocket"))
        || key.is_empty()
        || !(origin == format!("http://{host}") || origin == format!("https://{host}"))
    {
        reply(req, 403, Value::Null);
        return;
    }
    let control = {
        let slot = lease.lock().unwrap();
        if protocol == format!("mar.{}", slot.control) {
            true
        } else if protocol == format!("mar.{}", slot.viewer) {
            false
        } else {
            reply(req, 403, Value::Null);
            return;
        }
    };
    if VIEWERS.fetch_add(1, Ordering::Relaxed) >= 128 {
        VIEWERS.fetch_sub(1, Ordering::Relaxed);
        reply(req, 503, Value::Null);
        return;
    }
    let response = Response::empty(101)
        .with_header(
            Header::from_bytes(
                "Sec-WebSocket-Accept",
                tungstenite::handshake::derive_accept_key(key.as_bytes()),
            )
            .unwrap(),
        )
        .with_header(Header::from_bytes("Sec-WebSocket-Protocol", protocol.as_bytes()).unwrap());
    std::thread::spawn(move || {
        let io = req.upgrade("websocket", response);
        let config = WebSocketConfig::default()
            .max_message_size(Some(65536))
            .max_frame_size(Some(65536));
        let mut ws = WebSocket::from_raw_socket(io, Role::Server, Some(config));
        let mut previous = std::sync::Arc::new(Value::Null);
        let mut owns = false;
        while let Ok(message) = ws.read() {
            if message.is_close() {
                break;
            }
            let Message::Text(text) = message else {
                continue;
            };
            let Ok(command) = serde_json::from_str::<Value>(&text) else {
                break;
            };
            let answer = match respond(&lease, control, &mut owns, &command, &mut previous) {
                Ok(result) => result,
                Err(e) => json!({"error":e.to_string()}),
            };
            if ws.send(Message::text(answer.to_string())).is_err() || answer["expired"] == true {
                break;
            }
        }
        if owns {
            lease.lock().unwrap().human = false;
        }
        VIEWERS.fetch_sub(1, Ordering::Relaxed);
    });
}

fn respond(
    lease: &Lease,
    control: bool,
    owns: &mut bool,
    cmd: &Value,
    previous: &mut std::sync::Arc<Value>,
) -> Result<Value> {
    let mut slot = lease.lock().unwrap();
    if slot.worker.is_none() {
        return Ok(json!({"expired":true}));
    }
    match cmd["op"].as_str() {
        Some("take") => {
            ensure!(control && !slot.human, "control unavailable");
            slot.human = true;
            *owns = true;
        }
        Some("release") => {
            ensure!(*owns, "not in control");
            slot.human = false;
            *owns = false;
        }
        Some("poll") => {}
        Some("act" | "open" | "switch" | "resume" | "pause") => {
            ensure!(*owns, "take control first");
            let result = slot.command(cmd.clone(), true)?;
            if result["ok"] == false || result.get("error").is_some() {
                return Ok(result);
            }
        }
        _ => anyhow::bail!("unknown viewer command"),
    }
    if *owns {
        slot.last = std::time::Instant::now();
    }
    let mut answer =
        json!({"canControl":control,"owns":owns,"human":slot.human,"paused":slot.paused});
    if previous["sequence"] != slot.sequence {
        let frame = slot.mirror()?;
        drop(slot);
        append_patch(&mut answer, previous, &frame)?;
        *previous = frame;
    }
    Ok(answer)
}

fn append_patch(answer: &mut Value, previous: &Value, frame: &Value) -> Result<()> {
    let tree = frame["tree"]
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("missing tree"))?;
    let reset = previous["prefix"] != frame["prefix"];
    let mut patch = serde_json::Map::new();
    for (key, node) in tree {
        if reset || previous["tree"][key] != *node {
            patch.insert(key.clone(), node.clone());
        }
    }
    let removed: Vec<_> = previous["tree"]
        .as_object()
        .into_iter()
        .flat_map(|t| t.keys())
        .filter(|k| !reset && !tree.contains_key(*k))
        .collect();
    answer["removed"] = json!(removed);
    answer["patch"] = Value::Object(patch);
    answer["reset"] = json!(reset);
    for (key, v) in frame.as_object().unwrap() {
        if key != "tree" {
            answer["meta"][key] = v.clone();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_changed_nodes_are_sent_until_navigation() {
        let old = json!({"prefix":"a","tree":{"e1":1,"e2":2,"e3":3}});
        let mut next = json!({"prefix":"a","tree":{"e1":1,"e2":4}});
        let mut reply = json!({});
        append_patch(&mut reply, &old, &next).unwrap();
        assert_eq!(reply["patch"], json!({"e2":4}));
        assert_eq!(reply["removed"], json!(["e3"]));
        next["prefix"] = json!("b");
        append_patch(&mut reply, &old, &next).unwrap();
        assert_eq!(reply["patch"], next["tree"]);
        assert_eq!(reply["reset"], true);
        assert!(reply["meta"].get("tree").is_none());
    }
}
