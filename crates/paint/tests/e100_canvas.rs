//! E100-M5: canvas 2D pixel tests through a whole page render — `Path2D`,
//! `getImageData` / `putImageData`, `createPattern`, `toDataURL`, composite
//! modes. A script's own checks paint a marker box lime (pass) or red.

#![cfg(all(feature = "js", feature = "canvas"))] // E104-M5: every test here draws on a canvas by script
use starfish_paint::{render_document, Pixmap, RouterLoader, Url};

fn px(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
    let p = pm.pixel(x, y).expect("in bounds");
    (p.red(), p.green(), p.blue(), p.alpha())
}

const LIME: (u8, u8, u8, u8) = (0, 255, 0, 255);
const RED: (u8, u8, u8, u8) = (255, 0, 0, 255);
const WHITE: (u8, u8, u8, u8) = (255, 255, 255, 255);

/// Render `script` over a 100×50 canvas `c` at (0, 0) and a 10×10 marker `m`
/// at (150, 0); the script sets `ok` (default `true`) for the marker.
fn render(script: &str) -> Pixmap {
    let html = format!(
        "<!doctype html><body style='margin:0'>\
         <canvas id=c width=100 height=50 style='display:block'></canvas>\
         <div id=m style='position:absolute;left:150px;top:0;width:10px;height:10px'></div>\
         <script>var c = document.getElementById('c'), ctx = c.getContext('2d'), ok = true;\
         {script}\n\
         document.getElementById('m').style.background = ok ? 'lime' : 'red';</script>"
    );
    let base = Url::parse("file:///e100/index.html").unwrap();
    render_document(&html, &base, 200.0, &RouterLoader::new())
}

/// `getImageData(x, y, 1, 1)` as `[r, g, b, a]` (a JS expression).
const PIXEL: &str =
    "function px(x, y) { return Array.from(ctx.getImageData(x, y, 1, 1).data).join(); }";

#[test]
fn path2d_fill_stroke_clip() {
    let pm = render(
        "var p = new Path2D('M0 0 H40 V40 H0 Z');\
         ctx.fillStyle = 'lime'; ctx.fill(p);\
         var q = new Path2D(); q.rect(50, 0, 40, 40);\
         ctx.save(); ctx.clip(q); ctx.fillStyle = 'red'; ctx.fillRect(45, 0, 55, 50); ctx.restore();\
         var s = new Path2D(p); s.addPath(new Path2D('M0 45 H100'));\
         ctx.strokeStyle = 'blue'; ctx.lineWidth = 4; ctx.stroke(s);\
         ok = ctx.isPointInPath(p, 20, 20) && !ctx.isPointInPath(p, 60, 20)\
           && ctx.isPointInStroke(s, 50, 45) && !ctx.isPointInStroke(s, 50, 30);",
    );
    assert_eq!(px(&pm, 20, 20), LIME, "fill(path)");
    assert_eq!(px(&pm, 70, 20), RED, "clip(path) keeps the inside");
    assert_eq!(px(&pm, 47, 20), WHITE, "clip(path) cuts the outside");
    assert_eq!(px(&pm, 50, 45), (0, 0, 255, 255), "stroke(path)");
    assert_eq!(px(&pm, 155, 5), LIME, "isPointInPath / isPointInStroke");
}

#[test]
fn get_image_data_after_drawing() {
    let pm = render(&format!(
        "{PIXEL} ctx.fillStyle = '#0f0'; ctx.fillRect(0, 0, 50, 50);\
         ctx.fillStyle = 'rgba(0, 0, 255, 0.5)'; ctx.fillRect(50, 0, 50, 50);\
         var d = ctx.getImageData(40, 10, 20, 5);\
         ok = px(10, 10) === '0,255,0,255' && px(70, 10) === '0,0,255,128' && px(-5, 0) === '0,0,0,0'\
           && d.width === 20 && d.data.length === 400 && d.data[1] === 255 && d.data[78] === 255;"
    ));
    assert_eq!(px(&pm, 155, 5), LIME);
}

#[test]
fn put_image_data_round_trip() {
    let pm = render(&format!(
        "{PIXEL} var id = ctx.createImageData(10, 10);\
         for (var i = 0; i < id.data.length; i += 4) {{ id.data[i + 1] = 255; id.data[i + 3] = 255; }}\
         ctx.fillStyle = 'red'; ctx.fillRect(0, 0, 100, 50);\
         ctx.putImageData(id, 20, 20);\
         ctx.putImageData(id, 60, 20, 0, 0, 5, 5);\
         var back = ctx.getImageData(20, 20, 10, 10);\
         ok = Array.from(back.data).join() === Array.from(id.data).join()\
           && px(64, 24) === '0,255,0,255' && px(66, 26) === '255,0,0,255';"
    ));
    assert_eq!(px(&pm, 25, 25), LIME, "put pixels render");
    assert_eq!(px(&pm, 62, 22), LIME, "dirty rect copied");
    assert_eq!(px(&pm, 67, 27), RED, "outside the dirty rect untouched");
    assert_eq!(px(&pm, 155, 5), LIME, "getImageData reads what was put");
}

