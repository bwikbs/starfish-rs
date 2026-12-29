//! E105-M2: the C interface of the engine. `include/starfish.h` documents it
//! and is written by hand; `tests/c.rs` compiles a C program against it.
//!
//! # Safety
//!
//! Every function trusts its caller with what the header asks for: a view
//! comes from `starfish_view_new`, is not freed yet and is used on its own
//! thread; text is NULL or zero-terminated.
#![allow(clippy::missing_safety_doc)] // the one above

use std::collections::VecDeque;
use std::ffi::{c_char, CStr, CString};
use std::time::Duration;

use starfish::{Event, Key, Settings, TouchPhase, Url, WebView};

pub struct View {
    view: WebView,
    events: VecDeque<Event>,
}

/// The order of `starfish_key` in the header.
const KEYS: [Key; 15] = [
    Key::Tab,
    Key::Enter,
    Key::Backspace,
    Key::Delete,
    Key::Space,
    Key::Left,
    Key::Right,
    Key::Up,
    Key::Down,
    Key::PageUp,
    Key::PageDown,
    Key::Home,
    Key::End,
    Key::F5,
    Key::Escape,
];

/// Text for the caller to free; a zero byte inside it would end it early.
fn give(text: &str) -> *mut c_char {
    CString::new(text.replace('\0', "\u{fffd}")).expect("no zero byte left").into_raw()
}

/// The caller's text (`None`: NULL).
unsafe fn take<'a>(text: *const c_char) -> Option<std::borrow::Cow<'a, str>> {
    (!text.is_null()).then(|| unsafe { CStr::from_ptr(text) }.to_string_lossy())
}

/// Run `f` on the view. A panic must not cross into C: it gives `other`, as
/// does NULL.
unsafe fn with<R>(view: *mut View, other: R, f: impl FnOnce(&mut View) -> R) -> R {
    let Some(view) = (unsafe { view.as_mut() }) else {
        return other;
    };
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(view))).unwrap_or(other)
}

#[no_mangle]
pub extern "C" fn starfish_view_new(width: u32, height: u32) -> *mut View {
    let new = || WebView::new(Settings { width, height, ..Settings::default() });
    match std::panic::catch_unwind(new) {
        Ok(view) => Box::into_raw(Box::new(View { view, events: VecDeque::new() })),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_free(view: *mut View) {
    if !view.is_null() {
        let view = unsafe { Box::from_raw(view) };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(view)));
    }
}

