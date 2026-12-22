//! E8-M3, E147-M6: `URL` / `URLSearchParams` (URL §6) — native classes over the `url`
//! crate, whose `quirks` are the getters and setters of the standard. A `URL` and its
//! `searchParams` follow each other. The iterators of the params are in html.js.

use std::cell::RefCell;

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::object::builtins::JsArray;
use boa_engine::property::PropertyKey;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsObject, JsResult, JsString, JsSymbol,
    JsValue, NativeFunction, Trace,
};
use starfish_net::{quirks, Url};

use super::{accessor, method, type_err};

// --- URL ---

/// A parsed WHATWG URL.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct UrlClass {
    #[unsafe_ignore_trace]
    url: RefCell<Url>,
    /// Its `searchParams`, once asked for.
    params: boa_gc::GcRefCell<Option<JsObject>>,
}

/// Argument `i` as a USVString.
fn usv(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<String> {
    Ok(args.get(i).cloned().unwrap_or_default().to_string(ctx)?.to_std_string_lossy())
}

fn parse(args: &[JsValue], ctx: &mut Context) -> JsResult<Result<Url, String>> {
    let input = usv(args, 0, ctx)?;
    let base = match args.get(1) {
        Some(v) if !v.is_undefined() => match Url::parse(&usv(args, 1, ctx)?) {
            Ok(base) => Some(base),
            Err(e) => return Ok(Err(format!("Invalid base URL: {e}"))),
        },
        _ => None,
    };
    let url = Url::options().base_url(base.as_ref()).parse(&input);
    Ok(url.map_err(|e| format!("Invalid URL: {e}")))
}

impl Class for UrlClass {
    const NAME: &'static str = "URL";
    const LENGTH: usize = 1;

    fn data_constructor(_nt: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<Self> {
        let url = parse(args, ctx)?.map_err(|why| type_err(&why))?;
        Ok(UrlClass { url: url.into(), params: Default::default() })
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        for (name, get, set) in PARTS {
            accessor(class, name, get, set);
        }
        accessor(class, "searchParams", get_search_params, None);
        method(class, "toString", 0, get_href);
        method(class, "toJSON", 0, get_href);
        for (name, f) in [("canParse", can_parse as super::NativeFn), ("parse", parse_static)] {
            class.static_method(js_string!(name), 1, NativeFunction::from_fn_ptr(f));
        }
        // E98-M4
        for (name, f) in [
            ("createObjectURL", create_object_url as super::NativeFn),
            ("revokeObjectURL", revoke_object_url),
        ] {
            class.static_method(js_string!(name), 1, NativeFunction::from_fn_ptr(f));
        }
        Ok(())
    }
}

/// E98-M4: `URL.createObjectURL(blob)` — `blob:<document origin>/<uuid>`
/// (File API §8.3.1), registered in the `starfish_net` blob-URL store that
/// the page loader, `fetch` and XHR read.
fn create_object_url(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let data = args
        .first()
        .and_then(super::blob::blob_data)
        .ok_or_else(|| type_err("createObjectURL: parameter 1 is not of type 'Blob'"))?;
    let origin = ctx
        .realm()
        .host_defined()
        .get::<super::DomState>()
        .map(|s| s.current_url.borrow().origin().ascii_serialization())
        .unwrap_or_else(|| "null".to_string());
    let uuid = crate::globals::random_uuid(&JsValue::undefined(), &[], ctx)?;
    let uuid = uuid.to_string(ctx)?.to_std_string_escaped();
    let url = format!("blob:{origin}/{uuid}");
    starfish_net::register_blob_url(&url, &data.bytes, &data.mime);
    Ok(JsString::from(url).into())
}

/// E98-M4: `URL.revokeObjectURL(url)`; an unknown URL is ignored.
// shortcut: no same-origin check (§8.3.2 step 3); every URL here is ours.
fn revoke_object_url(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if args.is_empty() {
        return Err(type_err("revokeObjectURL: 1 argument required"));
    }
    starfish_net::revoke_blob_url(&usv(args, 0, ctx)?);
    Ok(JsValue::undefined())
}

/// `URL.canParse(url, base)`.
fn can_parse(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    Ok(parse(args, ctx)?.is_ok().into())
}

/// `URL.parse(url, base)`: `null` for an invalid one.
fn parse_static(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Ok(url) = parse(args, ctx)? else {
        return Ok(JsValue::null());
    };
    let url = UrlClass { url: url.into(), params: Default::default() };
    Ok(UrlClass::from_data(url, ctx)?.into())
}

/// Run `f` with `this`'s `UrlClass`, throwing `TypeError` otherwise.
fn with_url<R>(this: &JsValue, f: impl FnOnce(&UrlClass) -> R) -> JsResult<R> {
    let object = this.as_object();
    let data = object.as_ref().and_then(|o| o.downcast_ref::<UrlClass>());
    data.map(|url| f(&url)).ok_or_else(|| type_err("not a URL"))
}

fn part(this: &JsValue, f: impl FnOnce(&Url) -> String) -> JsResult<JsValue> {
    with_url(this, |u| JsString::from(f(&u.url.borrow())).into())
}

type Set = fn(&mut Url, &str) -> Result<(), ()>;

/// A setter; the params follow the query.
fn put(this: &JsValue, args: &[JsValue], ctx: &mut Context, set: Set) -> JsResult<JsValue> {
    let value = usv(args, 0, ctx)?;
    let ok = with_url(this, |u| {
        let ok = set(&mut u.url.borrow_mut(), &value).is_ok(); // a bad value changes nothing
        let params = u.params.borrow();
        if let Some(params) = params.as_ref().and_then(|p| p.downcast_ref::<UrlSearchParams>()) {
            *params.pairs.borrow_mut() = parse_query(u.url.borrow().query().unwrap_or_default());
        }
        ok
    })?;
    Ok(ok.into())
}

macro_rules! setter {
    ($set:expr) => {
        Some(|this, args, ctx| put(this, args, ctx, $set).map(|_| JsValue::undefined()))
    };
}

type Part = (&'static str, super::NativeFn, Option<super::NativeFn>);

const PARTS: [Part; 11] = [
    ("href", get_href, Some(set_href)),
    ("origin", |t, _, _| part(t, quirks::origin), None),
    ("protocol", |t, _, _| part(t, |u| quirks::protocol(u).into()), setter!(quirks::set_protocol)),
    ("username", |t, _, _| part(t, |u| quirks::username(u).into()), setter!(quirks::set_username)),
    ("password", |t, _, _| part(t, |u| quirks::password(u).into()), setter!(quirks::set_password)),
    ("host", |t, _, _| part(t, |u| quirks::host(u).into()), setter!(quirks::set_host)),
    ("hostname", |t, _, _| part(t, |u| quirks::hostname(u).into()), setter!(quirks::set_hostname)),
    ("port", |t, _, _| part(t, |u| quirks::port(u).into()), setter!(quirks::set_port)),
    (
        "pathname",
        |t, _, _| part(t, |u| quirks::pathname(u).into()),
        setter!(|u, v| {
            quirks::set_pathname(u, v);
            Ok(())
        }),
    ),
    (
        "search",
        |t, _, _| part(t, |u| quirks::search(u).into()),
        setter!(|u, v| {
            quirks::set_search(u, v);
            Ok(())
        }),
    ),
    (
        "hash",
        |t, _, _| part(t, |u| quirks::hash(u).into()),
        setter!(|u, v| {
            quirks::set_hash(u, v);
            Ok(())
        }),
    ),
];

fn get_href(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    part(this, |u| u.to_string())
}

fn set_href(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let ok = put(this, args, ctx, |u, v| quirks::set_href(u, v).map_err(|_| ()))?;
    ok.to_boolean().then(JsValue::undefined).ok_or_else(|| type_err("Invalid URL"))
}

/// `searchParams`: one object, which follows the URL and which the URL follows.
fn get_search_params(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(params) = with_url(this, |u| u.params.borrow().clone())? {
        return Ok(params.into());
    }
    let query = with_url(this, |u| u.url.borrow().query().unwrap_or("").to_string())?;
    let params = UrlSearchParams { pairs: parse_query(&query).into(), url: this.as_object() };
    let params = UrlSearchParams::from_data(params, ctx)?;
    with_url(this, |u| *u.params.borrow_mut() = Some(params.clone()))?;
    Ok(params.into())
}

// --- URLSearchParams ---

/// Ordered `(name, value)` query pairs.
#[derive(Trace, Finalize, JsData, Default)]
pub(crate) struct UrlSearchParams {
    #[unsafe_ignore_trace]
    pairs: RefCell<Vec<(String, String)>>,
    /// The `URL` they are the `searchParams` of.
    url: Option<JsObject>,
}

/// What iterating over `object` gives, if it can be.
fn items(object: &JsObject, ctx: &mut Context) -> JsResult<Option<Vec<JsValue>>> {
    let iterator = object.get(JsSymbol::iterator(), ctx)?;
    if iterator.is_null_or_undefined() {
        return Ok(None);
    }
    let bad = || type_err("not iterable");
    let iterator = iterator.as_callable().ok_or_else(bad)?;
    let iterator = iterator.call(&object.clone().into(), &[], ctx)?.as_object().ok_or_else(bad)?;
    let next = iterator.get(js_string!("next"), ctx)?.as_callable().ok_or_else(bad)?;
    let mut out = Vec::new();
    loop {
        let item = next.call(&iterator.clone().into(), &[], ctx)?.as_object().ok_or_else(bad)?;
        if item.get(js_string!("done"), ctx)?.to_boolean() {
            return Ok(Some(out));
        }
        out.push(item.get(js_string!("value"), ctx)?);
    }
}

/// The pairs `new URLSearchParams(init)` starts with, of a sequence or a record.
fn pairs_of(init: &JsObject, ctx: &mut Context) -> JsResult<Vec<(String, String)>> {
    let mut out: Vec<(String, String)> = Vec::new();
    if let Some(list) = items(init, ctx)? {
        for pair in list {
            let pair = pair.as_object().map(|pair| items(&pair, ctx)).transpose()?.flatten();
            let pair = pair.filter(|p| p.len() == 2);
            let pair = pair.ok_or_else(|| type_err("each item has to be a pair"))?;
            out.push((usv(&pair, 0, ctx)?, usv(&pair, 1, ctx)?));
        }
        return Ok(out);
    }
    for key in init.own_property_keys(ctx)? {
        let own = |k: &PropertyKey| !matches!(k, PropertyKey::Symbol(_));
        let shown = init.borrow().properties().get(&key).and_then(|d| d.enumerable());
        if !own(&key) || shown == Some(false) {
            continue;
        }
        let value = init.get(key.clone(), ctx)?;
        let (name, value) = (usv(&[key.into()], 0, ctx)?, usv(&[value], 0, ctx)?);
        match out.iter_mut().find(|(n, _)| *n == name) {
            Some(pair) => pair.1 = value,
            None => out.push((name, value)),
        }
    }
    Ok(out)
}

impl Class for UrlSearchParams {
    const NAME: &'static str = "URLSearchParams";
    const LENGTH: usize = 0;

    fn data_constructor(_nt: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<Self> {
        let init = args.first().cloned().unwrap_or_default();
        let pairs = match init.as_object() {
            Some(init) => pairs_of(&init, ctx)?,
            None if init.is_undefined() => Vec::new(),
            None => {
                let text = usv(args, 0, ctx)?;
                parse_query(text.strip_prefix('?').unwrap_or(&text))
            },
        };
        Ok(UrlSearchParams { pairs: pairs.into(), url: None })
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        method(class, "get", 1, usp_get);
        method(class, "getAll", 1, usp_get_all);
        method(class, "has", 1, usp_has);
        method(class, "set", 2, usp_set);
        method(class, "append", 2, usp_append);
        method(class, "delete", 1, usp_delete);
        method(class, "toString", 0, usp_to_string);
        method(class, "forEach", 1, usp_for_each);
        method(class, "sort", 0, usp_sort);
        accessor(class, "size", usp_size, None);
        Ok(())
    }
}

/// Parse `"a=1&b=2"` into ordered `(name, value)` pairs
/// via a throwaway URL (so percent-decoding + `+`→space matches the platform,
/// no new dep).
fn parse_query(q: &str) -> Vec<(String, String)> {
    if q.is_empty() {
        return Vec::new();
    }
    match Url::parse(&format!("http://x/?{}", q.replace('#', "%23"))) {
        Ok(u) => u
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// Serialize ordered pairs back to `application/x-www-form-urlencoded` via a
/// throwaway URL (matching the platform's encoding).
fn serialize_pairs(pairs: &[(String, String)]) -> String {
    if pairs.is_empty() {
        return String::new();
    }
    let mut u = match Url::parse("http://x/") {
        Ok(u) => u,
        Err(_) => return String::new(),
    };
    u.query_pairs_mut().clear().extend_pairs(pairs.iter());
    u.query().unwrap_or("").to_string()
}

fn with_usp<R>(this: &JsValue, f: impl FnOnce(&UrlSearchParams) -> R) -> JsResult<R> {
    let object = this.as_object();
    let data = object.as_ref().and_then(|o| o.downcast_ref::<UrlSearchParams>());
    data.map(|p| f(&p)).ok_or_else(|| type_err("not a URLSearchParams"))
}

/// Change the pairs; the URL they are of follows.
fn change(this: &JsValue, f: impl FnOnce(&mut Vec<(String, String)>)) -> JsResult<JsValue> {
    with_usp(this, |p| {
        f(&mut p.pairs.borrow_mut());
        if let Some(url) = p.url.as_ref().and_then(|u| u.downcast_ref::<UrlClass>()) {
            let query = serialize_pairs(&p.pairs.borrow());
            url.url.borrow_mut().set_query(Some(query.as_str()).filter(|q| !q.is_empty()));
        }
        JsValue::undefined()
    })
}

/// The name, and the value if one is given, that `has` and `delete` look for.
fn wanted(
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<impl Fn(&(String, String)) -> bool + use<>> {
    let name = usv(args, 0, ctx)?;
    let given = args.get(1).is_some_and(|v| !v.is_undefined());
    let value = given.then(|| usv(args, 1, ctx)).transpose()?;
    Ok(move |(n, v): &(String, String)| *n == name && value.as_ref().is_none_or(|w| w == v))
}

fn needs(args: &[JsValue], count: usize) -> JsResult<()> {
    let enough = args.len() >= count;
    enough.then_some(()).ok_or_else(|| type_err("not enough arguments"))
}

fn usp_get(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    needs(args, 1)?;
    let name = usv(args, 0, ctx)?;
    with_usp(this, |p| match p.pairs.borrow().iter().find(|(k, _)| *k == name) {
        Some((_, v)) => JsString::from(v.as_str()).into(),
        None => JsValue::null(),
    })
}

fn usp_get_all(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    needs(args, 1)?;
    let name = usv(args, 0, ctx)?;
    let values: Vec<JsValue> = with_usp(this, |p| {
        let pairs = p.pairs.borrow();
        let found = pairs.iter().filter(|(k, _)| *k == name);
        found.map(|(_, v)| JsString::from(v.as_str()).into()).collect()
    })?;
    Ok(JsArray::from_iter(values, ctx).into())
}

fn usp_has(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    needs(args, 1)?;
    let is = wanted(args, ctx)?;
    with_usp(this, |p| p.pairs.borrow().iter().any(is).into())
}

/// The first pair of the name gets the value, the others go.
fn usp_set(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    needs(args, 2)?;
    let (name, value) = (usv(args, 0, ctx)?, usv(args, 1, ctx)?);
    change(this, |pairs| {
        let at = pairs.iter().position(|(k, _)| *k == name).unwrap_or(pairs.len());
        let rest = pairs.split_off(at);
        let rest: Vec<_> = rest.into_iter().filter(|(k, _)| *k != name).collect();
        pairs.push((name, value));
        pairs.extend(rest);
    })
}

fn usp_append(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    needs(args, 2)?;
    let pair = (usv(args, 0, ctx)?, usv(args, 1, ctx)?);
    change(this, |pairs| pairs.push(pair))
}

fn usp_delete(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    needs(args, 1)?;
    let is = wanted(args, ctx)?;
    change(this, |pairs| pairs.retain(|pair| !is(pair)))
}

/// By the UTF-16 code units of the names; pairs of one name stay in their order.
fn usp_sort(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    change(this, |pairs| pairs.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16())))
}

fn usp_size(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    with_usp(this, |p| (p.pairs.borrow().len() as u32).into())
}

/// `param(params, i)`: pair `i` as `[name, value]`, for the iterators.
pub(crate) fn param(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let params = args.first().cloned().unwrap_or_default();
    let i = args.get(1).and_then(JsValue::as_number).unwrap_or(0.0) as usize;
    let pair = with_usp(&params, |p| p.pairs.borrow().get(i).cloned())?;
    let pair = pair.map(|(k, v)| [k, v].map(|s| JsValue::from(JsString::from(s))));
    Ok(pair.map_or(JsValue::undefined(), |pair| JsArray::from_iter(pair, ctx).into()))
}

fn usp_to_string(this: &JsValue, _a: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    with_usp(this, |p| JsString::from(serialize_pairs(&p.pairs.borrow())).into())
}

/// `forEach(cb, self)`: call `cb(value, name, this)` for each pair in order, as they are
/// when it comes to them.
fn usp_for_each(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let cb = args.first().and_then(JsValue::as_callable);
    let cb = cb.ok_or_else(|| type_err("forEach callback is not a function"))?;
    let own = args.get(1).cloned().unwrap_or_default();
    for i in 0.. {
        let Some((k, v)) = with_usp(this, |p| p.pairs.borrow().get(i).cloned())? else {
            break;
        };
        let args = [JsString::from(v).into(), JsString::from(k).into(), this.clone()];
        cb.call(&own, &args, ctx)?;
    }
    Ok(JsValue::undefined())
}
