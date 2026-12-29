//! E98-M5: the Fetch API and `XMLHttpRequest`. `fetch.js` builds `Headers`,
//! `Request`, `Response` (with the Body mixin), `fetch` and the
//! `AbortSignal` statics; `xhr.js` builds `XMLHttpRequest` on its internals.
//! This module evaluates both and gives them the natives they need: the
//! network request (through the borrowed `ResourceLoader`, see
//! [`loader_and_base`]), byte conversions and URL / origin helpers.
//!
//! A request to a server runs on a thread (E162-M2) and its answer comes as a task;
//! another one, or a synchronous XHR, runs when `fetch` / `send` is called, and the shims
//! deliver the result in a microtask (`fetch`) or a task (async XHR).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::Arc;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsString, JsValue, NativeFunction,
    Trace,
};
use starfish_net::fetch::{fetch, Credentials, FetchRequest, FetchResponse, Mode};
use starfish_net::{Redirect, Url};

use super::blob::{array_buffer, bytes_of};
use super::{loader_and_base, type_err, DomState};

const SHIM: &str = include_str!("fetch.js");

/// Install `fetch`, `Headers`, `Request`, `Response` and `XMLHttpRequest`.
/// A shim failure must not take the page's other globals down.
// shortcut: evaluated eagerly (~15 ms per script context); a lazy getter
// that evaluates on first use breaks the caller's bindings in Boa 0.21, so
// retry that after a Boa upgrade.
pub(crate) fn install(ctx: &mut Context) {
    if let Err(e) = try_install(ctx) {
        debug_assert!(false, "fetch shim failed: {e}");
    }
}

fn try_install(ctx: &mut Context) -> JsResult<()> {
    let natives: [(&str, super::NativeFn, usize); 9] = [
        ("request", request, 12),
        ("bytes", bytes, 1),
        ("encode", encode, 1),
        ("decode", decode, 2),
        ("resolve", resolve, 1),
        ("origin", origin, 1),
        ("streams", streams, 0),
        ("formEntries", super::formdata::entries, 2),
        ("customForms", super::custom_elements::forms, 0), // E154-M3
    ];
    let mut init = ObjectInitializer::new(ctx);
    for (name, f, len) in natives {
        init.function(NativeFunction::from_fn_ptr(f), JsString::from(name), len);
    }
    let private = super::private(init.context())?;
    init.property(js_string!("private"), private, Attribute::all());
    let policy = super::doc_state_shared(init.context())?.borrow().referrer_policy().to_string();
    init.property(js_string!("policy"), JsString::from(policy), Attribute::all()); // E198-M2
    let native: JsValue = init.build().into();
    let shim = ctx.eval_shared(SHIM)?;
    let shim = shim
        .as_callable()
        .ok_or_else(|| type_err("fetch shim is not a function"))?;
    let internals = shim.call(&JsValue::undefined(), std::slice::from_ref(&native), ctx)?;
    super::xhr::install(ctx, native, internals)
}

/// What `streams.js` returned, once evaluated in the realm.
#[derive(Trace, Finalize, JsData)]
struct Streams(JsObject);

/// E144-M4: `streams()`: evaluate `streams.js` (it takes some milliseconds, so
/// only for a page that uses a stream) and return its internals.
pub(crate) fn streams(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(s) = ctx.realm().host_defined().get::<Streams>() {
        return Ok(s.0.clone().into());
    }
    let shim = crate::frames::eval(ctx, include_str!("streams.js"))?;
    let shim = shim.as_callable().ok_or_else(|| type_err("not a function"))?;
    let private = super::private(ctx)?;
    let codec = super::compression::native(ctx);
    let api = shim.call(&JsValue::undefined(), &[private.into(), codec.into()], ctx)?;
    let api = api.as_object().ok_or_else(|| type_err("not an object"))?;
    ctx.realm().host_defined_mut().insert(Streams(api.clone()));
    Ok(api.into())
}

fn arg(args: &[JsValue], i: usize) -> JsValue {
    args.get(i).cloned().unwrap_or_default()
}

fn str_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    Ok(arg(args, i).to_string(ctx)?.to_std_string_escaped())
}

/// A byte string (every code unit ≤ U+00FF, checked by the shim) as chars.
fn byte_string(v: &JsValue, ctx: &mut Context) -> JsResult<String> {
    let s = v.to_string(ctx)?;
    Ok(s.to_vec()
        .into_iter()
        .map(|u| char::from(u as u8))
        .collect())
}

