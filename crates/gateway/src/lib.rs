//! yap-gateway: a WebSocket↔IRC bridge and media proxy for the yap web app.

pub mod config;
pub mod ssrf;

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{CloseFrame, Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tracing::info;
use yap_core::proto::{MAX_LINE_BYTES, Message, decode_line};

pub use config::Config;

const SUBPROTOCOL: &str = "text.ircv3.net";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_HTML_BYTES: usize = 512 * 1024;

struct AppState {
    cfg: Config,
    counts: Mutex<HashMap<IpAddr, usize>>,
    http: Option<reqwest::Client>,
}

/// Serves the gateway on `listener` until the process stops.
pub async fn serve(cfg: Config, listener: TcpListener) -> std::io::Result<()> {
    let http = if cfg.media.enabled {
        Some(media_client().map_err(std::io::Error::other)?)
    } else {
        None
    };
    let state = Arc::new(AppState { cfg, counts: Mutex::new(HashMap::new()), http });
    let app = Router::new()
        .route("/irc", get(irc))
        .route("/media", get(media))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(state);
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await
}

static TLS_CONFIG: LazyLock<Result<Arc<rustls::ClientConfig>, String>> = LazyLock::new(|| {
    // The plan pins the ring provider (no aws-lc build dependency); ring lacks post-quantum key exchange.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    use rustls_platform_verifier::BuilderVerifierExt;
    let cfg = rustls::ClientConfig::builder()
        .with_platform_verifier()
        .map_err(|e| e.to_string())?
        .with_no_client_auth();
    Ok(Arc::new(cfg))
});

fn tls_config() -> Result<Arc<rustls::ClientConfig>, String> {
    TLS_CONFIG.clone()
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    (status, text).into_response()
}

/// Checks the `Origin` header against `allowed_origins`; returns the origin when present.
fn check_origin(cfg: &Config, headers: &HeaderMap) -> Result<Option<String>, Response> {
    let origin = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()).map(str::to_string);
    if cfg.allowed_origins.is_empty() {
        return Ok(origin);
    }
    match origin {
        Some(o) if cfg.allowed_origins.contains(&o) => Ok(Some(o)),
        _ => Err(plain(StatusCode::FORBIDDEN, "origin not allowed")),
    }
}

fn client_ip(cfg: &Config, peer: SocketAddr, headers: &HeaderMap) -> IpAddr {
    let forwarded = cfg
        .trust_proxy
        .then(|| headers.get("x-forwarded-for")?.to_str().ok()?.split(',').next()?.trim().parse().ok())
        .flatten();
    forwarded.unwrap_or(peer.ip()).to_canonical()
}

/// The ident sent in place of the client's `USER` name when the network has no WEBIRC block.
pub fn hex_ident(ip: IpAddr) -> String {
    match ip.to_canonical() {
        IpAddr::V4(v4) => v4.octets().iter().map(|b| format!("{b:02x}")).collect(),
        IpAddr::V6(v6) => Sha256::digest(v6.octets())[..4].iter().map(|b| format!("{b:02x}")).collect(),
    }
}

/// One slot in the per-IP connection count; released on drop.
struct Slot {
    state: Arc<AppState>,
    ip: IpAddr,
}

impl Slot {
    fn take(state: &Arc<AppState>, ip: IpAddr) -> Option<Slot> {
        let mut counts = state.counts.lock().unwrap();
        let n = counts.entry(ip).or_default();
        if *n >= state.cfg.max_connections_per_ip {
            return None;
        }
        *n += 1;
        Some(Slot { state: state.clone(), ip })
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut counts = self.state.counts.lock().unwrap();
        if let Some(n) = counts.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                counts.remove(&self.ip);
            }
        }
    }
}

#[derive(Deserialize)]
struct IrcQuery {
    host: String,
    port: u16,
    tls: String,
}

async fn irc(
    State(state): State<Arc<AppState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<IrcQuery>,
    ws: WebSocketUpgrade,
) -> Response {
    if let Err(resp) = check_origin(&state.cfg, &headers) {
        return resp;
    }
    let tls = matches!(q.tls.as_str(), "1" | "true");
    let Some(network) = state.cfg.find_network(&q.host, q.port, tls).cloned() else {
        return plain(StatusCode::FORBIDDEN, "network not allowed");
    };
    let ip = client_ip(&state.cfg, peer, &headers);
    let Some(slot) = Slot::take(&state, ip) else {
        return plain(StatusCode::TOO_MANY_REQUESTS, "too many connections");
    };
    let gateway_name = state.cfg.gateway_name.clone();
    ws.max_message_size(MAX_LINE_BYTES * 4).protocols([SUBPROTOCOL]).on_upgrade(move |socket| async move {
        info!(%ip, host = %network.host, port = q.port, "irc connect");
        bridge(socket, &network.host, q.port, tls, &network.webirc_password, &gateway_name, ip).await;
        info!(%ip, host = %network.host, "irc disconnect");
        drop(slot);
    })
}

trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}

async fn connect_irc(host: &str, port: u16, tls: bool) -> Result<Box<dyn Io>, String> {
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host, port)))
        .await
        .map_err(|_| "connection timed out".to_string())?
        .map_err(|e| e.to_string())?;
    if !tls {
        return Ok(Box::new(tcp));
    }
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|e| e.to_string())?;
    let handshake = tokio_rustls::TlsConnector::from(tls_config()?).connect(name, tcp);
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, handshake)
        .await
        .map_err(|_| "TLS handshake timed out".to_string())?
        .map_err(|e| e.to_string())?;
    Ok(Box::new(stream))
}

async fn bridge(mut socket: WebSocket, host: &str, port: u16, tls: bool, webirc: &str, gateway: &str, ip: IpAddr) {
    let irc = match connect_irc(host, port, tls).await {
        Ok(irc) => irc,
        Err(err) => {
            let mut reason = err;
            while reason.len() > 120 {
                reason.pop();
            }
            let frame = CloseFrame { code: 1011, reason: reason.into() };
            let _ = socket.send(WsMessage::Close(Some(frame))).await;
            return;
        }
    };
    let (irc_r, mut irc_w) = tokio::io::split(irc);
    let (mut ws_tx, mut ws_rx) = socket.split();

    let to_irc = async {
        let mut ident = None;
        if webirc.is_empty() {
            ident = Some(hex_ident(ip));
        } else {
            // A leading ':' would read as a trailing param, so IPv6 like "::1" becomes "0::1".
            let ip = ip.to_string();
            let ip = if ip.starts_with(':') { format!("0{ip}") } else { ip };
            let line = format!("WEBIRC {webirc} {gateway} {ip} {ip}\r\n");
            irc_w.write_all(line.as_bytes()).await?;
        }
        while let Some(Ok(msg)) = ws_rx.next().await {
            let text = match msg {
                WsMessage::Text(t) => t.as_str().to_string(),
                WsMessage::Binary(b) => decode_line(&b),
                WsMessage::Close(_) => break,
                WsMessage::Ping(_) | WsMessage::Pong(_) => continue,
            };
            for line in text.split(['\r', '\n']).filter(|l| !l.is_empty()) {
                let Some(out) = client_line(line, &mut ident) else { continue };
                irc_w.write_all(out.as_bytes()).await?;
                irc_w.write_all(b"\r\n").await?;
            }
        }
        std::io::Result::Ok(())
    };

    let to_ws = async {
        let mut reader = BufReader::new(irc_r);
        let mut line = Vec::new();
        let mut overflow = false;
        loop {
            let buf = match reader.fill_buf().await {
                Ok([]) | Err(_) => break,
                Ok(buf) => buf,
            };
            let (chunk, done, used) = match buf.iter().position(|&b| b == b'\n') {
                Some(pos) => (&buf[..pos], true, pos + 1),
                None => (buf, false, buf.len()),
            };
            if line.len() + chunk.len() > MAX_LINE_BYTES + 1 {
                overflow = true;
                line.clear();
            } else if !overflow {
                line.extend_from_slice(chunk);
            }
            reader.consume(used);
            if !done {
                continue;
            }
            if !overflow {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if !line.is_empty() && line.len() <= MAX_LINE_BYTES && ws_tx.send(WsMessage::Text(decode_line(&line).into())).await.is_err() {
                    return;
                }
            }
            line.clear();
            overflow = false;
        }
        let _ = ws_tx.send(WsMessage::Close(None)).await;
    };

    tokio::select! {
        _ = to_irc => {}
        _ = to_ws => {}
    }
}

/// Filters one client line: drops `WEBIRC` and rewrites the first `USER` ident.
fn client_line(line: &str, ident: &mut Option<String>) -> Option<String> {
    if line.len() > MAX_LINE_BYTES || line.contains('\0') {
        return None;
    }
    let Ok(mut msg) = Message::parse(line) else { return None };
    match msg.command.as_str() {
        "WEBIRC" => None,
        "USER" if ident.is_some() && !msg.params.is_empty() => {
            let ident = ident.take().unwrap();
            Some(replace_first_param(line, &ident).unwrap_or_else(|| {
                msg.params[0] = ident;
                msg.to_line()
            }))
        }
        _ => Some(line.to_string()),
    }
}

