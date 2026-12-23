//! E152-M3: the fonts a document brings. Each `@font-face` rule and `FontFace` is in
//! the font matcher from the start; the first text that matches one asks for its file
//! (`FontDb::resolve_id`), and who laid that text out has it loaded and does it again.
//! So a page with a hundred slices of a Korean font gets those its text is in.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, RandomState};
use std::rc::Rc;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use fontdb::{Source, ID};
use rustybuzz::ttf_parser::Face;
use starfish_css::{FontFaceRule, FontSrc};
use starfish_layout::{FaceState, FontQuery, TextMeasurer, WebFace, WebFonts};

use crate::font::{unharmed, FontDb};
use crate::lru::Lru;

/// The files of fonts, plain and checked.
type File = Arc<Vec<u8>>;

/// How many bytes of fonts are kept for the next page that brings the same file.
const KEPT: usize = 32 << 20;

/// What `open` made of a file, by its size and a hash of it.
type Opened = Lru<(usize, u64), Option<File>>;

/// The font in `bytes`, unpacked; `None` if there is none we can draw. E152-M3: once
/// for all pages.
fn open(bytes: Vec<u8>) -> Option<File> {
    static OPENED: LazyLock<(RandomState, Mutex<Opened>)> =
        LazyLock::new(|| (RandomState::new(), Mutex::new(Lru::new(KEPT))));
    let (hasher, opened) = &*OPENED;
    let key = (bytes.len(), hasher.hash_one(&bytes));
    let lock = || opened.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(font) = lock().get(&key, Option::clone) {
        return font;
    }
    #[cfg(feature = "web-fonts")]
    let bytes = crate::woff::unpack(&bytes).unwrap_or(bytes);
    let fine = || Face::parse(&bytes, 0).ok().filter(crate::sane::drawable).map(|_| ());
    let font = unharmed(fine).map(|_| Arc::new(bytes));
    let size = 100 + font.as_ref().map_or(0, |f| f.len());
    lock().insert(key, font.clone(), size);
    font
}

/// A face, and what became of it.
struct Entry {
    face: WebFace,
    /// The next of its sources to try.
    next: usize,
    font: Option<(Source, u32)>,
    /// Its place in the matcher, and whether its font is there.
    id: Option<(ID, bool)>,
}

/// The faces a document brings.
#[derive(Default)]
pub(crate) struct Web {
    entries: Vec<Entry>,
    /// The numbers of the faces in the matcher without their font.
    pending: HashMap<ID, u32>,
    /// Those of them that text needs.
    asked: Vec<u32>,
    /// The files so far, by URL; `None`: no font there.
    files: HashMap<String, Option<File>>,
    numbers: u32,
    /// How many times another face became the one for some text.
    changes: u64,
}

impl Web {
    /// Whether the face at `id` is not loaded; it is asked for then.
    pub fn asks(&mut self, id: ID) -> bool {
        // (Most documents bring none, and later all are there.)
        let number = match self.pending.is_empty() {
            true => return false,
            false => self.pending.get(&id).copied(),
        };
        self.asked.extend(number.filter(|n| !self.asked.contains(n)));
        number.is_some()
    }

    /// The bytes of the fonts, each once.
    pub fn bytes(&self) -> usize {
        self.sources().iter().map(|b| b.len()).sum()
    }

    fn sources(&self) -> Vec<&[u8]> {
        let mut seen = HashSet::new();
        let fonts = self.entries.iter().filter_map(|e| match &e.font {
            Some((Source::Binary(b), _)) => Some((**b).as_ref()),
            _ => None,
        });
        fonts.filter(|b| seen.insert(b.as_ptr())).collect()
    }

    fn new_number(&mut self) -> u32 {
        self.numbers += 1;
        self.numbers
    }

    fn entry(&mut self, number: u32) -> Option<&mut Entry> {
        self.entries.iter_mut().find(|e| e.face.number == number)
    }
}

impl Entry {
    fn new(number: u32, css: bool, rule: FontFaceRule) -> Entry {
        let face = WebFace { number, css, shown: css, rule, state: FaceState::Unloaded };
        Entry { face, next: 0, font: None, id: None }
    }

