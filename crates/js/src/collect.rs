//! Walk the DOM in document order → `Vec<ScriptSource>` (fully-resolved source
//! text ready to eval). Inline `<script>` text vs external `<script src>` fetched
//! through the existing `ResourceLoader`. `type` gating + non-fatal failures
//! (§3 of the design note).

use starfish_dom::{Document, NodeId, NodeKind};
use starfish_net::csp::Csp;
use starfish_net::fetch::{Client, Load};
use starfish_net::{ResourceLoader, Url};

/// One runnable classic script's source text.
pub(crate) struct ScriptSource {
    /// `None`: the external script did not load (E143-M5: `error` fires at it).
    pub code: Option<String>,
    /// E95-M6: the element (`document.currentScript`).
    pub id: NodeId,
    /// E145-M4: where it came from, and whether the page may read it.
    pub from: Option<(Url, bool)>,
    /// E143-M5: it has a `src`: an event tells how its load ended.
    pub external: bool,
}

/// E143-M5: what script element `id` loads: its `src`, an SVG one's `href`.
pub(crate) fn script_src(doc: &Document, id: NodeId) -> Option<&str> {
    let attr = |n| doc.get_attribute(id, n);
    if doc.namespace(id) == "http://www.w3.org/2000/svg" {
        return attr("href").or_else(|| attr("xlink:href"));
    }
    attr("src")
}

/// Outcome of collecting a single external `<script src>`: either resolved
/// source bytes, or a recorded load-failure message (non-fatal).
enum External {
    Loaded(String, (Url, bool)),
    Failed(String),
}

/// Document-order DFS collecting every runnable `<script>`, in the order they
/// run (E143-M5): the ones the parser waits for, then the `async` ones, then the
/// `defer` ones. External-load
/// failures are returned alongside as messages so `run_scripts` can record them
/// as `ScriptError`s; nothing here ever panics or aborts the walk.
/// `client`: who the document is for the network (E145-M3).
pub(crate) fn collect_scripts(
    doc: &Document,
    base: &Url,
    client: &Client,
    loader: &dyn ResourceLoader,
) -> (Vec<ScriptSource>, Vec<String>) {
    let base = &document_base(doc, base); // E91-M5
    // shortcut: `async` scripts run in document order, after the parser: the
    // loader is synchronous, so no script can overtake another.
    let [mut out, mut later, mut deferred] = [(); 3].map(|()| Vec::new());
    // E102-M5: a script CSP blocks is skipped with a message.
    // shortcut: parser-inserted scripts fire no `securitypolicyviolation`
    // (the script context does not exist yet); queue them if a page needs it.
    let csp = Csp::of(doc.csp());
    let mut load_errors = Vec::new();
    let mut stack = vec![doc.root()];
    // DFS; children pushed reversed so we pop them in document order.
    while let Some(id) = stack.pop() {
        if doc.tag_name(id) == Some("script") && is_runnable_type(doc.get_attribute(id, "type")) {
            match script_src(doc, id) {
                // External: a <script src> ignores its inline text (HTML spec).
                Some(src) => {
                    // E98-M2: `<script charset>`, else the document's encoding.
                    let fallback = doc.get_attribute(id, "charset").unwrap_or(doc.encoding());
                    let ask = Load {
                        nonce: doc.get_attribute(id, "nonce"),
                        crossorigin: doc.get_attribute(id, "crossorigin"),
                        integrity: doc.get_attribute(id, "integrity"),
                        ..Load::plain(client, &csp, "script-src", base)
                    };
                    let src = src.trim();
                    let (code, from) = match fetch_external(src, base, loader, fallback, ask) {
                        External::Loaded(code, from) => (Some(code), Some(from)),
                        External::Failed(msg) => {
                            load_errors.push(msg);
                            (None, None)
                        }
                    };
                    let has = |a| doc.get_attribute(id, a).is_some();
                    let list = match (has("async"), has("defer")) {
                        (true, _) => &mut later,
                        (_, true) => &mut deferred,
                        _ => &mut out,
                    };
                    list.push(ScriptSource { code, id, from, external: true });
                }
                // Inline: concatenate child Text nodes.
                None => {
                    let code = inline_text(doc, id);
                    let nonce = doc.get_attribute(id, "nonce");
                    if code.trim().is_empty() {
                        // nothing to run
                    } else if csp.allows_inline("script-src", nonce, Some(&code)) {
                        let code = Some(code);
                        out.push(ScriptSource { code, id, from: None, external: false });
                    } else {
                        load_errors.push("Content-Security-Policy refused an inline script".into());
                    }
                }
            }
        }
        for c in doc.children(id).into_iter().rev() {
            stack.push(c);
        }
    }
    out.append(&mut later);
    out.append(&mut deferred);
    (out, load_errors)
}

