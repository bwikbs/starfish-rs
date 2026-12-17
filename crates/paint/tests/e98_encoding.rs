//! E98-M2: documents, sheets and scripts in legacy encodings render as their
//! UTF-8 equivalents. Each page checks its own decoded text with a script
//! (`\u` escapes keep the checks ASCII) and prints `ok` / `bad` plus
//! `document.characterSet`, so a render equals an ASCII reference page
//! regardless of the CJK fonts installed.

#![cfg_attr(not(feature = "js"), allow(dead_code, unused_imports))] // E104-M5: helpers of the gated tests
use std::collections::HashMap;
use std::sync::Arc;
use std::thread;

use starfish_paint::{render_document, render_path, render_url, Pixmap, RouterLoader, Url};

const HANGUL_EUC_KR: &[u8] = b"\xC7\xD1\xB1\xDB"; // 한글
const HANGUL: &str = "\\uD55C\\uAE00";
const TESUTO_SJIS: &[u8] = b"\x83\x65\x83\x58\x83\x67"; // テスト
const TESUTO: &str = "\\u30C6\\u30B9\\u30C8";

/// `head` + a hidden `#k` holding `text` + the scripts `scripts` + a check
/// that writes `ok|bad <characterSet>` when `#k` and every script's `s` equal
/// `want`.
fn page(head: &[u8], text: &[u8], scripts: &str, want: &str) -> Vec<u8> {
    let mut b = head.to_vec();
    b.extend(b"<p id=k style=display:none>");
    b.extend(text);
    b.extend(b"</p><p id=o></p>");
    b.extend(scripts.as_bytes());
    b.extend(
        format!(
            "<script>var w='{want}';o.textContent=(k.textContent==w&&\
             (typeof s=='undefined'||s==w)?'ok ':'bad ')+document.characterSet+' '+\
             document.charset+' '+document.inputEncoding</script>"
        )
        .as_bytes(),
    );
    b
}

/// A script that sets `s` to `text`, or to `bad` if an earlier script set
/// `s` to something else.
fn script(text: &[u8]) -> Vec<u8> {
    let t = [b"'".as_slice(), text, b"'"].concat();
    [
        b"var s=window.s===undefined||s==".as_slice(),
        &t,
        b"?",
        &t,
        b":'bad';",
    ]
    .concat()
}

fn reference(line: &str) -> Pixmap {
    let html = format!("<p id=k style=display:none></p><p>{line}</p>");
    render_document(
        &html,
        &Url::parse("about:blank").unwrap(),
        300.0,
        &RouterLoader::new(),
    )
}

