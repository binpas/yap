//! TCP and TLS connections on a small tokio runtime.

use std::sync::{Arc, LazyLock};
use std::time::Duration;

use rustls::ClientConfig;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls_platform_verifier::BuilderVerifierExt as _;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::runtime::{Handle, Runtime};

use super::{ConnectTarget, Connection, Connector, NetEvent};
use yap_core::proto::{MAX_LINE_BYTES, decode_line};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[allow(deprecated)] // Use the same ring provider for the app and the gateway.
static PROVIDER: LazyLock<Arc<rustls::crypto::CryptoProvider>> =
    LazyLock::new(|| Arc::new(rustls::crypto::ring::default_provider()));

/// The shared runtime for sockets, HTTP and helper processes.
pub static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    let _ = PROVIDER.as_ref().clone().install_default();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("yap-net")
        .enable_all()
        .build()
        .expect("start the network runtime")
});

pub struct NativeConnector {
    handle: Handle,
}

impl NativeConnector {
    pub fn new() -> Self {
        NativeConnector {
            handle: RUNTIME.handle().clone(),
        }
    }
}

impl Connector for NativeConnector {
    fn connect(
        &self,
        target: ConnectTarget,
        events: async_channel::Sender<NetEvent>,
    ) -> Connection {
        let (tx, rx) = async_channel::unbounded::<String>();
        self.handle.spawn(async move {
            let reason = match run(target, &events, rx).await {
                Ok(()) => None,
                Err(error) => Some(error),
            };
            let _ = events.send(NetEvent::Closed(reason)).await;
        });
        Connection::new(tx)
    }
}

async fn run(
    target: ConnectTarget,
    events: &async_channel::Sender<NetEvent>,
    rx: async_channel::Receiver<String>,
) -> Result<(), String> {
    let ConnectTarget::Tcp {
        host,
        port,
        tls,
        tls_verify,
        client_cert,
    } = target
    else {
        return Err("WebSocket connections are for the web build".into());
    };
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host.as_str(), port)))
        .await
        .map_err(|_| format!("Connection to {host}:{port} timed out"))?
        .map_err(|e| format!("Cannot connect to {host}:{port}: {e}"))?;
    let _ = tcp.set_nodelay(true);
    if !tls {
        return pump(tcp, events, rx).await;
    }
    let config = tls_config(tls_verify, client_cert.as_deref())?;
    let name =
        ServerName::try_from(host.clone()).map_err(|e| format!("Bad server name {host}: {e}"))?;
    let handshake = tokio_rustls::TlsConnector::from(Arc::new(config)).connect(name, tcp);
    let stream = tokio::time::timeout(CONNECT_TIMEOUT, handshake)
        .await
        .map_err(|_| format!("TLS handshake with {host} timed out"))?
        .map_err(|e| format!("TLS handshake with {host} failed: {e}"))?;
    pump(stream, events, rx).await
}

async fn pump<S: AsyncRead + AsyncWrite + Unpin>(
    stream: S,
    events: &async_channel::Sender<NetEvent>,
    rx: async_channel::Receiver<String>,
) -> Result<(), String> {
    if events.send(NetEvent::Connected).await.is_err() {
        return Ok(());
    }
    let (read, mut write) = tokio::io::split(stream);
    let outgoing = async {
        while let Ok(mut line) = rx.recv().await {
            line.push_str("\r\n");
            write
                .write_all(line.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
        }
        write.shutdown().await.map_err(|e| e.to_string())
    };
    tokio::select! {
        result = outgoing => result,
        result = receive(BufReader::new(read), events) => result,
    }
}

async fn receive(
    mut reader: impl tokio::io::AsyncBufRead + Unpin,
    events: &async_channel::Sender<NetEvent>,
) -> Result<(), String> {
    let mut line = Vec::with_capacity(512);
    let mut overflow = false;
    loop {
        let chunk = reader.fill_buf().await.map_err(|e| e.to_string())?;
        if chunk.is_empty() {
            return Err("Server closed the connection".into());
        }
        let end = chunk.iter().position(|&b| b == b'\n');
        let count = end.unwrap_or(chunk.len());
        overflow |= line.len() + count > MAX_LINE_BYTES + 1;
        if !overflow {
            line.extend_from_slice(&chunk[..count]);
        }
        reader.consume(count + usize::from(end.is_some()));
        if end.is_some() {
            let body = line.strip_suffix(b"\r").unwrap_or(&line);
            if !overflow
                && !body.is_empty()
                && body.len() <= MAX_LINE_BYTES
                && events
                    .send(NetEvent::Line(decode_line(body)))
                    .await
                    .is_err()
            {
                return Ok(());
            }
            line.clear();
            overflow = false;
        }
    }
}

fn tls_config(verify: bool, client_cert: Option<&std::path::Path>) -> Result<ClientConfig, String> {
    let builder = if verify {
        ClientConfig::builder()
            .with_platform_verifier()
            .map_err(|e| format!("TLS setup failed: {e}"))?
    } else {
        ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAny))
    };
    match client_cert {
        None => Ok(builder.with_no_client_auth()),
        Some(path) => {
            let pem =
                std::fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
            let certs: Vec<CertificateDer<'static>> = rustls_pemfile::certs(&mut pem.as_slice())
                .collect::<Result<_, _>>()
                .map_err(|e| format!("Bad certificate in {}: {e}", path.display()))?;
            let key = rustls_pemfile::private_key(&mut pem.as_slice())
                .map_err(|e| format!("Bad key in {}: {e}", path.display()))?
                .ok_or_else(|| format!("No private key in {}", path.display()))?;
            builder
                .with_client_auth_cert(certs, key)
                .map_err(|e| format!("Client certificate rejected: {e}"))
        }
    }
}

/// `tls_verify = false`: accept any server certificate.
#[derive(Debug)]
struct AcceptAny;

impl ServerCertVerifier for AcceptAny {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            signature,
            &PROVIDER.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            signature,
            &PROVIDER.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        PROVIDER
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn drops_oversized_lines_without_losing_the_next_line() {
        let (mut server, stream) = tokio::io::duplex(1024);
        let (tx, rx) = async_channel::unbounded();
        let reader = tokio::spawn(async move { receive(BufReader::new(stream), &tx).await });
        server
            .write_all(&vec![b'x'; MAX_LINE_BYTES + 1])
            .await
            .unwrap();
        server.write_all(b"\r\n").await.unwrap();
        server.write_all(&vec![b'y'; MAX_LINE_BYTES]).await.unwrap();
        server.write_all(b"\r\ncaf\xe9\r\n").await.unwrap();
        drop(server);
        assert_eq!(
            rx.recv().await.unwrap(),
            NetEvent::Line("y".repeat(MAX_LINE_BYTES))
        );
        assert_eq!(rx.recv().await.unwrap(), NetEvent::Line("café".into()));
        assert!(rx.recv().await.is_err());
        assert_eq!(
            reader.await.unwrap().unwrap_err(),
            "Server closed the connection"
        );
    }
}