/// Replaces the first middle param in `line`, keeping the rest of the line byte for byte.
fn replace_first_param(line: &str, new: &str) -> Option<String> {
    let mut pos = 0;
    let mut command_seen = false;
    for tok in line.split(' ') {
        let start = pos;
        pos += tok.len() + 1;
        if tok.is_empty() {
            continue;
        }
        if !command_seen {
            command_seen = !(start == 0 && tok.starts_with('@')) && !tok.starts_with(':');
            continue;
        }
        if tok.starts_with(':') {
            return None;
        }
        return Some(format!("{}{new}{}", &line[..start], &line[start + tok.len()..]));
    }
    None
}

fn media_client() -> Result<reqwest::Client, String> {
    let mut tls = (*tls_config()?).clone();
    tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    let redirects = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() > 5 {
            attempt.error("too many redirects")
        } else if !matches!(attempt.url().scheme(), "http" | "https") {
            attempt.error("bad redirect")
        } else if ssrf::literal_host_blocked(attempt.url()) {
            attempt.error(ssrf::Blocked)
        } else {
            attempt.follow()
        }
    });
    reqwest::Client::builder()
        .tls_backend_preconfigured(tls)
        .dns_resolver(Arc::new(ssrf::PublicResolver))
        .redirect(redirects)
        .no_proxy()
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("yap-gateway/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct MediaQuery {
    url: String,
}

async fn media(State(state): State<Arc<AppState>>, headers: HeaderMap, Query(q): Query<MediaQuery>) -> Response {
    let origin = match check_origin(&state.cfg, &headers) {
        Ok(origin) => origin,
        Err(resp) => return resp,
    };
    let Some(http) = &state.http else {
        return plain(StatusCode::NOT_FOUND, "media disabled");
    };
    let url = match reqwest::Url::parse(&q.url) {
        Ok(url) if matches!(url.scheme(), "http" | "https") && url.host().is_some() => url,
        _ => return plain(StatusCode::BAD_REQUEST, "bad url"),
    };
    if ssrf::literal_host_blocked(&url) {
        return plain(StatusCode::FORBIDDEN, "address not allowed");
    }
    let mut resp = match http.get(url).send().await {
        Ok(resp) => resp,
        Err(err) if ssrf::is_blocked(&err) => return plain(StatusCode::FORBIDDEN, "address not allowed"),
        Err(_) => return plain(StatusCode::BAD_GATEWAY, "fetch failed"),
    };
    if !resp.status().is_success() {
        return plain(StatusCode::BAD_GATEWAY, "upstream error");
    }
    let Some(content_type) = resp.headers().get(header::CONTENT_TYPE).cloned() else {
        return plain(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported content type");
    };
    let mime = content_type.to_str().unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let (limit, truncate) = if mime.starts_with("image/") {
        (state.cfg.media.max_bytes, false)
    } else if mime == "text/html" {
        (MAX_HTML_BYTES, true)
    } else {
        return plain(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported content type");
    };
    let mut body = Vec::new();
    loop {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                if body.len() + chunk.len() > limit {
                    if !truncate {
                        return plain(StatusCode::PAYLOAD_TOO_LARGE, "too large");
                    }
                    body.extend_from_slice(&chunk[..limit - body.len()]);
                    break;
                }
                body.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(_) => return plain(StatusCode::BAD_GATEWAY, "fetch failed"),
        }
    }
    let mut out = (StatusCode::OK, body).into_response();
    let h = out.headers_mut();
    h.insert(header::CONTENT_TYPE, content_type);
    if let Some(origin) = origin.and_then(|o| HeaderValue::from_str(&o).ok()) {
        h.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin);
    }
    h.insert(header::VARY, HeaderValue::from_static("Origin"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("public, max-age=3600"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox; default-src 'none'"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_ident_v4_and_v6() {
        assert_eq!(hex_ident("127.0.0.1".parse().unwrap()), "7f000001");
        assert_eq!(hex_ident("::ffff:10.0.0.1".parse().unwrap()), "0a000001");
        let v6: std::net::Ipv6Addr = "2001:db8::1".parse().unwrap();
        let want: String = Sha256::digest(v6.octets())[..4].iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(want.len(), 8);
        assert_eq!(hex_ident(IpAddr::V6(v6)), want);
    }
}