struct Server {
    server: Arc<tiny_http::Server>,
    handle: Option<thread::JoinHandle<()>>,
    base: Url,
}
impl Drop for Server {
    fn drop(&mut self) {
        self.server.unblock();
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

/// Serve `routes` (path → (Content-Type, body)) on a loopback port.
fn serve(routes: Vec<(&'static str, &'static str, Vec<u8>)>) -> Server {
    let routes: HashMap<_, _> = routes.into_iter().map(|(p, t, b)| (p, (t, b))).collect();
    let server = Arc::new(tiny_http::Server::http("127.0.0.1:0").unwrap());
    let port = server.server_addr().to_ip().unwrap().port();
    let srv = server.clone();
    let handle = thread::spawn(move || {
        while let Ok(req) = srv.recv() {
            let (ct, body) = routes
                .get(req.url())
                .cloned()
                .unwrap_or(("text/plain", Vec::new()));
            let header =
                tiny_http::Header::from_bytes(&b"Content-Type"[..], ct.as_bytes()).unwrap();
            let _ = req.respond(tiny_http::Response::from_data(body).with_header(header));
        }
    });
    let base = Url::parse(&format!("http://127.0.0.1:{port}/")).unwrap();
    Server {
        server,
        handle: Some(handle),
        base,
    }
}

fn render(s: &Server, path: &str) -> Pixmap {
    render_url(&s.base.join(path).unwrap(), 300.0).unwrap()
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn euc_kr_meta_file_document_and_its_script() {
    let dir = std::env::temp_dir().join(format!("starfish-e98m2-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.js"), script(HANGUL_EUC_KR)).unwrap();
    let html = page(
        b"<meta charset=\"euc-kr\">",
        HANGUL_EUC_KR,
        "<script src=a.js></script>",
        HANGUL,
    );
    std::fs::write(dir.join("p.html"), html).unwrap();
    // windows-1252 fallback for a local file that is not UTF-8.
    std::fs::write(dir.join("q.html"), page(b"", b"caf\xE9", "", "caf\\u00E9")).unwrap();
    let euc_kr = render_path(&dir.join("p.html"), 300.0).unwrap();
    let latin = render_path(&dir.join("q.html"), 300.0).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(euc_kr.data(), reference("ok EUC-KR EUC-KR EUC-KR").data());
    assert_eq!(
        latin.data(),
        reference("ok windows-1252 windows-1252 windows-1252").data()
    );
}

#[cfg(feature = "js")] // E104-M5
#[test]
fn content_type_charset_and_fallbacks_over_http() {
    let sjis_scripts = "<script src=/s.js></script><script src=/e.js charset=euc-kr></script>";
    let server = serve(vec![
        // Shift_JIS from Content-Type alone; `s.js` inherits it, `e.js`
        // takes `<script charset>`, and both must agree.
        (
            "/sjis",
            "text/html; charset=Shift_JIS",
            page(b"", TESUTO_SJIS, sjis_scripts, TESUTO),
        ),
        ("/s.js", "text/javascript", script(TESUTO_SJIS)),
        (
            "/e.js",
            "text/javascript",
            script(b"\xAB\xC6\xAB\xB9\xAB\xC8"),
        ), // テスト in EUC-KR
        // No charset anywhere over HTTP: windows-1252.
        (
            "/latin",
            "text/html",
            page(b"", b"caf\xE9", "", "caf\\u00E9"),
        ),
        // A BOM beats Content-Type and `<meta>`.
        (
            "/bom",
            "text/html; charset=Shift_JIS",
            page(
                b"\xEF\xBB\xBF<meta charset=euc-kr>",
                "한글".as_bytes(),
                "",
                HANGUL,
            ),
        ),
    ]);
    assert_eq!(
        render(&server, "/sjis").data(),
        reference("ok Shift_JIS Shift_JIS Shift_JIS").data()
    );
    let latin = reference("ok windows-1252 windows-1252 windows-1252");
    assert_eq!(render(&server, "/latin").data(), latin.data());
    assert_eq!(
        render(&server, "/bom").data(),
        reference("ok UTF-8 UTF-8 UTF-8").data()
    );
}

#[test]
fn css_charset_rule_and_document_fallback() {
    let blue = |pm: &Pixmap| {
        pm.pixels()
            .iter()
            .any(|p| p.blue() > 120 && p.red() < 80 && p.green() < 80)
    };
    // An attribute selector: non-ASCII class selectors don't parse yet.
    let sheet =
        |prefix: &[u8], title: &[u8]| [prefix, b"[title=\"", title, b"\"]{color:blue}"].concat();
    let doc = |head: &[u8], title: &[u8]| {
        [
            head,
            b"<link rel=stylesheet href=c.css><p title=\"",
            title,
            b"\">hi</p>",
        ]
        .concat()
    };
    let server = serve(vec![
        // `@charset` in a UTF-8 document's sheet.
        (
            "/a",
            "text/html",
            doc(b"<meta charset=utf-8>", "テスト".as_bytes()),
        ),
        (
            "/c.css",
            "text/css",
            sheet(b"@charset \"shift_jis\";", TESUTO_SJIS),
        ),
        // A sheet without a charset decodes with the EUC-KR document's encoding.
        (
            "/k/a",
            "text/html",
            doc(b"<meta charset=euc-kr>", HANGUL_EUC_KR),
        ),
        ("/k/c.css", "text/css", sheet(b"", HANGUL_EUC_KR)),
    ]);
    assert!(
        blue(&render(&server, "/a")),
        "@charset \"shift_jis\" sheet matched"
    );
    assert!(
        blue(&render(&server, "/k/a")),
        "EUC-KR fallback sheet matched"
    );
}