/// E91-M5: the document base URL (HTML §2.4.1) — the first `<base href>` in
/// tree order resolved against the document URL `url`, else `url` (as
/// `starfish_paint`'s `document_base`). Script-side resolution uses it;
/// `location` / `document.URL` keep `url`. E93-M6: `DomState::document_base`
/// re-derives it when the DOM changes.
pub(crate) fn document_base(doc: &Document, url: &Url) -> Url {
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        if doc.tag_name(id) == Some("base") {
            if let Some(h) = doc.get_attribute(id, "href") {
                return url.join(h).unwrap_or_else(|_| url.clone());
            }
        }
        stack.extend(doc.children(id).into_iter().rev());
    }
    url.clone()
}

/// Run a script iff its `type` is absent or a classic-script MIME type. A
/// `type="module"` or any other value (e.g. `application/json`) is skipped — not
/// an error, just not executed.
pub(crate) fn is_runnable_type(t: Option<&str>) -> bool {
    match t {
        None => true,
        Some(t) => {
            let t = t.trim().to_ascii_lowercase();
            matches!(
                t.as_str(),
                "" | "text/javascript"
                    | "application/javascript"
                    | "application/ecmascript"
                    | "text/ecmascript"
            )
        }
    }
}

/// Concatenate a `<script>`'s child `Text` payloads (its raw content).
pub(crate) fn inline_text(doc: &Document, id: NodeId) -> String {
    let mut s = String::new();
    for c in doc.children(id) {
        if let NodeKind::Text(t) = doc.kind(c) {
            s.push_str(t);
        }
    }
    s
}

/// Resolve `src` against `base`, fetch via `loader`, decode (E98-M2: BOM /
/// Content-Type charset / `fallback`). Any resolution or fetch failure →
/// `External::Failed("failed to load …")`, as a URL CSP does not allow or a
/// `nosniff` response that is not JavaScript (E102-M5). `ask`: what its element
/// says (E145-M3), but for the URL.
fn fetch_external(
    src: &str,
    base: &Url,
    loader: &dyn ResourceLoader,
    fallback: &str,
    ask: Load,
) -> External {
    let url = match base.join(src) {
        Ok(u) if !src.is_empty() => u,
        _ => return External::Failed(format!("failed to load script src {src:?}: bad URL")),
    };
    let ask = Load { url: &url, ..ask };
    match starfish_net::fetch::load(loader, &ask) {
        Err(_) if ask.was_blocked() => {
            External::Failed(format!("Content-Security-Policy refused script {url}"))
        }
        Ok((res, _)) if res.blocked_by_nosniff(true) => External::Failed(format!(
            "failed to load script {url}: nosniff and not JavaScript"
        )),
        Ok((res, readable)) => {
            let ct = res.content_type.as_deref();
            let code = starfish_net::decode_subresource(&res.bytes, ct, fallback);
            External::Loaded(code, (url, readable))
        }
        Err(e) => External::Failed(format!("failed to load script {url}: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runnable_type_gating() {
        assert!(is_runnable_type(None));
        assert!(is_runnable_type(Some("")));
        assert!(is_runnable_type(Some("text/javascript")));
        assert!(is_runnable_type(Some(" Application/JavaScript ")));
        assert!(is_runnable_type(Some("application/ecmascript")));
        assert!(!is_runnable_type(Some("module")));
        assert!(!is_runnable_type(Some("application/json")));
        assert!(!is_runnable_type(Some("text/coffeescript")));
    }
}