#[test]
fn create_pattern_repeats() {
    let pm = render(
        "var t = document.createElement('canvas'); t.width = 2; t.height = 2;\
         var tc = t.getContext('2d'); tc.fillStyle = 'lime'; tc.fillRect(0, 0, 1, 2);\
         tc.fillStyle = 'blue'; tc.fillRect(1, 0, 1, 2);\
         ctx.fillStyle = ctx.createPattern(t, 'repeat'); ctx.fillRect(0, 0, 50, 50);\
         ctx.fillStyle = ctx.createPattern(t, 'no-repeat'); ctx.translate(60, 10); ctx.fillRect(0, 0, 40, 40);",
    );
    assert_eq!(px(&pm, 10, 10), LIME);
    assert_eq!(px(&pm, 11, 10), (0, 0, 255, 255));
    assert_eq!(px(&pm, 60, 10), LIME, "no-repeat draws the tile once");
    assert_eq!(px(&pm, 61, 10), (0, 0, 255, 255));
    assert_eq!(px(&pm, 70, 20), WHITE, "no-repeat leaves the rest");
}

#[test]
fn to_data_url_is_a_png_of_the_pixels() {
    let pm = render(
        "ctx.fillStyle = 'lime'; ctx.fillRect(0, 0, 100, 50);\
         ctx.fillStyle = 'blue'; ctx.fillRect(0, 25, 100, 25);\
         var url = c.toDataURL();\
         ok = url.indexOf('data:image/png;base64,') === 0;\
         var img = document.createElement('img'); img.src = url;\
         img.setAttribute('style', 'display:block');\
         document.body.appendChild(img);",
    );
    assert_eq!(px(&pm, 155, 5), LIME, "data: URL prefix");
    // The decoded PNG, drawn by an <img> under the canvas.
    assert_eq!(px(&pm, 50, 60), LIME);
    assert_eq!(px(&pm, 50, 90), (0, 0, 255, 255));
}

#[test]
fn composite_modes() {
    let pm = render(&format!(
        "{PIXEL} function at(mode) {{\
           ctx.reset(); ctx.fillStyle = 'lime'; ctx.fillRect(0, 0, 50, 50);\
           ctx.globalCompositeOperation = mode; ctx.fillStyle = 'blue'; ctx.fillRect(25, 0, 50, 50);\
           return [px(10, 10), px(40, 10), px(60, 10)].join('|');\
         }}\
         var r = {{ 'source-over': at('source-over'), 'source-in': at('source-in'),\
           'destination-over': at('destination-over'), 'destination-out': at('destination-out'),\
           'xor': at('xor'), 'copy': at('copy') }};\
         ok = r['source-over'] === '0,255,0,255|0,0,255,255|0,0,255,255'\
           && r['source-in'] === '0,0,0,0|0,0,255,255|0,0,0,0'\
           && r['destination-over'] === '0,255,0,255|0,255,0,255|0,0,255,255'\
           && r['destination-out'] === '0,255,0,255|0,0,0,0|0,0,0,0'\
           && r['xor'] === '0,255,0,255|0,0,0,0|0,0,255,255'\
           && r['copy'] === '0,0,0,0|0,0,255,255|0,0,255,255';\
         if (!ok) console.log(JSON.stringify(r));"
    ));
    assert_eq!(px(&pm, 155, 5), LIME);
    // The last mode drawn (`copy`) cleared the lime the shape didn't cover.
    assert_eq!(px(&pm, 10, 10), WHITE);
    assert_eq!(px(&pm, 40, 10), (0, 0, 255, 255));
}

#[test]
fn state_save_restore_and_width_reset() {
    let pm = render(
        "ctx.save(); ctx.fillStyle = 'red'; ctx.lineWidth = 3; ctx.setLineDash([2, 1]);\
         ctx.translate(5, 6); ctx.restore();\
         var a = ctx.fillStyle === '#000000' && ctx.lineWidth === 1 && ctx.getLineDash().length === 0\
           && ctx.getTransform().e === 0;\
         ctx.fillStyle = 'blue'; ctx.globalAlpha = 0.5; c.width = 100;\
         ok = a && ctx.fillStyle === '#000000' && ctx.globalAlpha === 1;\
         ctx.fillStyle = 'lime'; ctx.fillRect(0, 0, 10, 10);",
    );
    assert_eq!(px(&pm, 155, 5), LIME);
    assert_eq!(px(&pm, 5, 5), LIME);
}

