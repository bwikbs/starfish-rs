//! E147-M4: import maps (HTML §8.1.6): parsing, merging, and how a module
//! specifier becomes a URL. Pure; `dom/module.rs` keeps the map of a document.

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;
use starfish_net::Url;

/// Specifiers to URLs (`None`: not to be used). Walked from the end, so that a
/// longer key comes before the prefixes of it.
type Specifiers = BTreeMap<String, Option<Url>>;

/// The import map of a document.
#[derive(Debug, Default)]
pub(crate) struct ImportMap {
    imports: Specifiers,
    scopes: BTreeMap<String, Specifiers>,
    integrity: BTreeMap<String, String>,
    /// What was resolved so far; later maps change nothing about it.
    resolved: HashSet<Resolved>,
}

/// A specifier in a script with a base URL.
#[derive(Debug, PartialEq, Eq, Hash)]
struct Resolved {
    base: String,
    specifier: String,
    /// A prefix key may stand for it: it is bare, or a URL of a special scheme.
    prefixes: bool,
}

impl Resolved {
    /// Would the key `key` of a map have a say in it?
    fn by(&self, key: &str) -> bool {
        self.specifier == key
            || key.ends_with('/') && self.prefixes && self.specifier.starts_with(key)
    }
}

/// "Resolve a URL-like module specifier": not a bare one.
fn url_like(specifier: &str, base: &Url) -> Option<Url> {
    if ["/", "./", "../"].iter().any(|p| specifier.starts_with(p)) {
        return base.join(specifier).ok();
    }
    Url::parse(specifier).ok()
}

fn special(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https" | "ws" | "wss" | "ftp" | "file")
}

/// "Sort and normalize a module specifier map".
fn specifiers(value: &Value, name: &str, base: &Url) -> Result<Specifiers, String> {
    let map = value.as_object().ok_or(format!("{name} of an import map is not an object"))?;
    let known = map.iter().filter(|(key, _)| !key.is_empty());
    let entries = known.map(|(key, address)| {
        let to = address.as_str().and_then(|a| url_like(a, base));
        let to = to.filter(|to| !key.ends_with('/') || to.as_str().ends_with('/'));
        (url_like(key, base).map_or(key.clone(), String::from), to)
    });
    Ok(entries.collect())
}

/// "Resolve an imports match". `None`: no key is for it.
fn find(specifier: &str, prefixes: bool, map: &Specifiers) -> Result<Option<Url>, String> {
    let blocked = |key: &str| format!("the import map has no URL for {key:?}");
    if let Some(to) = map.get(specifier) {
        return to.clone().map(Some).ok_or_else(|| blocked(specifier));
    }
    let key = |key: &String| key.ends_with('/') && prefixes && specifier.starts_with(key);
    let Some((key, to)) = map.range(..specifier.to_string()).rev().find(|(k, _)| key(k)) else {
        return Ok(None);
    };
    let to = to.as_ref().ok_or_else(|| blocked(key))?;
    let url = to.join(&specifier[key.len()..]).ok();
    // It may not climb out of what the key stands for.
    let url = url.filter(|u| u.as_str().starts_with(to.as_str()));
    url.map(Some).ok_or_else(|| format!("{specifier:?} is not below {to}"))
}

impl ImportMap {
    /// The text of a `<script type=importmap>`; `Err` with whether it is no JSON at
    /// all (a `SyntaxError`, else a `TypeError`), and why.
    pub fn parse(text: &str, base: &Url) -> Result<ImportMap, (bool, String)> {
        let json: Value =
            serde_json::from_str(text).map_err(|e| (true, format!("import map: {e}")))?;
        let bad = |why: String| (false, why);
        let json = json.as_object().ok_or_else(|| bad("an import map is an object".into()))?;
        let mut map = ImportMap::default();
        if let Some(imports) = json.get("imports") {
            map.imports = specifiers(imports, "\"imports\"", base).map_err(bad)?;
        }
        if let Some(scopes) = json.get("scopes") {
            let scopes = scopes.as_object();
            for (prefix, to) in scopes.ok_or_else(|| bad("\"scopes\" is not an object".into()))? {
                let to = specifiers(to, "a scope", base).map_err(bad)?;
                if let Ok(prefix) = base.join(prefix) {
                    map.scopes.insert(prefix.into(), to);
                }
            }
        }
        if let Some(integrity) = json.get("integrity") {
            let all = integrity.as_object();
            for (key, value) in all.ok_or_else(|| bad("\"integrity\" is not an object".into()))? {
                if let (Some(url), Some(value)) = (url_like(key, base), value.as_str()) {
                    map.integrity.insert(url.into(), value.into());
                }
            }
        }
        Ok(map)
    }

    /// "Merge existing and new import maps": what this one has stays, and so does
    /// what was resolved without it.
    pub fn merge(&mut self, mut new: ImportMap) {
        for (prefix, mut to) in std::mem::take(&mut new.scopes) {
            let below = |r: &&Resolved| {
                prefix == r.base || prefix.ends_with('/') && r.base.starts_with(&prefix)
            };
            let done: Vec<&Resolved> = self.resolved.iter().filter(below).collect();
            to.retain(|key, _| !done.iter().any(|r| r.by(key)));
            let own = self.scopes.entry(prefix).or_default();
            for (key, to) in to {
                own.entry(key).or_insert(to);
            }
        }
        for (url, value) in new.integrity {
            self.integrity.entry(url).or_insert(value);
        }
        new.imports.retain(|key, _| !self.resolved.iter().any(|r| r.by(key)));
        for (key, to) in new.imports {
            self.imports.entry(key).or_insert(to);
        }
    }

