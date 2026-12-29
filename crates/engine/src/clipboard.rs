//! E101-M3: the window's clipboard — Ctrl+A / C / X / V and Shift+arrows in
//! the shell — and the system clipboard behind the [`Clipboard`] trait
//! (defined next to `navigator.clipboard` in `starfish_js`, so the page's
//! scripts and the shell share one object).

use std::cell::RefCell;
use std::ffi::OsStr;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;

pub use starfish_paint::{Clipboard, MemoryClipboard};
use starfish_paint::{CaretMove, NodeId};

use crate::shell::{Doc, Input, Key};

/// The system clipboard through a command-line tool: (program, arguments)
/// to copy stdin and to print the clipboard.
// shortcut: one process per copy / paste, plain text only, and only the
// Linux tools below (elsewhere, or with none installed, the clipboard is
// in-memory: copy and paste work inside the window only); use a clipboard
// crate — or the windowing library's clipboard — once one is vendored.
pub struct SystemClipboard {
    copy: (PathBuf, &'static [&'static str]),
    paste: (PathBuf, &'static [&'static str]),
    /// E191-M2: what was copied here last, text and HTML: the tools take one of them.
    copied: RefCell<(String, String)>,
}

/// (copy program, its arguments, paste program, its arguments, the
/// environment variable of the display it needs).
type Tool = (&'static str, &'static [&'static str], &'static str, &'static [&'static str], &'static str);
const TOOLS: [Tool; 3] = [
    ("wl-copy", &[], "wl-paste", &["--no-newline"], "WAYLAND_DISPLAY"),
    ("xclip", &["-selection", "clipboard", "-in"], "xclip", &["-selection", "clipboard", "-out"], "DISPLAY"),
    ("xsel", &["--clipboard", "--input"], "xsel", &["--clipboard", "--output"], "DISPLAY"),
];

impl SystemClipboard {
    /// The first tool whose programs are in a directory of `path` and whose
    /// display `has_display` says is there.
    fn find(path: &OsStr, has_display: impl Fn(&str) -> bool) -> Option<SystemClipboard> {
        let program = |name: &str| std::env::split_paths(path).map(|d| d.join(name)).find(|p| p.is_file());
        TOOLS.iter().filter(|t| has_display(t.4)).find_map(|&(copy, copy_args, paste, paste_args, _)| {
            Some(SystemClipboard { copy: (program(copy)?, copy_args), paste: (program(paste)?, paste_args), copied: Default::default() })
        })
    }
}

impl Clipboard for SystemClipboard {
    fn get(&self) -> String {
        let out = Command::new(&self.paste.0).args(self.paste.1).stdin(Stdio::null()).output();
        // An empty clipboard is a failure exit for some tools.
        out.ok().filter(|o| o.status.success()).map_or(String::new(), |o| String::from_utf8_lossy(&o.stdout).into_owned())
    }

    fn set(&self, text: &str) {
        // The text goes through stdin, never through a command line. The
        // tools keep serving the selection in a child of their own, so
        // their output must not be a pipe we would wait on.
        let child = Command::new(&self.copy.0)
            .args(self.copy.1)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = child {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = child.wait();
        }
    }

    fn html(&self, text: &str) -> String {
        let copied = self.copied.borrow();
        if copied.0 == text { copied.1.clone() } else { String::new() }
    }

    fn set_html(&self, text: &str, html: &str) {
        self.set(text);
        self.copied.replace((text.to_string(), html.to_string()));
    }
}

/// The clipboard of a real window: the system one when a tool for it is on
/// `PATH`, else an in-memory one.
pub fn system() -> Rc<dyn Clipboard> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    match SystemClipboard::find(&path, |var| std::env::var_os(var).is_some()) {
        Some(c) => Rc::new(c),
        None => Rc::new(MemoryClipboard::default()),
    }
}

/// A caret key in the focused text control `f`: with Shift it extends the
/// selection (and fires `select`), else it moves the caret. Returns whether
/// the selection changed.
pub fn caret_key<D: Doc>(doc: &mut D, f: NodeId, to: CaretMove, shift: bool) -> bool {
    if !shift {
        return doc.move_caret(f, to);
    }
    let changed = doc.extend_caret(f, to);
    if changed && doc.text_control(f).is_some() {
        doc.event(f, "select");
    }
    changed
}