#[test]
fn radial_gradient_between_two_circles() {
    // Equal radii: the circles sweep a band y ∈ [20, 30]; outside it is unpainted.
    let pm = render(&format!(
        "{PIXEL} var g = ctx.createRadialGradient(10, 25, 5, 90, 25, 5);\
         g.addColorStop(0, '#0f0'); g.addColorStop(1, '#0f0');\
         ctx.fillStyle = g; ctx.fillRect(0, 0, 100, 50);\
         ok = px(50, 25) === '0,255,0,255' && px(50, 5) === '0,0,0,0';"
    ));
    assert_eq!(px(&pm, 50, 25), LIME, "inside the swept band");
    assert_eq!(px(&pm, 50, 5), WHITE, "no circle passes here");
    assert_eq!(px(&pm, 155, 5), LIME);
}

/// E149-M6: an `OffscreenCanvas` and its `ImageBitmap`s.
#[test]
fn offscreen_canvas_and_bitmaps() {
    let pm = render(&format!(
        "{PIXEL} var s = new OffscreenCanvas(20, 20), x = s.getContext('2d');\
         x.fillStyle = 'lime'; x.fillRect(0, 0, 20, 20);\
         ok = x.canvas === s && s.getContext('2d') === x\
           && x instanceof OffscreenCanvasRenderingContext2D;\
         var b = s.transferToImageBitmap(); x.fillRect(0, 0, 10, 10);\
         ctx.drawImage(b, 0, 0); ctx.drawImage(s, 30, 0); ctx.drawImage(b, 60, 0, 40, 40);\
         ok = ok && b.width === 20 && px(15, 15) === '0,255,0,255' && px(45, 15) === '0,0,0,0'\
           && px(35, 5) === '0,255,0,255' && px(95, 35) === '0,255,0,255';\
         function threw(f) {{ try {{ f(); }} catch (e) {{ return e.name; }} }}\
         b.close(); ok = ok && threw(() => ctx.drawImage(b, 0, 0)) === 'InvalidStateError'\
           && threw(() => new OffscreenCanvas(-1, 1)) === 'TypeError';\
         createImageBitmap(new ImageData(4, 4), -2, -2, 4e9, 3).then((b) => {{\
           if (b.width !== 4e9 || b.height !== 3) throw 0;\
         }}).catch(() => {{ document.getElementById('m').style.background = 'red'; }});"
    ));
    assert_eq!(px(&pm, 155, 5), LIME);
}

/// E149-M6: a bitmap has the pixels of when it was made, whatever comes after.
#[test]
fn bitmaps_are_copies() {
    let pm = render(&format!(
        "{PIXEL} var s = new OffscreenCanvas(10, 10), x = s.getContext('2d'); ok = false;\
         (async () => {{ const all = [];\
           for (const v of ['lime', 'red', 'blue']) {{\
             x.fillStyle = v; x.fillRect(0, 0, 10, 10); all.push(await createImageBitmap(s)); }}\
           x.clearRect(0, 0, 10, 10); x.drawImage(all[0], 0, 0);\
           all.forEach((b, i) => ctx.drawImage(b, i * 10, 0)); all.forEach((b) => b.close());\
           ctx.drawImage(s, 30, 0); x.clearRect(0, 0, 10, 10);\
           const now = [5, 15, 25, 35].map((v) => px(v, 5)).join(' ');\
           const blob = await s.convertToBlob(); x.fillStyle = 'lime'; x.fillRect(0, 0, 10, 10);\
           ctx.drawImage(await createImageBitmap(await s.convertToBlob()), 40, 0);\
           if (now === '0,255,0,255 255,0,0,255 0,0,255,255 0,255,0,255')\
             document.getElementById('m').style.background = 'lime'; }})();"
    ));
    assert_eq!(px(&pm, 155, 5), LIME);
    assert_eq!((px(&pm, 5, 5), px(&pm, 15, 5), px(&pm, 35, 5)), (LIME, RED, LIME));
    // That of a file is painted too, though no element shows it.
    assert_eq!(px(&pm, 45, 5), LIME);
}

