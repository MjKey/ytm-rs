//! Local HTTP control API on `127.0.0.1:7947` for external integrations.
//!
//! Endpoints (GET or POST):
//! - `/status` (or `/`) — current track state as JSON
//! - `/like` — like the currently playing track
//! - `/dislike` — dislike the currently playing track and skip to next
//! - `/hide-artist` (or `/not-recommend-artist`) — hide recommendations for the current track's artist(s) and skip to next
//! - `/not-interested` — mark the currently playing track as "Not interested" and skip to next

use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender, TryRecvError, unbounded};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;

pub const PORT: u16 = 7947;

const MAX_REQUEST_BYTES: usize = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    Status,
    Like,
    Dislike,
    HideArtist,
    NotInterested,
}

pub struct LocalRequest {
    pub endpoint: Endpoint,
    pub reply: oneshot::Sender<LocalResponse>,
}

#[derive(Clone, Debug)]
pub struct LocalResponse {
    pub status: u16,
    pub body: Value,
}

impl LocalResponse {
    pub fn ok(body: Value) -> Self {
        Self { status: 200, body }
    }

    pub fn err(status: u16, message: &str) -> Self {
        Self {
            status,
            body: serde_json::json!({ "ok": false, "error": message }),
        }
    }
}

pub struct LocalApi {
    cmds: Receiver<LocalRequest>,
    cmd_tx: Sender<LocalRequest>,
    started: bool,
}

impl LocalApi {
    pub fn new() -> Self {
        let (cmd_tx, cmds) = unbounded();
        Self { cmds, cmd_tx, started: false }
    }

    pub fn ensure_started(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        if self.started {
            return;
        }
        self.started = true;
        let cmd_tx = self.cmd_tx.clone();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        if let Err(e) = std::thread::Builder::new()
            .name("local-api".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
                    Ok(rt) => rt,
                    Err(e) => {
                        log::warn!("local api runtime: {e}");
                        return;
                    }
                };
                rt.block_on(serve(cmd_tx, wake));
            })
        {
            log::warn!("local api thread: {e}");
        }
    }

    pub fn try_recv(&self) -> Result<LocalRequest, TryRecvError> {
        self.cmds.try_recv()
    }
}

async fn serve(cmd_tx: Sender<LocalRequest>, wake: Arc<dyn Fn() + Send + Sync>) {
    let listener = match TcpListener::bind(("127.0.0.1", PORT)).await {
        Ok(l) => l,
        Err(e) => {
            log::warn!("local api bind 127.0.0.1:{PORT}: {e}");
            return;
        }
    };
    log::info!("local api listening on http://127.0.0.1:{PORT}");

    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let tx = cmd_tx.clone();
        let wake = wake.clone();
        tokio::spawn(async move {
            handle_conn(stream, tx, wake).await;
        });
    }
}

async fn handle_conn(mut stream: TcpStream, cmd_tx: Sender<LocalRequest>, wake: Arc<dyn Fn() + Send + Sync>) {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let read_res = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let n = stream.read(&mut tmp).await?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&tmp[..n]);
            if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() >= MAX_REQUEST_BYTES {
                break;
            }
        }
        Ok::<(), std::io::Error>(())
    })
    .await;

    if !matches!(read_res, Ok(Ok(()))) || buf.is_empty() {
        return;
    }

    let head = String::from_utf8_lossy(&buf);
    let Some(request_line) = head.lines().next() else {
        return;
    };
    let mut parts = request_line.split_whitespace();
    let (Some(method), Some(raw_target)) = (parts.next(), parts.next()) else {
        let _ = write_response(&mut stream, &LocalResponse::err(400, "bad request")).await;
        return;
    };

    if method.eq_ignore_ascii_case("OPTIONS") {
        let _ = write_options(&mut stream).await;
        return;
    }
    if !method.eq_ignore_ascii_case("GET") && !method.eq_ignore_ascii_case("POST") {
        let _ = write_response(&mut stream, &LocalResponse::err(405, "method not allowed")).await;
        return;
    }

    let Some(endpoint) = parse_endpoint(raw_target) else {
        let _ = write_response(&mut stream, &LocalResponse::err(404, "unknown endpoint")).await;
        return;
    };

    let (reply_tx, reply_rx) = oneshot::channel();
    if cmd_tx.send(LocalRequest { endpoint, reply: reply_tx }).is_err() {
        let _ = write_response(&mut stream, &LocalResponse::err(503, "app shutting down")).await;
        return;
    }
    wake();

    let response = match tokio::time::timeout(Duration::from_secs(3), reply_rx).await {
        Ok(Ok(resp)) => resp,
        _ => LocalResponse::err(504, "ui timeout"),
    };
    let _ = write_response(&mut stream, &response).await;
}

fn parse_endpoint(raw_target: &str) -> Option<Endpoint> {
    let path = raw_target.split('?').next().unwrap_or(raw_target);
    let path = if path.len() > 1 { path.trim_end_matches('/') } else { path };
    match path {
        "/" | "/status" => Some(Endpoint::Status),
        "/like" => Some(Endpoint::Like),
        "/dislike" => Some(Endpoint::Dislike),
        "/hide-artist" | "/not-recommend-artist" => Some(Endpoint::HideArtist),
        "/not-interested" => Some(Endpoint::NotInterested),
        _ => None,
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Internal Server Error",
    }
}

async fn write_options(stream: &mut TcpStream) -> std::io::Result<()> {
    let raw = "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    stream.write_all(raw.as_bytes()).await
}

async fn write_response(stream: &mut TcpStream, resp: &LocalResponse) -> std::io::Result<()> {
    let body = serde_json::to_string(&resp.body).unwrap_or_else(|_| "{}".into());
    let header = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: application/json; charset=utf-8\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp.status,
        reason_phrase(resp.status),
        body.len()
    );
    stream.write_all(header.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_supported_endpoints() {
        assert_eq!(parse_endpoint("/"), Some(Endpoint::Status));
        assert_eq!(parse_endpoint("/status?x=1"), Some(Endpoint::Status));
        assert_eq!(parse_endpoint("/like"), Some(Endpoint::Like));
        assert_eq!(parse_endpoint("/dislike/"), Some(Endpoint::Dislike));
        assert_eq!(parse_endpoint("/hide-artist"), Some(Endpoint::HideArtist));
        assert_eq!(parse_endpoint("/not-recommend-artist"), Some(Endpoint::HideArtist));
        assert_eq!(parse_endpoint("/not-interested"), Some(Endpoint::NotInterested));
        assert_eq!(parse_endpoint("/unknown"), None);
    }
}
