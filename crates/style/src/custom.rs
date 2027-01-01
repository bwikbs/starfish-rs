//! E151-M6: the custom properties of an element, and what `@property` says of them:
//! one with `inherits: false` starts anew in each element, from its initial value
//! (CSS Properties and Values API §3).

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::Deref;
use std::rc::Rc;

use starfish_css::Component;

use crate::properties::{has_var, substitute_vars, EmContext, CYCLE};
use crate::registered::{of_font, Syntax};
use crate::{serialize, ComputedStyle};

/// E154-M5: by name, in its order, and shared: thousands of elements make their own of
/// hundreds that are the same.
#[derive(Debug, Clone, Default)]
pub(crate) struct Values(Vec<(Rc<str>, Rc<[Component]>)>);

impl Values {
    fn at(&self, name: &str) -> Result<usize, usize> {
        self.0.binary_search_by(|v| (*v.0).cmp(name))
    }

    pub(crate) fn get(&self, name: &str) -> Option<&Rc<[Component]>> {
        self.at(name).ok().map(|i| &self.0[i].1)
    }

    fn insert(&mut self, name: &str, value: Rc<[Component]>) {
        match self.at(name) {
            Ok(i) => self.0[i].1 = value,
            Err(i) => self.0.insert(i, (name.into(), value)),
        }
    }

    fn remove(&mut self, name: &str) {
        if let Ok(i) = self.at(name) {
            self.0.remove(i);
        }
    }

    /// The bytes of it, for `memory`.
    pub(crate) fn bytes(&self) -> usize {
        let one = |(k, v): &(Rc<str>, Rc<[Component]>)| k.len() + size_of_val(&**v);
        self.0.capacity() * size_of::<(Rc<str>, Rc<[Component]>)>() + self.0.iter().map(one).sum::<usize>()
    }
}

/// Looks first whether they are the same allocations.
impl PartialEq for Values {
    fn eq(&self, o: &Values) -> bool {
        let same = |(a, b): (&(Rc<str>, Rc<_>), &(Rc<str>, Rc<_>))| {
            (Rc::ptr_eq(&a.0, &b.0) || a.0 == b.0) && (Rc::ptr_eq(&a.1, &b.1) || a.1 == b.1)
        };
        self.0.len() == o.0.len() && self.0.iter().zip(&o.0).all(same)
    }
}

pub(crate) type Registered = HashMap<Rc<str>, Registration>;

/// Of a registered property: whether it is inherited, its initial value, E228: and its type.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Registration {
    pub inherits: bool,
    pub initial: Option<Rc<[Component]>>,
    pub syntax: Syntax,
}

/// E228-M3: how much is known of the element: its custom properties can be in units of its
/// font, which can be in terms of them.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Stage {
    /// Nothing of its font.
    First,
    /// Its font, but not how high a line is.
    Line,
    All,
}

/// What values are computed with.
#[derive(Clone, Copy)]
pub(crate) struct Reading<'a> {
    pub stage: Stage,
    pub style: &'a ComputedStyle,
    pub ctx: EmContext<'a>,
    /// Whether the element is the root.
    pub root: bool,
    /// What sets the font, or how high a line is: what that refers to must not be in its units.
    /// (`true`: the line alone.)
    pub font: &'a [(bool, &'a [Component])],
}

/// What `revert`, `revert-layer` and `revert-rule` are for some custom properties.
pub(crate) type Fallbacks = HashMap<String, [Option<Rc<[Component]>>; 3]>;

/// The values by name; read as that map.
#[derive(Debug, Clone, Default)]
pub(crate) struct CustomProps {
    values: Values,
    registered: Rc<Registered>,
    /// What the children get, when it is not all of this: filled in when needed.
    passed: Option<OnceCell<Rc<CustomProps>>>,
}

impl Deref for CustomProps {
    type Target = Values;
    fn deref(&self) -> &Values {
        &self.values
    }
}

impl PartialEq for CustomProps {
    fn eq(&self, o: &CustomProps) -> bool {
        let pair = (std::ptr::from_ref(self), std::ptr::from_ref(o));
        let equal = || self.values == o.values;
        pair.0 == pair.1
            || COMPARED.with_borrow_mut(|c| match c {
                Some(known) => *known.entry(pair).or_insert_with(equal),
                None => equal(),
            })
    }
}

type Pair = (*const CustomProps, *const CustomProps);
thread_local! {
    static COMPARED: RefCell<Option<HashMap<Pair, bool>>> = const { RefCell::new(None) };
}

/// E153-M6: while this lives each pair of those is compared once: thousands of elements
/// share a few, with hundreds of values. For as long as all of them are borrowed.
pub(crate) struct CompareOnce;

