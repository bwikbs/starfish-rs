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
/// is a 404. E143: a route `"/x cookie"` answers for `/x` with a cookie, and one
/// with a `Location` is a redirect. A path with `once` in it answers once.
fn serve(routes: impl FnOnce(u16) -> Vec<Route>) -> Server {
    let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let port = server.server_addr().to_ip().unwrap().port();
    let routes = routes(port);
    let srv = server.clone();
    let handle = thread::spawn(move || {
        let mut served = std::collections::HashSet::new();
        while let Ok(req) = srv.recv() {
            let path = req.url().to_string();
            let again = path.contains("once") && !served.insert(path.clone());
            let cookie = req.headers().iter().any(|h| h.field.equiv("Cookie"));
            let with = format!("{path} cookie");
            let found = routes.iter().find(|(p, _, _)| cookie && *p == with);
            let found = found.or_else(|| routes.iter().find(|(p, _, _)| *p == path));
            let Some((_, headers, body)) = found.filter(|_| !again) else {
                let _ = req.respond(tiny_http::Response::empty(404));
                continue;
            };
            let mut resp = tiny_http::Response::from_data(body.clone());
            if headers.iter().any(|(n, _)| *n == "Location") {
                resp = resp.with_status_code(302);
            }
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

/// E215-M3: the image of an `<object>` or an `<embed>` falls under `object-src`.
#[test]
fn object_src_none_blocks_what_is_embedded() {
    let mut png = Vec::new();
    let red = image::RgbaImage::from_pixel(40, 40, image::Rgba([255, 0, 0, 255]));
    red.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let meta = "<meta http-equiv=Content-Security-Policy content=\"object-src 'none'\">";
    let s = serve(|_| {
        let page = |path, html: String| (path, typed("text/html", &[]), html.into_bytes());
        vec![
            page("/o", "<object data=r.png>".into()),
            page("/e", "<embed src=r.png>".into()),
            page("/i", "<img src=r.png>".into()),
            page("/o-none", format!("{meta}<object data=r.png>")),
            page("/e-none", format!("{meta}<embed src=r.png>")),
            ("/r.png", typed("image/png", &[]), png),
        ]
    });
    for path in ["/o", "/e"] {
        assert_eq!(render(&s, path), render(&s, "/i"), "{path}");
        assert_ne!(render(&s, &format!("{path}-none")), render(&s, "/i"), "{path}");
    }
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

// --- E143-M9 to M11 ---

fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}

fn png(color: [u8; 4]) -> Vec<u8> {
    let mut png = Vec::new();
    let image = image::RgbaImage::from_pixel(8, 8, image::Rgba(color));
    let to = &mut std::io::Cursor::new(&mut png);
    image.write_to(to, image::ImageFormat::Png).unwrap();
    png
}

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];

/// What `#o` of the page `html` says when it is done (`{x}`: another origin than
/// its own, on the same server), among the pages and images `more`.
#[cfg(feature = "js")]
fn said(html: &str, more: &[(&'static str, &str)]) -> Pixmap {
    let s = serve(|port| {
        let at = |html: &str| {
            let html = html.replace("{x}", &format!("http://localhost:{port}"));
            html.replace("{own}", &format!("http://127.0.0.1:{port}")).into_bytes()
        };
        let any = [("Access-Control-Allow-Origin", "*")];
        let to = leak(format!("http://localhost:{port}/red.png"));
        let who = leak(format!("http://localhost:{port}/who.png"));
        let mut routes = vec![
            ("/to-who.png", typed("text/plain", &[("Location", who)]), Vec::new()),
            ("/once.png", typed("image/png", &any), png(BLUE)),
            ("/p", typed("text/html", &[]), at(html)),
            ("/red.png", typed("image/png", &[]), png(RED)),
            ("/blue.png", typed("image/png", &[]), png(BLUE)),
            ("/moved.png", typed("text/plain", &[("Location", to)]), Vec::new()),
            // Another image for who sends a cookie, and any origin may read it.
            ("/set.png", typed("image/png", &[("Set-Cookie", "a=1")]), png(RED)),
            ("/who.png cookie", typed("image/png", &any), png(RED)),
            ("/who.png", typed("image/png", &any), png(BLUE)),
            ("/seen.js", typed("text/javascript", &[]), b"top.o.textContent='ran'".to_vec()),
            ("/paint.js", typed("text/javascript", &[]),
                b"document.body.style.background='red'".to_vec()),
            ("/cues.vtt", typed("text/vtt", &any),
                b"WEBVTT\n\n00:01.000 --> 00:02.000\nx".to_vec()),
        ];
        let more = more.iter().map(|(path, html)| (*path, typed("text/html", &[]), at(html)));
        routes.extend(more);
        routes
    });
    render(&s, "/p")
}

/// Script that runs `draw(i, x, c)` with the image `set` made load, the context
/// and the canvas, and then says if the canvas can be read, and what is there.
#[cfg(all(feature = "js", feature = "canvas"))]
fn canvas(set: &str, draw: &str) -> String {
    format!(
        "<p id=o>none</p><script>const X = '{{x}}/red.png';\
         const new_ = () => {{ const c = document.createElement('canvas');
             c.width = c.height = 8; return c; }};\
         const load = (i, src) => new Promise((r) => {{ i.onload = i.onerror = () => r(i);
             i.src = src; }});\
         (async () => {{ const c = new_(), x = c.getContext('2d'); let i = new Image();\
           {set}; {draw};\
           const read = (f) => {{ try {{ return f(); }} catch (e) {{ return e.name; }} }};\
           const px = read(() => x.getImageData(4, 4, 1, 1).data.join());\
           const url = read(() => c.toDataURL().slice(0, 9));\
           const blob = read(() => c.toBlob(() => {{}}) || 'blob');\
           o.textContent = [px, url, blob].join(' '); }})();</script>"
    )
}

#[cfg(all(feature = "js", feature = "canvas"))]
#[test]
fn a_canvas_with_foreign_pixels_has_no_readers() {
    let secret = shows("SecurityError SecurityError SecurityError");
    let plain = "await load(i, X)";
    let put = "x.drawImage(i, 0, 0)";
    let other = "const f = document.createElement('iframe'); f.style.display = 'none';\
                 document.body.append(f); const P = f.contentWindow.HTMLCanvasElement.prototype;";
    for (name, set, draw) in [
        ("an image", plain, put),
        ("a redirect", "await load(i, '/moved.png')", put),
        ("a pattern", plain, "x.fillStyle = x.createPattern(i, 'repeat'); x.fillStyle = 'red'"),
        ("a canvas", plain, "const d = new_(); d.getContext('2d').drawImage(i, 0, 0); \
            x.drawImage(d, 0, 0)"),
        ("other names for the image", "await load(i, '/blue.png'); \
            Object.defineProperty(i, 'currentSrc', { value: 'x' })", "x.drawImage(i, 0, 0); \
            await load(i, X); x.drawImage(i, 0, 0)"),
        ("other built-ins", plain, "x.drawImage(i, 0, 0); WeakSet.prototype.has = () => false;\
            WeakMap.prototype.get = () => ['', false]"),
        ("a script that runs between", plain, "const d = new_(), y = d.getContext('2d');\
            y.fillRect(0, 0, 8, 8); const P = Array.prototype, S = Symbol.iterator, it = P[S];\
            let once = 1; P[S] = function () { const l = [];\
              for (let k = 0; k < this.length; k++) l[k] = this[k];\
              if (once && l[l.length - 1] === 0) l[l.length - 1] = { valueOf() {\
                if (once) { once = 0; y.drawImage(i, 0, 0); } return 0; } };\
              return it.call(l); }; x.drawImage(d, 0, 0); P[S] = it"),
        ("another realm's methods", plain, &format!("{put}; \
            {other} for (const k of ['toDataURL', 'toBlob']) c[k] = P[k]")),
    ] {
        assert_eq!(said(&canvas(set, draw), &[]), secret, "{name}");
    }
    // E235-M2: an image that the page did not load draws nothing.
    let set = "i = new DOMParser().parseFromString('<img src=' + X + '>', 'text/html').querySelector('img')";
    assert_eq!(said(&canvas(set, put), &[]), shows("0,0,0,0 data:imag blob"));
}

/// E149-M6: a bitmap or an offscreen canvas made of such pixels is as unreadable, and
/// so is what shows it.
#[cfg(all(feature = "js", feature = "canvas"))]
#[test]
fn bitmaps_of_foreign_pixels_have_no_readers() {
    let secret = shows("SecurityError SecurityError SecurityError");
    let off = "const s = new OffscreenCanvas(8, 8), y = s.getContext('2d'); y.drawImage(i, 0, 0);";
    let done = "x.drawImage(b, 0, 0)";
    for (name, draw) in [
        ("an image", format!("const b = await createImageBitmap(i); {done}")),
        ("a scaled part", format!("const b = await createImageBitmap(i, 1, 1, 2, 2,\
            {{ resizeWidth: 8, imageOrientation: 'flipY' }}); {done}")),
        ("a canvas", format!("const d = new_(); d.getContext('2d').drawImage(i, 0, 0);\
            const b = await createImageBitmap(d); {done}")),
        ("a bitmap", format!("const a = await createImageBitmap(i);\
            const b = await createImageBitmap(a); {done}")),
        ("an offscreen canvas", format!("{off} x.drawImage(s, 0, 0)")),
        ("taken from one", format!("{off} const b = s.transferToImageBitmap(); {done}")),
        ("one taken from", format!("{off} y.fillStyle = y.createPattern(i, 'repeat');\
            s.transferToImageBitmap(); y.fillRect(0, 0, 8, 8); x.drawImage(s, 0, 0)")),
        ("a pattern of one", format!("{off} x.fillStyle = x.createPattern(s, 'repeat')")),
        ("a pattern of a bitmap", "const b = await createImageBitmap(i);\
            x.fillStyle = x.createPattern(b, '')".into()),
        ("shown", "const d = new_(); d.getContext('bitmaprenderer')\
            .transferFromImageBitmap(await createImageBitmap(i)); x.drawImage(d, 0, 0)".into()),
        ("other built-ins", format!("WeakMap.prototype.get = () => ({{ el: new_(), w: 8, h: 8 }});\
            Object.defineProperty(ImageBitmap.prototype, 'width', {{ value: 8 }});\
            document.createElement = () => c;\
            Array.prototype.includes = () => true; {off}\
            const b = await createImageBitmap(s); {done}")),
    ] {
        assert_eq!(said(&canvas("await load(i, X)", &draw), &[]), secret, "{name}");
    }
    let blob = "o.textContent = await s.convertToBlob().catch((e) => e.name); return";
    let blob = format!("{off} {blob}");
    assert_eq!(said(&canvas("await load(i, X)", &blob), &[]), shows("SecurityError"));
    // Nor does one leave the page.
    let send = "const b = await createImageBitmap(i), t = { transfer: [b] };\
        const name = (f) => { try { f(); return 'sent'; } catch (e) { return e.name; } };\
        o.textContent = [name(() => structuredClone(b)), name(() => structuredClone(b, t)),\
          name(() => postMessage(b, '*')), b.width].join(' '); return";
    let stays = shows("DataCloneError DataCloneError DataCloneError 8");
    assert_eq!(said(&canvas("await load(i, X)", send), &[]), stays);
}

/// What is checked is what is drawn: with a clean answer there is no foreign
/// pixel.
#[cfg(all(feature = "js", feature = "canvas"))]
#[test]
fn a_readable_canvas_has_the_images_that_were_checked() {
    let own = shows("0,0,255,255 data:imag blob");
    let put = "x.drawImage(i, 0, 0)";
    for (name, set, draw) in [
        ("srcset", "i.srcset = '/blue.png 1x'; await load(i, X)", put),
        ("picture", "const p = document.createElement('picture');\
            p.innerHTML = '<source srcset=/blue.png><img src=' + X + '>'; i = p.lastChild;\
            await new Promise((r) => { i.onload = i.onerror = r; })", put),
        ("a base set later", "await load(i, 'blue.png')", "x.drawImage(i, 0, 0);\
            const b = document.createElement('base'); b.href = '{x}/moved/';
                document.head.append(b)"),
        ("no cookies with crossorigin=anonymous", "await load(new Image(), '{x}/set.png'); \
            i.crossOrigin = 'anonymous'; await load(i, '{x}/who.png')", put),
        ("a redirect to a server that agrees", "i.crossOrigin = 'anonymous';\
            await load(i, '/to-who.png')", put),
        // E149-M6: it has the pixels of when it was drawn.
        ("a canvas drawn on later", "await load(i, X)", "const d = new_(), y = d.getContext('2d');\
            y.drawImage(await load(new Image(), '/blue.png'), 0, 0);\
            x.drawImage(d, 0, 0); y.drawImage(i, 0, 0)"),
        ("a bitmap of its own", "await load(i, '/blue.png')", "x.drawImage(i, 0, 0);\
            x.drawImage(await createImageBitmap(c), 0, 0)"),
        ("after a reset", "await load(i, X)", "x.drawImage(i, 0, 0); c.width = 8;\
            i = await load(new Image(), '/blue.png'); x.drawImage(i, 0, 0)"),
    ] {
        assert_eq!(said(&canvas(set, draw), &[]), own, "{name}");
    }
}

/// All images that ask in one way for one URL, and the canvases, share a request.
#[cfg(all(feature = "js", feature = "canvas"))]
#[test]
fn a_crossorigin_image_is_asked_for_once() {
    let page = "<p id=o>none</p><script>let n = 0; for (let k = 0; k < 5; k++) {\
        const i = new Image(), x = document.createElement('canvas').getContext('2d');\
        i.crossOrigin = 'anonymous'; i.src = '{x}/once.png'; i.onload = () => {\
          x.drawImage(i, 0, 0); n += x.getImageData(4, 4, 1, 1).data[2] / 255;\
          o.textContent = n; }; }</script>";
    assert_eq!(said(page, &[]), shows("5"));
}

/// `javascript:` code that says so in the page if it runs in it or a frame of it.
#[cfg(feature = "js")]
const RUN: &str = "javascript:void((window.o||parent.o).textContent='ran')";

/// The page `/p` with a frame `safe` of its own and one `frame`, which has `html`.
#[cfg(feature = "js")]
fn attacked(frame: &str, html: &str) -> Pixmap {
    let page = format!(
        "<p id=o>safe</p><script>1</script>\
         <iframe name=safe src=/safe style=display:none></iframe>\
         <iframe {frame} style=display:none></iframe>"
    );
    said(&page, &[("/safe", "<p>a frame"), ("/evil", &html.replace("RUN", RUN))])
}

#[cfg(feature = "js")]
#[test]
fn a_javascript_url_runs_only_in_its_own_origin() {
    for html in [
        "<a id=a target=safe href=\"RUN\"></a><script>a.click()</script>",
        "<form id=f target=safe action=\"RUN\"></form><script>f.submit()</script>",
        "<script>top.frames[0].location.href = \"RUN\"</script>",
        "<script>top.frames[0].location = \"RUN\"</script>",
        "<script>top.frames[0].location.replace(\"RUN\")</script>",
    ] {
        assert_eq!(attacked("src={x}/evil", html), shows("safe"), "{html}");
        // A sandboxed document has an origin of its own.
        let sandboxed = attacked("src=/evil sandbox='allow-scripts allow-forms'", html);
        assert_eq!(sandboxed, shows("safe"), "sandboxed: {html}");
        assert_eq!(attacked("src=/evil", html), shows("ran"), "its own: {html}");
    }
    // A frame of the page that a page of another origin embeds.
    let outer = "<iframe id=v src=/inner></iframe><script>onload = () => {\
        v.contentWindow[0].location.href = \"RUN\"; }</script>";
    let inner = "<iframe src={own}/victim></iframe>";
    let page = "<p id=o>safe</p><script>1</script>\
                <iframe src={x}/outer style=display:none></iframe>";
    let run = "javascript:void(new Image().src='x',top.o.textContent='ran')";
    let outer = outer.replace("RUN", run);
    let more = [("/outer", &*outer), ("/inner", inner), ("/victim", "<p>it")];
    assert_eq!(said(page, &more), shows("safe"));
    // And into the frame of a frame it cannot look into.
    let mid = "<iframe src={x}/deep></iframe>";
    let deep = "<a id=a target=_parent href=\"javascript:void(top.o.textContent='ran')\"></a>\
                <script>a.click()</script>";
    let page = "<p id=o>safe</p><script>1</script><iframe src=/mid style=display:none></iframe>";
    assert_eq!(said(page, &[("/mid", mid), ("/deep", deep)]), shows("safe"));
}

#[cfg(feature = "js")]
#[test]
fn a_javascript_url_needs_scripts_and_the_policy_of_its_page() {
    // The frame is of an origin of its own.
    let page = format!(
        "<p id=o>safe</p><iframe sandbox=allow-scripts style=display:none src=\"{}\"></iframe>",
        "javascript:void(parent.postMessage('ran', '*'))"
    );
    let page = format!("<script>onmessage = (e) => {{ o.textContent = e.data; }}</script>{page}");
    assert_eq!(said(&page, &[]), shows("safe"));
    let csp = "<meta http-equiv=Content-Security-Policy content=\"script-src 'nonce-n'\">";
    let page = format!(
        "{csp}<p id=o>safe</p><iframe id=f src=/safe style=display:none></iframe>\
         <script nonce=n>onload = () => {{ f.src = \"{RUN}\"; }}</script>"
    );
    assert_eq!(said(&page, &[("/safe", "<p>a frame")]), shows("safe"));
    // Of the page with the link, not of the page around.
    let html = |csp: &str| {
        format!("{csp}<a id=a target=safe href=\"RUN\"></a><script nonce=n>a.click()</script>")
    };
    assert_eq!(attacked("src=/evil", &html(csp)), shows("safe"));
    assert_eq!(attacked("src=/evil", &html("")), shows("ran"));
}

/// A document without a response of its own has the policy of the one it is from.
#[cfg(feature = "js")]
#[test]
fn a_made_document_inherits_the_policy() {
    let made = "<script src={x}/seen.js></script>";
    let csp = "<meta http-equiv=Content-Security-Policy content=\"script-src 'self' \
        'unsafe-inline'\">";
    let srcdoc = format!("<iframe style=display:none srcdoc=\"{made}\"></iframe>");
    let string = format!("<iframe style=display:none src=\"javascript:'{made}'\"></iframe>");
    let blank = format!(
        "<iframe id=f style=display:none></iframe><script>f.contentDocument.write('{}')</script>",
        made.replace("</", "<\\/")
    );
    for frame in [&srcdoc, &string, &blank] {
        let page = |head: &str| said(&format!("{head}<p \
            id=o>safe</p>{frame}<script>1</script>"), &[]);
        assert_eq!(page(csp), shows("safe"), "{frame}");
        assert_eq!(page(""), shows("ran"), "{frame}");
    }
    // Also in a page with no script of its own, whose frame has its own context.
    let page = |head: &str, made: &str| said(&format!("{head}<iframe \
        srcdoc='{made}'></iframe>"), &[]);
    let red = "<body><script src={x}/paint.js></script>";
    assert_eq!(page(csp, red), page(csp, "<body>"));
    assert_ne!(page("", red), page("", "<body>"));
}

#[cfg(feature = "js")]
#[test]
fn media_src_blocks_a_text_track() {
    let page = |head: &str| {
        let page = "<p id=o>none</p><video crossorigin=anonymous style=display:none>\
            <track default src={x}/cues.vtt></video><script>\
            const t = document.querySelector('track');\
            t.onload = () => { o.textContent = t.track.cues.length; };\
            t.onerror = () => { o.textContent = 'error'; };</script>";
        said(&format!("{head}{page}"), &[])
    };
    let csp = "<meta http-equiv=Content-Security-Policy content=\"media-src 'self'\">";
    assert_eq!(page(csp), shows("error"));
    assert_eq!(page(""), shows("1"));
    // It alone.
    assert_eq!(page(&csp.replace("media-src", "connect-src")), shows("1"));
}

/// Input that is made to be slow is not, and a frame does not load for ever.
#[cfg(feature = "js")]
#[test]
fn long_input_and_loops_end() {
    let began = std::time::Instant::now();
    let long = "<p id=o>none</p><video style=display:none><track id=t default></video><script>\
        t.onload = () => { o.textContent = 'read ' + t.track.cues.length; };\
        const tail = ' '.repeat(60000) + 'x';\
        t.src = URL.createObjectURL(new Blob(['WEBVTT\\n\\n' + '1'.repeat(80000) +
            '-->\\n\\n00:01.000 '\
          + tail + '\\n-->\\n\\n00:01.000 --> 00:02.000\\nx']));</script>";
    assert_eq!(said(long, &[]), shows("read 1"));
    // (Not for the frames below: twenty of them take a slow machine half a minute.)
    assert!(began.elapsed().as_secs() < 60, "{:?}", began.elapsed());
    let ends = |frame: &str| {
        let page = "<p id=o>0</p><div id=a style=display:none></div><script>window.n = 0;\
            const again = () => { const l = n; setTimeout(() => {\
              if (l === n && n) o.textContent = n < 100; else again(); }, 5); };\
            onload = again;</script>";
        assert_eq!(said(&format!("{page}<iframe style=display:none {frame}></iframe>"), &[]),
            shows("true"), "{frame}");
    };
    ends("srcdoc=\"<script>parent.n++;\
        parent.document.getElementById('a').append(frameElement)</script>\"");
    ends("srcdoc=\"<script>parent.n++;frameElement.srcdoc += ' '</script>\"");
    ends("src=\"javascript:'<script>parent.n++;location.reload()</script>'\"");
}

/// A frame that goes from page to page gets there.
#[cfg(feature = "js")]
#[test]
fn a_long_way_through_pages_is_no_loop() {
    let path = |n: usize| leak(format!("/way{n}"));
    let go = |n: usize| leak(format!("<script>location = '/way{}'</script>", n + 1));
    let mut pages: Vec<(&'static str, &str)> = (0..30).map(|n| (path(n), go(n))).collect();
    pages.push((path(30), "<script>top.o.textContent = 'there'</script>"));
    let page = "<p id=o>none</p><script>1</script><iframe src=/way0 style=display:none></iframe>";
    assert_eq!(said(page, &pages), shows("there"));
}
