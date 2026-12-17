//! E98-M4: a `blob:` URL a script assigns to `img.src` is fetched by the
//! page loader (through the `starfish_net` blob-URL store) and painted.

#![cfg(feature = "js")] // E104-M5: every test here runs a script
use starfish_paint::{render_document, Pixmap, RouterLoader, Url};

fn px(pm: &Pixmap, x: u32, y: u32) -> (u8, u8, u8, u8) {
    let p = pm.pixel(x, y).expect("in bounds");
    (p.red(), p.green(), p.blue(), p.alpha())
}

#[test]
fn script_made_blob_url_image_paints() {
    let html = r##"<!doctype html><body style="margin:0"><img id=i><script>
        const svg = '<svg xmlns="http://www.w3.org/2000/svg" width="40" height="30">' +
            '<rect width="40" height="30" fill="#00ff00"/></svg>';
        const blob = new Blob([svg], {type: 'image/svg+xml'});
        document.getElementById('i').src = URL.createObjectURL(blob);
    </script>"##;
    let base = Url::parse("file:///blob-test/index.html").unwrap();
    let pm = render_document(html, &base, 100.0, &RouterLoader::new());
    assert_eq!(px(&pm, 20, 15), (0, 255, 0, 255));
    assert_eq!(px(&pm, 60, 15), (255, 255, 255, 255));
}
