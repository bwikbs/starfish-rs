//! E235: canvases that draw elsewhere, layers, conic gradients, opaque canvases and the text
//! attributes of the 2D context.
#![cfg(all(feature = "js", feature = "canvas"))]

use starfish_paint::{render_document, RouterLoader, Url};

/// The checks (`ok(…)`, in turn) of `script` that did not hold.
fn failed(script: &str, checks: u32) -> Vec<u32> {
    let html = format!(
        "<!DOCTYPE html><html class=reftest-wait><body style='margin:0'><script>
        let n = 0;
        const ok = (v) => {{
          const m = document.body.appendChild(document.createElement('div'));
          m.style.cssText = 'position:absolute;top:0;width:10px;height:10px;left:' + 10 * n++ + 'px;background:' + (v ? 'lime' : 'red');
        }};
        const done = () => document.documentElement.classList.remove('reftest-wait');
        const make = (w = 20, h = 20, o) => Object.assign(document.createElement('canvas'), {{ width: w, height: h }}).getContext('2d', o);
        const px = (x, a, b) => x.getImageData(a, b, 1, 1).data.join();
        const frame = () => new Promise((r) => setTimeout(r, 30));
        (async () => {{ {script} }})().catch(() => ok(false)).then(done);
        </script>"
    );
    let p = render_document(&html, &Url::parse("file:///e235/index.html").unwrap(), 400.0, &RouterLoader::new());
    let lime = |i: u32| {
        let c = p.pixel(10 * i + 5, 5).expect("in the page").demultiply();
        [c.red(), c.green(), c.blue()] == [0, 255, 0]
    };
    (0..checks).filter(|&i| !lime(i)).collect()
}

#[test]
fn a_canvas_is_drawn_by_a_worker() {
    let script = "
        const el = document.body.appendChild(make(20, 20).canvas.cloneNode());
        const off = el.transferControlToOffscreen();
        const src = `onmessage = (e) => { const c = e.data, x = c.getContext('2d'); c.width = 30;
          x.fillStyle = 'lime'; x.fillRect(0, 0, 30, 20);
          const b = new OffscreenCanvas(4, 4); b.getContext('2d').fillRect(0, 0, 4, 4);
          const m = b.transferToImageBitmap(); setTimeout(() => postMessage('shown'), 50);
          postMessage([b.getContext('2d').getImageData(0, 0, 1, 1).data[3], m], [m]); }`;
        const w = new Worker(URL.createObjectURL(new Blob([src])));
        const said = [], back = (k) => new Promise((r) => { w.onmessage = (e) => { said.push(e.data); if (said.length > k) r(said[k]); }; });
        w.postMessage(off, [off]);
        ok(off.width === 0); // what was sent is no longer here
        const [left, bitmap] = await back(0);
        ok(left === 0 && bitmap.width === 4);
        await back(1); // (a worker has a clock of its own)
        for (let i = 0; i < 50 && el.width !== 30; i++) await frame();
        ok(el.width === 30);
        const c = make(30, 20); c.drawImage(el, 0, 0);
        ok(px(c, 25, 10) === '0,255,0,255');
        let code; try { el.getContext('2d'); } catch (e) { code = e.name; }
        ok(code === 'InvalidStateError');";
    assert_eq!(failed(script, 5), [0u32; 0]);
}

#[test]
fn a_layer_is_drawn_as_one() {
    let script = "
        const c = make();
        c.globalAlpha = 0.5; c.beginLayer();
        ok(c.globalAlpha === 1);
        c.fillStyle = 'red'; c.fillRect(0, 0, 20, 20); c.fillStyle = 'lime'; c.fillRect(0, 0, 20, 20);
        let code; try { c.getImageData(0, 0, 1, 1); } catch (e) { code = e.name; }
        ok(code === 'InvalidStateError');
        c.endLayer();
        ok(/^0,25[345],0,12[78]$/.test(px(c, 5, 5)) && c.globalAlpha === 0.5);
        const flat = make(); flat.scale(1, 0); flat.beginLayer(); flat.resetTransform(); flat.fillRect(0, 0, 20, 20); flat.endLayer();
        ok(px(flat, 5, 5) === '0,0,0,0');
        const f = make(); f.beginLayer({ filter: { name: 'dropShadow', dx: 10, dy: 0, stdDeviation: 0, floodColor: 'lime' } });
        f.fillRect(0, 0, 8, 20); f.endLayer();
        ok(px(f, 14, 5) === '0,255,0,255');
        // An open one is not shown.
        const o = new OffscreenCanvas(20, 20), x = o.getContext('2d'); x.beginLayer(); x.fillRect(0, 0, 20, 20);
        let taken; try { o.transferToImageBitmap(); } catch (e) { taken = e.name; }
        ok(taken === 'InvalidStateError');";
    assert_eq!(failed(script, 6), [0u32; 0]);
}

