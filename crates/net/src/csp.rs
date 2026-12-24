//! E102-M5: Content Security Policy (CSP3, the subset in
//! `docs/design/E102-M5.md`): parse a document's policies and check URLs,
//! inline content and `eval` against them. Pure: callers fetch, block and
//! report.
//!
//! Directives: `default-src`, `script-src`, `style-src`, `img-src`,
//! `connect-src`, `media-src` (each falls back to `default-src`). Sources: `*`, `'self'`,
//! `'none'`, scheme sources (`https:`, `data:`, `blob:`), host sources
//! (`[scheme://]host[:port][/path]`, `*.` wildcards, `:*`), `'unsafe-inline'`,
//! `'unsafe-eval'`, `'nonce-…'`, `'sha256-…'` / `'sha384-…'` / `'sha512-…'`.
// shortcut: no `script-src-elem` / `-attr`,
// `'unsafe-hashes'` or `'report-sample'` (they are ignored); add them when a page
// or list needs them.

use base64::Engine as _;
use url::Url;

/// One policy: its directives (lowercase name, source expressions), first
/// occurrence wins (CSP3 §2.2.1).
#[derive(Debug, Clone, Default)]
struct Policy(Vec<(String, Vec<String>)>);

/// Every policy a document enforces; a check passes only if all allow it.
#[derive(Debug, Clone, Default)]
pub struct Csp {
    /// The protected document's URL: what `'self'` means.
    origin: Option<Url>,
    policies: Vec<Policy>,
}

impl Csp {
    /// The policies `texts` (one policy each: a header value split at `,`, or
    /// a `<meta>` content) of the document at `self_url`.
    pub fn new(self_url: &str, texts: &[String]) -> Csp {
        Csp {
            origin: Url::parse(self_url).ok(),
            policies: texts.iter().map(|t| parse_policy(t)).collect(),
        }
    }

    /// A document's `(self URL, policies)` (`starfish_dom::Document::csp`);
    /// none → a CSP that allows everything.
    pub fn of(doc_csp: Option<&(String, Vec<String>)>) -> Csp {
        doc_csp.map_or_else(Csp::default, |(u, p)| Csp::new(u, p))
    }

    /// No policy at all (the common case: nothing to check).
    pub fn is_empty(&self) -> bool {
        self.policies.is_empty()
    }

    /// May a `directive` load (`script-src`, `img-src`, …) fetch `url`? An
    /// element `nonce` matching a `'nonce-…'` source allows it too.
    pub fn allows_url(&self, directive: &str, url: &Url, nonce: Option<&str>) -> bool {
        self.allows_hop(directive, url, nonce, false)
    }

    /// E145-M1: as `allows_url`, for a URL a redirect gave when `redirected`: the
    /// path of a source says nothing then (CSP3 §7.6: it would tell the page
    /// where the redirect went).
    pub fn allows_hop(
        &self,
        directive: &str,
        url: &Url,
        nonce: Option<&str>,
        redirected: bool,
    ) -> bool {
        self.policies.iter().all(|p| match p.list(directive) {
            None => true,
            Some(list) => {
                has_nonce(list, nonce) || list.iter().any(|s| self.matches(s, url, redirected))
            }
        })
    }

    /// E147-M2: may a script of `url` be loaded, or what a module script imports from
    /// there? As `allows_url`, but with `'strict-dynamic'` (CSP3 §8.2) only the nonce,
    /// or that no parser made the script that asks (`parser`), counts.
    pub fn allows_script(
        &self,
        directive: &str,
        (url, redirected): (&Url, bool),
        nonce: Option<&str>,
        parser: bool,
    ) -> bool {
        let scripts = matches!(directive, "script-src" | "worker-src");
        self.policies.iter().all(|p| match p.list(directive) {
            None => true,
            Some(list) if scripts && is_strict(list) => !parser || has_nonce(list, nonce),
            Some(list) => {
                has_nonce(list, nonce) || list.iter().any(|s| self.matches(s, url, redirected))
            }
        })
    }