/// `request(method, url, headers, body, mode, credentials, redirect, referrer,
/// policy, integrity, streamed, done)`: send it by the rules of `starfish_net::fetch`
/// (E145-M1) and give what the page may see: `{ type, status, statusText,
/// headers: [[n, v]], body: ArrayBuffer or null, url, redirected }`, or a
/// `TypeError`. The arguments come from the page's realm: they say what it wants,
/// never what it may.
/// E162-M2: with a function `done`, it may give a function: the request is on its way, and
/// `done` is called in a task with the answer, or `null`, unless that function was called.
fn request(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let method = str_arg(args, 0, ctx)?;
    let url = Url::parse(&str_arg(args, 1, ctx)?).map_err(|e| type_err(&e.to_string()))?;
    let mut headers = Vec::new();
    if let Some(list) = arg(args, 2).as_object() {
        let len = list.get(js_string!("length"), ctx)?.to_length(ctx)?;
        for i in 0..len {
            let Some(pair) = list.get(i, ctx)?.as_object() else {
                continue;
            };
            let name = byte_string(&pair.get(0, ctx)?, ctx)?;
            let value = byte_string(&pair.get(1, ctx)?, ctx)?;
            headers.push((name, value));
        }
    }
    let body = match arg(args, 3) {
        b if b.is_null_or_undefined() => None,
        b => bytes_of(&b, ctx)?,
    };
    let mode = match str_arg(args, 4, ctx)?.as_str() {
        "same-origin" => Mode::SameOrigin,
        "no-cors" => Mode::NoCors,
        _ => Mode::Cors,
    };
    let credentials = Credentials::of(&str_arg(args, 5, ctx)?);
    let redirect = match str_arg(args, 6, ctx)?.as_str() {
        "error" => Redirect::Error,
        "manual" => Redirect::Manual,
        _ => Redirect::Follow,
    };
    let referrer = match str_arg(args, 7, ctx)?.as_str() {
        "no-referrer" => "about:blank".to_string(),
        r => r.to_string(), // `client`: the document's URL
    };
    let asked = url.clone();
    let req = FetchRequest {
        method,
        url,
        headers,
        body,
        streamed: arg(args, 10).to_boolean(),
        mode,
        credentials,
        redirect,
        referrer: Url::parse(&referrer).ok(),
        policy: str_arg(args, 8, ctx)?,
        integrity: str_arg(args, 9, ctx)?,
    };
    let failed = || type_err("Failed to fetch");
    let Some((loader, _)) = loader_and_base(ctx) else {
        return Err(failed());
    };
    let client = crate::frames::client(ctx);
    let req = match arg(args, 11).as_object() {
        Some(done) => {
            if !super::csp::allows_request(ctx, "connect-src", &asked, (&asked, false)) {
                return Err(failed());
            }
            let csp = super::csp::policies(ctx);
            let blocked = Arc::new(AtomicBool::new(false));
            let told = blocked.clone();
            let may = move |to: &Url, r| {
                let ok = csp.allows_script("connect-src", (to, r), None, false);
                told.store(!ok, Relaxed);
                ok
            };
            match starfish_net::fetch::fetch_later(loader, &client, req, may) {
                Ok(answer) => {
                    let dropped = Rc::new(Cell::new(false));
                    let flag = dropped.clone();
                    let later = Later { answer, blocked, asked, dropped, done: Some(done) };
                    crate::tasks::register(ctx, Box::new(later));
                    // SAFETY: it captures nothing the collector has to know of.
                    let drop = unsafe {
                        NativeFunction::from_closure(move |_, _, _| {
                            flag.set(true);
                            Ok(JsValue::undefined())
                        })
                    };
                    return Ok(drop.to_js_function(ctx.realm()).into());
                }
                Err(req) => *req,
            }
        }
        None => req,
    };
    let mut may = |to: &Url, r| super::csp::allows_request(ctx, "connect-src", &asked, (to, r));
    // Why it failed is not the page's to know.
    let res = fetch(loader, &client, req, &mut may).map_err(|_| failed())?;
    answer(res, ctx)
}

/// E162-M2: a request on its way.
struct Later {
    answer: Receiver<Result<FetchResponse, starfish_net::LoadError>>,
    /// The policy of the page did not let it go on.
    blocked: Arc<AtomicBool>,
    asked: Url,
    /// Nobody wants the answer any more.
    dropped: Rc<Cell<bool>>,
    /// `None`: it was called.
    done: Option<JsObject>,
}

