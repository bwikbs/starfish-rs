use arrayvec::ArrayVec;
use itertools::Itertools;
use std::{cell::Cell, fmt};

use boa_gc::GcRefCell;
use boa_macros::{Finalize, Trace};

use crate::{
    JsObject, JsString,
    object::shape::{
        Shape, WeakShape,
        slot::{Slot, SlotAttributes},
    },
    property::PropertyKey,
};

#[cfg(test)]
mod tests;

pub(crate) const PIC_CAPACITY: usize = 4;

/// A cached shape-to-slot mapping for a polymorphic inline cache.
#[derive(Clone, Debug, Trace, Finalize)]
pub(crate) struct CacheEntry {
    /// A weak reference is kept to the shape to avoid the shape preventing deallocation.
    pub(crate) shape: WeakShape,
    /// starfish: the shape of the prototype, if the property is one of it: `slot` is only
    /// right as long as it has that one.
    pub(crate) prototype: Option<WeakShape>,
    #[unsafe_ignore_trace]
    pub(crate) slot: Slot,
}

/// An inline cache entry for a property access.
#[derive(Clone, Debug, Trace, Finalize)]
pub(crate) struct InlineCache {
    /// The property that is accessed.
    pub(crate) name: JsString,

    /// Multiple cached shape-to-slot entries.
    pub(crate) entries: GcRefCell<ArrayVec<CacheEntry, PIC_CAPACITY>>,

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
        let entries = entries.iter().map(|e| e.shape.to_addr_usize()).format(", ");

        write!(f, "({entries:#x}))")
    }
}

impl InlineCache {
    pub(crate) fn new(name: JsString) -> Self {
        Self {
            name,
            entries: GcRefCell::new(ArrayVec::new()),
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
            shape: (&shape).into(),
            prototype: prototype.as_ref().map(Into::into),
            slot,
        };
        let mut entries = self.entries.borrow_mut();

        // Add a new entry if there's space.
        if entries.try_push(entry).is_err() {
            // Polymorphic cache is full, transition to megamorphic.
            self.megamorphic.set(true);
            entries.clear();
        }
    }

    /// Returns the cached `(Shape, Slot)` if a matching shape exists in the inline cache.
    ///
    /// Opportunistically cleans up stale weak shape references during lookup.
    pub(crate) fn get(&self, shape: &Shape) -> Option<(Shape, Slot)> {
        if self.megamorphic.get() {
            return None;
        }

        let mut entries = self.entries.borrow_mut();
        let mut i = 0;
        let mut result = None;
        let shape_addr = shape.to_addr_usize();

        while i < entries.len() {
            if let Some(upgraded) = entries[i].shape.upgrade() {
                if upgraded.to_addr_usize() == shape_addr {
                    // starfish: another shape of the prototype, another place there.
                    if !self.is_current(&upgraded, &entries[i]) {
                        entries.swap_remove(i);
                        break;
                    }
                    result = Some((upgraded, entries[i].slot));
                    break;
                }
                i += 1;
            } else {
                // Opportunistically clean up stale weak shapes.
                entries.swap_remove(i);
            }
        }

        result
    }

    /// starfish: is a property found on the prototype of `shape` still where it was?
    fn is_current(&self, shape: &Shape, entry: &CacheEntry) -> bool {
        let Some(cached) = &entry.prototype else {
            return !entry.slot.attributes.contains(SlotAttributes::PROTOTYPE);
        };
        shape.prototype().is_some_and(|prototype| {
            prototype.borrow().shape().to_addr_usize() == cached.to_addr_usize()
        })
            // A unique shape stays the same when a property is added, which may be this one.
            && (shape.is_shared()
                || shape.lookup(&PropertyKey::from(self.name.clone())).is_none())
    }
}