/// NULL, or why it failed.
fn failure<E: std::fmt::Display>(result: Result<(), E>) -> *mut c_char {
    result.map_or_else(|e| give(&e.to_string()), |()| std::ptr::null_mut())
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_load_url(
    view: *mut View,
    url: *const c_char,
) -> *mut c_char {
    let url = unsafe { take(url) }.unwrap_or_default();
    unsafe { with(view, std::ptr::null_mut(), |v| failure(v.view.load_url(&url))) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_load_html(
    view: *mut View,
    html: *const c_char,
    base: *const c_char,
) {
    let html = unsafe { take(html) }.unwrap_or_default();
    let base = unsafe { take(base) }.and_then(|b| Url::parse(&b).ok());
    unsafe { with(view, (), |v| v.view.load_html(&html, base.as_ref())) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_reload(view: *mut View) -> *mut c_char {
    unsafe { with(view, std::ptr::null_mut(), |v| failure(v.view.reload())) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_go_by(view: *mut View, delta: i32) -> bool {
    unsafe { with(view, false, |v| v.view.go_by(delta as isize).unwrap_or(true)) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_url(view: *mut View) -> *mut c_char {
    unsafe { with(view, std::ptr::null_mut(), |v| give(v.view.url().as_str())) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_title(view: *mut View) -> *mut c_char {
    let null = std::ptr::null_mut();
    unsafe { with(view, null, |v| v.view.title().map_or(null, give)) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_advance(view: *mut View, milliseconds: u32) {
    let time = Duration::from_millis(milliseconds.into());
    unsafe { with(view, (), |v| v.view.advance(time)) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_next_event(view: *mut View, text: *mut *mut c_char) -> i32 {
    let event = unsafe {
        with(view, None, |v| {
            v.events.extend(v.view.take_events());
            v.events.pop_front()
        })
    };
    let (kind, says) = match event {
        None => (0, None),
        Some(Event::Loaded(url)) => (1, Some(url.to_string())),
        Some(Event::UrlChanged(url)) => (2, Some(url.to_string())),
        Some(Event::Title(title)) => (3, Some(title)),
        Some(Event::LoadFailed(url, why)) => (4, Some(format!("{url}\n{why}"))),
        Some(Event::Console(_, line)) => (5, Some(line)),
        Some(Event::ScriptError(error)) => (6, Some(error)),
        Some(_) => (7, None),
    };
    if let Some(out) = unsafe { text.as_mut() } {
        *out = says.map_or(std::ptr::null_mut(), |s| give(&s));
    }
    kind
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_resize(view: *mut View, width: u32, height: u32) {
    unsafe { with(view, (), |v| v.view.resize(width, height)) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_mouse_move(view: *mut View, x: f32, y: f32) {
    unsafe { with(view, (), |v| v.view.mouse_move(Some((x, y)))) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_mouse_leave(view: *mut View) {
    unsafe { with(view, (), |v| v.view.mouse_move(None)) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_mouse_button(view: *mut View, down: bool) {
    unsafe { with(view, (), |v| v.view.mouse_button(down)) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_other_button(view: *mut View, button: u8, down: bool) {
    unsafe { with(view, (), |v| v.view.other_button(button, down)) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_set_touch_screen(view: *mut View, touch_screen: bool) {
    unsafe { with(view, (), |v| v.view.set_touch_screen(touch_screen)) }
}

/// `phase` is an `int`, not the enum: C may pass any number.
#[no_mangle]
pub unsafe extern "C" fn starfish_view_touch(view: *mut View, id: u32, phase: i32, x: f32, y: f32) {
    let phase = match phase {
        0 => TouchPhase::Down,
        1 => TouchPhase::Move,
        2 => TouchPhase::Up,
        3 => TouchPhase::Cancel,
        _ => return,
    };
    unsafe { with(view, (), |v| v.view.touch(id, phase, x, y)) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_wheel(view: *mut View, dy: f32) {
    unsafe { with(view, (), |v| v.view.wheel(0.0, dy)) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_modifiers(
    view: *mut View,
    alt: bool,
    ctrl: bool,
    shift: bool,
) {
    unsafe { with(view, (), |v| v.view.modifiers(alt, ctrl, shift)) }
}

/// `key` is an `int`, not the enum: C may pass any number.
#[no_mangle]
pub unsafe extern "C" fn starfish_view_key(view: *mut View, key: i32) {
    if let Some(&key) = usize::try_from(key).ok().and_then(|k| KEYS.get(k)) {
        unsafe { with(view, (), |v| v.view.key(key)) }
    }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_type_text(view: *mut View, text: *const c_char) {
    let text = unsafe { take(text) }.unwrap_or_default();
    unsafe { with(view, (), |v| v.view.type_text(&text)) }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_evaluate(
    view: *mut View,
    code: *const c_char,
    failed: *mut bool,
) -> *mut c_char {
    let code = unsafe { take(code) }.unwrap_or_default();
    let crashed = Err("the engine failed".to_string());
    let result = unsafe { with(view, crashed, |v| evaluate(&mut v.view, &code)) };
    if let Some(failed) = unsafe { failed.as_mut() } {
        *failed = result.is_err();
    }
    give(&result.unwrap_or_else(|e| e))
}

#[cfg(feature = "js")]
fn evaluate(view: &mut WebView, code: &str) -> Result<String, String> {
    let value = view.evaluate(code)?;
    Ok(value.map_or("undefined".into(), |v| v.to_string()))
}

#[cfg(not(feature = "js"))]
fn evaluate(_: &mut WebView, _: &str) -> Result<String, String> {
    Err("built without scripting".into())
}

#[no_mangle]
pub unsafe extern "C" fn starfish_view_pixels(
    view: *mut View,
    pixels: *mut u8,
    size: usize,
) -> bool {
    unsafe {
        with(view, false, |v| {
            let (width, height) = v.view.size();
            if pixels.is_null() || size != width as usize * height as usize * 4 {
                return false;
            }
            // Opaque, so premultiplied and plain colors are the same.
            let shot = v.view.screenshot();
            std::ptr::copy_nonoverlapping(shot.data().as_ptr(), pixels, size);
            true
        })
    }
}

#[no_mangle]
pub unsafe extern "C" fn starfish_string_free(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}