    fn loaded(&mut self, font: (Source, u32)) {
        self.font = Some(font);
        self.face.state = FaceState::Loaded;
    }
}

fn source(file: File) -> (Source, u32) {
    (Source::Binary(file), 0)
}

impl FontDb {
    /// The installed font that `local(name)` names.
    // shortcut: a full name ("Roboto Bold") is compared with the PostScript name
    // ("Roboto-Bold"); read the names of all installed fonts when one differs in more.
    fn local(&self, name: &str) -> Option<(Source, u32)> {
        let db = self.db.borrow();
        let web = self.web.borrow();
        let own: HashSet<ID> = web.entries.iter().filter_map(|e| Some(e.id?.0)).collect();
        let faces = || db.faces().filter(|f| !own.contains(&f.id));
        let plain = |s: &str| s.replace([' ', '-'], "").to_ascii_lowercase();
        let family = faces().filter(|f| f.families.iter().any(|n| n.0.eq_ignore_ascii_case(name)));
        let regular = family.min_by_key(|f| {
            let upright = f.style == fontdb::Style::Normal;
            (!upright, f.stretch != fontdb::Stretch::Normal, f.weight.0.abs_diff(400))
        });
        let named = || faces().find(|f| plain(&f.post_script_name) == plain(name));
        regular.or_else(named).map(|f| (f.source.clone(), f.index))
    }

    /// E152-M3: changes when text may look another way than before.
    pub(crate) fn changes(&self) -> u64 {
        self.web.borrow().changes
    }

    /// Have the matcher know the faces as they are now.
    fn update(&self) {
        let web = &mut *self.web.borrow_mut();
        // Of two rules for the same text the later one counts, if it has a font.
        let mut seen = HashSet::new();
        for e in web.entries.iter_mut().rev() {
            let rule = &e.face.rule;
            let more = &rule.descriptors;
            let stretch = more.stretch.map(|(a, b)| (a.to_bits(), b.to_bits()));
            let family = rule.family.trim().to_ascii_lowercase();
            let style = rule.style.map(|s| s as u8).filter(|&s| s > 0);
            let weight = rule.weight.unwrap_or(400);
            let key = (family, weight, style, stretch, more.unicode_range.clone());
            let there = e.face.shown && e.face.state != FaceState::Error && seen.insert(key);
            let loaded = e.font.is_some();
            if let Some((id, _)) = e.id.filter(|&(_, with)| !there || with != loaded) {
                self.unregister(id);
                e.id = None;
            }
            if there && e.id.is_none() {
                e.id = Some((self.register(rule, e.font.clone()), loaded));
            }
        }
        let there = web.entries.iter().filter(|e| e.id.is_some());
        self.registered(there.map(|e| &e.face.rule));
        let pending = web.entries.iter().filter_map(|e| match e.id {
            Some((id, false)) => Some((id, e.face.number)),
            _ => None,
        });
        web.pending = pending.collect();
        web.changes += 1;
    }
}

impl WebFonts for FontDb {
    fn set_rules(&self, rules: Vec<FontFaceRule>) {
        {
            let web = &mut *self.web.borrow_mut();
            let css = web.entries.iter().filter(|e| e.face.css);
            if css.map(|e| &e.face.rule).eq(&rules) {
                return;
            }
            // One that was there stays as it is.
            let old = std::mem::take(&mut web.entries);
            let (mut old, own): (Vec<_>, Vec<_>) = old.into_iter().partition(|e| e.face.css);
            for rule in rules {
                let entry = match old.iter().position(|e| e.face.rule == rule) {
                    Some(i) => old.remove(i),
                    None => Entry::new(web.new_number(), true, rule),
                };
                web.entries.push(entry);
            }
            web.entries.extend(own);
            old.iter().filter_map(|e| e.id).for_each(|(id, _)| self.unregister(id));
            let named = |src: &FontSrc| match src {
                FontSrc::Url { url, .. } => Some(url.clone()),
                FontSrc::Local(_) => None,
            };
            let all = web.entries.iter().flat_map(|e| &e.face.rule.src);
            let used: HashSet<String> = all.filter_map(named).collect();
            web.files.retain(|url, _| used.contains(url));
        }
        self.update();
    }

