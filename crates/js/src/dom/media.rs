//! E143-M2: `<audio>`, `<video>` and their text tracks, in `media.js`.

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::{
    js_string, Context, JsResult, JsString, JsValue, NativeFunction, Source,
};

const SHIM: &str = include_str!("media.js");

/// Evaluate `media.js`. Runs after `fetch::install`.
pub(crate) fn install(ctx: &mut Context) {
    let run = |ctx: &mut Context| -> JsResult<()> {
        let shim = ctx.eval(Source::from_bytes(SHIM))?;
        let shim = shim.as_callable().ok_or_else(|| super::type_err("media shim"))?;
        let natives: [(&str, super::NativeFn, usize); 5] = [
            ("vtt", vtt, 1), // E143-M11
            ("track", track, 3), // E143-M11
            ("handler", super::handler::get, 2),
            ("setHandler", super::handler::set, 3),
            ("onElement", super::html::on_element, 1),
        ];
        let mut init = ObjectInitializer::new(ctx);
        for (name, f, len) in natives {
            init.function(NativeFunction::from_fn_ptr(f), js_string!(name), len);
        }
        let native = init.build();
        shim.call(&JsValue::undefined(), &[native.into()], ctx).map(drop)
    };
    if let Err(e) = run(ctx) {
        debug_assert!(false, "media shim failed: {e}");
    }
}

/// E143-M11: a cue of a WebVTT file: its id, start, end, settings and text.
type Cue<'a> = (&'a str, f64, f64, Vec<&'a str>, String);

/// E143-M11: the cues of a WebVTT file (WebVTT §4), `None` when it is none. Every
/// line is read once: the file may be anybody's.
fn cues(text: &str) -> Option<Vec<Cue<'_>>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // (`\r\n` gives one line, not two.)
    let ends = |c: char| c == '\n' || c == '\r';
    let mut lines = Vec::new();
    let mut rest = Some(text);
    while let Some(text) = rest {
        let end = text.find(ends);
        lines.push(&text[..end.unwrap_or(text.len())]);
        rest = end.map(|i| text[i..].strip_prefix("\r\n").unwrap_or(&text[i + 1..]));
    }
    let head = lines[0].strip_prefix("WEBVTT")?;
    if !(head.is_empty() || head.starts_with(['\t', ' '])) {
        return None;
    }
    let timed = |line: &str| line.contains("-->");
    let mut lines = lines.into_iter().skip(1).peekable();
    while lines.next_if(|l| !l.is_empty() && !timed(l)).is_some() {} // the header
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        if line.is_empty() {
            continue;
        }
        let (id, line) = match timed(line) {
            true => ("", line),
            false => match lines.next_if(|l| timed(l)) {
                Some(timing) => (line, timing),
                None => {
                    // A note, a style or a region.
                    while lines.next_if(|l| !l.is_empty()).is_some() {}
                    continue;
                }
            },
        };
        let mut body = Vec::new();
        while let Some(line) = lines.next_if(|l| !l.is_empty() && !timed(l)) {
            body.push(line);
        }
        if let Some((start, end, words)) = timings(line) {
            out.push((id, start, end, words, body.join("\n")));
        }
    }
    Some(out)
}

/// `start --> end settings…`
fn timings(line: &str) -> Option<(f64, f64, Vec<&str>)> {
    let space = ['\t', '\x0c', ' '];
    let (start, rest) = line.split_once("-->")?;
    let rest = rest.trim_start_matches(space);
    let at = rest.find(space).unwrap_or(rest.len());
    let words = rest[at..].split(['\t', ' ']).filter(|w| !w.is_empty());
    Some((seconds(start.trim_matches(space))?, seconds(&rest[..at])?, words.collect()))
}

/// `hh:mm:ss.ttt`, the hours optional and two digits or more.
fn seconds(s: &str) -> Option<f64> {
    let (whole, thousandths) = s.split_once('.')?;
    let number = |s: &str, digits: fn(usize) -> bool| {
        let ok = digits(s.len()) && s.bytes().all(|b| b.is_ascii_digit());
        ok.then(|| s.parse::<f64>().ok()).flatten()
    };
    let mut parts = whole.rsplitn(3, ':');
    let (sec, min) = (number(parts.next()?, |n| n == 2)?, number(parts.next()?, |n| n == 2)?);
    let hours = parts.next().map_or(Some(0.0), |h| number(h, |n| (2..20).contains(&n)))?;
    let thousandths = number(thousandths, |n| n == 3)?;
    (sec < 60.0 && min < 60.0).then_some(hours * 3600.0 + min * 60.0 + sec + thousandths / 1000.0)
}

