//! E186-M1: the cookies of a loader as a tool sees them (the DevTools server): HttpOnly
//! ones too, with all that is known of each.

use cookie_store::CookieExpiration;
use url::Url;

use crate::http::{secure_origin, HttpLoader};

#[derive(Clone, Debug, PartialEq)]
pub struct Cookie {
    pub name: String,
    pub value: String,
    /// With a dot in front: of its subdomains, too.
    pub domain: String,
    pub path: String,
    /// Seconds since 1970; `None`: as long as the session.
    pub expires: Option<f64>,
    pub secure: bool,
    pub http_only: bool,
    /// "Strict", "Lax" or "None".
    pub same_site: Option<String>,
}

impl Cookie {
    /// Whether a request to `url` carries it (whatever page makes it).
    pub fn is_for(&self, url: &Url) -> bool {
        let host = url.host_str().unwrap_or_default();
        let bare = self.domain.trim_start_matches('.');
        let sub = || self.domain.len() > bare.len() && host.strip_suffix(bare).is_some_and(|h| h.ends_with('.'));
        let below = |rest: &str| rest.is_empty() || self.path.ends_with('/') || rest.starts_with('/');
        (host == bare || sub())
            && url.path().strip_prefix(&*self.path).is_some_and(below)
            && (!self.secure || secure_origin(url))
    }
}

impl HttpLoader {
    pub(crate) fn all_cookies(&self) -> Vec<Cookie> {
        let jar = self.jar();
        let cookie = |c: &cookie_store::Cookie| {
            let domain = String::from(&c.domain);
            Cookie {
                name: c.name().into(),
                value: c.value().into(),
                domain: if matches!(c.domain, cookie_store::CookieDomain::Suffix(_)) { format!(".{domain}") } else { domain },
                path: String::from(&c.path),
                expires: match &c.expires {
                    CookieExpiration::AtUtc(at) => Some(at.unix_timestamp() as f64),
                    CookieExpiration::SessionEnd => None,
                },
                secure: c.secure() == Some(true),
                http_only: c.http_only() == Some(true),
                same_site: c.same_site().map(|s| s.to_string()),
            }
        };
        jar.iter_unexpired().map(cookie).collect()
    }

    /// `now`: seconds since 1970. Returns whether it is one that can be.
    pub(crate) fn put_cookie(&self, c: &Cookie, now: f64) -> bool {
        // They must not end what is made of them below, or a header.
        let bad = |s: &str| s.contains(|c: char| c == ';' || c.is_control());
        if [&c.name, &c.value, &c.domain, &c.path].into_iter().any(|s| bad(s)) || c.name.contains('=') {
            return false;
        }
        let host = c.domain.trim_start_matches('.');
        let Ok(url) = Url::parse(&format!("https://{host}/")) else { return false };
        let mut line = format!("{}={}; Path={}", c.name, c.value, c.path);
        if host.len() < c.domain.len() {
            line += &format!("; Domain={host}");
        }
        if let Some(at) = c.expires {
            line += &format!("; Max-Age={}", (at - now).ceil().max(0.0) as i64);
        }
        if let Some(s) = c.same_site.as_deref().filter(|s| matches!(*s, "Strict" | "Lax" | "None")) {
            line += &format!("; SameSite={s}");
        }
        line += if c.secure { "; Secure" } else { "" };
        line += if c.http_only { "; HttpOnly" } else { "" };
        let Ok(new) = cookie_store::Cookie::parse(line, &url) else { return false };
        // (One that is over already takes away the one there is, or does nothing.)
        self.jar().insert(new.into_owned(), &url).is_ok() || c.expires.is_some_and(|at| at <= now)
    }

    pub(crate) fn drop_cookies(&self, which: impl Fn(&Cookie) -> bool) {
        for c in self.all_cookies().into_iter().filter(which) {
            self.jar().remove(c.domain.trim_start_matches('.'), &c.path, &c.name);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ResourceLoader;

    #[test]
    fn cookies_come_out_as_they_went_in() {
        let http = HttpLoader::new();
        let plain = Cookie {
            name: "a".into(), value: "1".into(), domain: "x.test".into(), path: "/".into(),
            expires: None, secure: false, http_only: false, same_site: None,
        };
        let full = Cookie {
            name: "b".into(), domain: ".x.test".into(), path: "/in".into(), expires: Some(2000.0 + 1e9),
            secure: true, http_only: true, same_site: Some("Lax".into()), ..plain.clone()
        };
        let now = std::time::SystemTime::UNIX_EPOCH.elapsed().unwrap().as_secs_f64();
        let full = Cookie { expires: Some(now.floor() + 500.0), ..full };
        assert!(http.put_cookie(&plain, now) && http.put_cookie(&full, now));
        let mut all = http.all_cookies();
        let late = all[1].expires.unwrap() - full.expires.unwrap();
        assert!(late.abs() <= 1.0, "{late}");
        all[1].expires = full.expires;
        assert_eq!(all, [plain.clone(), full.clone()]);
        let url = |s: &str| Url::parse(s).unwrap();
        assert!(full.is_for(&url("https://y.x.test/in/a")) && full.is_for(&url("https://x.test/in")));
        for no in ["http://x.test/in", "https://x.test/inn", "https://yx.test/in", "https://x.test/"] {
            assert!(!full.is_for(&url(no)), "{no}");
        }
        assert!(plain.is_for(&url("http://x.test/a")) && !plain.is_for(&url("http://y.x.test/")));
        assert_eq!(http.cookies(&url("https://x.test/in")), "a=1");
        // What would be something else as a header is none.
        assert!(!http.put_cookie(&Cookie { value: "1; Domain=test".into(), ..plain.clone() }, now));
        assert!(!http.put_cookie(&Cookie { value: "1\r\n".into(), ..plain.clone() }, now));
        assert!(http.put_cookie(&Cookie { expires: Some(1.0), ..plain }, now));
        assert_eq!(http.all_cookies().len(), 1);
        http.drop_cookies(|c| c.name == "b");
        assert!(http.all_cookies().is_empty());
    }
}