impl CompareOnce {
    pub(crate) fn new() -> CompareOnce {
        COMPARED.set(Some(HashMap::new()));
        CompareOnce
    }
}

impl Drop for CompareOnce {
    fn drop(&mut self) {
        COMPARED.set(None);
    }
}

impl CustomProps {
    /// Those of the root's parent.
    pub(crate) fn initial(registered: Registered) -> CustomProps {
        let mut values = Values::default();
        for (name, r) in &registered {
            if let Some(v) = &r.initial {
                values.insert(name, v.clone());
            }
        }
        CustomProps {
            values,
            registered: Rc::new(registered),
            passed: None,
        }
    }

    /// Those an element starts with whose parent has these.
    pub(crate) fn passed_on(self: &Rc<Self>) -> Rc<CustomProps> {
        let Some(passed) = &self.passed else { return self.clone() };
        let reset = || {
            let mut to = CustomProps { passed: None, ..(**self).clone() };
            for (name, _) in self.registered.iter().filter(|(_, r)| !r.inherits) {
                to.reset(name);
            }
            Rc::new(to)
        };
        passed.get_or_init(reset).clone()
    }

    /// E154-M5: whether the children get the same of it as well.
    pub(crate) fn same(&self, o: &CustomProps) -> bool {
        self.passed.is_some() == o.passed.is_some()
            && (Rc::ptr_eq(&self.registered, &o.registered) || self.registered == o.registered)
            && self.values == o.values
    }

    pub(crate) fn inherits(&self, name: &str) -> bool {
        self.registered.get(name).is_none_or(|r| r.inherits)
    }

    /// E204-M2: what `name` is where nothing gives it a value.
    pub(crate) fn initial_value(&self, name: &str) -> Option<Vec<Component>> {
        self.registered.get(name)?.initial.as_ref().map(|v| v.to_vec())
    }

    pub(crate) fn set(&mut self, name: &str, value: &[Component]) {
        if self.values.get(name).is_none_or(|v| **v != *value) {
            self.values.insert(name, value.into());
        }
    }

    /// Back to the initial value.
    pub(crate) fn reset(&mut self, name: &str) {
        match self.registered.get(name).and_then(|r| r.initial.as_ref()) {
            Some(v) => self.values.insert(name, v.clone()),
            None => self.values.remove(name),
        };
    }

    /// `value` is what an animation gives it (`None`: none).
    pub(crate) fn animate(&mut self, name: &str, value: Option<&[Component]>) {
        match value {
            Some(v) => self.set(name, v),
            None => self.reset(name),
        }
        self.passed = self.registered.values().any(|r| !r.inherits).then(OnceCell::new);
    }

