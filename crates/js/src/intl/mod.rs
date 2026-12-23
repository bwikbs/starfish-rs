//! E154-M2: `Intl` and the `toLocale…` methods of the default build, in `intl.js` over
//! CLDR's words for a few languages. Nothing is evaluated before a script asks for one.
//! With the feature `intl` they are Boa's, over ICU4X (E106-M4).

mod collate;
mod zone;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::{FunctionObjectBuilder, ObjectInitializer};
use boa_engine::property::PropertyDescriptor;
use boa_engine::{
    js_string, Context, Finalize, JsArgs, JsData, JsNativeError, JsObject, JsResult, JsString,
    JsValue, NativeFunction, Source, Trace,
};

const SHIM: &str = include_str!("intl.js");

/// The words and patterns of a language, as `Intl` of Chrome gives them (`docs/ROADMAP-epic154.md`).
const LOCALES: [(&str, &str); 9] = [
    ("en", include_str!("en.json")),
    ("en-GB", include_str!("en-GB.json")), // what differs from `en`
    ("ko", include_str!("ko.json")),
    ("ja", include_str!("ja.json")),
    ("zh", include_str!("zh.json")),
    ("zh-TW", include_str!("zh-TW.json")),
    ("de", include_str!("de.json")),
    ("fr", include_str!("fr.json")),
    ("es", include_str!("es.json")),
];

/// The evaluated `intl.js` of a realm.
#[derive(Trace, Finalize, JsData)]
struct Loaded(JsObject);

/// Define `Intl` and the methods.
pub(crate) fn install(ctx: &mut Context) {
    let realm = ctx.realm().clone();
    let native = |f| NativeFunction::from_fn_ptr(f).to_js_function(&realm);
    let accessor = PropertyDescriptor::builder()
        .get(native(intl))
        .set(native(set_intl))
        .enumerable(false)
        .configurable(true);
    let global = ctx.global_object();
    let _ = global.define_property_or_throw(js_string!("Intl"), accessor, ctx);

    let of = ctx.intrinsics().constructors();
    let (number, bigint) = (of.number().prototype(), of.bigint().prototype());
    let (date, string) = (of.date().prototype(), of.string().prototype());
    let methods: [(JsObject, &str, usize, fn(&JsValue, &[JsValue], &mut Context) -> JsResult<JsValue>); 6] = [
        (number, "toLocaleString", 0, |t, a, c| call("number", t, a, c)),
        (bigint, "toLocaleString", 0, |t, a, c| call("bigint", t, a, c)),
        (date.clone(), "toLocaleString", 0, |t, a, c| call("date", t, a, c)),
        (date.clone(), "toLocaleDateString", 0, |t, a, c| call("day", t, a, c)),
        (date, "toLocaleTimeString", 0, |t, a, c| call("time", t, a, c)),
        (string, "localeCompare", 1, locale_compare),
    ];
    for (proto, name, length, f) in methods {
        let f = FunctionObjectBuilder::new(&realm, NativeFunction::from_fn_ptr(f))
            .name(JsString::from(name))
            .length(length)
            .constructor(false)
            .build();
        let method = PropertyDescriptor::builder().value(f).writable(true).enumerable(false).configurable(true);
        let _ = proto.define_property_or_throw(JsString::from(name), method, ctx);
    }
}

fn loaded(ctx: &mut Context) -> JsResult<JsObject> {
    if let Some(l) = ctx.realm().host_defined().get::<Loaded>() {
        return Ok(l.0.clone());
    }
    let shim = ctx.eval(Source::from_bytes(SHIM))?;
    let shim = shim.as_callable().ok_or_else(|| JsNativeError::typ().with_message("intl shim is not a function"))?;
    let native = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(load), js_string!("load"), 1)
        .function(NativeFunction::from_fn_ptr(zone), js_string!("zone"), 0)
        .function(NativeFunction::from_fn_ptr(offset), js_string!("offset"), 2)
        .function(NativeFunction::from_fn_ptr(compare), js_string!("compare"), 7)
        .build();
    // The language `navigator.language` says.
    let made = shim.call(&JsValue::undefined(), &[native.into(), js_string!("en-US").into()], ctx)?;
    let made = made.as_object().ok_or_else(|| JsNativeError::typ().with_message("no intl"))?;
    ctx.realm().host_defined_mut().insert(Loaded(made.clone()));
    Ok(made)
}

