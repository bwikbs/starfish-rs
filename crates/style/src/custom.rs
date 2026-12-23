//! E151-M6: the custom properties of an element, and what `@property` says of them:
//! one with `inherits: false` starts anew in each element, from its initial value
//! (CSS Properties and Values API §3).

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::Deref;
use std::rc::Rc;

use starfish_css::Component;

use crate::properties::{has_var, substitute_vars};

type Values = HashMap<String, Vec<Component>>;

/// Of a registered property: whether it is inherited, and its initial value.
type Registered = HashMap<String, (bool, Option<Vec<Component>>)>;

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
        let first = registered.iter().filter_map(|(name, (_, v))| Some((name.clone(), v.clone()?)));
        CustomProps {
            values: first.collect(),
            registered: Rc::new(registered),
            passed: None,
        }
    }

    /// Those an element starts with whose parent has these.
    pub(crate) fn passed_on(self: &Rc<Self>) -> Rc<CustomProps> {
        let Some(passed) = &self.passed else { return self.clone() };
        let reset = || {
            let mut to = CustomProps { passed: None, ..(**self).clone() };
            for (name, _) in self.registered.iter().filter(|(_, r)| !r.0) {
                to.reset(name);
            }
            Rc::new(to)
        };
        passed.get_or_init(reset).clone()
    }

    pub(crate) fn inherits(&self, name: &str) -> bool {
        self.registered.get(name).is_none_or(|r| r.0)
    }

    pub(crate) fn set(&mut self, name: &str, value: &[Component]) {
        self.values.insert(name.to_string(), value.to_vec());
    }

    /// Back to the initial value.
    pub(crate) fn reset(&mut self, name: &str) {
        match self.registered.get(name).and_then(|r| r.1.as_ref()) {
            Some(v) => self.values.insert(name.to_string(), v.clone()),
            None => self.values.remove(name),
        };
    }

    /// `value` is what an animation gives it (`None`: none).
    pub(crate) fn animate(&mut self, name: &str, value: Option<&[Component]>) {
        match value {
            Some(v) => self.set(name, v),
            None => self.reset(name),
        }
        self.passed = self.registered.values().any(|r| !r.0).then(OnceCell::new);
    }

    /// Puts the values of others where the ones of `names` say `var()`: what is
    /// inherited is what this element made of it (CSS Variables §2.2, §3). One that
    /// does not resolve is unset, if it is registered.
    fn substitute<'a>(&mut self, from: &CustomProps, names: impl Iterator<Item = &'a str>) {
        let with_var = |n: &&str| self.values.get(*n).is_some_and(|v| has_var(v));
        let value = |n: &'a str| {
            let own = substitute_vars(&self.values[n], &self.values, &mut vec![n.to_string()]);
            let inherited = || from.get(n).filter(|_| self.registered.contains_key(n)).cloned();
            (n, own.or_else(inherited))
        };
        let values: Vec<_> = names.filter(with_var).map(value).collect();
        for (n, value) in values {
            match value {
                Some(v) => self.set(n, &v),
                None => drop(self.values.remove(n)),
            }
        }
    }

    /// These are of an element that started with `from` and declared `names`.
    pub(crate) fn declared<'a>(
        mut self,
        from: &Rc<CustomProps>,
        mut names: impl Iterator<Item = &'a str> + Clone,
    ) -> Rc<CustomProps> {
        self.substitute(from, names.clone());
        if names.clone().any(|n| !self.inherits(n)) {
            let passed = OnceCell::new();
            // (Most often nothing else: then the children start with the same.)
            if names.all(|n| !self.inherits(n)) {
                let _ = passed.set(from.clone());
            }
            self.passed = Some(passed);
        }
        Rc::new(self)
    }
}
