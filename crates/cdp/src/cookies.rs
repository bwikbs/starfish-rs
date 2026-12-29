//! E186-M1: the cookies of a tab or a browser context: `Network.getCookies` and the like,
//! `Storage.getCookies` and the like.

use serde_json::{json, Value as Json};
use starfish::{Cookie, RouterLoader, Url};

use crate::browser::{failed, text, Answer, BAD_PARAMS};
use crate::page::now;

/// `None`: no method about cookies. `page`: what the tab shows.
pub(crate) fn method(loader: &RouterLoader, page: Option<&Url>, method: &str, params: &Json) -> Option<Answer> {
    Some(match method {
        "Network.getCookies" => {
            let urls = params["urls"].as_array();
            let named = urls.map(|all| all.iter().filter_map(|u| Url::parse(u.as_str()?).ok()).collect::<Vec<_>>());
            // shortcut: those of the page, not of its frames; ask for their URLs, too, when a
            // client misses them.
            let urls = named.unwrap_or_else(|| page.cloned().into_iter().collect());
            shown(loader.all_cookies().iter().filter(|c| urls.iter().any(|u| c.is_for(u))))
        }
        "Network.getAllCookies" | "Storage.getCookies" => shown(loader.all_cookies().iter()),
        "Network.setCookie" => cookie(params).map(|c| json!({ "success": loader.put_cookie(&c, now()) })),
        "Network.setCookies" | "Storage.setCookies" => put_all(loader, params),
        "Network.deleteCookies" => delete(loader, params),
        "Network.clearBrowserCookies" | "Storage.clearCookies" => {
            loader.drop_cookies(|_| true);
            Ok(json!({}))
        }
        _ => return None,
    })
}

fn put_all(loader: &RouterLoader, params: &Json) -> Answer {
    // First look at them all: either each is set or none.
    let all = params["cookies"].as_array().into_iter().flatten().map(cookie).collect::<Result<Vec<_>, _>>()?;
    for c in &all {
        if !loader.put_cookie(c, now()) {
            return failed(format!("Invalid cookie fields: {}", c.name));
        }
    }
    Ok(json!({}))
}

fn delete(loader: &RouterLoader, params: &Json) -> Answer {
    let name = text(params, "name")?;
    let url = params["url"].as_str().and_then(|u| Url::parse(u).ok());
    let (domain, path) = (params["domain"].as_str(), params["path"].as_str());
    if url.is_none() && domain.is_none() {
        return Err((BAD_PARAMS, "At least one of the url and domain needs to be specified".into()));
    }
    let bare = |d: &str| d.trim_start_matches('.').to_string();
    loader.drop_cookies(|c| {
        c.name == name
            && domain.is_none_or(|d| bare(d) == bare(&c.domain))
            && path.is_none_or(|p| p == c.path)
            // (A path that is named is looked for whatever the URL's is.)
            && url.as_ref().is_none_or(|u| {
                let mut u = u.clone();
                if path.is_some() {
                    u.set_path(&c.path);
                }
                c.is_for(&u)
            })
    });
    Ok(json!({}))
}

/// A `Network.CookieParam`.
fn cookie(params: &Json) -> Result<Cookie, (i64, String)> {
    let url = params["url"].as_str().and_then(|u| Url::parse(u).ok());
    let host = || url.as_ref().and_then(|u| u.host_str()).map(String::from);
    let Some(domain) = params["domain"].as_str().filter(|d| !d.is_empty()).map(str::to_ascii_lowercase).or_else(host) else {
        return Err((BAD_PARAMS, "At least one of the url or domain needs to be specified".into()));
    };
    Ok(Cookie {
        name: text(params, "name")?.into(),
        value: text(params, "value")?.into(),
        domain,
        path: params["path"].as_str().filter(|p| p.starts_with('/')).unwrap_or("/").into(),
        expires: params["expires"].as_f64().filter(|at| *at >= 0.0),
        secure: params["secure"] == true,
        http_only: params["httpOnly"] == true,
        same_site: params["sameSite"].as_str().map(String::from),
    })
}

fn shown<'a>(cookies: impl Iterator<Item = &'a Cookie>) -> Answer {
    let one = |c: &Cookie| {
        let mut out = json!({
            "name": c.name, "value": c.value, "domain": c.domain, "path": c.path,
            "expires": c.expires.unwrap_or(-1.0), "size": c.name.len() + c.value.len(),
            "httpOnly": c.http_only, "secure": c.secure, "session": c.expires.is_none(),
            "priority": "Medium", "sameParty": false, "sourcePort": -1,
            "sourceScheme": if c.secure { "Secure" } else { "Unset" },
        });
        if let Some(s) = &c.same_site {
            out["sameSite"] = s.as_str().into();
        }
        out
    };
    Ok(json!({ "cookies": cookies.map(one).collect::<Vec<_>>() }))
}
