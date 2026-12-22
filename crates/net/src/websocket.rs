//! E102-M2: a WebSocket client (RFC 6455) over `tungstenite`, `ws:` and
//! `wss:` (rustls + webpki roots, as ureq uses).
//!
//! [`connect`] spawns one thread per socket. The thread owns the socket: it
//! runs the opening handshake, then alternates between draining the
//! [`WsCommand`]s the script sends and reading frames (a short read timeout
//! keeps both moving), and reports everything as [`WsEvent`]s over a
//! `std::sync::mpsc` channel. The script side (`starfish_js`, a `TaskSource`)
//! turns the events into DOM events; nothing here touches the script.

use std::io::ErrorKind;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::Duration;

use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::protocol::CloseFrame;
use tungstenite::{Error, Message};

use crate::{is_wpt_host, Url};

/// What happened on the connection, in order.
#[derive(Debug, Clone, PartialEq)]
pub enum WsEvent {
    /// The handshake succeeded: the selected subprotocol and extensions.
    Open {
        protocol: String,
        extensions: String,
    },
    Text(String),
    Binary(Vec<u8>),
    /// This many bytes of application data left the send buffer.
    Sent(usize),
    /// The connection is gone (always the last event). `clean` is false when
    /// it failed or dropped without a closing handshake (code 1006).
    Closed {
        code: u16,
        reason: String,
        clean: bool,
    },
}

/// What the script asks of the connection.
#[derive(Debug, Clone, PartialEq)]
pub enum WsCommand {
    Text(String),
    Binary(Vec<u8>),
    /// Start the closing handshake (`None`: a close frame without a body).
    Close(Option<u16>, String),
}

/// The script's end of a connection.
pub struct WsConnection {
    pub events: Receiver<WsEvent>,
    pub commands: Sender<WsCommand>,
}

/// How long one read waits before the thread looks at its commands again.
const POLL: Duration = Duration::from_millis(5);
/// Connect and handshake limit.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// Open a WebSocket to `url` (`ws:` / `wss:`, already validated by the
/// caller) offering `protocols`, with the page's `origin` and `cookies` (a
/// `Cookie` header value, empty for none).
pub fn connect(url: &Url, protocols: &[String], origin: &str, cookies: &str) -> WsConnection {
    let (ev_tx, events) = channel();
    let (commands, cmd_rx) = channel();
    let (url, protocols) = (url.clone(), protocols.to_vec());
    let (origin, cookies) = (origin.to_string(), cookies.to_string());
    std::thread::spawn(move || {
        let last = match run(&url, &protocols, &origin, &cookies, &ev_tx, &cmd_rx) {
            Ok(closed) => closed,
            Err(()) => WsEvent::Closed {
                code: 1006,
                reason: String::new(),
                clean: false,
            },
        };
        let _ = ev_tx.send(last);
    });
    WsConnection { events, commands }
}

/// E145-M2: a connection that may not be made: it fails like one that cannot.
pub fn refused() -> WsConnection {
    let (ev_tx, events) = channel();
    let _ = ev_tx.send(WsEvent::Closed { code: 1006, reason: String::new(), clean: false });
    WsConnection { events, commands: channel().0 }
}