    /// May inline content run (`<script>` / `<style>` text, or with `text`
    /// `None` an `on*` / `style=""` attribute)? CSP3 §6.7.3.3: a matching
    /// nonce or hash, else `'unsafe-inline'` unless a nonce or hash is listed.
    /// E154-M1: with `'strict-dynamic'` also a script no parser made (`parser`).
    pub fn allows_inline(
        &self,
        directive: &str,
        nonce: Option<&str>,
        text: Option<&str>,
        parser: bool,
    ) -> bool {
        self.policies.iter().all(|p| match p.list(directive) {
            None => true,
            Some(list) if text.is_some() && !parser && is_strict(list) => true,
            Some(list) => {
                let strict = is_strict(list) // E147-M7
                    || list.iter().any(|s| is_nonce(s) || hash_of(s).is_some());
                (!strict && list.iter().any(|s| keyword(s, "'unsafe-inline'")))
                    || (text.is_some() && has_nonce(list, nonce))
                    || text.is_some_and(|t| list.iter().any(|s| hash_matches(s, t)))
            }
        })
    }

    /// E99-M5: is the document sandboxed without the `allow` token — an
    /// `<iframe sandbox>` attribute (the frame loaders file it as a policy)
    /// or a `sandbox` directive (HTML §7.6.5, CSP3 §6.3.2)? E143-M9: `""` asks
    /// whether it is sandboxed at all.
    pub fn sandboxed(&self, allow: &str) -> bool {
        self.policies.iter().any(|p| p.sandboxed(allow))
    }

    /// May `eval` / `new Function` / string timers compile code?
    pub fn allows_eval(&self) -> bool {
        self.policies.iter().all(|p| {
            p.list("script-src")
                .is_none_or(|l| l.iter().any(|s| keyword(s, "'unsafe-eval'")))
        })
    }

    /// May bytes be compiled as WebAssembly?
    pub fn allows_wasm(&self) -> bool {
        let allows = |s: &String| keyword(s, "'unsafe-eval'") || keyword(s, "'wasm-unsafe-eval'");
        self.policies.iter().all(|p| p.list("script-src").is_none_or(|l| l.iter().any(allows)))
    }

    /// CSP3 §6.7.2.6 "does url match expression in origin".
    fn matches(&self, expr: &str, url: &Url, redirected: bool) -> bool {
        let scheme = url.scheme();
        let self_scheme = self.origin.as_ref().map_or("", Url::scheme);
        if expr == "*" {
            return matches!(scheme, "http" | "https" | "ws" | "wss") || scheme == self_scheme;
        }
        if keyword(expr, "'self'") {
            let Some(o) = &self.origin else { return false };
            let same_host = o.host_str().is_some() && o.host_str() == url.host_str();
            let port = |u: &Url| u.port_or_known_default();
            let upgrade =
                matches!(scheme, "https" | "wss") || (o.scheme() == "http" && scheme == "ws");
            let defaults = o.port().is_none() && url.port().is_none();
            return same_host
                && ((o.scheme() == scheme && port(o) == port(url))
                    || (upgrade && (port(o) == port(url) || defaults)));
        }
        if expr.starts_with('\'') {
            return false; // other keywords, nonces and hashes match no URL
        }
        // A scheme source: `https:`, `data:`.
        if let Some(s) = expr.strip_suffix(':') {
            if !s.is_empty()
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
            {
                return scheme_matches(&s.to_ascii_lowercase(), scheme);
            }
        }
        // A host source: `[scheme://]host[:port][/path]`.
        let (src_scheme, rest) = match expr.split_once("://") {
            Some((s, r)) => (Some(s.to_ascii_lowercase()), r),
            None => (None, expr),
        };
        let Some(host) = url.host_str() else {
            return false;
        };
        let scheme_ok = match &src_scheme {
            Some(s) => scheme_matches(s, scheme),
            None => {
                scheme == self_scheme
                    || (self_scheme == "http" && matches!(scheme, "https" | "ws" | "wss"))
                    || (self_scheme == "https" && scheme == "wss")
            }
        };
        let (hostport, path) = match rest.find('/') {
            Some(i) => rest.split_at(i),
            None => (rest, ""),
        };
        let (src_host, src_port) = match hostport.rsplit_once(':') {
            Some((h, p)) if !p.contains(']') => (h, Some(p)),
            _ => (hostport, None),
        };
        let src_host = src_host.to_ascii_lowercase();
        let host_ok = match src_host.strip_prefix("*.") {
            _ if src_host == "*" => true,
            Some(suffix) => host.strip_suffix(suffix).is_some_and(|h| h.ends_with('.')),
            None => host == src_host,
        };
        let port_ok = match src_port {
            Some("*") => true,
            Some(p) => p.parse::<u16>().ok() == url.port_or_known_default(),
            None => url.port().is_none(),
        };
        let path_ok = match path {
            "" | "/" => true,
            _ if redirected => true,
            p if p.ends_with('/') => url.path().starts_with(p),
            p => url.path() == p,
        };
        scheme_ok && host_ok && port_ok && path_ok
    }
}