fn set_intl(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let value = args.get_or_undefined(0).clone();
    let global = ctx.global_object();
    let data = PropertyDescriptor::builder().value(value.clone()).writable(true).enumerable(false).configurable(true);
    global.define_property_or_throw(js_string!("Intl"), data, ctx)?;
    Ok(value)
}

fn intl(this: &JsValue, _: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let intl = loaded(ctx)?.get(js_string!("Intl"), ctx)?;
    set_intl(this, &[intl], ctx)
}

/// `this`, then the locales and options, given to the function `name` of `intl.js`.
fn call(name: &str, this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let f = loaded(ctx)?.get(JsString::from(name), ctx)?;
    let f = f.as_callable().ok_or_else(|| JsNativeError::typ().with_message("no intl"))?;
    let args = [this.clone(), args.get_or_undefined(0).clone(), args.get_or_undefined(1).clone()];
    f.call(&JsValue::undefined(), &args, ctx)
}

fn locale_compare(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let a = this.require_object_coercible()?.to_string(ctx)?;
    let b = args.get_or_undefined(0).to_string(ctx)?;
    // Lists are sorted with this: no `intl.js` for the plain call with plain text.
    if args.len() < 2 {
        let (x, y) = (a.to_std_string_lossy(), b.to_std_string_lossy());
        if collate::composed(&x) && collate::composed(&y) {
            return Ok(collate::compare(&x, &y, &collate::Rules::default()).into());
        }
    }
    let pair = [b.into(), args.get_or_undefined(1).clone(), args.get_or_undefined(2).clone()];
    let f = loaded(ctx)?.get(js_string!("compare"), ctx)?;
    let f = f.as_callable().ok_or_else(|| JsNativeError::typ().with_message("no intl"))?;
    let [b, locales, options] = pair;
    f.call(&JsValue::undefined(), &[a.into(), b, locales, options], ctx)
}

// ---------------------------------------------------------------- natives

fn load(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = args.get_or_undefined(0).to_string(ctx)?.to_std_string_lossy();
    let file = LOCALES.iter().find(|(l, _)| *l == name);
    Ok(file.map_or(JsValue::undefined(), |(_, text)| JsString::from(*text).into()))
}

fn zone(_t: &JsValue, _: &[JsValue], _: &mut Context) -> JsResult<JsValue> {
    Ok(JsString::from(zone::system()).into())
}

fn offset(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let name = args.get_or_undefined(0).to_string(ctx)?.to_std_string_lossy();
    let ms = args.get_or_undefined(1).to_number(ctx)?;
    let Some((seconds, short)) = zone::offset(&name, (ms / 1000.0).floor() as i64) else {
        return Ok(JsValue::null());
    };
    Ok(JsArray::from_iter([seconds.into(), JsString::from(short).into()], ctx).into())
}

/// `(a, b, strength, numeric, upper first, ignore punctuation, language)`, the strings in NFD.
fn compare(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let mut text = |i| args.get_or_undefined(i).to_string(ctx).map(|s| s.to_std_string_lossy());
    let (a, b, language) = (text(0)?, text(1)?, text(6)?);
    let on = |i| args.get_or_undefined(i).to_boolean();
    let strength = args.get_or_undefined(2).to_number(ctx)?;
    let rules = collate::Rules {
        accents: strength == 1.0 || strength == 3.0,
        case: strength >= 2.0,
        numeric: on(3),
        upper_first: on(4),
        ignore_punctuation: on(5),
        language: &language,
    };
    Ok(collate::compare(&a, &b, &rules).into())
}