/// Handshake, then pump frames until the connection ends. `Ok(Closed)` after
/// a closing handshake, `Err` when the connection failed or dropped.
fn run(
    url: &Url,
    protocols: &[String],
    origin: &str,
    cookies: &str,
    events: &Sender<WsEvent>,
    commands: &Receiver<WsCommand>,
) -> Result<WsEvent, ()> {
    let mut req = url.as_str().into_client_request().map_err(|_| ())?;
    let headers = req.headers_mut();
    let mut add = |name: &'static str, value: &str| {
        if let Ok(v) = value.parse() {
            headers.insert(name, v);
        }
    };
    if !protocols.is_empty() {
        add("Sec-WebSocket-Protocol", &protocols.join(", "));
    }
    add("Origin", origin);
    if !cookies.is_empty() {
        add("Cookie", cookies);
    }
    let host = url.host_str().ok_or(())?;
    let port = url.port_or_known_default().ok_or(())?;
    // As `HttpLoader`: WPT's test hosts are this machine.
    let host = if is_wpt_host(host) { "127.0.0.1" } else { host };
    let addr = (host, port)
        .to_socket_addrs()
        .map_err(|_| ())?
        .next()
        .ok_or(())?;
    let tcp = TcpStream::connect_timeout(&addr, HANDSHAKE).map_err(|_| ())?;
    tcp.set_read_timeout(Some(HANDSHAKE)).map_err(|_| ())?;
    let reader = tcp.try_clone().map_err(|_| ())?;
    let test_host = url.host_str().is_some_and(is_wpt_host);
    let pem = if test_host { crate::http::wpt_ca() } else { None };
    let connector = pem.and_then(|pem| test_ca(&pem));
    // shortcut: tungstenite fails the handshake when protocols were offered
    // and the server selected none (the spec allows it, `protocol` = ""),
    // check the subprotocol ourselves if a page needs that.
    let (mut ws, res) =
        tungstenite::client_tls_with_config(req, tcp, None, connector).map_err(|_| ())?;
    reader.set_read_timeout(Some(POLL)).map_err(|_| ())?;
    let header = |name: &str| {
        let v = res.headers().get(name);
        v.and_then(|v| v.to_str().ok()).unwrap_or("").to_string()
    };
    let open = WsEvent::Open {
        protocol: header("Sec-WebSocket-Protocol"),
        extensions: header("Sec-WebSocket-Extensions"),
    };
    let _ = events.send(open);
    // The server's close frame, once it came.
    let mut close: Option<(u16, String)> = None;
    loop {
        loop {
            let cmd = match commands.try_recv() {
                Ok(cmd) => cmd,
                Err(TryRecvError::Empty) => break,
                // The page is gone: close the socket and stop.
                Err(TryRecvError::Disconnected) => WsCommand::Close(Some(1001), String::new()),
            };
            let (sent, result) = match cmd {
                WsCommand::Text(s) => (s.len(), ws.send(Message::text(s))),
                WsCommand::Binary(b) => (b.len(), ws.send(Message::binary(b))),
                WsCommand::Close(code, reason) => {
                    let frame = code.map(|c| CloseFrame {
                        code: CloseCode::from(c),
                        reason: reason.into(),
                    });
                    (0, ws.close(frame))
                }
            };
            match result {
                Ok(()) if sent > 0 => {
                    let _ = events.send(WsEvent::Sent(sent));
                }
                Ok(()) | Err(Error::AlreadyClosed) | Err(Error::Protocol(_)) => {}
                Err(_) => return Err(()),
            }
        }
        match ws.read() {
            Ok(Message::Text(s)) => {
                let _ = events.send(WsEvent::Text(s.to_string()));
            }
            Ok(Message::Binary(b)) => {
                let _ = events.send(WsEvent::Binary(b.to_vec()));
            }
            Ok(Message::Close(frame)) => {
                close = Some(match frame {
                    Some(f) => (f.code.into(), f.reason.to_string()),
                    None => (1005, String::new()),
                });
            }
            Ok(_) => {}
            Err(Error::Io(e))
                if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => {
                // A closing handshake ended it; no close frame is an abnormal close.
                // E144-M1: however the server then drops the connection (many
                // TLS servers do so without a `close_notify`).
                let (code, reason) = close.ok_or(())?;
                return Ok(WsEvent::Closed {
                    code,
                    reason,
                    clean: true,
                });
            }
        }
    }
}

/// E144-M1: `wss:` trusts the CA of `wpt serve` as `https:` does (`wpt_tls`).
fn test_ca(pem: &[u8]) -> Option<tungstenite::Connector> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    let mut roots = rustls::RootCertStore::empty();
    roots.add(CertificateDer::from_pem_slice(pem).ok()?).ok()?;
    let config = rustls::ClientConfig::builder().with_root_certificates(roots);
    Some(tungstenite::Connector::Rustls(config.with_no_client_auth().into()))
}

