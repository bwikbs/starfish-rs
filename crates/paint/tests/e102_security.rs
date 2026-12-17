//! E102-M5: CSP, `nosniff` and cookie attributes, end to end over a local
//! HTTP server. Script pages write what they saw into `#o`, so each render is
//! compared with a page that just shows the expected text.

#![cfg_attr(not(feature = "js"), allow(dead_code, unused_imports))] // E104-M5: helpers of the gated tests
use std::sync::Arc;
use std::thread;

use starfish_paint::{render_document, render_url, Pixmap, RouterLoader, Url};

/// (path, response headers, body).
type Route = (&'static str, Vec<(&'static str, &'static str)>, Vec<u8>);

struct Server {
    server: Arc<tiny_http::Server>,
    handle: Option<thread::JoinHandle<()>>,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Serve the routes `routes(port)` makes on a loopback port; any other path
/// is a 404.
fn serve(routes: impl FnOnce(u16) -> Vec<Route>) -> Server {
    let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let port = server.server_addr().to_ip().unwrap().port();
    let routes = routes(port);
    let srv = server.clone();
    let handle = thread::spawn(move || {
        while let Ok(req) = srv.recv() {
            let path = req.url().to_string();
            let Some((_, headers, body)) = routes.iter().find(|(p, _, _)| *p == path) else {
                let _ = req.respond(tiny_http::Response::empty(404));
                continue;
            };
            let mut resp = tiny_http::Response::from_data(body.clone());
            for (n, v) in headers {
                resp.add_header(tiny_http::Header::from_bytes(n.as_bytes(), v.as_bytes()).unwrap());
            }
            let _ = req.respond(resp);
        }
    });
    Server {
        server,
        handle: Some(handle),
        port,
    }
}

/// Headers: `Content-Type: ct` plus `extra`.
fn typed(
    ct: &'static str,
    extra: &[(&'static str, &'static str)],
) -> Vec<(&'static str, &'static str)> {
    let mut h = vec![("Content-Type", ct)];
    h.extend_from_slice(extra);
    h
}

fn render(s: &Server, path: &str) -> Pixmap {
    let url = Url::parse(&format!("http://127.0.0.1:{}{path}", s.port)).unwrap();
    render_url(&url, 300.0).unwrap()
}

/// A page showing just `text` in `#o`.
fn shows(text: &str) -> Pixmap {
    let page = format!("<p id=o>{text}</p>");
    render_document(
        &page,
        &Url::parse("about:blank").unwrap(),
        300.0,
        &RouterLoader::new(),
    )
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn inline_script_blocked_by_self_and_allowed_by_its_nonce() {
    let meta = "<meta http-equiv=Content-Security-Policy content=\"script-src 'self' 'nonce-n1'\">";
    let page = |nonce: &str| {
        let p = format!("{meta}<p id=o>blocked</p><script{nonce}>o.textContent='ran'</script>");
        p.into_bytes()
    };
    let s = serve(|_| {
        vec![
            ("/none", typed("text/html", &[]), page("")),
            ("/nonce", typed("text/html", &[]), page(" nonce=n1")),
            ("/wrong", typed("text/html", &[]), page(" nonce=n2")),
        ]
    });
    assert_eq!(render(&s, "/none"), shows("blocked"));
    assert_eq!(render(&s, "/nonce"), shows("ran"));
    assert_eq!(render(&s, "/wrong"), shows("blocked"));
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn header_policy_blocks_an_external_script_from_another_origin() {
    // `localhost` is another origin than `127.0.0.1` (the same server).
    let csp = [(
        "Content-Security-Policy",
        "script-src 'self' 'unsafe-inline'",
    )];
    let s = serve(|port| {
        let page = format!(
            "<p id=o>none</p><script>var seen=[]</script>\
             <script src=/a.js></script><script src=http://localhost:{port}/b.js></script>\
             <script>o.textContent=seen.join('+')</script>"
        );
        vec![
            ("/p", typed("text/html", &csp), page.into_bytes()),
            (
                "/a.js",
                typed("text/javascript", &[]),
                b"seen.push('a')".to_vec(),
            ),
            (
                "/b.js",
                typed("text/javascript", &[]),
                b"seen.push('b')".to_vec(),
            ),
        ]
    });
    assert_eq!(render(&s, "/p"), shows("a"));
}

#[test]
fn img_src_none_blocks_an_image() {
    let mut png = Vec::new();
    let red = image::RgbaImage::from_pixel(40, 40, image::Rgba([255, 0, 0, 255]));
    red.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let meta = "<meta http-equiv=Content-Security-Policy content=\"img-src 'none'\">";
    let s = serve(|_| {
        vec![
            (
                "/blocked",
                typed("text/html", &[]),
                format!("{meta}<img src=r.png>").into_bytes(),
            ),
            (
                "/shown",
                typed("text/html", &[]),
                b"<img src=r.png>".to_vec(),
            ),
            (
                "/broken",
                typed("text/html", &[]),
                b"<img src=missing.png>".to_vec(),
            ),
            ("/r.png", typed("image/png", &[]), png),
        ]
    });
    let blocked = render(&s, "/blocked");
    assert_eq!(blocked, render(&s, "/broken"));
    assert_ne!(blocked, render(&s, "/shown"));
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn nosniff_blocks_a_text_plain_script() {
    let nosniff = [("X-Content-Type-Options", "nosniff")];
    let s = serve(|_| {
        let page = "<p id=o>none</p><script>var seen=[]</script>\
                    <script src=/plain.js></script><script src=/real.js></script>\
                    <script src=/sniffed.js></script><script>o.textContent=seen.join('+')</script>";
        vec![
            ("/p", typed("text/html", &[]), page.as_bytes().to_vec()),
            (
                "/plain.js",
                typed("text/plain", &nosniff),
                b"seen.push('plain')".to_vec(),
            ),
            (
                "/real.js",
                typed("text/javascript", &nosniff),
                b"seen.push('real')".to_vec(),
            ),
            // Without nosniff, a text/plain script still runs.
            (
                "/sniffed.js",
                typed("text/plain", &[]),
                b"seen.push('sniffed')".to_vec(),
            ),
        ]
    });
    assert_eq!(render(&s, "/p"), shows("real+sniffed"));
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn eval_and_connect_src_are_enforced_with_violation_events() {
    let csp = [(
        "Content-Security-Policy",
        "script-src 'self' 'unsafe-inline'; connect-src 'none'",
    )];
    let s = serve(|_| {
        let page = "<p id=o>none</p><script>var seen=[];\
             addEventListener('securitypolicyviolation',function(e){seen.push(e.violatedDirective)});\
             try{eval('1')}catch(e){seen.push(e.name)}\
             try{setTimeout('seen.push(1)')}catch(e){seen.push('x')}\
             fetch('/d').then(function(){seen.push('fetched')},function(e){seen.push(e.name)})\
             .then(function(){setTimeout(function(){o.textContent=seen.join(' ')},10)})</script>";
        vec![
            ("/p", typed("text/html", &csp), page.as_bytes().to_vec()),
            ("/d", typed("text/plain", &[]), b"data".to_vec()),
        ]
    });
    // The violation events are queued tasks: they come after the throws.
    let want = "EvalError TypeError script-src script-src connect-src";
    assert_eq!(render(&s, "/p"), shows(want));
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn http_only_cookie_is_hidden_from_document_cookie() {
    let cookies = [
        ("Set-Cookie", "secret=1; HttpOnly"),
        ("Set-Cookie", "shown=2"),
        ("Set-Cookie", "sec=3; Secure"), // a loopback host counts as secure
    ];
    let s = serve(|_| {
        let page = "<p id=o>none</p><script>document.cookie='secret=overwritten';\
                    o.textContent=document.cookie</script>";
        vec![("/p", typed("text/html", &cookies), page.as_bytes().to_vec())]
    });
    assert_eq!(render(&s, "/p"), shows("shown=2; sec=3"));
}

#[test]
fn style_src_blocks_inline_styles_but_not_nonced_ones() {
    let meta = "<meta http-equiv=Content-Security-Policy content=\"style-src 'nonce-n1'\">";
    let page = |m: &str, nonce: &str| {
        format!(
            "{m}<style{nonce}>#a{{background:red;height:20px}}</style>\
             <div id=a></div><div style=background:blue;height:20px></div>"
        )
        .into_bytes()
    };
    let s = serve(|_| {
        vec![
            ("/blocked", typed("text/html", &[]), page(meta, "")),
            ("/nonce", typed("text/html", &[]), page(meta, " nonce=n1")),
            (
                "/plain",
                typed("text/html", &[]),
                b"<div id=a></div><div></div>".to_vec(),
            ),
            ("/open", typed("text/html", &[]), page("", " nonce=n1")),
        ]
    });
    assert_eq!(render(&s, "/blocked"), render(&s, "/plain"));
    let nonce = render(&s, "/nonce");
    assert_ne!(nonce, render(&s, "/plain"));
    assert_ne!(nonce, render(&s, "/open")); // the style attribute stays blocked
}
