//! E99-M3: may a response be shown in a frame? CSP `frame-ancestors` (CSP3
//! §6.4.2) and `X-Frame-Options` (HTML §7.5.1.1). Pure: the caller fetched
//! the response and decides what a refusal shows.

use url::Url;

use crate::csp::Csp;

/// Whether the response `headers` of the document at `url` forbid showing
/// it in a frame whose ancestor documents are at `ancestors`.
// shortcut: a `frame-ancestors` in any policy turns `X-Frame-Options` off
// and conflicting `X-Frame-Options` values are not treated as `DENY`; follow
// the spec's exact steps when a page sends both.
pub fn refuses_framing(headers: &[(String, String)], url: &Url, ancestors: &[Url]) -> bool {
    let values = |name: &'static str| {
        let named = headers
            .iter()
            .filter(move |(n, _)| n.eq_ignore_ascii_case(name));
        named.flat_map(|(_, v)| v.split(','))
    };
    let mut frame_ancestors = false;
    for policy in values("content-security-policy") {
        let is = |d: &&str| {
            let name = d.split_ascii_whitespace().next();
            name.is_some_and(|n| n.eq_ignore_ascii_case("frame-ancestors"))
        };
        // The directive alone: it must not fall back to `default-src`.
        let Some(directive) = policy.split(';').find(is) else {
            continue;
        };
        frame_ancestors = true;
        let csp = Csp::new(url.as_str(), &[directive.to_string()]);
        let allowed = |a: &Url| csp.allows_url("frame-ancestors", a, None);
        if !ancestors.iter().all(allowed) {
            return true;
        }
    }
    if frame_ancestors {
        return false;
    }
    values("x-frame-options").any(|v| match v.trim().to_ascii_lowercase().as_str() {
        "deny" => true,
        "sameorigin" => !ancestors.iter().all(|a| a.origin() == url.origin()),
        _ => false,
    })
}

#[cfg(test)]
mod e99_tests {
    use super::*;

    fn refused(name: &str, value: &str, parent: &str) -> bool {
        let headers = [(name.to_string(), value.to_string())];
        let url = Url::parse("http://a.test/frame.html").unwrap();
        refuses_framing(&headers, &url, &[Url::parse(parent).unwrap()])
    }

    #[test]
    fn x_frame_options_and_frame_ancestors() {
        let (same, other) = ("http://a.test/", "http://b.test/");
        assert!(refused("x-frame-options", "DENY", same));
        assert!(!refused("x-frame-options", "sameorigin", same));
        assert!(refused("X-Frame-Options", "SAMEORIGIN", other));
        assert!(!refused("x-frame-options", "allowall", other));
        let csp = "content-security-policy";
        assert!(refused(csp, "frame-ancestors 'none'", same));
        assert!(!refused(
            csp,
            "img-src 'none'; frame-ancestors 'self'",
            same
        ));
        assert!(refused(csp, "frame-ancestors 'self'", other));
        assert!(!refused(csp, "frame-ancestors http://b.test", other));
        assert!(!refused(csp, "default-src 'none'", other));
    }
}
