//! WebSocket connections.

use std::sync::Arc;

use futures_util::{SinkExt, StreamExt};
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{CertificateDer, ServerName, UnixTime},
};
use tokio::{net::TcpStream, sync::mpsc};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{self, client::IntoClientRequest, protocol::Message},
};

use super::{Command, ConnectError, Ended, Handshake, Shared};
use crate::{http, model::HttpRequest};

pub type Connection = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Accepts any certificate, for requests that turn TLS verification off.
#[derive(Debug)]
struct AcceptAnything(Arc<rustls::crypto::CryptoProvider>);

impl ServerCertVerifier for AcceptAnything {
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
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn unverified() -> Connector {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .expect("the default protocol versions are valid")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnything(provider)))
        .with_no_client_auth();
    Connector::Rustls(Arc::new(config))
}

/// Headers the handshake sets itself. Sending the request's own would break it.
fn is_ours(name: &str) -> bool {
    matches!(
        name,
        "host" | "connection" | "upgrade" | "sec-websocket-key" | "sec-websocket-version"
    )
}

fn failed(e: tungstenite::Error) -> ConnectError {
    use tungstenite::Error;
    match e {
        // The server answered, but not with an upgrade. Most such answers won't change.
        Error::Http(response) => {
            let status = response.status();
            let body = response
                .body()
                .as_ref()
                .map(|b| String::from_utf8_lossy(b).trim().to_string())
                .filter(|b| !b.is_empty());
            let mut message = format!(
                "the server refused the WebSocket upgrade with {} {}",
                status.as_u16(),
                status.canonical_reason().unwrap_or_default()
            );
            if let Some(body) = body {
                message += &format!("\n{}", body.chars().take(500).collect::<String>());
            }
            ConnectError {
                message,
                retryable: !status.is_client_error() || matches!(status.as_u16(), 408 | 429),
            }
        }
        Error::Url(e) => ConnectError::fatal(e.to_string()),
        other => ConnectError::retryable(other.to_string()),
    }
}

pub async fn connect(request: &HttpRequest) -> Result<(Connection, Handshake), ConnectError> {
    if request.auth.as_ref().is_some_and(|a| a.kind == "awsv4") {
        return Err(ConnectError::fatal(
            "AWS signature auth isn't supported for WebSockets yet",
        ));
    }
    let (url, headers) = http::target(request)?;
    if !matches!(url.scheme(), "ws" | "wss") {
        return Err(ConnectError::fatal(format!(
            "WebSocket URLs start with ws:// or wss://, not {}://",
            url.scheme()
        )));
    }
    let mut handshake = url
        .as_str()
        .into_client_request()
        .map_err(|e| ConnectError::fatal(e.to_string()))?;
    for (name, value) in &headers {
        if !is_ours(name.as_str()) {
            handshake.headers_mut().insert(name.clone(), value.clone());
        }
    }
    let connector = (!request.settings.verify_tls.unwrap_or(true)).then(unverified);
    let timeout = http::timeout(request)?;
    let (socket, response) = tokio::time::timeout(
        timeout,
        connect_async_tls_with_config(handshake, None, false, connector),
    )
    .await
    .map_err(|_| ConnectError::retryable("the server didn't answer the WebSocket upgrade in time"))?
    .map_err(failed)?;
    let status = response.status();
    let handshake = Handshake {
        status: status.as_u16(),
        status_text: status.canonical_reason().unwrap_or_default().into(),
        headers: response
            .headers()
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string(),
                    String::from_utf8_lossy(v.as_bytes()).into_owned(),
                )
            })
            .collect(),
    };
    Ok((socket, handshake))
}

fn hex_preview(bytes: &[u8]) -> String {
    let shown: Vec<String> = bytes.iter().take(256).map(|b| format!("{b:02x}")).collect();
    let more = if bytes.len() > 256 { " …" } else { "" };
    format!("{}{more}", shown.join(" "))
}

fn describe_close(frame: Option<&tungstenite::protocol::CloseFrame>) -> String {
    match frame {
        None => "the server closed the connection".into(),
        Some(f) if f.reason.is_empty() => {
            format!(
                "the server closed the connection (code {})",
                u16::from(f.code)
            )
        }
        Some(f) => format!(
            "the server closed the connection (code {}): {}",
            u16::from(f.code),
            f.reason
        ),
    }
}

pub async fn pump(
    mut socket: Connection,
    shared: &Shared,
    commands: &mut mpsc::UnboundedReceiver<Command>,
) -> Ended {
    loop {
        tokio::select! {
            incoming = socket.next() => match incoming {
                Some(Ok(Message::Text(text))) => {
                    shared.add_bytes(text.len());
                    shared.received("text", text.as_str().to_string(), None, false);
                }
                Some(Ok(Message::Binary(bytes))) => {
                    shared.add_bytes(bytes.len());
                    shared.received_sized("binary", hex_preview(&bytes), None, true, bytes.len());
                }
                Some(Ok(Message::Ping(_))) => {
                    // tungstenite queues the reply. Without this it would wait for the next send.
                    if let Err(e) = socket.flush().await {
                        return Ended::Failed(e.to_string());
                    }
                }
                Some(Ok(Message::Pong(_) | Message::Frame(_))) => {}
                Some(Ok(Message::Close(frame))) => {
                    return Ended::Server(describe_close(frame.as_ref()));
                }
                Some(Err(e)) => return Ended::Failed(e.to_string()),
                None => return Ended::Server("the connection was closed".into()),
            },
            command = commands.recv() => match command {
                Some(Command::Send(text)) => {
                    let sent = text.clone();
                    match socket.send(Message::text(text)).await {
                        Ok(()) => shared.sent("text", sent),
                        Err(e) => return Ended::Failed(e.to_string()),
                    }
                }
                Some(Command::Close) | None => {
                    // A polite goodbye, then give the server a moment to answer in kind.
                    let _ = socket.close(None).await;
                    let _ = tokio::time::timeout(std::time::Duration::from_secs(1), async {
                        while let Some(Ok(_)) = socket.next().await {}
                    })
                    .await;
                    return Ended::User;
                }
            },
        }
    }
}