/// `vtt(text)`: [`cues`], each as `[id, start, end, [setting…], text]`, or `null`.
fn vtt(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let text = super::node::arg_str(args, 0, ctx)?.replace('\0', "\u{fffd}");
    let Some(cues) = cues(&text) else {
        return Ok(JsValue::null());
    };
    let str = |s: &str| JsValue::from(JsString::from(s));
    let cues = cues.into_iter().map(|(id, start, end, words, text)| {
        let words = JsArray::from_iter(words.into_iter().map(str), ctx);
        let cue = [str(id), start.into(), end.into(), words.into(), str(&text)];
        JsArray::from_iter(cue, ctx).into()
    });
    let cues: Vec<JsValue> = cues.collect();
    Ok(JsArray::from_iter(cues, ctx).into())
}

/// E143-M11: `track(el, url, crossOrigin)`: the text of the file of the `<track>`
/// `el`, `null` when the page may not read it. `media-src` is the one directive
/// that is asked, about each URL on the way.
fn track(_this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let el = super::NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let Ok(url) = starfish_net::Url::parse(&super::node::arg_str(args, 1, ctx)?) else {
        return Ok(JsValue::null());
    };
    let mode = args.get(2).and_then(JsValue::as_string);
    let mode = mode.map(|m| m == js_string!("use-credentials"));
    let bytes = if matches!(url.scheme(), "http" | "https") {
        super::resource::fetch_cors(ctx, &url, mode, "media-src", Some(el.id)).map(|r| r.body)
    } else {
        let may = super::resource::same_origin(ctx, &url)
            && super::csp::allows_url(ctx, "media-src", &url, Some(el.id));
        let loader = super::loader_and_base(ctx).filter(|_| may);
        loader.and_then(|(loader, _)| loader.fetch(&url).ok()).map(|r| r.bytes)
    };
    let text = |b: Vec<u8>| JsString::from(String::from_utf8_lossy(&b).as_ref()).into();
    Ok(bytes.map_or(JsValue::null(), text))
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use starfish_net::{RouterLoader, Url};

    fn run(body: &str, js: &str) -> Vec<String> {
        let mut doc = starfish_html::parse(&format!("<body>{body}<script>{js}</script>"));
        let base = Url::parse("http://page.test/index.html").unwrap();
        let loader = RouterLoader::new();
        let out = crate::run_scripts(&mut doc, &base, &loader, Rc::default(), 800.0);
        assert!(out.errors.is_empty(), "script errors: {:?}", out.errors);
        out.console.iter().map(|m| m.text.clone()).collect()
    }

    #[test]
    fn a_format_nobody_plays() {
        let js = "const v = document.querySelector('video'), log = [];\
            const on = (t) => v.addEventListener(t, (e) => log.push(e.type));\
            ['loadstart', 'error', 'volumechange'].forEach(on);\
            v.volume = 0.5;\
            try { v.volume = 2; } catch (e) { log.push(e.name); }\
            v.play().catch((e) => log.push(e.name));\
            setTimeout(() => console.log(log.join(), v.error.code, v.paused, v.volume), 50);";
        assert_eq!(
            run("<video src=a.mp4></video>", js),
            ["IndexSizeError,volumechange,loadstart,error,NotSupportedError 4 false 0.5"]
        );
    }

    #[test]
    fn a_track_reads_its_cues() {
        let js = "const t = document.querySelector('track');\
            const show = (c) => [c.id, c.startTime, c.endTime, c.text, c.align];\
            t.onload = () => console.log(t.readyState, t.track.mode,\
              [...t.track.cues].map(show).join('|'));\
            console.log(document.querySelector('video').textTracks.length, t.track.cues);";
        let file = "WEBVTT\n\nNOTE x\n\nb\n00:02.000 --> 00:03.500 align:left\nhi\nyou\n\n\
                    00:01.000 --> 00:02.000\nfirst";
        let src = format!("data:text/vtt,{}", file.replace('\n', "%0A"));
        let body = format!("<video><track default src='{src}'></video>");
        assert_eq!(run(&body, js), ["1 null", "2 showing ,1,2,first,center|b,2,3.5,hi\nyou,left"]);
    }
}