impl crate::tasks::TaskSource for Later {
    fn poll(&mut self) -> Vec<crate::tasks::Task> {
        let res = match self.answer.try_recv() {
            Err(TryRecvError::Empty) => return Vec::new(),
            res => res.ok().and_then(Result::ok),
        };
        let Some(done) = self.done.take().filter(|_| !self.dropped.get()) else {
            return Vec::new();
        };
        let blocked = self.blocked.load(Relaxed).then(|| self.asked.clone());
        vec![Box::new(move |ctx| {
            if let Some(url) = blocked {
                super::csp::violation(ctx, None, "connect-src", url.as_str());
            }
            let res = res.and_then(|res| answer(res, ctx).ok()).unwrap_or(JsValue::null());
            if let Err(e) = done.call(&JsValue::undefined(), &[res], ctx) {
                super::script::record_throw(ctx, &e);
            }
        })]
    }

    fn is_live(&self) -> bool {
        self.done.is_some() && !self.dropped.get()
    }
}

/// What the page may see of `res`.
fn answer(res: FetchResponse, ctx: &mut Context) -> JsResult<JsValue> {
    let pairs: Vec<JsValue> = res
        .headers
        .iter()
        .map(|(n, v)| {
            let pair = [
                JsString::from(n.as_str()).into(),
                JsString::from(v.as_str()).into(),
            ];
            JsArray::from_iter(pair, ctx).into()
        })
        .collect();
    let headers = JsArray::from_iter(pairs, ctx);
    let body = match &res.body {
        Some(b) => array_buffer(b, ctx)?.into(),
        None => JsValue::null(),
    };
    let out = ObjectInitializer::new(ctx)
        .property(js_string!("type"), JsString::from(res.kind), Attribute::all())
        .property(js_string!("status"), res.status, Attribute::all())
        .property(
            js_string!("statusText"),
            JsString::from(res.status_text.as_str()),
            Attribute::all(),
        )
        .property(js_string!("headers"), headers, Attribute::all())
        .property(js_string!("body"), body, Attribute::all())
        .property(
            js_string!("url"),
            JsString::from(res.url.as_str()),
            Attribute::all(),
        )
        .property(js_string!("redirected"), res.redirected, Attribute::all())
        .build();
    Ok(out.into())
}

/// `bytes(v)`: a copy of a buffer source's or a blob's bytes as an
/// `ArrayBuffer`.
fn bytes(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let b = bytes_of(&arg(args, 0), ctx)?.ok_or_else(|| type_err("not a buffer source or Blob"))?;
    Ok(array_buffer(&b, ctx)?.into())
}

/// `encode(s)`: UTF-8 of `s` as a USVString (lone surrogates → U+FFFD).
fn encode(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let s = arg(args, 0).to_string(ctx)?.to_std_string_lossy();
    Ok(array_buffer(s.as_bytes(), ctx)?.into())
}

/// `decode(bytes, label?)`: text in the encoding `label` names (UTF-8 when
/// absent or unknown), a BOM winning (Encoding §6 "decode").
fn decode(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let b = bytes_of(&arg(args, 0), ctx)?.unwrap_or_default();
    let label = arg(args, 1);
    let enc = match label.is_null_or_undefined() {
        true => None,
        false => encoding_rs::Encoding::for_label(
            label.to_string(ctx)?.to_std_string_escaped().as_bytes(),
        ),
    };
    let enc = enc.unwrap_or(encoding_rs::UTF_8);
    // E198-M3: with a third argument a byte order mark is a character as any other.
    let text = match arg(args, 2).to_boolean() {
        true => enc.decode_without_bom_handling(&b).0,
        false => enc.decode(&b).0,
    };
    Ok(JsString::from(&*text).into())
}

/// `resolve(url)`: `url` parsed against the document base, or a TypeError.
fn resolve(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let input = arg(args, 0).to_string(ctx)?.to_std_string_lossy();
    let base = match ctx.realm().host_defined().get::<DomState>() {
        Some(state) => state.document_base(),
        None => return Err(type_err("no document")),
    };
    let url = base
        .join(&input)
        .map_err(|_| type_err(&format!("Invalid URL: {input}")))?;
    Ok(JsString::from(url.as_str()).into())
}