/// E149-M6: `transferToImageBitmap()` leaves the drawing state, its clip and its stack.
#[test]
fn a_taken_bitmap_leaves_the_state() {
    let pm = render(&format!(
        "{PIXEL} var s = new OffscreenCanvas(40, 40), x = s.getContext('2d');\
         x.fillStyle = 'lime'; x.beginPath(); x.rect(0, 0, 20, 40); x.clip(); x.save();\
         x.fillStyle = 'red'; x.translate(10, 0); x.beginPath(); x.rect(0, 0, 5, 5);\
         s.transferToImageBitmap(); x.fill(); x.restore(); x.fillRect(0, 20, 40, 20);\
         ctx.drawImage(s, 0, 0);\
         ok = [[12, 2], [2, 2], [2, 30], [30, 30]].map((p) => px(...p)).join(' ')\
           === '255,0,0,255 0,0,0,0 0,255,0,255 0,0,0,0';"
    ));
    assert_eq!(px(&pm, 155, 5), LIME);
}

/// E149-M6: bitmaps fed back into their canvas, and canvases into each other.
#[test]
fn canvases_drawn_into_each_other() {
    let pm = render(&format!(
        "{PIXEL} var a = document.createElement('canvas'), b = document.createElement('canvas');\
         var x = a.getContext('2d'), y = b.getContext('2d'); x.fillStyle = 'lime';\
         x.fillRect(0, 0, 10, 10);\
         for (let i = 0; i < 60; i++) {{ y.drawImage(a, 1, 0); x.drawImage(b, 0, 0); }}\
         var s = new OffscreenCanvas(20, 20), z = s.getContext('2d'); z.drawImage(a, 0, 0);\
         for (let i = 0; i < 12; i++) z.drawImage(s.transferToImageBitmap(), 0, 0);\
         ctx.drawImage(s, 0, 0); ctx.drawImage(a, 0, 20);\
         ok = px(5, 5) === '0,255,0,255' && px(65, 25) === '0,255,0,255'\
           && px(75, 25) === '0,0,0,0';"
    ));
    assert_eq!(px(&pm, 155, 5), LIME);
}

/// E149-M6: clones, transfers and wrong options.
#[test]
fn bitmaps_travel() {
    let pm = render(&format!(
        "{PIXEL} var s = new OffscreenCanvas(8, 8), x = s.getContext('2d'); x.fillStyle = 'lime';\
         x.fillRect(0, 0, 8, 8); var b = s.transferToImageBitmap(); ok = false;\
         const name = (f) => {{ try {{ return f(); }} catch (e) {{ return e.name; }} }};\
         const c1 = structuredClone({{ b }}).b, c2 = structuredClone(c1, {{ transfer: [c1] }});\
         const f = document.createElement('iframe'); document.body.append(f);\
         const o = new f.contentWindow.OffscreenCanvas(8, 8), w = o.getContext('2d');\
         w.fillStyle = 'lime'; w.fillRect(0, 0, 8, 8);\
         ctx.drawImage(b, 0, 0); ctx.drawImage(c2, 10, 0); ctx.drawImage(o, 20, 0);\
         const said = [b.width, c1.width, c2.width, px(5, 5) === px(15, 5), px(5, 5) === px(25, 5),\
           name(() => structuredClone(c1)), name(() => structuredClone(s)),\
           name(() => structuredClone(1, {{ transfer: [c1] }}))];\
         onmessage = async (e) => {{ said.push(e.data.width, c2.width);\
           for (const p of [{{ imageOrientation: 'x' }}, {{ resizeQuality: 'x' }}])\
             said.push(await createImageBitmap(b, p).catch((e) => e.name));\
           if (said.join() === '8,0,8,true,true,DataCloneError,DataCloneError,DataCloneError,8,0,\
TypeError,TypeError') document.getElementById('m').style.background = 'lime'; }};\
         postMessage(c2, '*', [c2]);"
    ));
    assert_eq!(px(&pm, 155, 5), LIME);
}

/// E149-M6: a bitmap made of a file has its pixels when it is drawn, later.
#[test]
fn a_bitmap_of_a_blob_is_drawn() {
    let pm = render(&format!(
        "{PIXEL} var s = new OffscreenCanvas(20, 20), x = s.getContext('2d');\
         x.fillStyle = 'lime'; x.fillRect(0, 0, 20, 20); ok = false;\
         s.convertToBlob().then((b) => createImageBitmap(b)).then((b) => {{\
           ctx.drawImage(b, 10, 0);\
           if (px(20, 10) === '0,255,0,255' && px(5, 10) === '0,0,0,0')\
             document.getElementById('m').style.background = 'lime'; }});"
    ));
    assert_eq!(px(&pm, 155, 5), LIME);
}
