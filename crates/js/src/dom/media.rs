//! E143-M2: `<audio>`, `<video>` and their text tracks, in `media.js`.

use boa_engine::object::ObjectInitializer;
use boa_engine::{js_string, Context, JsResult, JsValue, NativeFunction, Source};

const SHIM: &str = include_str!("media.js");

/// Evaluate `media.js`. Runs after `fetch::install`.
pub(crate) fn install(ctx: &mut Context) {
    let run = |ctx: &mut Context| -> JsResult<()> {
        let shim = ctx.eval(Source::from_bytes(SHIM))?;
        let shim = shim.as_callable().ok_or_else(|| super::type_err("media shim"))?;
        let natives: [(&str, super::NativeFn, usize); 3] = [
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
