//! `starfish wpt drive` (E105-M4), the child that runs a testharness test
//! which acts as a user (`testdriver.js`): it opens the page in a [`WebView`]
//! and does what `tools/wpt/testdriver-vendor.js` asks for.

use std::time::Duration;

use serde_json::Value;
use starfish::{Document, Event, Key, NodeId, Settings, TouchPhase, WebView};

const BINDING: &str = "__sfDriver";
/// One frame.
const TICK: Duration = Duration::from_millis(16);

/// `starfish wpt drive <url>`: run the test, printing what it logs, until the
/// harness is done (`testharnessreport.js` gives up after 10 s of page time, 60 s in a long test).
pub fn drive(args: Vec<String>) -> Result<(), String> {
    let [url] = &args[..] else { return Err("usage: starfish wpt drive <url>".into()) };
    // E190-M1: its https hosts have a certificate of the test CA.
    let loader = starfish_net::RouterLoader::for_wpt(Duration::from_secs(30));
    let mut view = WebView::new(Settings { width: 800, height: 600, loader, ..Default::default() });
    let mut setup = starfish::Setup::default();
    setup.bindings.push(BINDING.into());
    view.set_setup(setup);
    view.load_url(url).map_err(|e| e.to_string())?;
    let mut driver = Driver::default();
    loop {
        let mut quiet = true;
        for event in view.take_events() {
            match event {
                Event::Console(_, line) => {
                    println!("[console] {line}");
                    if line.starts_with("WPTR DONE ") {
                        return Ok(());
                    }
                }
                Event::ScriptError(e) => println!("[error] {e}"),
                Event::Message(name, command) if name == BINDING => {
                    quiet = false;
                    driver.run(&mut view, &command)?;
                }
                _ => {}
            }
        }
        view.advance(TICK);
        if quiet {
            // Page time runs faster than the clock, but leaves the network some.
            std::thread::sleep(TICK / 8);
        }
    }
}

/// The modifier keys held.
#[derive(Default)]
struct Driver {
    alt: bool,
    ctrl: bool,
    shift: bool,
}

impl Driver {
    /// Take one step and tell the page that it is done.
    fn run(&mut self, view: &mut WebView, command: &str) -> Result<(), String> {
        let command: Value = serde_json::from_str(command).map_err(|e| e.to_string())?;
        let (value, error) = match self.step(view, &command) {
            Ok(value) => (value, None),
            Err(error) => (Value::Null, Some(error)),
        };
        let done = format!("__sfDriverDone({}, {}, {value})", command["id"], Value::from(error));
        // The step may have left the page.
        let _ = view.evaluate(&done);
        Ok(())
    }

    fn step(&mut self, view: &mut WebView, command: &Value) -> Result<Value, String> {
        let number = |name: &str| command[name].as_f64().unwrap_or(0.0) as f32;
        match command["do"].as_str().unwrap_or_default() {
            "move" => {
                view.pen(command["pen"] == true); // E177-M5
                view.mouse_move(Some((number("x"), number("y"))));
            }
            what @ ("down" | "up") => match command["button"].as_u64() {
                Some(0) => view.mouse_button(what == "down"),
                Some(button) => view.other_button(button as u8, what == "down"),
                None => return Err("which button?".into()),
            },
            "touch" => {
                let phase = match command["phase"].as_str() {
                    Some("down") => TouchPhase::Down,
                    Some("move") => TouchPhase::Move,
                    Some("up") => TouchPhase::Up,
                    _ => TouchPhase::Cancel,
                };
                view.touch(number("finger") as u32, phase, number("x"), number("y"));
            }
            "wheel" => view.wheel(number("x"), number("y")),
            "wait" => view.advance(Duration::from_secs_f32(number("ms") / 1000.0)),
            "resize" => view.resize(number("width") as u32, number("height") as u32),
            what @ ("keydown" | "keyup") => {
                self.key(view, command["key"].as_str().unwrap_or_default(), what == "keydown")
            }
            what @ ("role" | "label") => {
                let node = element(view.page().document(), &command["path"]).ok_or("no such element")?;
                // E105-M5
                return Ok(view.accessibility(|ax| match what {
                    "role" => ax.role(node).into(),
                    _ => ax.name(node).into(),
                }));
            }
            other => return Err(format!("no '{other}' step")),
        }
        view.advance(TICK);
        Ok(Value::Null)
    }

    /// A key by its WebDriver value: a character, or a code point of the
    /// private use area for the others.
    fn key(&mut self, view: &mut WebView, key: &str, down: bool) {
        let held = match key {
            "\u{e008}" | "\u{e050}" => &mut self.shift,
            "\u{e009}" | "\u{e051}" => &mut self.ctrl,
            "\u{e00a}" | "\u{e052}" => &mut self.alt,
            // The engine makes `keyup` itself, after `keydown`.
            _ if !down => return,
            _ => return self.press(view, key),
        };
        *held = down;
        view.modifiers(self.alt, self.ctrl, self.shift);
    }

