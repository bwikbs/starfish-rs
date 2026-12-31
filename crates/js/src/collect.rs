//! Walk the DOM in document order → `Vec<ScriptSource>` (fully-resolved source
//! text ready to eval). Inline `<script>` text vs external `<script src>` fetched
//! through the existing `ResourceLoader`. `type` gating + non-fatal failures
//! (§3 of the design note).

use starfish_dom::{Document, NodeId, NodeKind};
use starfish_net::csp::Csp;
use starfish_net::fetch::{Client, Load};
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
    /// E162-M2: an external `async` script, on its way still.
    Async,
    /// E210-M1: the parser is at the end; what follows are `async` scripts.
    Parsed,
    /// It is, and what follows are `defer` scripts and modules.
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
    Loaded(String, (Url, bool), Url),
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
    // shortcut: `async` scripts run after the parser (E162-M2: when they are there).
    let [mut out, mut later, mut deferred] = [(); 3].map(|()| Vec::new());
    // E102-M5: a script CSP blocks is skipped with a message.
    // shortcut: parser-inserted scripts fire no `securitypolicyviolation`
    // (the script context does not exist yet); queue them if a page needs it.
    let csp = Csp::of(doc.csp());
    let mut load_errors = Vec::new();
    // E162-M2: they load at once.
    let mut going = std::collections::HashSet::new();
    let mut stack = vec![doc.root()];
    while let Some(id) = stack.pop() {
        stack.extend(doc.children(id).into_iter().rev());
        let src = script_src(doc, id).filter(|_| kind(doc, id) == Kind::Classic);
        let url = src.filter(|s| !s.trim().is_empty()).and_then(|s| base.join(s.trim()).ok());
        let Some(url) = url else { continue };
        let ask = Load {
            nonce: doc.get_attribute(id, "nonce"),
            crossorigin: doc.get_attribute(id, "crossorigin"),
            ..Load::plain(client, &csp, "script-src", &url)
        };
        if starfish_net::fetch::start(loader, &ask).is_some() {
            going.insert(id);
        }
    }
    let mut stack = vec![doc.root()];
    // DFS; children pushed reversed so we pop them in document order.
    while let Some(id) = stack.pop() {
        let step = |what| ScriptSource {
            what,
            code: None,
            base: None,
            from: None,
            id,
            external: false,
        };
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
                Some(_) if has("async") && going.contains(&id) => later.push(step(What::Async)),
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
                    let (code, from, base) = match fetch_external(src, base, loader, fallback, ask) {
                        External::Loaded(code, from, base) => (Some(code), Some(from), Some(base)),
                        External::Failed(msg) => {
                            load_errors.push(msg);
                            (None, None, None)
                        }
                    };
                    let list = match (has("async"), has("defer")) {
                        (true, _) => &mut later,
                        (_, true) => &mut deferred,
                        _ => &mut out,
                    };
                    let what = What::Classic;
                    list.push(ScriptSource { what, code, base, id, from, external: true });
                }
                // Inline: concatenate child Text nodes.
                None => {
                    let code = inline_text(doc, id);
                    let nonce = doc.get_attribute(id, "nonce");
                    if code.trim().is_empty() {
                        // nothing to run
                    } else if csp.allows_inline("script-src", nonce, Some(&code), true) {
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
    if let Some(id) = later.first().map(|s| s.id) {
        let (what, code, base, from) = (What::Parsed, None, None, None);
        out.push(ScriptSource { what, code, base, from, id, external: false });
    }
    out.append(&mut later);
    if let Some(id) = deferred.first().map(|s| s.id) {
        let (what, code, base, from) = (What::End, None, None, None);
        out.push(ScriptSource { what, code, base, from, id, external: false });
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

/// E147-M3: the base URL of the external script `res`, asked for at `url`, for its
/// `import()`s: none that helps when the page may not read it ("muted errors").
pub(crate) fn base_of(res: &starfish_net::Resource, url: &Url, readable: bool) -> Url {
    match readable {
        true => res.final_url.clone().unwrap_or_else(|| url.clone()),
        false => Url::parse("about:blank").expect("a valid URL"),
    }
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
    let attr = |n| doc.get_attribute(id, n);
    let ty = attr("type");
    let is = |name| ty.is_some_and(|t| t.eq_ignore_ascii_case(name));
    match () {
        _ if is("module") => Kind::Module,
        _ if is("importmap") => Kind::ImportMap,
        _ if !is_runnable_type(ty, attr("language")) || attr("nomodule").is_some() => Kind::Other,
        // E210-M2: one for an event (of old) is for the load of the window, or for none.
        _ => match (attr("for"), attr("event")) {
            (Some(target), Some(event)) => {
                let is = |s: &str, of: &str| s.trim_matches(ASCII_SPACE).eq_ignore_ascii_case(of);
                match is(target, "window") && (is(event, "onload") || is(event, "onload()")) {
                    true => Kind::Classic,
                    false => Kind::Other,
                }
            }
            _ => Kind::Classic,
        },
    }
}

/// E147-M5: is it a `<link rel=modulepreload>`?
pub(crate) fn preloads_module(doc: &Document, id: NodeId) -> bool {
    let rel = doc.get_attribute(id, "rel").filter(|_| doc.tag_name(id) == Some("link"));
    rel.is_some_and(|r| r.split_ascii_whitespace().any(|t| t.eq_ignore_ascii_case("modulepreload")))
}

const ASCII_SPACE: [char; 5] = [' ', '\t', '\n', '\x0c', '\r'];

/// Run a script iff its `type`, or else its `language` (E210-M2), is of JavaScript or not
/// there. Any other value (e.g. `application/json`) is skipped — not
/// an error, just not executed.
fn is_runnable_type(ty: Option<&str>, language: Option<&str>) -> bool {
    let ty = match (ty, language) {
        (None | Some(""), None) | (Some(""), _) | (None, Some("")) => return true,
        (Some(ty), _) => ty.trim_matches(ASCII_SPACE).to_ascii_lowercase(),
        (None, Some(language)) => format!("text/{}", language.to_ascii_lowercase()),
    };
    match ty.split_once('/') {
        Some(("application", of)) => {
            matches!(of, "javascript" | "ecmascript" | "x-javascript" | "x-ecmascript")
        }
        Some(("text", of)) => matches!(
            of,
            "javascript" | "ecmascript" | "x-javascript" | "x-ecmascript" | "jscript" | "livescript"
                | "javascript1.0" | "javascript1.1" | "javascript1.2" | "javascript1.3"
                | "javascript1.4" | "javascript1.5"
        ),
        _ => false,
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
            let base = base_of(&res, &url, readable);
            External::Loaded(code, (url, readable), base)
        }
        Err(e) => External::Failed(format!("failed to load script {url}: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runnable_type_gating() {
        for ty in ["", "text/javascript", " Application/JavaScript ", "text/jscript", "text/javascript1.5"] {
            assert!(is_runnable_type(Some(ty), None), "{ty}");
        }
        for ty in [" ", "module", "application/json", "text/coffeescript", "javascript", "text/javascript;a=b"] {
            assert!(!is_runnable_type(Some(ty), None), "{ty}");
        }
        assert!(is_runnable_type(None, None) && is_runnable_type(None, Some("JavaScript1.2")));
        assert!(!is_runnable_type(None, Some("vbscript")) && !is_runnable_type(None, Some(" ")));
    }
}
