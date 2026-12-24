//! E171-M1: the text of a style sheet that scripts change, kept by rule: one more rule
//! does not write the others again.

use std::cell::OnceCell;
use std::rc::Rc;

/// The rules, one a line. Reads as a `str`.
#[derive(Clone, Default)]
pub struct SheetText {
    rules: Rc<Vec<Rc<str>>>,
    joined: OnceCell<Rc<str>>,
}

impl SheetText {
    pub fn new(rules: impl IntoIterator<Item = String>) -> Self {
        let rules = rules.into_iter().map(Rc::from).collect();
        SheetText { rules: Rc::new(rules), joined: OnceCell::new() }
    }

    /// Take `remove` rules out at `at` and put `rule` there; false (and nothing is done) when
    /// they are not there.
    fn splice(&mut self, at: usize, remove: usize, rule: Option<&str>) -> bool {
        if at + remove > self.rules.len() {
            return false;
        }
        Rc::make_mut(&mut self.rules).splice(at..at + remove, rule.map(Rc::from));
        self.joined.take();
        true
    }
}

impl std::ops::Deref for SheetText {
    type Target = str;
    fn deref(&self) -> &str {
        self.joined.get_or_init(|| self.rules.join("\n").into())
    }
}

impl PartialEq for SheetText {
    fn eq(&self, other: &Self) -> bool {
        self.rules == other.rules
    }
}

impl std::fmt::Debug for SheetText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

impl crate::Document {
    /// The sheet of `id`, read from `source`, has `rule` at `at` now in place of `remove`
    /// rules. False when its rules are not known: `set_cssom` is to tell them all.
    pub fn splice_sheet(
        &mut self,
        id: crate::NodeId,
        source: &str,
        at: usize,
        remove: usize,
        rule: Option<&str>,
    ) -> bool {
        let sheet = self.cssom.rewritten.get_mut(&id).filter(|(s, _)| s == source);
        let done = sheet.is_some_and(|(_, text)| text.splice(at, remove, rule));
        if done {
            self.shadow_version += 1;
            self.mutation_version += 1;
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_goes_in_and_out() {
        let mut a = SheetText::new(["a {}".into(), "b {}".into()]);
        let old = a.clone();
        assert_eq!(&*a, "a {}\nb {}");
        assert!(a.splice(1, 0, Some("c {}")) && a.splice(0, 1, None));
        assert_eq!((&*a, &*old), ("c {}\nb {}", "a {}\nb {}"));
        assert!(a != old && !a.splice(2, 1, None) && a.splice(2, 0, Some("d {}")));
        assert_eq!(&*a, "c {}\nb {}\nd {}");
    }
}
