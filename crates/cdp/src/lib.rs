//! E105-M3: a Chrome DevTools Protocol server, the part of it that clients
//! such as Puppeteer need to drive a page: Target, Page, Runtime, DOM, Input,
//! Emulation and some of Network.
//!
//! A method that is not there answers with the error Chrome gives for an
//! unknown one (-32601), and one that cannot do what it is asked says so: a
//! client never believes that something happened that did not.
//! `docs/design/E105-M3.md` lists the methods.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use starfish::Settings;

mod browser;
mod cookies;
mod dom;
mod page;
mod runtime;
mod socket;
mod traffic;

/// A server that is bound but does not answer yet.
pub struct Server {
    listener: TcpListener,
    address: SocketAddr,
    /// The last part of the browser endpoint's path, different every time.
    id: String,
}

impl Server {
    /// Listen on a port of the loopback interface (0: any free one). Whoever
    /// can connect controls the engine, so no other interface is offered.
    pub fn bind(port: u16) -> io::Result<Server> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
        let address = listener.local_addr()?;
        Ok(Server { listener, address, id: browser::random_id() })
    }

    /// The WebSocket URL clients connect to.
    pub fn endpoint(&self) -> String {
        format!("ws://{}/devtools/browser/{}", self.address, self.id)
    }

    /// Serve until a client sends `Browser.close`, with one tab open at `url`.
    /// Tabs are made from `settings`.
    // shortcut: every tab lives on this thread, so while one loads a document
    // the others (and their clients) wait; give each its own when that hurts.
    pub fn run(self, settings: Settings, url: &str) {
        let (tx, incoming) = channel();
        let Server { listener, address, id } = self;
        let traffic = std::sync::Arc::new(traffic::Traffic::default()); // E184
        let heard = traffic.clone();
        thread::spawn(move || socket::accept(listener, tx, heard));
        let mut browser = browser::Browser::new(settings, address, id, traffic);
        browser.open_tab(url, None);
        const FRAME: Duration = Duration::from_millis(16);
        let mut last = Instant::now();
        while !browser.closed {
            // Without a client nothing watches the pages: they stand still.
            let next = if browser.idle() {
                incoming.recv().map_err(|_| RecvTimeoutError::Disconnected)
            } else {
                incoming.recv_timeout(FRAME.saturating_sub(last.elapsed()))
            };
            match next {
                Ok(message) => browser.receive(message),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let passed = last.elapsed();
            if passed >= FRAME {
                last = Instant::now();
                // A pause (no client, a long load) does not make up for itself.
                browser.advance(passed.min(Duration::from_millis(100)));
            }
        }
        // Let the writer threads send the last answers.
        thread::sleep(Duration::from_millis(50));
    }
}