    fn waits(&self) -> bool {
        !self.web.borrow().asked.is_empty()
    }

    fn load(&self, fetch: &dyn Fn(&[String]) -> Vec<Option<Vec<u8>>>) {
        let mut left = std::mem::take(&mut self.web.borrow_mut().asked);
        while !left.is_empty() {
            // The next file of each, together.
            let mut urls: Vec<String> = Vec::new();
            for &number in &left {
                let web = self.web.borrow();
                let of = web.entries.iter().find(|e| e.face.number == number);
                let next = of.and_then(|e| e.face.rule.src.get(e.next));
                if let Some(FontSrc::Url { url, .. }) = next {
                    if !web.files.contains_key(url) && !urls.contains(url) {
                        urls.push(url.clone());
                    }
                }
            }
            let files = if urls.is_empty() { Vec::new() } else { fetch(&urls) };
            let files = urls.into_iter().zip(files.into_iter().map(|f| f.and_then(open)));
            self.web.borrow_mut().files.extend(files);
            left.retain(|&number| {
                let next = {
                    let mut web = self.web.borrow_mut();
                    web.entry(number).map(|e| e.face.rule.src.get(e.next).cloned())
                };
                let Some(next) = next else { return false };
                let font = match &next {
                    Some(FontSrc::Url { url, .. }) => {
                        self.web.borrow().files.get(url).cloned().flatten().map(source)
                    }
                    Some(FontSrc::Local(name)) => self.local(name),
                    None => None,
                };
                let mut web = self.web.borrow_mut();
                let e = web.entry(number).expect("found above");
                match font {
                    Some(font) => e.loaded(font),
                    None if next.is_none() => e.face.state = FaceState::Error,
                    None => e.next += 1,
                }
                e.face.state == FaceState::Unloaded
            });
        }
        self.update();
    }

    fn faces(&self) -> Vec<WebFace> {
        self.web.borrow().entries.iter().map(|e| e.face.clone()).collect()
    }

    fn add(&self, rule: FontFaceRule, file: Option<Vec<u8>>) -> u32 {
        let mut web = self.web.borrow_mut();
        let number = web.new_number();
        let mut entry = Entry::new(number, false, rule);
        match file.map(open) {
            Some(Some(font)) => entry.loaded(source(font)),
            Some(None) => entry.face.state = FaceState::Error,
            None => {}
        }
        web.entries.push(entry);
        number
    }

    fn change(&self, face: u32, change: &mut dyn FnMut(&mut WebFace)) {
        if let Some(e) = self.web.borrow_mut().entry(face) {
            let was = e.face.clone();
            change(&mut e.face);
            if e.face.rule != was.rule {
                e.id.take().into_iter().for_each(|(id, _)| self.unregister(id));
            }
        }
        self.update();
    }

    fn pending(&self) -> bool {
        !self.web.borrow().pending.is_empty()
    }

    fn want(&self, characters: &str, q: &FontQuery) {
        self.first_available(q); // its metrics count for every line
        for c in characters.chars() {
            let families = self.families_for(&self.covering(c), q.family);
            let _ = families.iter().any(|name| self.has_or_waits(name, q, c));
        }
    }