/// E143-M9: the document that asked for a navigation, as it was then.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker {
    /// Its origin, serialized; an opaque one has a name of its own.
    pub origin: String,
    /// Its policies, a sandbox among them (`starfish_dom::Document::csp`).
    pub csp: Option<(String, Vec<String>)>,
}

impl Asker {
    /// May a `javascript:` URL this document asked for run in a document of
    /// `origin` with the policies `csp` (HTML §7.4.2.3.2)? Only in one of its own
    /// origin where scripts run, and if its own policy lets inline code run.
    pub fn may_run(&self, origin: &str, csp: Option<&(String, Vec<String>)>) -> bool {
        self.origin == origin
            && !Csp::of(csp).sandboxed("allow-scripts")
            && Csp::of(self.csp.as_ref()).allows_inline("script-src", None, None, true)
    }
}

impl Policy {
    /// The source list governing `directive`: its own, else `default-src`.
    fn list(&self, directive: &str) -> Option<&[String]> {
        // E99-M5: a sandbox without `allow-scripts` runs no script at all.
        if directive == "script-src" && self.sandboxed("allow-scripts") {
            return Some(&[]);
        }
        let find = |name: &str| self.0.iter().find(|(n, _)| n == name).map(|(_, l)| &l[..]);
        // E145-M2: CSP3 §6.8.3 "directive fallback list".
        let others: &[&str] = match directive {
            "worker-src" => &["child-src", "script-src"],
            "frame-src" => &["child-src"],
            _ => &[],
        };
        let names = [directive].into_iter().chain(others.iter().copied()).chain(["default-src"]);
        names.into_iter().find_map(find)
    }
}

impl Policy {
    fn sandboxed(&self, allow: &str) -> bool {
        let sandbox = self.0.iter().find(|(n, _)| n == "sandbox");
        sandbox.is_some_and(|(_, l)| !l.iter().any(|t| t.eq_ignore_ascii_case(allow)))
    }
}

/// E99-M5: the policies a frame document gets from its embedder: the
/// `<iframe sandbox>` attribute `attr` as a `sandbox` directive, and every
/// sandbox of the embedding document (`embedder`: its `Document::csp`) —
/// a sandboxed document's frames are sandboxed at least as much.
pub fn sandbox_policies(
    embedder: Option<&(String, Vec<String>)>,
    attr: Option<&str>,
) -> Vec<String> {
    let name = |d: &&str| {
        let first = d.split_ascii_whitespace().next();
        first.is_some_and(|n| n.eq_ignore_ascii_case("sandbox"))
    };
    let inherited = embedder.into_iter().flat_map(|(_, policies)| policies);
    let inherited = inherited.filter_map(|p| p.split(';').find(name).map(str::to_string));
    // The attribute's tokens only: it cannot smuggle in other directives.
    let token = |t: &&str| t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let own = attr.map(|a| {
        let tokens: Vec<&str> = a.split_ascii_whitespace().filter(token).collect();
        format!("sandbox {}", tokens.join(" "))
    });
    inherited.chain(own).collect()
}

/// CSP3 §2.2.1 "parse a serialized CSP" (one policy; `;` separates
/// directives).
fn parse_policy(text: &str) -> Policy {
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    for token in text.split(';') {
        let mut words = token.split_ascii_whitespace();
        let Some(name) = words.next().map(str::to_ascii_lowercase) else {
            continue;
        };
        let valid = name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        if valid && !out.iter().any(|(n, _)| *n == name) {
            out.push((name, words.map(str::to_string).collect()));
        }
    }
    Policy(out)
}

/// Is `expr` the quoted keyword `kw` (case-insensitively)?
fn keyword(expr: &str, kw: &str) -> bool {
    expr.eq_ignore_ascii_case(kw)
}

