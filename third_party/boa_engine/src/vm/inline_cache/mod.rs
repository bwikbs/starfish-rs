use itertools::Itertools;
use std::{
    cell::{Cell, RefCell},
    fmt,
};

use boa_macros::{Finalize, Trace};
use thin_vec::ThinVec;

use crate::{
    JsObject, JsString, JsValue,
    object::shape::{
        Shape, ShapeId,
        slot::{Slot, SlotAttributes},
    },
    property::PropertyKey,
};

#[cfg(test)]
mod tests;

pub(crate) const PIC_CAPACITY: usize = 4;

/// A cached shape-to-slot mapping for a polymorphic inline cache.
#[derive(Clone, Debug)]
pub(crate) struct CacheEntry {
    pub(crate) shape: ShapeId,
    /// starfish: the shape of the prototype, if the property is one of it: `slot` is only
    /// right as long as it has that one.
    pub(crate) prototype: Option<ShapeId>,
    pub(crate) slot: Slot,
}

/// An inline cache entry for a property access.
#[derive(Clone, Debug, Trace, Finalize)]
pub(crate) struct InlineCache {
    /// The property that is accessed.
    pub(crate) name: JsString,

    /// Multiple cached shape-to-slot entries.
    #[unsafe_ignore_trace]
    pub(crate) entries: RefCell<ThinVec<CacheEntry>>,

    /// starfish: shapes that get this property here by a set, with the versions of the shapes
    /// of their prototypes, none of which has it.
    #[unsafe_ignore_trace]
    pub(crate) additions: RefCell<ThinVec<(ShapeId, ThinVec<ShapeId>)>>,

    /// Whether this access site has seen too many shapes and should no longer be cached.
    #[unsafe_ignore_trace]
    pub(crate) megamorphic: Cell<bool>,
}

impl fmt::Display for InlineCache {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "(name:{} entries:", self.name.display_escaped())?;

        if self.megamorphic.get() {
            return write!(f, "(megamorphic))");
        }

        let entries = self.entries.borrow();
        let entries = entries.iter().map(|e| e.shape.0).format(", ");

        write!(f, "({entries:#x}))")
    }
}

impl InlineCache {
    pub(crate) fn new(name: JsString) -> Self {
        Self {
            name,
            entries: RefCell::default(),
            additions: RefCell::default(),
            megamorphic: Cell::new(false),
        }
    }

    // starfish: `object` is where the property was looked for. What was found may be gone
    // since: a getter ran, which often puts a value in its own place.
    pub(crate) fn set(&self, object: &JsObject, slot: Slot) {
        if self.megamorphic.get() {
            return;
        }

        let key = PropertyKey::from(self.name.clone());
        let shape = object.borrow().shape().clone();
        let own = shape.lookup(&key);
        let (found, prototype) = if !slot.attributes.contains(SlotAttributes::PROTOTYPE) {
            (own, None)
        } else if own.is_none()
            && let Some(prototype) = shape.prototype()
        {
            let prototype = prototype.borrow().shape().clone();
            (prototype.lookup(&key), Some(prototype))
        } else {
            return;
        };
        let attributes = slot.attributes & !SlotAttributes::INLINE_CACHE_BITS;
        if found.is_none_or(|now| now.index != slot.index || now.attributes != attributes) {
            return;
        }

        let entry = CacheEntry {
            shape: shape.id(),
            prototype: prototype.as_ref().map(Shape::id),
            slot,
        };
        let mut entries = self.entries.borrow_mut();

        // Add a new entry if there's space.
        if entries.len() < PIC_CAPACITY {
            entries.push(entry);
        } else {
            // Polymorphic cache is full, transition to megamorphic.
            self.megamorphic.set(true);
            entries.clear();
        }
    }

    /// Returns the cached `Slot` if a matching shape exists in the inline cache.
    pub(crate) fn get(&self, shape: &Shape) -> Option<Slot> {
        let mut entries = self.entries.borrow_mut();
        let id = shape.id();
        let i = entries.iter().position(|entry| entry.shape == id)?;
        // starfish: another shape of the prototype, another place there.
        if !self.is_current(shape, &entries[i]) {
            entries.swap_remove(i);
            return None;
        }
        Some(entries[i].slot)
    }

    /// starfish: sets a property that `object` does not have yet, if nothing on its prototypes
    /// has a say in it: the steps of `[[Set]]` go through all of them. `false`: not done.
    pub(crate) fn add(&self, object: &JsObject, value: &JsValue) -> bool {
        let key = PropertyKey::from(self.name.clone());
        let mut additions = self.additions.borrow_mut();
        let shape = object.borrow().shape().clone();
        if let Some(i) = additions.iter().position(|(id, _)| *id == shape.version()) {
            let mut next = shape.prototype();
            let same = additions[i].1.iter().all(|version| {
                next.take().is_some_and(|prototype| {
                    let object = prototype.borrow();
                    next = object.prototype();
                    object.shape().version() == *version
                })
            });
            if !same {
                additions.swap_remove(i);
            } else if object.takes_properties() {
                object.borrow_mut().properties_mut().add(key, value.clone());
                return true;
            }
        }
        if !object.can_add(&key) {
            return false;
        }
        let Some(versions) = object.prototypes_without(&key) else {
            return false;
        };
        if shape.is_shared() && additions.len() < PIC_CAPACITY {
            additions.push((shape.version(), versions));
        }
        object.borrow_mut().properties_mut().add(key, value.clone());
        true
    }

    /// starfish: is a property found on the prototype of `shape` still where it was?
    fn is_current(&self, shape: &Shape, entry: &CacheEntry) -> bool {
        let Some(cached) = entry.prototype else {
            return !entry.slot.attributes.contains(SlotAttributes::PROTOTYPE);
        };
        shape.prototype().is_some_and(|prototype| prototype.borrow().shape().id() == cached)
            // A unique shape stays the same when a property is added, which may be this one.
            && (shape.is_shared()
                || shape.lookup(&PropertyKey::from(self.name.clone())).is_none())
    }
}