/// Ctrl+A / C / X / V of this frame, for the focused element `focus` (or
/// the document). Returns whether the document changed.
/// - A selects the whole text control, else the document's body.
/// - C / X fire `copy` / `cut` (at `focus`, else the body); uncancelled,
///   the selected text goes to the clipboard and X deletes it (`input`);
///   cancelled, what the listener put in `clipboardData` goes there instead.
/// - V fires `paste` with the clipboard's text; uncancelled, it is typed
///   into `focus` (`input`).
// shortcut: no `keydown` / `keyup` is fired for these keys (like the other
// keys the shell handles itself); add them with keyboard shortcuts for pages.
pub fn shortcuts<D: Doc>(doc: &mut D, clipboard: &dyn Clipboard, focus: Option<NodeId>, input: &Input) -> bool {
    if !input.ctrl || input.alt {
        return false;
    }
    let pressed = |k| input.keys.contains(&k);
    let mut mutated = false;
    // E191-M1: a script may put the selection in an editing host without the focus, or in
    // another one than has it.
    let place = |doc: &D| {
        let field = focus.filter(|&f| doc.text_control(f).is_some());
        field.or_else(|| doc.selection().map(|s| s.focus.node).filter(|&n| doc.editing_host(n))).or(focus)
    };
    if pressed(Key::A) && doc.select_all(focus) {
        mutated = true;
        if let Some(f) = focus.filter(|&f| doc.text_control(f).is_some()) {
            doc.event(f, "select");
        }
    }
    for (key, ty) in [(Key::C, "copy"), (Key::X, "cut")] {
        if !pressed(key) {
            continue;
        }
        let (prevented, data, changed) = doc.clipboard_event(focus, ty, ("", ""));
        mutated |= changed;
        if prevented {
            if let Some((text, html)) = data {
                clipboard.set_html(&text, &html);
            }
            continue;
        }
        let text = doc.copy_text(focus);
        if text.is_empty() {
            continue; // nothing selected: the clipboard keeps what it has
        }
        clipboard.set_html(&text, &doc.copy_html(focus));
        if let Some(f) = place(doc).filter(|_| ty == "cut") {
            mutated |= doc.cut(f);
        }
    }
    if pressed(Key::V) {
        let text = clipboard.get();
        let html = clipboard.html(&text);
        let (prevented, _, changed) = doc.clipboard_event(focus, "paste", (&text, &html));
        mutated |= changed;
        if let Some(f) = place(doc).filter(|_| !prevented && !text.is_empty()) {
            mutated |= doc.paste(f, &text, &html);
        }
    }
    mutated
}

#[cfg(test)]
mod e101_tests {
    use super::*;

    /// A directory with a fake `xsel` that keeps the "clipboard" in a file
    /// next to it.
    #[cfg(unix)]
    fn fake_tools(name: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("starfish-e101-m3-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = "#!/bin/sh\ncase \"$*\" in\n*--output) cat \"$0.data\" ;;\n*) cat > \"$0.data\" ;;\nesac\n";
        let tool = dir.join("xsel");
        std::fs::write(&tool, script).unwrap();
        std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn the_system_clipboard_pipes_text_through_the_tool_on_path() {
        let dir = fake_tools("pipe");
        let x11 = |var: &str| var == "DISPLAY";
        let clip = SystemClipboard::find(dir.as_os_str(), x11).expect("xsel is on the path");
        assert_eq!(clip.get(), "", "an empty clipboard (the tool fails)");
        // Shell metacharacters and quotes are data, not a command line.
        let text = "it's \"$(echo no)\" `x`; 한글\nline 2";
        clip.set(text);
        assert_eq!(clip.get(), text);
        // No display for the tool, or no tool: no system clipboard.
        assert!(SystemClipboard::find(dir.as_os_str(), |_| false).is_none());
        assert!(SystemClipboard::find(OsStr::new("/nonexistent"), x11).is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_memory_clipboard_keeps_the_last_text() {
        let clip = MemoryClipboard::default();
        assert_eq!(clip.get(), "");
        clip.set("a");
        clip.set("b");
        assert_eq!(clip.get(), "b");
    }
}