fn is_strict(list: &[String]) -> bool {
    list.iter().any(|s| keyword(s, "'strict-dynamic'"))
}

fn is_nonce(expr: &str) -> bool {
    expr.len() > 8 && expr[..7].eq_ignore_ascii_case("'nonce-") && expr.ends_with('\'')
}

/// Does `list` carry `'nonce-<nonce>'` (the value is case-sensitive)?
fn has_nonce(list: &[String], nonce: Option<&str>) -> bool {
    let Some(nonce) = nonce.filter(|n| !n.is_empty()) else {
        return false;
    };
    list.iter()
        .any(|s| is_nonce(s) && &s[7..s.len() - 1] == nonce)
}

/// A hash source's algorithm and base64 digest.
fn hash_of(expr: &str) -> Option<(&'static ring::digest::Algorithm, &str)> {
    digest_of(expr.strip_prefix('\'')?.strip_suffix('\'')?)
}

fn digest_of(inner: &str) -> Option<(&'static ring::digest::Algorithm, &str)> {
    let (alg, b64) = inner.split_once('-')?;
    let alg = match alg.to_ascii_lowercase().as_str() {
        "sha256" => &ring::digest::SHA256,
        "sha384" => &ring::digest::SHA384,
        "sha512" => &ring::digest::SHA512,
        _ => return None,
    };
    Some((alg, b64))
}

/// Does `text`'s digest match the hash source `expr` (base64 or base64url)?
fn hash_matches(expr: &str, text: &str) -> bool {
    hash_of(expr).is_some_and(|(alg, b64)| digest_is(alg, b64, text.as_bytes()))
}

/// E145-M1: do `bytes` match the `integrity` attribute `meta` (SRI §3.3.5): one
/// of the digests of its strongest algorithm? One without a known digest asks for
/// nothing.
pub fn integrity_matches(meta: &str, bytes: &[u8]) -> bool {
    let tokens = meta.split_ascii_whitespace().filter_map(|t| t.split('?').next());
    let base64 = |d: &&str| {
        let d = d.trim_end_matches('=');
        !d.is_empty() && d.chars().all(|c| c.is_ascii_alphanumeric() || "+/-_".contains(c))
    };
    let known = tokens.filter_map(digest_of).filter(|(_, digest)| base64(digest));
    let known: Vec<_> = known.collect();
    let Some(best) = known.iter().map(|(alg, _)| alg.output_len()).max() else {
        return true;
    };
    let mut strong = known.iter().filter(|(alg, _)| alg.output_len() == best);
    strong.any(|(alg, b64)| digest_is(alg, b64, bytes))
}

fn digest_is(alg: &'static ring::digest::Algorithm, b64: &str, bytes: &[u8]) -> bool {
    let digest = ring::digest::digest(alg, bytes);
    let ours = base64::engine::general_purpose::STANDARD.encode(digest.as_ref());
    let theirs = b64.replace('-', "+").replace('_', "/");
    ours.trim_end_matches('=') == theirs.trim_end_matches('=')
}

/// CSP3 §6.7.2.8 scheme-part matching (an insecure scheme allows its secure
/// upgrade).
fn scheme_matches(src: &str, scheme: &str) -> bool {
    src == scheme
        || (src == "http" && scheme == "https")
        || (src == "ws" && matches!(scheme, "wss" | "http" | "https"))
        || (src == "wss" && scheme == "https")
}

#[cfg(test)]
mod e102_tests {
    use super::*;

    fn csp(policies: &[&str]) -> Csp {
        let texts: Vec<String> = policies.iter().map(|s| s.to_string()).collect();
        Csp::new("http://a.test:8000/dir/page.html", &texts)
    }