    fn press(&self, view: &mut WebView, key: &str) {
        let named = match key {
            "\u{e003}" => Key::Backspace,
            "\u{e004}" | "\t" => Key::Tab,
            "\u{e006}" | "\u{e007}" | "\n" | "\r" => Key::Enter,
            "\u{e00c}" => Key::Escape,
            "\u{e00d}" | " " => Key::Space,
            "\u{e00e}" => Key::PageUp,
            "\u{e00f}" => Key::PageDown,
            "\u{e010}" => Key::End,
            "\u{e011}" => Key::Home,
            "\u{e012}" => Key::Left,
            "\u{e013}" => Key::Up,
            "\u{e014}" => Key::Right,
            "\u{e015}" => Key::Down,
            "\u{e017}" => Key::Delete,
            "a" | "A" if self.ctrl => Key::A,
            "c" | "C" if self.ctrl => Key::C,
            "x" | "X" if self.ctrl => Key::X,
            "v" | "V" if self.ctrl => Key::V,
            _ if self.ctrl => return,
            _ => return view.type_text(key),
        };
        view.key_with_text(Some(named), if named == Key::Space { " " } else { "" });
    }
}

/// The element at the end of a path from the document: indices of children,
/// and -1 for the shadow root.
fn element(doc: &Document, path: &Value) -> Option<NodeId> {
    path.as_array()?.iter().try_fold(doc.root(), |n, at| match at.as_u64() {
        Some(i) => doc.children(n).get(i as usize).copied(),
        None => doc.shadow_root(n),
    })
}

#[cfg(test)]
mod tests {
    use super::super::harness::VENDOR;
    use super::*;

    #[test]
    fn the_vendor_script_drives_the_page() {
        let mut view = WebView::new(Settings { width: 300, height: 200, ..Default::default() });
        let mut setup = starfish::Setup::default();
        setup.bindings.push(BINDING.into());
        view.set_setup(setup);
        let page = format!(
            "<body style='margin:0'><input id=i><button id=b>go</button>
             <div id=t style='height:20px'></div><div id=s style='height:50px;overflow:auto'><p style='height:500px'></div>
             <script>window.test_driver_internal = {{}};</script><script>{VENDOR}</script><script>
             const d = test_driver_internal;
             b.onclick = (e) => console.log('click', i.value, e.shiftKey);
             (async () => {{
               await d.send_keys(i, 'abc\\uE003');
               await d.action_sequence([
                 {{ type: 'key', actions: [{{ type: 'keyDown', value: '\\uE008' }}] }},
                 {{ type: 'pointer', parameters: {{ pointerType: 'mouse' }}, actions: [
                   {{ type: 'pause', duration: 5 }}, {{ type: 'pointerMove', x: 0, y: 0, origin: b }},
                   {{ type: 'pointerDown', button: 0 }}, {{ type: 'pointerUp', button: 0 }}] }}]);
               await d.action_sequence([{{ type: 'wheel', actions: [
                 {{ type: 'scroll', x: 0, y: 0, deltaX: 0, deltaY: 40, origin: s }}] }}]);
               for (const e of ['contextmenu', 'pointerup', 'click']) t.addEventListener(e, (e) => console.log(e.type, e.pointerType));
               const at = {{ type: 'pointerMove', x: 0, y: 0, origin: t }};
               const press = (button) => [at, {{ type: 'pointerDown', button }}, {{ type: 'pointerUp', button }}];
               await d.action_sequence([{{ type: 'pointer', id: 'm', parameters: {{ pointerType: 'mouse' }}, actions: press(2) }}]);
               await d.action_sequence([{{ type: 'pointer', id: 'f', parameters: {{ pointerType: 'touch' }}, actions: press(0) }}]);
               await d.action_sequence([{{ type: 'pointer', id: 'p', parameters: {{ pointerType: 'pen' }}, actions: press(0) }}]);
               console.log(s.scrollTop > 0);
             }})();</script>"
        );
        view.load_html(&page, None);
        let (mut driver, mut said) = (Driver::default(), Vec::new());
        for _ in 0..40 {
            for event in view.take_events() {
                match event {
                    Event::Message(_, command) => driver.run(&mut view, &command).unwrap(),
                    Event::Console(_, line) => said.push(line),
                    Event::ScriptError(e) => panic!("{e}"),
                    _ => {}
                }
            }
            view.advance(TICK);
        }
        let want = [
            "click ab true", "contextmenu mouse", "pointerup mouse", "pointerup touch", "click touch",
            "pointerup pen", "click pen", "true",
        ];
        assert_eq!(said, want);
    }
}