    /// Puts the values of others where the ones of `names` say `var()`: what is
    /// inherited is what this element made of it (CSS Variables §2.2, §3). One that
    /// does not resolve is unset, if it is registered.
    /// (`back`: what one goes back to whose value turns out to be a `revert`.)
    fn substitute<'a>(&mut self, from: &CustomProps, names: impl Iterator<Item = &'a str>, back: &Fallbacks) {
        let with_var = |n: &&str| !self.typed(n) && self.values.get(n).is_some_and(|v| has_var(v));
        let values: Vec<_> = names.filter(with_var).map(|n| (n, self.resolved(n, from, back))).collect();
        for (n, value) in values {
            match value {
                Some(v) => self.set(n, &v),
                None => self.values.remove(n),
            }
        }
    }

    /// The value of `n` with no `var()`; `None`: it is the guaranteed-invalid one.
    fn resolved(&self, n: &str, from: &CustomProps, back: &Fallbacks) -> Option<Vec<Component>> {
        let resolve = |v: &[Component]| substitute_vars(v, &self.values, &mut vec![n.to_string()]);
        let own = self.values.get(n).and_then(|v| resolve(v));
        // E205-M4
        if let Some([Component::Keyword(w)]) = own.as_deref() {
            let word = w.to_ascii_lowercase();
            let was = back.get(n).zip(crate::cascade::goes_back(&word));
            let given = || from.get(n).map(|v| v.to_vec());
            match (word.as_str(), was) {
                (_, Some((was, i))) => return was[i].as_ref().and_then(|v| resolve(v)),
                ("initial", _) => return self.initial_value(n),
                ("unset", _) if !self.inherits(n) => return self.initial_value(n),
                ("inherit" | "unset", _) => return given(),
                _ => {}
            }
        }
        own
    }

    /// E228-M3: the syntax of `name`, if that is not `*`.
    pub(crate) fn syntax(&self, name: &str) -> Option<&Syntax> {
        self.registered.get(name).map(|r| &r.syntax).filter(|s| !s.universal())
    }

    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        self.values.0.iter().map(|v| &*v.0)
    }

    pub(crate) fn typed(&self, name: &str) -> bool {
        self.syntax(name).is_some()
    }

    fn put(&mut self, n: &str, value: Option<Rc<[Component]>>) {
        match value {
            Some(v) => self.values.insert(n, v),
            None => self.values.remove(n),
        }
    }

    /// Whether `value` has a `var()` for one of `names`, maybe by way of others.
    fn refers(&self, value: &[Component], names: &[&str], seen: &mut Vec<String>) -> bool {
        let text = serialize::components(value);
        text.split("var(").skip(1).any(|t| {
            let name = t.trim_start().split([',', ')', ' ']).next().unwrap_or_default();
            if names.contains(&name) {
                return true;
            }
            let new = !seen.iter().any(|s| s == name);
            seen.extend(new.then(|| name.to_string()));
            new && self.values.get(name).is_some_and(|v| self.refers(v, names, seen))
        })
    }

    /// Those of `names` that have a type become their computed values. Whether some have to be
    /// looked at again when more is known. (Not one in a cycle with `r.font`.)
    fn compute<'a>(&mut self, from: &CustomProps, names: impl Iterator<Item = &'a str>, back: &Fallbacks, r: Reading<'_>) -> bool {
        let mut left: Vec<&str> = names.filter(|n| self.typed(n)).collect();
        left.sort_unstable();
        left.dedup();
        let ctx = if r.stage == Stage::First { r.ctx } else { r.ctx.of_font(r.style, None) };
        let (mut later, mut unknown) = (false, Vec::new());
        while !left.is_empty() {
            let free = |n: &&str| !self.values.get(n).is_some_and(|v| self.refers(v, &left, &mut Vec::new()));
            let free: Vec<&str> = left.iter().copied().filter(free).collect();
            // (What is left then is in a cycle.)
            let cycle = free.is_empty();
            let now = if cycle { std::mem::take(&mut left) } else { free };
            left.retain(|n| !now.contains(n));
            for n in now {
                let value = self.resolved(n, from, back).filter(|_| !cycle);
                let text = value.as_deref().map(serialize::components);
                let of = |line| text.as_ref().is_some_and(|t| of_font(t, line, r.root));
                let sets = |line| r.font.iter().any(|(l, v)| (line || !l) && self.refers(v, &[n], &mut Vec::new()));
                if r.stage != Stage::First && of(false) && sets(false) || r.stage == Stage::All && of(true) && sets(true) {
                    self.put(n, from.get(n).cloned());
                    continue;
                }
                let wait = r.stage == Stage::First && of(false) || r.stage != Stage::All && of(true);
                let colors = |t: &String| ["currentcolor", "light-dark"].iter().any(|c| t.to_ascii_lowercase().contains(c));
                if wait || r.stage == Stage::First && text.as_ref().is_some_and(colors) {
                    later = true;
                    unknown.extend(wait.then_some(n));
                    if let Some(v) = value {
                        self.set(n, &v);
                    }
                    continue;
                }
                let syntax = self.syntax(n).expect("only those");
                match text.and_then(|t| syntax.compute(&t, r.style, ctx)) {
                    Some(v) => self.set(n, &starfish_css::parse_custom_value(&v)),
                    None => self.put(n, from.get(n).cloned()),
                }
            }
        }
        for n in unknown {
            self.set(n, &[Component::Raw(CYCLE.into())]);
        }
        later
    }

    /// These are of an element that started with `from` and declared `names`. E228-M3: and
    /// whether some are to be looked at again (`compute`).
    pub(crate) fn declared<'a>(
        mut self,
        from: &Rc<CustomProps>,
        mut names: impl Iterator<Item = &'a str> + Clone,
        back: &Fallbacks,
        reading: Reading<'_>,
    ) -> (Rc<CustomProps>, bool) {
        let later = self.compute(from, names.clone(), back, reading);
        self.substitute(from, names.clone(), back);
        if from.passed.is_none() && self.values == from.values {
            return (from.clone(), later); // E154-M5: the same go on to the children, too
        }
        if names.clone().any(|n| !self.inherits(n)) {
            let passed = OnceCell::new();
            // (Most often nothing else: then the children start with the same.)
            if names.all(|n| !self.inherits(n)) {
                let _ = passed.set(from.clone());
            }
            self.passed = Some(passed);
        }
        (Rc::new(self), later)
    }
}
