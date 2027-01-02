//! E233-M1: the joint session history (HTML §7.4.1): the entries of the page's window and
//! of its frames, in steps they share. The top realm holds it ([`crate::frames`]).
//!
//! The step is what the embedder has as the `id` of `HostRequest::PushState`: it gets one
//! for each step, also for those of frames, so its own back button goes through them.

use std::collections::HashMap;
use std::rc::Rc;

use starfish_net::Url;

use crate::frames::Load;
use crate::worker::clone::Cloned;

/// What a navigation does to the history.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum How {
    /// A new entry, unless the URL is the one that is shown.
    Auto,
    Replace,
    /// Back or forward to the entry of this step, or the shown one again.
    Step(u32),
}

/// A window or a frame, whatever document it shows. The window of the page is 0.
pub(crate) type Nav = u32;

#[derive(Clone)]
pub(crate) struct Entry {
    pub nav: Nav,
    pub step: u32,
    pub url: Url,
    /// `history.state`, serialized.
    pub state: Option<Rc<Cloned>>,
    /// Entries with the same one are of one document.
    pub doc: u32,
    /// How a frame gets the document again.
    pub load: Load,
    /// E233-M2: how far the window was scrolled when it was left, and whether the page
    /// scrolls back itself (`history.scrollRestoration`).
    pub scroll: Option<(f32, f32)>,
    pub manual: bool,
}

impl Entry {
    fn new(nav: Nav, step: u32, url: Url, doc: u32, load: Load) -> Self {
        Self { nav, step, url, state: None, doc, load, scroll: None, manual: false }
    }
}

pub(crate) struct Joint {
    /// The step the page is at.
    pub at: u32,
    /// What `history.go()` was called with and has not done yet, and the step it starts from.
    going: Option<(u32, Vec<i64>)>,
    next: u32,
    entries: Vec<Entry>,
    /// The step of the entry each window shows.
    shown: HashMap<Nav, u32>,
    /// The frames of each document, in the order they came.
    nested: Vec<(u32, Nav)>,
}

impl Joint {
    pub fn new(url: Url) -> Self {
        let entry = Entry::new(0, 0, url, 0, Load::Attrs);
        Self { at: 0, going: None, next: 1, entries: vec![entry], shown: HashMap::from([(0, 0)]), nested: Vec::new() }
    }

    fn fresh(&mut self) -> u32 {
        self.next += 1;
        self.next - 1
    }

    /// The entry `nav` shows.
    pub fn shown(&self, nav: Nav) -> Option<&Entry> {
        let step = self.shown.get(&nav)?;
        self.entries.iter().find(|e| e.nav == nav && e.step == *step)
    }

    pub fn shown_mut(&mut self, nav: Nav) -> Option<&mut Entry> {
        let step = self.shown.get(&nav)?;
        self.entries.iter_mut().find(|e| e.nav == nav && e.step == *step)
    }

    /// The entry `nav` has at `step`: the last one up to it.
    pub fn target(&self, nav: Nav, step: u32) -> Option<&Entry> {
        let own = || self.entries.iter().filter(|e| e.nav == nav);
        own().filter(|e| e.step <= step).max_by_key(|e| e.step).or_else(|| own().min_by_key(|e| e.step))
    }

    /// The steps there are, in order.
    fn steps(&self) -> Vec<u32> {
        let mut steps: Vec<u32> = self.entries.iter().map(|e| e.step).collect();
        steps.sort_unstable();
        steps.dedup();
        steps
    }

    pub fn len(&self) -> usize {
        self.steps().len()
    }

    /// The step `by` steps from here, or from where it goes.
    pub fn from_here(&self, by: i64) -> Option<u32> {
        self.from(self.goes().unwrap_or(self.at), by)
    }

    fn from(&self, at: u32, by: i64) -> Option<u32> {
        let steps = self.steps();
        let here = steps.iter().rposition(|&s| s <= at)?;
        steps.get(usize::try_from(here as i64 + by).ok()?).copied()
    }

    /// `history.go(by)`: whether it is the first one in the queue.
    pub fn queue(&mut self, by: i64) -> bool {
        let going = self.going.get_or_insert((self.at, Vec::new()));
        going.1.push(by);
        going.1.len() == 1
    }

    /// The steps the queued ones lead to, one after another. A step from before there was
    /// any of them counts from there, whatever was added since.
    pub fn take_queue(&mut self) -> Vec<u32> {
        let steps = self.way();
        self.going = None;
        steps
    }

    fn way(&self) -> Vec<u32> {
        let Some((mut at, by)) = self.going.clone() else { return Vec::new() };
        let way = by.into_iter().filter_map(|by| {
            at = self.from(at, by)?;
            Some(at)
        });
        way.collect()
    }

    fn goes(&self) -> Option<u32> {
        self.way().pop()
    }

    /// Whether `history.go()` brings `nav` to another entry soon.
    pub fn leaves(&self, nav: Nav) -> bool {
        let to = self.goes().and_then(|step| self.target(nav, step));
        to.is_some_and(|to| self.shown(nav).is_some_and(|e| e.step != to.step))
    }