#[test]
fn paints_modes_and_sources() {
    let script = "
        const g = make(), conic = g.createConicGradient(0, 10, 10);
        conic.addColorStop(0, 'red'); conic.addColorStop(0.5, 'red'); conic.addColorStop(0.5, 'lime'); conic.addColorStop(1, 'lime');
        g.fillStyle = conic; g.fillRect(0, 0, 20, 20);
        ok(px(g, 10, 15) === '255,0,0,255' && px(g, 10, 4) === '0,255,0,255');
        const o = make(20, 20, { alpha: false }); ok(px(o, 1, 1) === '0,0,0,255'); o.clearRect(0, 0, 20, 20); ok(px(o, 1, 1) === '0,0,0,255');
        // Compositing 1: the hue of lime on a blue, out of the gamut before it is clipped.
        const h = make(); h.fillStyle = 'rgb(0, 102, 240)'; h.fillRect(0, 0, 20, 20);
        h.globalCompositeOperation = 'hue'; h.fillStyle = 'rgb(52, 255, 52)'; h.fillRect(0, 0, 20, 20);
        const [r, green, b] = h.getImageData(5, 5, 1, 1).data;
        ok(r < 3 && Math.abs(green - 147) < 3 && b < 3);
        // An SVG image is there at once, also off the page.
        const i = new Image(), svg = '<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"10\" height=\"10\"><rect width=\"10\" height=\"10\" fill=\"lime\"/></svg>';
        i.src = 'data:image/svg+xml,' + encodeURIComponent(svg); await i.decode();
        const s = new OffscreenCanvas(10, 10).getContext('2d'); s.drawImage(i, 0, 0); ok(px(s, 5, 5) === '0,255,0,255');
        const d = make(40, 20); d.lineWidth = 10; d.setLineDash([10, 10]); d.moveTo(0, 10); d.lineTo(40, 10);
        ok(d.isPointInStroke(5, 10) && !d.isPointInStroke(15, 10) && d.isPointInStroke(25, 10));";
    assert_eq!(failed(script, 6), [0u32; 0]);
}

#[test]
fn text_attributes() {
    let script = "
        const c = make(200, 40), w = (t) => c.measureText(t).width;
        c.font = '20px serif'; const plain = w('abc');
        c.letterSpacing = '5px'; ok(Math.abs(w('abc') - plain - 15) < 0.1);
        c.letterSpacing = 'bogus'; ok(c.letterSpacing === '5px'); c.letterSpacing = '0px';
        c.fontVariantCaps = 'small-caps'; ok(w('abc') !== plain); c.font = '20px serif'; ok(c.fontVariantCaps === 'normal' && w('abc') === plain);
        c.font = 'inherit'; c.font = '10px {'; c.font = '1em a; color: red'; ok(c.font === '20px serif');
        c.textAlign = 'start'; c.direction = 'rtl'; ok(c.measureText('abc').actualBoundingBoxLeft > plain - 2);
        c.direction = 'ltr'; c.textBaseline = 'top'; const top = c.measureText('H').actualBoundingBoxAscent;
        c.textBaseline = 'alphabetic'; ok(top < c.measureText('H').actualBoundingBoxAscent);
        document.body.appendChild(c.canvas).innerHTML = '<button>b</button>'; const b = c.canvas.firstChild; b.focus(); ok(document.activeElement === b);";
    assert_eq!(failed(script, 8), [0u32; 0]);
}
