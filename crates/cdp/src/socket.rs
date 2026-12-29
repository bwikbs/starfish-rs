//! The sockets: HTTP for discovery, WebSocket for the protocol. The threads
//! here only move text; what it means is the main thread's business.

use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::mpsc::{channel, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use serde_json::{json, Value as Json};
use tungstenite::handshake::derive_accept_key;
use tungstenite::protocol::Role;
use tungstenite::{Message, WebSocket};

use crate::browser::Answer;
use crate::traffic::Traffic;

/// What a socket thread tells the main thread.
pub(crate) enum Incoming {
    /// GET of this path; the answer is a JSON document, if there is one.
    Get(String, Sender<Option<String>>),
    /// A client wants to talk to the endpoint at this path; answer whether
    /// there is one.
    Open(u64, String, Box<Outgoing>, Sender<bool>),
    Text(u64, String),
    Closed(u64),
}

/// The main thread's end of a connection.
pub(crate) struct Outgoing(WebSocket<Pipe>);

impl Outgoing {
    /// Queue a message; a client that is gone is noticed by its reader.
    pub fn send(&mut self, text: String) {
        let _ = self.0.send(Message::text(text));
    }

    pub fn answer(&mut self, session: Option<&str>, id: &Json, answer: Answer) {
        let mut reply = match answer {
            Ok(result) => json!({ "id": id, "result": result }),
            Err((code, message)) => {
                json!({ "id": id, "error": { "code": code, "message": message } })
            }
        };
        if let Some(session) = session {
            reply["sessionId"] = session.into();
        }
        self.send(reply.to_string());
    }

    fn to(to: Sender<Vec<u8>>) -> Outgoing {
        Outgoing(WebSocket::from_raw_socket(Pipe { from: None, to }, Role::Server, None))
    }

    /// E184: another end of the same connection.
    pub fn another(&self) -> Outgoing {
        Outgoing::to(self.0.get_ref().to.clone())
    }
}

/// Reads from the socket (the main thread's end: nothing); what is written
/// goes to the connection's writer thread, a frame at a time, so that the two
/// ends never mix their bytes.
struct Pipe {
    from: Option<TcpStream>,
    to: Sender<Vec<u8>>,
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.from.as_mut().map_or(Err(io::ErrorKind::WouldBlock.into()), |s| s.read(buf))
    }
}

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.to.send(buf.to_vec()).map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Take connections, each on threads of its own, for as long as the main
/// thread listens.
pub(crate) fn accept(listener: TcpListener, main: Sender<Incoming>, traffic: Arc<Traffic>) {
    for (id, stream) in (1..).zip(listener.incoming().flatten()) {
        let (main, traffic) = (main.clone(), traffic.clone());
        thread::spawn(move || {
            let _ = connection(id, stream, &main, &traffic);
            traffic.left(id, None, true);
        });
    }
}

struct Request {
    line: String,
    headers: Vec<(String, String)>,
    /// What came after the head.
    rest: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        let found = self.headers.iter().find(|(n, _)| n == name);
        found.map(|(_, v)| v.as_str())
    }

    /// Why the request is refused, if it is.
    ///
    /// The engine does whatever a client says, and any web page can make the
    /// user's browser talk to a loopback port. A page's WebSocket has an
    /// `Origin`; a page that had its own name resolve to 127.0.0.1 (DNS
    /// rebinding) to read `/json/list` has that name in `Host`.
    fn refused(&self) -> Option<&'static str> {
        if self.header("origin").is_some() {
            return Some("requests from web pages are refused\n");
        }
        let host = self.header("host").unwrap_or_default();
        let name = match host.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or_default(),
            None => host.split(':').next().unwrap_or_default(),
        };
        let local = name == "localhost" || name.parse::<IpAddr>().is_ok();
        (!local).then_some("the Host header is neither localhost nor an address\n")
    }
}

fn read_request(stream: &mut TcpStream) -> io::Result<Request> {
    const LIMIT: usize = 16 << 10;
    let mut bytes = Vec::new();
    let mut chunk = [0; 2048];
    let end = loop {
        if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        let n = stream.read(&mut chunk)?;
        if n == 0 || bytes.len() > LIMIT {
            return Err(io::ErrorKind::InvalidData.into());
        }
        bytes.extend_from_slice(&chunk[..n]);
    };
    let rest = bytes.split_off(end + 4);
    let head = String::from_utf8_lossy(&bytes);
    let mut lines = head.split("\r\n");
    let line = lines.next().unwrap_or_default().to_string();
    let field = |l: &str| {
        let (name, value) = l.split_once(':')?;
        Some((name.to_ascii_lowercase(), value.trim().to_string()))
    };
    Ok(Request { line, headers: lines.filter_map(field).collect(), rest })
}

fn connection(id: u64, mut stream: TcpStream, main: &Sender<Incoming>, traffic: &Traffic) -> io::Result<()> {
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let request = read_request(&mut stream)?;
    let reply = |status: &str, kind: &str, body: &str| {
        let length = body.len();
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\n\
             Connection: close\r\n\r\n{body}"
        )
    };
    let text = |status: &str, body: &str| reply(status, "text/plain; charset=UTF-8", body);
    if let Some(why) = request.refused() {
        return stream.write_all(text("403 Forbidden", why).as_bytes());
    }
    let path = request.line.split(' ').nth(1).unwrap_or_default().to_string();
    let Some(key) = request.header("sec-websocket-key") else {
        let (tx, rx) = channel();
        let _ = main.send(Incoming::Get(path, tx));
        let answer = match rx.recv().ok().flatten() {
            Some(json) => reply("200 OK", "application/json; charset=UTF-8", &json),
            None => text("404 Not Found", "no such document\n"),
        };
        return stream.write_all(answer.as_bytes());
    };

    let (to, bytes) = channel::<Vec<u8>>();
    let mut own = Outgoing::to(to.clone());
    let out = Box::new(own.another());
    let (tx, rx) = channel();
    let _ = main.send(Incoming::Open(id, path, out, tx));
    if rx.recv() != Ok(true) {
        return stream.write_all(text("404 Not Found", "no such endpoint\n").as_bytes());
    }
    let accept = derive_accept_key(key.as_bytes());
    let head = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream.write_all(head.as_bytes())?;
    stream.set_read_timeout(None)?;

    let mut writer = stream.try_clone()?;
    thread::spawn(move || {
        while let Ok(bytes) = bytes.recv() {
            if writer.write_all(&bytes).is_err() {
                break;
            }
        }
        // Both ends are gone, or the client is: wake the reader.
        let _ = writer.shutdown(std::net::Shutdown::Both);
    });
    let pipe = Pipe { from: Some(stream), to };
    let mut socket = WebSocket::from_partially_read(pipe, request.rest, Role::Server, None);
    loop {
        match socket.read() {
            Ok(Message::Text(text)) => {
                if traffic.heard(id, &text, &mut own) {
                    continue;
                }
                if main.send(Incoming::Text(id, text.to_string())).is_err() {
                    break;
                }
            }
            Ok(Message::Close(_)) => {
                let _ = socket.flush(); // the answering close frame
                break;
            }
            Err(_) => break,
            Ok(_) => {}
        }
    }
    let _ = main.send(Incoming::Closed(id));
    Ok(())
}