    fn needed(&self, text: &str, q: &FontQuery) -> Vec<u32> {
        let mut out = Vec::new();
        for c in text.chars().collect::<HashSet<_>>() {
            for name in self.families_for(&self.covering(c), q.family) {
                let id = self.find_id(&FontQuery { family: std::slice::from_ref(&name), ..*q });
                let web = self.web.borrow();
                let of = web.entries.iter().find(|e| e.id.is_some_and(|i| i.0 == id));
                out.extend(of.map(|e| e.face.number));
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    fn ask(&self, face: u32) {
        let web = &mut *self.web.borrow_mut();
        let waits = |e: &&mut Entry| e.face.state == FaceState::Unloaded;
        if web.entry(face).filter(waits).is_some() && !web.asked.contains(&face) {
            web.asked.push(face);
        }
    }

    fn fresh(&self) -> Rc<dyn TextMeasurer> {
        Rc::new(FontDb::new())
    }
}

#[cfg(all(test, feature = "web-fonts"))]
mod tests {
    use std::cell::RefCell;

    use starfish_net::{
        CachingLoader, LoadError, NetRequest, NetResponse, Resource, ResourceLoader, Url,
    };
    use starfish_style::MediaPrefs;

    use crate::woff::tests::LETTERS;
    use crate::Page;

    /// Serves the letters of a font at every `.woff2`, with CORS but at `/closed`, and a
    /// sheet at `/s.css`; notes what it is asked for.
    #[derive(Default)]
    struct Net(RefCell<Vec<String>>);

    impl ResourceLoader for Net {
        fn fetch(&self, url: &Url) -> Result<Resource, LoadError> {
            self.0.borrow_mut().push(format!("own {}", url.path()));
            let bytes = match url.path() {
                "/css/s.css" => b"@font-face { font-family: s; src: url(../f/s.woff2) }".to_vec(),
                path if path.ends_with(".woff2") => LETTERS.to_vec(),
                _ => return Err(LoadError::NotFound(url.clone())),
            };
            let final_url = Some(url.clone());
            Ok(Resource { bytes, content_type: None, final_url, headers: Vec::new() })
        }

        fn request(&self, req: &NetRequest) -> Result<NetResponse, LoadError> {
            let origin = req.headers.iter().find(|h| h.0 == "Origin").map(|h| &h.1[..]);
            self.0.borrow_mut().push(format!("{} from {origin:?}", req.url));
            let any = ("access-control-allow-origin".to_string(), "*".to_string());
            Ok(NetResponse {
                status: 200,
                status_text: String::new(),
                headers: Vec::from_iter((req.url.path() != "/closed.woff2").then_some(any)),
                body: LETTERS.to_vec(),
                url: req.url.clone(),
                redirected: false,
            })
        }
    }

    /// The page, what was asked for since, and how wide "Hamburg" is in each family.
    fn page<'a>(html: &str, net: &'a Net) -> Page<'a> {
        let url = Url::parse("http://page.test/").unwrap();
        let loader = CachingLoader::new(net);
        let page = Page::load(html, &url, 400.0, loader, MediaPrefs::default());
        page.render(400.0, 0.0);
        page
    }

    fn loaded(page: &Page) -> Vec<String> {
        let faces = starfish_layout::WebFonts::faces(&*page.fonts).into_iter();
        let there = faces.filter(|f| f.state == starfish_layout::FaceState::Loaded);
        there.map(|f| f.rule.family).collect()
    }

    /// Only what text is in is loaded, each file once, from the place of its sheet, by
    /// the rules for fonts; what does not come falls back.
    #[test]
    fn fonts_load_when_text_needs_them() {
        let net = Net::default();
        let html = "<link rel=stylesheet href=/css/s.css><style>\
            @font-face { font-family: a; src: url(/a.woff2); unicode-range: U+41-5A }\
            @font-face { font-family: a; src: url(/b.woff2); unicode-range: U+61-7A }\
            @font-face { font-family: a; src: url(/c.woff2); unicode-range: U+AC00-D7A3 }\
            @font-face { font-family: a; src: url(/a.woff2); font-weight: 700 }\
            @font-face { font-family: no; src: url(http://b.test/closed.woff2) }\
            @font-face { font-family: far; src: url(/x.eot) format('embedded-opentype'), \
              local(no such), url(/404), url(http://b.test/open.woff2) }\
            @font-face { font-family: unused; src: url(/unused.woff2) }</style>\
            <p style='font-family: a'>Aa <b>bold</b></p><p style='font-family: s'>x</p>\
            <p style='font-family: no, far'>x</p><p style='font-family: unused; display: none'>x";
        let page = page(html, &net);
        assert_eq!(loaded(&page), ["s", "a", "a", "a", "far"]);
        let mut asked = net.0.borrow().clone();
        asked.retain(|a| !a.contains("css"));
        asked.sort();
        let from = "from Some(\"http://page.test\")";
        let far = ["closed", "open"].map(|n| format!("http://b.test/{n}.woff2 {from}"));
        let own = ["own /404", "own /a.woff2", "own /b.woff2", "own /f/s.woff2"].map(String::from);
        assert_eq!(asked, [&far[..], &own].concat());
        // The same file is one font, also on another page.
        let font = |page: &Page| {
            let web = page.fonts.web.borrow();
            let all: Vec<_> = web.sources().iter().map(|b| b.as_ptr()).collect();
            all
        };
        let again = self::page(html, &net);
        assert_eq!(font(&page).len(), 1);
        assert_eq!(font(&page), font(&again));
    }

    /// What a script puts in, or needs, is there for what it measures and what is drawn.
    #[cfg(feature = "js")]
    #[test]
    fn scripts_bring_fonts() {
        use base64::Engine;
        let file = base64::engine::general_purpose::STANDARD.encode(LETTERS);
        let html = format!(
            "<style>p {{ font: 40px mine, monospace }}</style><p><span id=t>Hamburg</span></p>\
             <script>const log = [], w = () => t.getBoundingClientRect().width, before = w();\
             const bytes = Uint8Array.from(atob('{file}'), (c) => c.charCodeAt(0));\
             const f = new FontFace('mine', bytes, {{ weight: '700' }});\
             document.fonts.onloading = () => log.push('loading');\
             document.fonts.add(f); log.push(f.status, w() < before);\
             f.weight = '400'; log.push(f.weight, document.fonts.check('40px mine'));\
             const g = new FontFace('late', 'url(/late.woff2)'); document.fonts.add(g);\
             log.push(g.status, document.fonts.check('9px late'));\
             document.fonts.load('9px late').then((l) => log.push(l[0] === g, g.status));\
             log.push(g.status, document.fonts.status);\
             new FontFace('bad', new ArrayBuffer(9)).loaded.catch((e) => log.push(e.name));\
             document.fonts.ready.then(() => {{ document.title = log.join(' ');\
               document.fonts.delete(g) }});</script>"
        );
        let net = Net::default();
        let page = page(&html, &net);
        let title = crate::document_title(page.document());
        let want = "loaded true 400 true unloaded false loading loading SyntaxError loading \
                    true loaded";
        assert_eq!(title.as_deref(), Some(want));
        assert_eq!(loaded(&page), ["mine", "late"]);
        assert_eq!(*net.0.borrow(), ["own /late.woff2"]);
        let shown = starfish_layout::WebFonts::faces(&*page.fonts);
        assert_eq!(shown.iter().map(|f| f.shown).collect::<Vec<_>>(), [true, false, false]);
    }

    /// A preloaded font is not asked for again.
    #[cfg(feature = "js")]
    #[test]
    fn preloaded_fonts_are_used() {
        let net = Net::default();
        let html = "<meta http-equiv=content-security-policy content=\"style-src 'unsafe-inline'\">\
            <link rel=preload as=font crossorigin href=http://b.test/open.woff2 \
              onload='document.title = 1'>\
            <style>@font-face { font-family: a; src: url(http://b.test/open.woff2) }</style>\
            <p style='font-family: a'>x";
        let page = page(html, &net);
        assert_eq!(crate::document_title(page.document()).as_deref(), Some("1"));
        assert_eq!((loaded(&page).len(), net.0.borrow().len()), (1, 1));
    }

    /// A frame has the fonts of its own document, a sheet a script changes counts.
    #[cfg(feature = "js")]
    #[test]
    fn fonts_are_of_a_document() {
        let net = Net::default();
        let html = "<style id=s>@font-face { font-family: a; src: url(/a.woff2) }</style>\
            <p style='font-family: a'>x</p>\
            <iframe srcdoc=\"<p style='font-family: a'>x\"></iframe><script>onload = () => {\
            s.textContent = s.textContent.replaceAll('a;', 'b;').replace('/a', '/b');\
            document.title = [document.fonts.size, frames[0].document.fonts.size,\
              document.fonts.values().next().value.family] }</script>";
        let page = page(html, &net);
        assert_eq!(crate::document_title(page.document()).as_deref(), Some("1,0,b"));
        assert!(loaded(&page).is_empty());
    }
}