/// `origin(url?)`: the serialized origin of `url`, or of the document;
/// `"null"` for an opaque origin.
fn origin(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let origin = match arg(args, 0) {
        v if v.is_undefined() => crate::frames::client(ctx).serialized(),
        v => Url::parse(&v.to_string(ctx)?.to_std_string_escaped())
            .map_or("null".to_string(), |u| u.origin().ascii_serialization()),
    };
    Ok(JsString::from(origin).into())
}

#[cfg(test)]
mod e98_tests {
    use std::rc::Rc;

    use starfish_net::{RouterLoader, Url};

    /// Console output of `js` run at `file:///x/index.html` (asserting no
    /// script errors), lines joined with `|`.
    fn run(js: &str) -> String {
        let mut doc = starfish_html::parse(&format!("<script>{js}</script>"));
        let base = Url::parse("file:///x/index.html").unwrap();
        let loader = RouterLoader::new();
        let out = crate::run_scripts(&mut doc, &base, &loader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        let lines: Vec<String> = out.console.iter().map(|m| m.text.clone()).collect();
        lines.join("|")
    }

    /// Redirects `/a` to `/b` with a 307, and notes each request.
    #[derive(Default)]
    struct Redirects(std::cell::RefCell<Vec<String>>);

    impl starfish_net::ResourceLoader for Redirects {
        fn fetch(&self, url: &Url) -> Result<starfish_net::Resource, starfish_net::LoadError> {
            Err(starfish_net::LoadError::NotFound(url.clone()))
        }
        fn request(
            &self,
            req: &starfish_net::NetRequest,
        ) -> Result<starfish_net::NetResponse, starfish_net::LoadError> {
            self.0.borrow_mut().push(req.url.path().to_string());
            Ok(starfish_net::NetResponse {
                status: if req.url.path() == "/a" { 307 } else { 200 },
                status_text: String::new(),
                headers: vec![("location".into(), "/b".into())],
                body: Vec::new(),
                url: req.url.clone(),
                redirected: false,
            })
        }
    }

    /// Answers `data:` URLs, and notes other requests.
    #[derive(Default)]
    struct Data(std::cell::RefCell<Vec<String>>);

    impl starfish_net::ResourceLoader for Data {
        fn fetch(&self, url: &Url) -> Result<starfish_net::Resource, starfish_net::LoadError> {
            if url.scheme() == "data" {
                return starfish_net::DataLoader.fetch(url);
            }
            self.0.borrow_mut().push(url.to_string());
            Err(starfish_net::LoadError::NotFound(url.clone()))
        }
    }

    // E145-M7
    #[test]
    fn a_frame_in_a_secure_page_asks_for_no_mixed_content() {
        let asked = |page: &str| {
            let code = "<script>fetch('http://b.test/a').catch(() => 0)</script>";
            let html = format!(
                "<script>1</script><iframe src=\"data:text/html,{code}\"></iframe>\
                 <iframe sandbox=allow-scripts srcdoc=\"{code}\"></iframe>\
                 <iframe srcdoc=\"<iframe srcdoc='{}'></iframe>\"></iframe>",
                code.replace('\'', "&amp;quot;")
            );
            let (mut doc, loader) = (starfish_html::parse(&html), Data::default());
            let base = Url::parse(page).unwrap();
            crate::run_scripts(&mut doc, &base, &loader, Rc::new(Vec::new()), 800.0);
            loader.0.into_inner().len()
        };
        assert_eq!((asked("http://a.test/"), asked("https://a.test/")), (3, 0));
    }

    // E147-M8: Boa's own module loader would read it, relative to the process.
    #[test]
    fn a_bare_import_reads_no_file() {
        assert!(std::path::Path::new("src/dom/xhr.js").exists());
        let js = "import('src/dom/xhr.js').then(() => console.log('read'),\
                  (e) => console.log(e.name, e.message.includes('open')))";
        assert_eq!(run(js), "TypeError false");
    }

    // E144-M12
    #[test]
    fn a_streamed_body_is_sent_once() {
        let js = "(async () => {\
                  const all = [{ body: 'x' }, { body: 1 }, { body: 1, redirect: 'error' }];\
                  for (const init of all) {\
                  if (init.body === 1) { init.duplex = 'half';\
                    init.body = new ReadableStream({ start(c) { c.close(); } }); }\
                  await fetch('/a', { method: 'POST', ...init }).catch(() => {}); } })()";
        let mut doc = starfish_html::parse(&format!("<script>{js}</script>"));
        let (base, loader) = (Url::parse("http://h/x").unwrap(), Redirects::default());
        let out = crate::run_scripts(&mut doc, &base, &loader, Rc::new(Vec::new()), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        assert_eq!(*loader.0.borrow(), ["/a", "/b", "/a", "/a"]);
    }

    #[test]
    fn headers_sort_combine_and_guards() {
        let js = "const h = new Headers([['B', '2'], ['a', ' 1 '], ['b', '3'], ['Set-Cookie', 'x'], ['set-cookie', 'y']]);\
                  console.log(JSON.stringify([...h]), h.get('B'), h.has('A'), h.getSetCookie().length);\
                  h.set('b', '4'); h.delete('A'); console.log(JSON.stringify([...h.keys()]), h.get('b'));\
                  let e = ''; try { h.append('bad name', 'v'); } catch (x) { e += x.name; }\
                  try { h.append('ok', 'a\\nb'); } catch (x) { e += ' ' + x.name; } console.log(e);\
                  const r = new Request('x', {headers: {Cookie: 'c', 'X-Ok': '1'}});\
                  console.log(r.headers.has('cookie'), r.headers.get('x-ok'));\
                  const n = new Request('x', {mode: 'no-cors', headers: {'X-Custom': '1', Accept: 'text/html'}});\
                  console.log(n.headers.has('x-custom'), n.headers.get('accept'));\
                  try { Response.error().headers.set('a', 'b'); } catch (x) { console.log('immutable', x.name); }";
        assert_eq!(
            run(js),
            "[[\"a\",\"1\"],[\"b\",\"2, 3\"],[\"set-cookie\",\"x\"],[\"set-cookie\",\"y\"]] 2, 3 true 2\
             |[\"b\",\"set-cookie\",\"set-cookie\"] 4\
             |TypeError TypeError\
             |false 1\
             |false text/html\
             |immutable TypeError"
        );
    }

    #[test]
    fn request_init_and_clone() {
        let js = "const r = new Request('a/b?q#f', {method: 'post', body: 'hi', redirect: 'manual', cache: 'no-store', referrer: ''});\
                  console.log(r.method, r.url, r.mode, r.credentials, r.redirect, r.cache, r.referrer === '', r.signal instanceof AbortSignal);\
                  console.log(r.headers.get('content-type'), new Request('x', {method: 'patch'}).method);\
                  const c = r.clone(); c.text().then(t => console.log('clone', t, c.bodyUsed, r.bodyUsed));\
                  const e = []; for (const init of [{method: 'GET', body: 'x'}, {method: 'TRACE'}, {mode: 'navigate'}, {method: 'PUT', mode: 'no-cors'}, {credentials: 'bogus'}]) {\
                  try { new Request('x', init); e.push('ok'); } catch (x) { e.push(x.name); } } console.log(e.join());";
        assert_eq!(
            run(js),
            "POST file:///x/a/b?q#f cors same-origin manual no-store true true\
             |text/plain;charset=UTF-8 patch\
             |TypeError,TypeError,TypeError,TypeError,TypeError\
             |clone hi true false"
        );
    }

    #[test]
    fn response_body_mixin_and_statics() {
        let js = "const r = new Response('{\"a\":1}', {status: 201, statusText: 'Made', headers: {'Content-Type': 'Application/JSON'}});\
                  console.log(r.status, r.ok, r.statusText, r.type, r.url === '', r.bodyUsed);\
                  r.json().then(j => console.log('json', j.a, r.bodyUsed));\
                  r.text().catch(x => console.log('again', x.name));\
                  new Response(new Uint8Array([104, 105])).arrayBuffer().then(b => console.log('buf', b.byteLength));\
                  new Response('x', {headers: {'content-type': 'Text/Plain; Charset=UTF-8'}}).blob().then(b => console.log('blob', b.size, b.type));\
                  new Response(new URLSearchParams('a=1&b=2')).formData().then(f => console.log('form', f.get('b')));\
                  const fd = new FormData(); fd.append('k', 'v'); const m = new Response(fd);\
                  m.formData().then(f => console.log('multipart', f.get('k'), m.headers.get('content-type').startsWith('multipart/form-data; boundary=')));\
                  const e = Response.error(); console.log(e.type, e.status, e.body);\
                  const d = Response.redirect('/to', 301); console.log(d.status, d.headers.get('location'));\
                  Response.json({x: 2}).json().then(j => console.log('static json', j.x));\
                  const errs = []; for (const f of [() => new Response('', {status: 99}), () => new Response('b', {status: 204}), () => Response.redirect('/', 200)]) {\
                  try { f(); } catch (x) { errs.push(x.name); } } console.log(errs.join());";
        assert_eq!(
            run(js),
            "201 true Made default true false\
             |error 0 null\
             |301 file:///to\
             |RangeError,TypeError,RangeError\
             |json 1 true\
             |again TypeError\
             |buf 2\
             |blob 1 text/plain;charset=utf-8\
             |form 2\
             |multipart v true\
             |static json 2"
        );
    }

    #[test]
    fn fetch_request_abort_and_signals() {
        let js = "const req = new Request('data:text/plain,hello', {method: 'GET'});\
                  fetch(req).then(r => r.text()).then(t => console.log('req', t));\
                  fetch('data:text/plain,x', {signal: AbortSignal.abort()}).catch(e => console.log('aborted', e.name));\
                  const c = new AbortController(); c.abort('why'); fetch('data:,x', {signal: c.signal}).catch(e => console.log('reason', e));\
                  const s = AbortSignal.timeout(5); s.onabort = () => console.log('timeout', s.reason.name);\
                  try { AbortSignal.abort().throwIfAborted(); } catch (e) { console.log('thrown', e.name); }\
                  const any = AbortSignal.any([new AbortController().signal, c.signal]); console.log('any', any.aborted, any.reason);\
                  fetch('bogus://x').catch(e => console.log('network', e.name));";
        assert_eq!(
            run(js),
            "thrown AbortError|any true why|aborted AbortError|reason why|network TypeError|req hello|timeout TimeoutError"
        );
    }

    #[test]
    fn xhr_response_types_and_events() {
        let js = "const log = [];\
                  const x = new XMLHttpRequest();\
                  for (const t of ['loadstart', 'progress', 'load', 'loadend']) x.addEventListener(t, e => log.push(t + ':' + e.loaded));\
                  x.onreadystatechange = () => log.push('rs' + x.readyState);\
                  x.open('GET', 'data:application/json,%7B%22a%22%3A3%7D'); x.responseType = 'json'; x.send();\
                  log.push('sent:' + x.readyState);\
                  x.onloadend = () => console.log(log.join(), x.response.a, x.status, x.getAllResponseHeaders().trim());\
                  const b = new XMLHttpRequest(); b.open('GET', 'data:text/plain,abc', false); b.send();\
                  console.log('sync', b.readyState, b.responseText, b.response);\
                  const a = new XMLHttpRequest(); a.open('GET', 'data:text/plain,abc'); a.responseType = 'arraybuffer';\
                  a.onload = () => console.log('ab', a.response.byteLength, a.response === a.response);\
                  a.send();\
                  const k = new XMLHttpRequest(); k.open('GET', 'data:text/plain,abc'); k.responseType = 'blob';\
                  k.onload = () => console.log('blob', k.response.size, k.response.type); k.send();\
                  const z = new XMLHttpRequest(); z.open('GET', 'data:,x'); z.onabort = () => console.log('abort', z.readyState); z.send(); z.abort();\
                  console.log('after abort', z.readyState);\
                  try { b.responseType = 'json'; } catch (e) { console.log('late', e.name); }";
        assert_eq!(
            run(js),
            "sync 4 abc abc\
             |abort 4\
             |after abort 0\
             |late InvalidStateError\
             |rs1,loadstart:0,sent:1,rs2,rs3,progress:7,rs4,load:7,loadend:7 3 200 content-type: application/json\
             |ab 3 true\
             |blob 3 text/plain"
        );
    }

    #[test]
    fn formdata_iterates_live() {
        let js = "const fd = new FormData(); fd.append('a', '1'); fd.append('b', '2'); fd.append('c', '3');\
                  const seen = []; for (const [k, v] of fd) { seen.push(k + v); fd.delete('b'); }\
                  fd.forEach((v, k) => seen.push(k)); console.log(seen.join(), [...fd.keys()].join());\
                  try { new FormData(null); } catch (e) { console.log('ctor', e.name); }\
                  try { fd.append('n', 'v', 'file.txt'); } catch (e) { console.log('filename', e.name); }";
        assert_eq!(run(js), "a1,c3,a,c a,c|ctor TypeError|filename TypeError");
    }
}
