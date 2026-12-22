//! Walk the DOM in document order → `Vec<ScriptSource>` (fully-resolved source
//! text ready to eval). Inline `<script>` text vs external `<script src>` fetched
//! through the existing `ResourceLoader`. `type` gating + non-fatal failures
//! (§3 of the design note).

use starfish_dom::{Document, NodeId, NodeKind};
use starfish_net::csp::Csp;
use starfish_net::{ResourceLoader, Url};

/// E147-M3: what the parser meets, or runs at its end.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    /// A classic script to run.
    Classic,
    ImportMap,
    /// The graph of the module script is loaded; it runs later (`Module`).
    Load,
    /// `<link rel=modulepreload>`.
    Preload,
    Module,
    /// The parser is at the end.
    End,
}

/// One runnable classic script's source text (E147-M3: or another step).
pub(crate) struct ScriptSource {
    pub what: What,
    /// `None`: the external script did not load (E143-M5: `error` fires at it).
    pub code: Option<String>,
    /// E147-M3: where an external script came from, after redirects.
    pub base: Option<Url>,
    /// E95-M6: the element (`document.currentScript`).
    pub id: NodeId,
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
    Loaded(String, Url),
    Failed(String),
}

/// Document-order DFS collecting every runnable `<script>`, in the order they
/// run (E143-M5): the ones the parser waits for, then the `async` ones, then the
/// `defer` ones. External-load
/// failures are returned alongside as messages so `run_scripts` can record them
/// as `ScriptError`s; nothing here ever panics or aborts the walk.
pub(crate) fn collect_scripts(
    doc: &Document,
    base: &Url,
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
        let step = |what| ScriptSource { what, code: None, base: None, id, external: false };
        let has = |a| doc.get_attribute(id, a).is_some();
        // E147-M3: a module runs after the parser unless it is `async`; what it imports
        // is resolved, by the import maps so far, when the parser meets it.
        match kind(doc, id) {
            Kind::Module => {
                out.push(step(What::Load));
                let list = if has("async") { &mut later } else { &mut deferred };
                list.push(step(What::Module));
            }
            Kind::ImportMap => out.push(step(What::ImportMap)),
            _ if preloads_module(doc, id) => out.push(step(What::Preload)),
            _ => {}
        }
        if kind(doc, id) == Kind::Classic {
            match script_src(doc, id) {
                // External: a <script src> ignores its inline text (HTML spec).
                Some(src) => {
                    // E98-M2: `<script charset>`, else the document's encoding.
                    let fallback = doc.get_attribute(id, "charset").unwrap_or(doc.encoding());
                    let nonce = doc.get_attribute(id, "nonce");
                    let allowed = |u: &Url| csp.allows_url("script-src", u, nonce);
                    let src = src.trim();
                    let (code, base) = match fetch_external(src, base, loader, fallback, allowed) {
                        External::Loaded(code, base) => (Some(code), Some(base)),
                        External::Failed(msg) => {
                            load_errors.push(msg);
                            (None, None)
                        }
                    };
                    let list = match (has("async"), has("defer")) {
                        (true, _) => &mut later,
                        (_, true) => &mut deferred,
                        _ => &mut out,
                    };
                    let what = What::Classic;
                    list.push(ScriptSource { what, code, base, id, external: true });
                }
                // Inline: concatenate child Text nodes.
                None => {
                    let code = inline_text(doc, id);
                    let nonce = doc.get_attribute(id, "nonce");
                    if code.trim().is_empty() {
                        // nothing to run
                    } else if csp.allows_inline("script-src", nonce, Some(&code)) {
                        let base = Some(base.clone());
                        out.push(ScriptSource { code: Some(code), base, ..step(What::Classic) });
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
    if let Some(id) = deferred.first().map(|s| s.id) {
        out.push(ScriptSource { what: What::End, code: None, base: None, id, external: false });
    }
    out.append(&mut deferred);
    // Without a script nothing needs what a `<link>` preloads.
    if out.iter().all(|s| s.what == What::Preload) {
        out.clear();
    }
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

/// E147-M3: what a `<script>` is (HTML §4.12.1.1 "prepare the script element").
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    Classic,
    Module,
    ImportMap,
    /// No script, one of data, or a classic one for browsers without modules.
    Other,
}

pub(crate) fn kind(doc: &Document, id: NodeId) -> Kind {
    if doc.tag_name(id) != Some("script") {
        return Kind::Other;
    }
    let ty = doc.get_attribute(id, "type");
    let is = |name| ty.is_some_and(|t| t.eq_ignore_ascii_case(name));
    match () {
        _ if is("module") => Kind::Module,
        _ if is("importmap") => Kind::ImportMap,
        _ if is_runnable_type(ty) && doc.get_attribute(id, "nomodule").is_none() => Kind::Classic,
        _ => Kind::Other,
    }
}

/// E147-M5: is it a `<link rel=modulepreload>`?
pub(crate) fn preloads_module(doc: &Document, id: NodeId) -> bool {
    let rel = doc.get_attribute(id, "rel").filter(|_| doc.tag_name(id) == Some("link"));
    rel.is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("modulepreload")))
}

/// Run a script iff its `type` is absent or a classic-script MIME type. Any other
/// value (e.g. `application/json`) is skipped — not
/// an error, just not executed.
fn is_runnable_type(t: Option<&str>) -> bool {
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
/// `External::Failed("failed to load …")`, as a URL CSP does not allow
/// (`allowed`) or a `nosniff` response that is not JavaScript (E102-M5).
fn fetch_external(
    src: &str,
    base: &Url,
    loader: &dyn ResourceLoader,
    fallback: &str,
    allowed: impl Fn(&Url) -> bool,
) -> External {
    let url = match base.join(src) {
        Ok(u) if !src.is_empty() => u,
        _ => return External::Failed(format!("failed to load script src {src:?}: bad URL")),
    };
    if !allowed(&url) {
        return External::Failed(format!("Content-Security-Policy refused script {url}"));
    }
    match loader.fetch(&url) {
        Ok(res) if res.blocked_by_nosniff(true) => External::Failed(format!(
            "failed to load script {url}: nosniff and not JavaScript"
        )),
        Ok(res) => {
            let ct = res.content_type.as_deref();
            let code = starfish_net::decode_subresource(&res.bytes, ct, fallback);
            External::Loaded(code, res.final_url.unwrap_or(url))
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
