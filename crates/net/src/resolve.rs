//! Building a document base `Url` from a user-supplied input (a URL string or a
//! filesystem path). `url::Url` already does absolute parse, relative `join`,
//! scheme detection, and `file://` ↔ path conversion; these two free functions
//! cover the one operation it doesn't spell directly.

use std::net::Ipv4Addr;
use std::path::Path;

use url::Url;

use crate::loader::LoadError;

/// Turn a user-supplied input (a URL string OR a filesystem path) into the
/// document's absolute base `Url`.
///
/// - If `input` parses as an absolute URL (`file://…`, `http://…`, …) it is
///   used as-is.
/// - Otherwise, if `input` is not an existing file but starts with a host
///   (`example.com/a`, `localhost:8000`, `127.0.0.1`), it is that host's
///   `https://` URL — `http://` for localhost or an IP address.
/// - Otherwise `input` is treated as a filesystem path and converted to a
///   `file://` URL: relative paths are first made absolute by joining the
///   current working directory.
pub fn base_url_from_input(input: &str) -> Result<Url, LoadError> {
    let host = host_url(input).filter(|_| !Path::new(input).exists());
    // `Url::parse` succeeds only for an absolute URL with a scheme; a bare path
    // like "page.html" or "./sub/p.html" fails here and falls through to path
    // handling. `localhost:8000` parses too, with scheme `localhost`.
    if let Ok(u) = Url::parse(input) {
        let loaded = matches!(u.scheme(), "file" | "http" | "https" | "data" | "about");
        if loaded || host.is_none() {
            return Ok(u);
        }
    }
    match host {
        Some(u) => Ok(u),
        None => file_url_from_path(Path::new(input)),
    }
}

/// The URL for an `input` that starts with `host[:port]`, else `None`.
fn host_url(input: &str) -> Option<Url> {
    let authority = input.split(['/', '?', '#']).next()?;
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, Some(port.parse::<u16>().ok()?)),
        None => (authority, None),
    };
    let labels_ok = host.split('.').all(|label| {
        !label.is_empty()
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    let local = host.eq_ignore_ascii_case("localhost") || host.parse::<Ipv4Addr>().is_ok();
    // shortcut: a dotted name is a host unless it ends in .html / .htm (then it
    // is a missing page file), and `[::1]` is not one; ask the public-suffix
    // list / parse IPv6 once either is needed.
    let tld = host.rsplit('.').next()?;
    let page = tld.eq_ignore_ascii_case("html") || tld.eq_ignore_ascii_case("htm");
    let named = labels_ok && (port.is_some() || (host.contains('.') && !page));
    if !local && !named {
        return None;
    }
    let scheme = if local { "http" } else { "https" };
    Url::parse(&format!("{scheme}://{input}")).ok()
}

/// Convert a filesystem path to an absolute `file://` URL. Relative paths join
/// the current working directory. The path need not exist (resolution is
/// lexical; the loader reports a missing file at fetch time).
pub fn file_url_from_path(path: &Path) -> Result<Url, LoadError> {
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().map_err(LoadError::Io)?.join(path)
    };
    Url::from_file_path(&abs).map_err(|()| LoadError::BadPath(abs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_path_becomes_cwd_joined_file_url() {
        let url = base_url_from_input("page.html").unwrap();
        assert_eq!(url.scheme(), "file");
        assert!(url.path().ends_with("/page.html"), "path: {}", url.path());
        let cwd = std::env::current_dir().unwrap();
        let expected = Url::from_file_path(cwd.join("page.html")).unwrap();
        assert_eq!(url, expected);
    }

    #[test]
    fn absolute_path_becomes_file_url() {
        let url = base_url_from_input("/abs/page.html").unwrap();
        assert_eq!(url.scheme(), "file");
        assert_eq!(url.path(), "/abs/page.html");
    }

    #[test]
    fn file_url_passes_through_unchanged() {
        let url = base_url_from_input("file:///x/y.html").unwrap();
        assert_eq!(url.as_str(), "file:///x/y.html");
    }

    #[test]
    fn http_url_passes_through() {
        let url = base_url_from_input("http://example.com/").unwrap();
        assert_eq!(url.scheme(), "http");
        assert_eq!(url.as_str(), "http://example.com/");
    }

    #[test]
    fn scheme_less_host_becomes_https_or_local_http() {
        let cases = [
            ("example.com", "https://example.com/"),
            ("example.com/a?b", "https://example.com/a?b"),
            (
                "www.example.co.kr:8443/x",
                "https://www.example.co.kr:8443/x",
            ),
            ("localhost:8000/x", "http://localhost:8000/x"),
            ("localhost", "http://localhost/"),
            ("127.0.0.1:8080", "http://127.0.0.1:8080/"),
        ];
        for (input, want) in cases {
            assert_eq!(base_url_from_input(input).unwrap().as_str(), want);
        }
        // Still paths: an existing file (tests run in the crate directory), a
        // missing page file, relative paths.
        for input in ["Cargo.toml", "page.html", "sub/page.html", "../x.html"] {
            assert_eq!(base_url_from_input(input).unwrap().scheme(), "file");
        }
        // Still URLs.
        let mailto = base_url_from_input("mailto:a@example.com").unwrap();
        assert_eq!(mailto.scheme(), "mailto");
    }

    #[test]
    fn join_relative_against_file_base() {
        let base = Url::parse("file:///a/b/page.html").unwrap();
        assert_eq!(
            base.join("theme.css").unwrap().as_str(),
            "file:///a/b/theme.css"
        );
        assert_eq!(
            base.join("sub/i.png").unwrap().as_str(),
            "file:///a/b/sub/i.png"
        );
        assert_eq!(base.join("/abs.css").unwrap().as_str(), "file:///abs.css");
        assert_eq!(
            base.join("http://h/x.css").unwrap().as_str(),
            "http://h/x.css"
        );
    }

    #[test]
    fn join_relative_against_dir_base() {
        // A trailing-slash directory base keeps the last segment when joining.
        let base = Url::parse("file:///a/b/").unwrap();
        assert_eq!(
            base.join("theme.css").unwrap().as_str(),
            "file:///a/b/theme.css"
        );
        assert_eq!(
            base.join("img/p.png").unwrap().as_str(),
            "file:///a/b/img/p.png"
        );
    }
}