    /// "Resolve a module specifier" of a script at `base`.
    pub fn resolve(&mut self, specifier: &str, base: &Url) -> Result<Url, String> {
        let url = url_like(specifier, base);
        let prefixes = url.as_ref().is_none_or(special);
        let name = url.as_ref().map_or(specifier, Url::as_str);
        let mut found = None;
        if !self.scopes.is_empty() {
            let base = base.as_str();
            let below = |p: &String| p == base || p.ends_with('/') && base.starts_with(p.as_str());
            for (_, to) in self.scopes.range(..=base.to_string()).rev().filter(|(p, _)| below(p)) {
                found = find(name, prefixes, to)?;
                if found.is_some() {
                    break;
                }
            }
        }
        if found.is_none() {
            found = find(name, prefixes, &self.imports)?;
        }
        let done = Resolved { base: base.to_string(), specifier: name.to_string(), prefixes };
        let found = found.or(url).ok_or_else(|| {
            format!(
                "Failed to resolve module specifier {specifier:?}: relative references must \
                 start with \"/\", \"./\", or \"../\""
            )
        })?;
        self.resolved.insert(done);
        Ok(found)
    }

    /// The `integrity` metadata of the module at `url`.
    pub fn integrity(&self, url: &Url) -> Option<&str> {
        self.integrity.get(url.as_str()).map(String::as_str)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(s: &str) -> Url {
        Url::parse(s).unwrap()
    }

    fn map(text: &str) -> ImportMap {
        ImportMap::parse(text, &url("http://h/app/page.html")).unwrap()
    }

    /// What `specifier` in `base` is, or `-`.
    fn at(map: &mut ImportMap, specifier: &str, base: &str) -> String {
        map.resolve(specifier, &url(base)).map_or("-".into(), String::from)
    }

    #[test]
    fn specifiers_resolve() {
        let mut m = map(
            r#"{"imports": {"lib": "./lib.js", "lib/": "/lib/", "lib/x/": "http://cdn/x/",
                "no": null, "no/": "/a.js", "lib/own": "/own.js", "/old.js": "/new.js",
                "data:a/": "/d/"},
                "scopes": {"/app/old/": {"lib": "/v1.js", "lib/": "/v1/"},
                "/app/old/m.js": {"lib": "/m.js"}}}"#,
        );
        let page = "http://h/app/page.html";
        for (specifier, to) in [
            ("lib", "http://h/app/lib.js"),
            ("lib/a/b.js", "http://h/lib/a/b.js"),
            ("lib/x/y", "http://cdn/x/y"),
            ("lib/own", "http://h/own.js"),
            ("lib/../a", "-"), // out of what it stands for
            ("no", "-"),
            ("no/a", "-"),
            ("bare", "-"),
            ("../old.js", "http://h/new.js"),
            ("http://h/old.js", "http://h/new.js"),
            ("./x.js?q", "http://h/app/x.js?q"),
            ("data:a/b", "data:a/b"),
            ("library", "-"),
        ] {
            assert_eq!(at(&mut m, specifier, page), to, "{specifier}");
        }
        assert_eq!(at(&mut m, "lib", "http://h/app/old/x.js"), "http://h/v1.js");
        assert_eq!(at(&mut m, "lib/a", "http://h/app/old/m.js"), "http://h/v1/a");
        assert_eq!(at(&mut m, "lib", "http://h/app/old/m.js"), "http://h/m.js");
        assert_eq!(at(&mut m, "bare", "http://h/app/old/m.js"), "-");
    }

    #[test]
    fn bad_maps_are_refused() {
        let kind = |text: &str| ImportMap::parse(text, &url("http://h/")).err().map(|e| e.0);
        assert_eq!(kind("{"), Some(true));
        for text in ["[]", r#"{"imports": 1}"#, r#"{"scopes": []}"#, r#"{"scopes": {"a": 1}}"#] {
            assert_eq!(kind(text), Some(false), "{text}");
        }
        assert_eq!(kind(r#"{"imports": {"a": 1, "": "/b"}, "more": 1}"#), None);
    }

    #[test]
    fn later_maps_change_nothing_that_was_used() {
        let mut m = map(r#"{"imports": {"a": "/a1.js"}, "integrity": {"/a1.js": "sha256-1"}}"#);
        let page = "http://h/app/page.html";
        assert_eq!(at(&mut m, "./x/y.js", page), "http://h/app/x/y.js");
        assert_eq!(at(&mut m, "b", page), "-"); // not resolved: still open
        m.merge(map(
            r#"{"imports": {"a": "/a2.js", "b": "/b.js", "./x/": "/z/", "./x/new": "/n.js"},
                "scopes": {"/app/": {"./x/y.js": "/s.js", "c": "/c.js"}},
                "integrity": {"/a1.js": "sha256-2", "/b.js": "sha256-3"}}"#,
        ));
        assert_eq!(at(&mut m, "a", page), "http://h/a1.js");
        assert_eq!(at(&mut m, "b", page), "http://h/b.js");
        assert_eq!(at(&mut m, "c", page), "http://h/c.js");
        assert_eq!(at(&mut m, "./x/y.js", page), "http://h/app/x/y.js");
        assert_eq!(at(&mut m, "./x/z.js", page), "http://h/app/x/z.js");
        assert_eq!(at(&mut m, "./x/new", page), "http://h/n.js");
        assert_eq!(m.integrity(&url("http://h/a1.js")), Some("sha256-1"));
        assert_eq!(m.integrity(&url("http://h/b.js")), Some("sha256-3"));
    }
}