    /// `nav` shows `url` now. `doc`: a document it had before, `None`: a new one.
    /// Whether that made a step.
    pub fn commit(&mut self, nav: Nav, how: How, url: Url, state: Option<Rc<Cloned>>, doc: Option<u32>, load: Load) -> bool {
        let doc = doc.unwrap_or_else(|| self.fresh());
        let push = how == How::Auto;
        let step = match how {
            How::Auto => {
                self.entries.retain(|e| e.step <= self.at);
                self.at += 1;
                self.at
            }
            How::Replace => self.shown.get(&nav).copied().unwrap_or(self.at),
            How::Step(step) => step,
        };
        let manual = self.shown(nav).is_some_and(|e| e.doc == doc && e.manual);
        let old = self.entries.iter().position(|e| e.nav == nav && e.step == step);
        let old = old.map(|i| self.entries.swap_remove(i)).filter(|_| matches!(how, How::Step(_)));
        let new = Entry { state, manual, ..Entry::new(nav, step, url, doc, load) };
        self.entries.push(match old {
            Some(old) => Entry { scroll: old.scroll, manual: old.manual, ..new },
            None => new,
        });
        self.shown.insert(nav, step);
        self.prune();
        push
    }

    /// `nav` goes to another entry of the document it shows.
    pub fn show(&mut self, nav: Nav, step: u32) {
        self.shown.insert(nav, step);
    }

    /// The embedder says the window is at `url`, `step`. `new`: the user went to a
    /// fragment there.
    pub fn at_window(&mut self, url: &Url, step: u32, new: bool) {
        if new {
            self.entries.retain(|e| e.step < step);
            self.prune();
        }
        // (Its scripts may have started after it left some entries.)
        let last = self.entries.iter().map(|e| e.step).max();
        let here = self.at == step && self.target(0, step).is_none_or(|e| e.url != *url);
        if here || last < Some(step) {
            self.entries.retain(|e| e.nav != 0 || e.step != step);
            let (url, load) = (url.clone(), Load::Attrs);
            self.entries.push(Entry::new(0, step, url, 0, load));
        }
    }

    /// A frame came into the document `doc`, whose window is `parent`.
    pub fn child(&mut self, parent: Nav, doc: u32, url: Url) -> Nav {
        let step = self.shown.get(&parent).copied().unwrap_or(self.at);
        let (nav, own) = (self.fresh(), self.fresh());
        self.nested.push((doc, nav));
        self.entries.push(Entry::new(nav, step, url, own, Load::Attrs));
        self.shown.insert(nav, step);
        nav
    }

    /// The frames the document `doc` had, for when it is made again.
    pub fn nested(&self, doc: u32) -> Vec<Nav> {
        self.nested.iter().filter(|n| n.0 == doc).map(|n| n.1).collect()
    }

    /// The frame `nav` was taken out of its document.
    pub fn remove(&mut self, nav: Nav) {
        self.nested.retain(|n| n.1 != nav);
        self.prune();
    }

    /// The document `doc` is made anew: its frames are others.
    pub fn forget(&mut self, doc: u32) {
        self.nested.retain(|n| n.0 != doc);
        self.prune();
    }

    /// Drop the entries of frames whose document has none.
    fn prune(&mut self) {
        if self.nested.is_empty() && self.entries.iter().all(|e| e.nav == 0) {
            return; // the common case
        }
        loop {
            let before = self.entries.len();
            let (nested, entries) = (&mut self.nested, &mut self.entries);
            nested.retain(|n| entries.iter().any(|e| e.doc == n.0));
            entries.retain(|e| e.nav == 0 || nested.iter().any(|n| n.1 == e.nav));
            if self.entries.len() == before {
                break;
            }
        }
        let nested = &self.nested;
        self.shown.retain(|nav, _| *nav == 0 || nested.iter().any(|n| n.1 == *nav));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_are_shared_by_the_window_and_its_frames() {
        let url = |s: &str| Url::parse(&format!("http://h/{s}")).unwrap();
        let mut j = Joint::new(url(""));
        let f = j.child(0, 0, url("blank"));
        let go = |j: &mut Joint, nav, how, to: &str| j.commit(nav, how, url(to), None, None, Load::Attrs);
        assert!(!go(&mut j, f, How::Replace, "f0"));
        assert_eq!((j.len(), j.at), (1, 0));
        assert!(go(&mut j, f, How::Auto, "f1"));
        assert!(j.commit(0, How::Auto, url("#a"), None, Some(0), Load::Attrs));
        assert_eq!((j.len(), j.at), (3, 2));
        assert_eq!((j.from_here(-2), j.from_here(-3), j.from_here(1)), (Some(0), None, None));
        assert_eq!(j.target(f, 2).unwrap().url, url("f1"));
        assert_eq!(j.target(f, 0).unwrap().url, url("f0"));
        // Back to the first step, and from there elsewhere: the others are gone.
        (j.at, _) = (0, j.show(f, 0));
        j.show(0, 0);
        go(&mut j, f, How::Auto, "f2");
        assert_eq!((j.len(), j.target(0, 9).unwrap().url.fragment()), (2, None));
        // Steps that are asked for count from where the first was.
        assert!(j.queue(-1) && j.leaves(f) && !j.leaves(0));
        assert!(!j.queue(-1) && !j.queue(1) && !j.leaves(f));
        go(&mut j, f, How::Replace, "f2");
        assert_eq!((j.take_queue(), j.take_queue()), (vec![0, 1], vec![]));
        // A frame in the frame goes with its document, and comes back with it.
        let doc = j.shown(f).unwrap().doc;
        let inner = j.child(f, doc, url("blank"));
        go(&mut j, inner, How::Auto, "i");
        go(&mut j, f, How::Auto, "f3");
        assert_eq!((j.len(), j.nested(doc)), (4, vec![inner]));
        j.remove(f);
        assert_eq!((j.len(), j.nested(doc).len()), (1, 0));
    }
}