    fn u(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    #[test]
    fn parse_keeps_first_duplicate_and_lowercases() {
        let p = parse_policy(" Script-Src 'none' ; script-src *; ;img-src a.test");
        assert_eq!(p.0.len(), 2);
        assert_eq!(
            p.0[0],
            ("script-src".to_string(), vec!["'none'".to_string()])
        );
        assert!(Csp::default().is_empty());
        assert!(Csp::of(None).allows_eval());
    }

    #[test]
    fn falls_back_to_default_src() {
        let c = csp(&["default-src 'self'"]);
        assert!(c.allows_url("img-src", &u("http://a.test:8000/x.png"), None));
        assert!(!c.allows_url("img-src", &u("http://b.test:8000/x.png"), None));
        assert!(!c.allows_url("connect-src", &u("http://b.test/"), None));
        // A directive of its own overrides default-src.
        let c = csp(&["default-src 'none'; img-src *"]);
        assert!(c.allows_url("img-src", &u("http://b.test/x.png"), None));
        assert!(!c.allows_url("script-src", &u("http://a.test:8000/x.js"), None));
        // No directive and no default-src: unrestricted.
        assert!(csp(&["img-src 'none'"]).allows_url("script-src", &u("http://z/"), None));
    }

    #[test]
    fn self_none_and_wildcards() {
        let c = csp(&["img-src 'self'"]);
        assert!(c.allows_url("img-src", &u("http://a.test:8000/y"), None));
        assert!(!c.allows_url("img-src", &u("http://a.test:8001/y"), None));
        assert!(!c.allows_url("img-src", &u("data:image/png,xx"), None));
        assert!(!c.allows_url("img-src", &u("blob:http://a.test:8000/uuid"), None));
        assert!(!csp(&["img-src 'none'"]).allows_url("img-src", &u("http://a.test:8000/"), None));
        let star = csp(&["img-src *"]);
        assert!(star.allows_url("img-src", &u("https://any.where/x"), None));
        assert!(!star.allows_url("img-src", &u("data:image/png,xx"), None));
    }

    #[test]
    fn host_and_scheme_sources() {
        let c = csp(&["img-src *.b.test:* https://c.test/p/ d.test/exact data: blob:"]);
        let ok = |s| c.allows_url("img-src", &u(s), None);
        assert!(ok("http://x.b.test:1234/i"));
        assert!(!ok("http://b.test/i")); // `*.` needs a subdomain
        assert!(ok("https://c.test/p/q.png"));
        assert!(!ok("https://c.test/other.png"));
        assert!(!ok("http://c.test/p/q.png")); // https source: no downgrade
        assert!(ok("http://d.test/exact"));
        assert!(!ok("http://d.test/exact/more"));
        assert!(!ok("http://d.test:81/exact")); // no port: the default only
        assert!(ok("data:image/png,xx"));
        assert!(ok("blob:http://a.test:8000/uuid"));
        let https = csp(&["img-src https:"]);
        assert!(https.allows_url("img-src", &u("https://e.test/"), None));
        assert!(!https.allows_url("img-src", &u("http://e.test/"), None));
        let c = csp(&["img-src a.test [::1]:8000"]);
        assert!(c.allows_url("img-src", &u("http://a.test/x"), None));
        assert!(c.allows_url("img-src", &u("http://[::1]:8000/x"), None));
    }

    #[test]
    fn nonce_and_unsafe_inline() {
        let c = csp(&["script-src 'self' 'unsafe-inline'"]);
        assert!(c.allows_inline("script-src", None, Some("x()"), true));
        let c = csp(&["script-src 'self'"]);
        assert!(!c.allows_inline("script-src", None, Some("x()"), true));
        // A nonce disables 'unsafe-inline' and allows only its own scripts.
        let c = csp(&["script-src 'nonce-abc' 'unsafe-inline'"]);
        assert!(c.allows_inline("script-src", Some("abc"), Some("x()"), true));
        assert!(!c.allows_inline("script-src", Some("ABC"), Some("x()"), true));
        assert!(!c.allows_inline("script-src", None, Some("x()"), true));
        assert!(!c.allows_inline("script-src", Some("abc"), None, true)); // attributes
                                                                    // External script: a nonce allows another origin.
        let other = u("http://elsewhere.test/x.js");
        assert!(c.allows_url("script-src", &other, Some("abc")));
        assert!(!c.allows_url("script-src", &other, None));
    }

    /// E147-M2
    #[test]
    fn strict_dynamic_trusts_what_trusted_scripts_load() {
        let far = u("http://elsewhere.test/x.js");
        let c = csp(&["script-src 'strict-dynamic' 'nonce-n' 'self' https:"]);
        let own = u("http://a.test:8000/x.js");
        assert!(!c.allows_script("script-src", (&own, false), None, true)); // no host, no scheme
        assert!(c.allows_script("script-src", (&far, false), Some("n"), true));
        assert!(c.allows_script("script-src", (&far, false), None, false));
        let c = csp(&["script-src 'self'", "script-src 'strict-dynamic'"]);
        assert!(!c.allows_script("script-src", (&far, false), None, false)); // each policy has a say
        assert!(c.allows_script("script-src", (&own, false), None, false));
        assert!(csp(&["img-src 'none'"]).allows_script("script-src", (&far, false), None, true));
    }

    /// E147-M2
    #[test]
    fn integrity_is_the_strongest_digest() {
        let sha256 = "sha256-DA60MzBixCYjqVk0k/qdi/IBsFekns6En1L2q5wvNCs=";
        let bytes = b"console.log('b');";
        assert!(integrity_matches(sha256, bytes) && !integrity_matches(sha256, b"x"));
        assert!(integrity_matches(&format!("sha256-AAAA {sha256}?opt"), bytes));
        assert!(!integrity_matches(&format!("{sha256} sha512-AAAA"), bytes));
        assert!(integrity_matches("", b"x") && integrity_matches("md5-x sha256", b"x"));
    }

    #[test]
    fn hashes_and_multiple_policies() {
        // sha256("alert(1);")
        let h = "'sha256-5jFwrAK0UV47oFbVg/iCCBbxD8X1w+QvoOUepu4C2YA='";
        let c = csp(&[&format!("script-src {h}")]);
        assert!(c.allows_inline("script-src", None, Some("alert(1);"), true));
        assert!(!c.allows_inline("script-src", None, Some("alert(2);"), true));
        // Every policy must allow.
        let c = csp(&["img-src *", "img-src 'self'"]);
        assert!(c.allows_url("img-src", &u("http://a.test:8000/i"), None));
        assert!(!c.allows_url("img-src", &u("http://b.test/i"), None));
    }

    #[test]
    fn eval_needs_unsafe_eval() {
        assert!(csp(&["img-src 'none'"]).allows_eval());
        assert!(!csp(&["script-src 'self'"]).allows_eval());
        assert!(!csp(&["default-src *"]).allows_eval());
        assert!(csp(&["default-src 'none'; script-src 'UNSAFE-EVAL'"]).allows_eval());
        let c = csp(&["script-src 'self' 'wasm-unsafe-eval'"]);
        assert!(c.allows_wasm() && !c.allows_eval());
        assert!(csp(&["script-src 'unsafe-eval'"]).allows_wasm());
        assert!(!csp(&["script-src 'self'"]).allows_wasm());
    }
}

#[cfg(test)]
mod e99_tests {
    use super::*;

