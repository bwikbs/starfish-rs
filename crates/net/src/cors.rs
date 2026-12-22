//! E143-M10: a GET in the mode `cors` or `same-origin` (Fetch §4.3 to §4.5) for
//! what an element loads: an image with `crossorigin`, a text track.

use url::Url;

use crate::loader::{NetRequest, NetResponse, Redirect, ResourceLoader};

/// Who asks, and how.
pub struct CorsRequest<'a> {
    /// The document's origin, serialized (`null`: an opaque one), and its URL.
    pub origin: &'a str,
    pub page: &'a Url,
    /// `None`: only the document's own origin. Else other servers may be asked,
    /// with cookies (`Some(true)`) or without.
    pub cors: Option<bool>,
}

const MAX_REDIRECTS: usize = 20;

/// The response of `url` if the document may read it: each server on the way that
/// is of another origin has to agree. `allowed` is asked about each URL (a policy).
pub fn fetch_cors(
    loader: &dyn ResourceLoader,
    url: &Url,
    ask: &CorsRequest<'_>,
    allowed: &mut dyn FnMut(&Url) -> bool,
) -> Option<NetResponse> {
    let mut url = url.clone();
    // Once another origin was asked every answer has to agree.
    let (mut crossed, mut origin) = (false, ask.origin);
    for _ in 0..=MAX_REDIRECTS {
        if !matches!(url.scheme(), "http" | "https") || !allowed(&url) {
            return None;
        }
        let here = url.origin().ascii_serialization();
        crossed |= here != ask.origin;
        if crossed && ask.cors.is_none() {
            return None;
        }
        let cookies = ask.cors == Some(true);
        let named = crossed.then(|| ("Origin".to_string(), origin.to_string()));
        let res = loader.request(&NetRequest {
            method: "GET".into(),
            url: url.clone(),
            headers: named.into_iter().collect(),
            body: None,
            credentials: cookies || !crossed,
            redirect: Redirect::Manual,
            site: Some(ask.page.clone()),
        });
        let res = res.ok()?;
        if crossed && !agrees(&res.headers, origin, cookies) {
            return None;
        }
        let to = res.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case("location"));
        let Some((_, to)) = to.filter(|_| matches!(res.status, 301 | 302 | 303 | 307 | 308)) else {
            return (200..300).contains(&res.status).then_some(res);
        };
        let next = url.join(to).ok()?;
        let elsewhere = next.origin() != url.origin();
        if !(next.username().is_empty() && next.password().is_none()) && (crossed || elsewhere) {
            return None;
        }
        if crossed && elsewhere {
            origin = "null"; // two servers of others: neither learns who asks
        }
        url = next;
    }
    None
}

/// The CORS check (Fetch §4.9).
fn agrees(headers: &[(String, String)], origin: &str, cookies: bool) -> bool {
    let only = |name: &str| {
        let mut all = headers.iter().filter(|(n, _)| n.eq_ignore_ascii_case(name));
        all.next().filter(|_| all.next().is_none()).map(|(_, v)| v.trim())
    };
    match only("access-control-allow-origin") {
        Some("*") => !cookies,
        Some(o) if o == origin => {
            !cookies || only("access-control-allow-credentials") == Some("true")
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::{LoadError, Resource};
    use std::cell::RefCell;

    /// Path to (`Location`, `Access-Control-Allow-Origin`); notes what was asked.
    struct Site(Vec<(&'static str, &'static str, &'static str)>, RefCell<Vec<String>>);

    impl ResourceLoader for Site {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            Err(LoadError::NotFound(url.clone()))
        }
        fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
            let origin = req.headers.first().map_or("-", |(_, v)| v.as_str());
            self.1.borrow_mut().push(format!("{} {origin} {}", req.url, req.credentials));
            let (_, to, allow) = self.0.iter().find(|r| r.0 == req.url.as_str()).unwrap();
            let mut headers = Vec::new();
            for (n, v) in [("location", to), ("access-control-allow-origin", allow)] {
                headers.extend((!v.is_empty()).then(|| (n.to_string(), v.to_string())));
            }
            Ok(NetResponse {
                status: if to.is_empty() { 200 } else { 302 },
                status_text: String::new(),
                headers,
                body: Vec::new(),
                url: req.url.clone(),
                redirected: false,
            })
        }
    }

    #[test]
    fn each_server_on_the_way_has_to_agree() {
        let page = Url::parse("http://own/p").unwrap();
        let ask = |routes: &[_], cors| {
            let site = Site(routes.to_vec(), RefCell::default());
            let ask = CorsRequest { origin: "http://own", page: &page, cors };
            let url = Url::parse(routes[0].0).unwrap();
            let ok = fetch_cors(&site, &url, &ask, &mut |u| u.path() != "/no").is_some();
            (ok, site.1.into_inner().join(", "))
        };
        let own = ("http://own/a", "http://b/a", "");
        let end = ("http://b/a", "", "*");
        // The document's own server redirects to one that agrees.
        let asked = "http://own/a - true, http://b/a http://own false";
        assert_eq!(ask(&[own, end], Some(false)), (true, asked.into()));
        assert!(!ask(&[own, end], None).0, "same-origin");
        assert!(!ask(&[own, end], Some(true)).0, "`*` is not for cookies");
        assert!(!ask(&[own, ("http://b/a", "", "")], Some(false)).0);
        // One that does not, though the last one does.
        assert!(!ask(&[("http://c/", "http://b/a", ""), end], Some(false)).0);
        // Two servers of others; the second is not told who asks.
        let (ok, asked) = ask(&[("http://c/", "http://b/a", "*"), end], Some(false));
        assert!(ok && asked.ends_with("http://b/a null false"), "{asked}");
        // The policy is asked about each; a loop ends.
        assert!(!ask(&[("http://own/a", "http://own/no", "")], Some(false)).0);
        assert!(!ask(&[("http://own/a", "http://own/a", "")], Some(false)).0);
        assert!(ask(&[("http://own/a", "", "")], None).0);
    }
}