#[cfg(test)]
mod e102_tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    /// An echo server for one connection on a free local port.
    fn echo_server() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let mut ws = tungstenite::accept(s).unwrap();
            while let Ok(m) = ws.read() {
                if m.is_text() || m.is_binary() {
                    ws.send(m).unwrap();
                }
            }
        });
        port
    }

    /// E144-M1: `wss:` with the test CA, to a server that answers the close
    /// frame but drops the TLS connection without a `close_notify`.
    #[test]
    fn wss_closes_cleanly_without_a_close_notify() {
        use rustls::pki_types::{pem::PemObject, CertificateDer, PrivateKeyDer};
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata");
        std::env::set_var("STARFISH_WPT_CA", format!("{dir}/wss-ca.pem"));
        let pem = std::fs::read(format!("{dir}/wss-server.pem")).unwrap();
        let cert = CertificateDer::from_pem_slice(&pem).unwrap();
        let key = PrivateKeyDer::from_pem_slice(&pem).unwrap();
        let config = rustls::ServerConfig::builder().with_no_client_auth();
        let config = config.with_single_cert(vec![cert], key).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (s, _) = listener.accept().unwrap();
            let tls = rustls::ServerConnection::new(config.into()).unwrap();
            let mut ws = tungstenite::accept(rustls::StreamOwned::new(tls, s)).unwrap();
            assert!(ws.read().unwrap().is_close());
            let _ = ws.flush();
        });
        let url = Url::parse(&format!("wss://web-platform.test:{port}/")).unwrap();
        let conn = connect(&url, &[], "null", "");
        assert!(matches!(next(&conn), WsEvent::Open { .. }));
        conn.commands.send(WsCommand::Close(None, String::new())).unwrap();
        assert!(matches!(next(&conn), WsEvent::Closed { clean: true, .. }));
    }

    fn next(conn: &WsConnection) -> WsEvent {
        conn.events.recv_timeout(Duration::from_secs(5)).unwrap()
    }

    #[test]
    fn echo_round_trip_and_close() {
        let port = echo_server();
        let url = Url::parse(&format!("ws://127.0.0.1:{port}/echo")).unwrap();
        let conn = connect(&url, &[], "http://127.0.0.1", "a=1");
        assert!(matches!(next(&conn), WsEvent::Open { .. }));
        conn.commands.send(WsCommand::Text("hi".into())).unwrap();
        conn.commands.send(WsCommand::Binary(vec![1, 2])).unwrap();
        // `Sent` reports interleave with the echoes; the echoes keep their order.
        let got: Vec<WsEvent> = (0..4).map(|_| next(&conn)).collect();
        let (sent, echoed): (Vec<_>, Vec<_>) =
            got.into_iter().partition(|e| matches!(e, WsEvent::Sent(_)));
        assert_eq!(sent, [WsEvent::Sent(2), WsEvent::Sent(2)]);
        assert_eq!(
            echoed,
            [WsEvent::Text("hi".into()), WsEvent::Binary(vec![1, 2])]
        );
        let close = WsCommand::Close(Some(3000), "bye".into());
        conn.commands.send(close).unwrap();
        let closed = WsEvent::Closed {
            code: 3000,
            reason: "bye".into(),
            clean: true,
        };
        assert_eq!(next(&conn), closed);
    }

    #[test]
    fn refused_connection_closes_uncleanly() {
        // Bind and drop a listener: its port is (almost surely) closed now.
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = Url::parse(&format!("ws://127.0.0.1:{port}/")).unwrap();
        let t = Instant::now();
        let conn = connect(&url, &[], "null", "");
        let closed = WsEvent::Closed {
            code: 1006,
            reason: String::new(),
            clean: false,
        };
        assert_eq!(next(&conn), closed);
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