    #[test]
    fn sandbox_blocks_scripts_unless_allowed() {
        let csp = |p: &str| Csp::new("http://a.test/", &[p.to_string()]);
        let url = |s: &str| Url::parse(s).unwrap();
        let none = csp("sandbox");
        assert!(none.sandboxed("allow-scripts") && none.sandboxed("allow-forms"));
        assert!(!none.allows_inline("script-src", None, Some("x"), true));
        assert!(!none.allows_inline("script-src", None, None, true));
        assert!(!none.allows_url("script-src", &url("http://a.test/s.js"), None));
        assert!(!none.allows_eval());
        // Other loads are not the sandbox's business.
        assert!(none.allows_url("img-src", &url("http://b.test/i"), None));
        let some = csp("sandbox ALLOW-SCRIPTS allow-popups");
        assert!(!some.sandboxed("allow-scripts") && some.sandboxed("allow-same-origin"));
        assert!(some.allows_inline("script-src", None, Some("x"), true) && some.allows_eval());
        // Not sandboxed at all.
        assert!(!csp("img-src *").sandboxed("allow-scripts"));
        assert!(!Csp::default().sandboxed("allow-scripts"));
        // What a frame inherits: the embedder's sandbox and the attribute.
        let embedder = (
            "u".to_string(),
            vec!["img-src *; Sandbox allow-forms".to_string()],
        );
        assert_eq!(
            sandbox_policies(Some(&embedder), Some("allow-scripts x;y")),
            [" Sandbox allow-forms", "sandbox allow-scripts"]
        );
        assert!(sandbox_policies(None, None).is_empty());
    }
}
