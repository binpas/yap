use std::net::SocketAddr;

use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use yap_gateway::Config;

const ORIGIN: &str = "https://binpas.github.io";

/// Starts the gateway with one allow-listed network on `irc_port` and returns its address.
async fn start_gateway(irc_port: u16, webirc: &str) -> SocketAddr {
    let cfg = Config::from_toml(&format!(
        r#"
allowed_origins = ["{ORIGIN}"]
[[network]]
host = "127.0.0.1"
ports = [{irc_port}]
tls = false
webirc_password = "{webirc}"
"#
    ))
    .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(yap_gateway::serve(cfg, listener));
    addr
}

async fn ws_connect(
    gw: SocketAddr,
    host: &str,
    port: u16,
    origin: &str,
) -> Result<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>, WsError> {
    let mut req = format!("ws://{gw}/irc?host={host}&port={port}&tls=0").into_client_request().unwrap();
    req.headers_mut().insert("origin", origin.parse().unwrap());
    req.headers_mut().insert("sec-websocket-protocol", "text.ircv3.net".parse().unwrap());
    tokio_tungstenite::connect_async(req).await.map(|(ws, resp)| {
        assert_eq!(resp.headers()["sec-websocket-protocol"], "text.ircv3.net");
        ws
    })
}

fn http_status(err: WsError) -> u16 {
    match err {
        WsError::Http(resp) => resp.status().as_u16(),
        other => panic!("expected an HTTP error, got {other}"),
    }
}

async fn read_line(r: &mut BufReader<TcpStream>) -> String {
    let mut line = String::new();
    r.read_line(&mut line).await.unwrap();
    line
}

async fn http_get_status(gw: SocketAddr, path: &str) -> u16 {
    let mut s = TcpStream::connect(gw).await.unwrap();
    let req = format!("GET {path} HTTP/1.1\r\nHost: x\r\nOrigin: {ORIGIN}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    let mut resp = String::new();
    s.read_to_string(&mut resp).await.unwrap();
    resp.split(' ').nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn webirc_line_comes_first() {
    let irc = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gw = start_gateway(irc.local_addr().unwrap().port(), "pw").await;
    let mut ws = ws_connect(gw, "127.0.0.1", irc.local_addr().unwrap().port(), ORIGIN).await.unwrap();
    let (server, _) = irc.accept().await.unwrap();
    let mut server = BufReader::new(server);
    ws.send(Message::text("USER u 0 * :r")).await.unwrap();
    assert_eq!(read_line(&mut server).await, "WEBIRC pw yap 127.0.0.1 127.0.0.1\r\n");
    assert_eq!(read_line(&mut server).await, "USER u 0 * :r\r\n");
}

#[tokio::test]
async fn hex_ident_and_client_webirc_dropped() {
    let irc = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = irc.local_addr().unwrap().port();
    let gw = start_gateway(port, "").await;
    let mut ws = ws_connect(gw, "127.0.0.1", port, ORIGIN).await.unwrap();
    let (server, _) = irc.accept().await.unwrap();
    let mut server = BufReader::new(server);
    ws.send(Message::text("WEBIRC evil gw 1.2.3.4 1.2.3.4\r\nNICK a")).await.unwrap();
    let oversized = format!("NOTICE a :{}", "x".repeat(yap_core::proto::MAX_LINE_BYTES));
    ws.send(Message::text(oversized)).await.unwrap();
    ws.send(Message::text("USER u 0 * :r")).await.unwrap();
    ws.send(Message::text("USER again 0 * :r")).await.unwrap();
    assert_eq!(read_line(&mut server).await, "NICK a\r\n");
    // The oversized frame was dropped, but the next line still arrived.
    assert_eq!(read_line(&mut server).await, "USER 7f000001 0 * :r\r\n");
    assert_eq!(read_line(&mut server).await, "USER again 0 * :r\r\n");
}

#[tokio::test]
async fn server_line_is_one_text_frame() {
    let irc = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = irc.local_addr().unwrap().port();
    let gw = start_gateway(port, "").await;
    let mut ws = ws_connect(gw, "127.0.0.1", port, ORIGIN).await.unwrap();
    let (mut server, _) = irc.accept().await.unwrap();
    let max = yap_core::proto::MAX_LINE_BYTES;
    server.write_all(format!("{}\r\n{}\r\n", "x".repeat(max + 1), "y".repeat(max)).as_bytes()).await.unwrap();
    assert_eq!(ws.next().await.unwrap().unwrap(), Message::text("y".repeat(max)));
    server.write_all(b":s 001 me :hi\r\n").await.unwrap();
    assert_eq!(ws.next().await.unwrap().unwrap(), Message::text(":s 001 me :hi"));
    drop(server);
    assert!(matches!(ws.next().await, Some(Ok(Message::Close(_))) | None));
}

#[tokio::test]
async fn rejects_bad_origin_and_unlisted_host() {
    let gw = start_gateway(6667, "").await;
    let err = ws_connect(gw, "127.0.0.1", 6667, "https://evil.example").await.unwrap_err();
    assert_eq!(http_status(err), 403);
    let err = ws_connect(gw, "irc.example.org", 6667, ORIGIN).await.unwrap_err();
    assert_eq!(http_status(err), 403);
}

#[tokio::test]
async fn sixth_connection_from_one_ip_is_refused() {
    let irc = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = irc.local_addr().unwrap().port();
    let gw = start_gateway(port, "").await;
    let (mut clients, mut servers) = (Vec::new(), Vec::new());
    for _ in 0..5 {
        clients.push(ws_connect(gw, "127.0.0.1", port, ORIGIN).await.unwrap());
        servers.push(irc.accept().await.unwrap().0);
    }
    let err = ws_connect(gw, "127.0.0.1", port, ORIGIN).await.unwrap_err();
    assert_eq!(http_status(err), 429);
}

#[tokio::test]
async fn media_rejects_private_and_bad_urls() {
    let gw = start_gateway(6667, "").await;
    assert_eq!(http_get_status(gw, "/media?url=http://127.0.0.1:1/x.png").await, 403);
    assert_eq!(http_get_status(gw, "/media?url=http://localhost:1/x.png").await, 403);
    assert_eq!(http_get_status(gw, "/media?url=ftp://x").await, 400);
    assert_eq!(http_get_status(gw, "/healthz").await, 200);
}
