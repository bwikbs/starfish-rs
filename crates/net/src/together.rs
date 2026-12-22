//! E147-M2: requests that each follow rules of their own, sent at the same time.

use std::cell::RefCell;

use url::Url;

use crate::loader::{LoadError, NetRequest, NetResponse, Resource, ResourceLoader};

/// What stands in for the loader of one of them.
struct Ahead<'a> {
    loader: &'a dyn ResourceLoader,
    /// While they are asked what they want: its first request is noted, not sent.
    asked: Option<&'a RefCell<Vec<NetRequest>>>,
    /// Then: the answer to that request.
    answer: RefCell<Option<Result<NetResponse, LoadError>>>,
}

impl ResourceLoader for Ahead<'_> {
    fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
        match self.asked {
            Some(_) => Err(LoadError::NotFound(url.clone())),
            None => self.loader.fetch(url),
        }
    }

    fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
        if let Some(asked) = self.asked {
            asked.borrow_mut().push(req.clone());
            return Err(LoadError::NotFound(req.url.clone()));
        }
        self.answer.take().unwrap_or_else(|| self.loader.request(req))
    }
}

/// `one(i, loader, true)` for each `i` below `count`; the first request each of them
/// makes is sent together with those of the others, where `loader` can. To know them,
/// `one(i, loader, false)` is called before with a loader that fails: it has to ask for
/// the same then, and to change nothing.
pub fn together<T>(
    loader: &dyn ResourceLoader,
    count: usize,
    one: impl Fn(usize, &dyn ResourceLoader, bool) -> T,
) -> Vec<T> {
    if count < 2 {
        return (0..count).map(|i| one(i, loader, true)).collect();
    }
    let asked = RefCell::default();
    let mut owner = Vec::new();
    for i in 0..count {
        let ahead = Ahead { loader, asked: Some(&asked), answer: RefCell::default() };
        one(i, &ahead, false);
        // It was told of a failure, so it asked once at most; if not, only for its first.
        asked.borrow_mut().truncate(owner.len() + 1);
        if asked.borrow().len() > owner.len() {
            owner.push(i);
        }
    }
    let mut answers = owner.into_iter().zip(loader.request_many(&asked.take())).peekable();
    let run = |i| {
        let answer = answers.next_if(|(owner, _)| *owner == i).map(|(_, res)| res);
        one(i, &Ahead { loader, asked: None, answer: RefCell::new(answer) }, true)
    };
    (0..count).map(run).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loader::Redirect;

    /// Notes what was sent, together or alone; `/r` redirects to `/x`.
    struct Site(RefCell<Vec<String>>);

    impl ResourceLoader for Site {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            Err(LoadError::NotFound(url.clone()))
        }
        fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
            self.0.borrow_mut().push(req.url.path().into());
            Ok(NetResponse {
                status: if req.url.path() == "/r" { 302 } else { 200 },
                status_text: String::new(),
                headers: Vec::new(),
                body: req.url.path().into(),
                url: req.url.clone(),
                redirected: false,
            })
        }
        fn request_many(&self, reqs: &[NetRequest]) -> Vec<Result<NetResponse, LoadError>> {
            self.0.borrow_mut().push(format!("{}:", reqs.len()));
            reqs.iter().map(|r| self.request(r)).collect()
        }
    }

    #[test]
    fn first_requests_go_together() {
        let site = Site(RefCell::default());
        let paths = ["/a", "none", "/r", "/b"];
        let got = together(&site, paths.len(), |i, loader, _| {
            let get = |path: &str| {
                let url = Url::parse("http://h").unwrap().join(path).unwrap();
                loader.request(&NetRequest {
                    method: "GET".into(),
                    url,
                    headers: Vec::new(),
                    body: None,
                    credentials: false,
                    redirect: Redirect::Manual,
                    site: None,
                })
            };
            if paths[i] == "none" {
                return "-".to_string();
            }
            let res = get(paths[i]).ok();
            let on = res.as_ref().is_some_and(|r| r.status == 302);
            let res = if on { get("/x").ok() } else { res };
            res.map_or("failed".into(), |r| String::from_utf8(r.body).unwrap())
        });
        assert_eq!(got, ["/a", "-", "/x", "/b"]);
        assert_eq!(*site.0.borrow(), ["3:", "/a", "/r", "/b", "/x"]);
    }
}
