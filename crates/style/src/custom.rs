//! E151-M6: the custom properties of an element, and what `@property` says of them:
//! one with `inherits: false` starts anew in each element, from its initial value
//! (CSS Properties and Values API §3).

use std::cell::OnceCell;
use std::collections::HashMap;
use std::ops::Deref;
use std::rc::Rc;

use starfish_css::Component;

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
        self.values == o.values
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

    /// These are of an element that started with `from` and declared `names`.
    pub(crate) fn declared<'a>(
        mut self,
        from: &Rc<CustomProps>,
        mut names: impl Iterator<Item = &'a str> + Clone,
    ) -> Rc<CustomProps> {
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
