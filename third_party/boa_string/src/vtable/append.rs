//! starfish: `VTable` implementations for [`AppendString`], what `s += x` gives.
use crate::iter::CodePointsIter;
use crate::r#type::InternalStringType;
use crate::vtable::JsStringVTable;
use crate::{JsStr, JsString, JsStringKind};
use std::cell::{Cell, UnsafeCell};
use std::mem::MaybeUninit;
use std::process::abort;
use std::ptr::NonNull;
use std::rc::Rc;

/// Room for characters, filled from the front. What is written never changes.
struct Buffer<T: InternalStringType> {
    used: Cell<usize>,
    data: UnsafeCell<Box<[MaybeUninit<T::Byte>]>>,
}

/// The first `vtable.len` characters of a buffer that may have room behind them.
///
/// Appending to the string that ends where the buffer is used up to writes behind
/// it and gives a second string over the same buffer: a loop of `s += x` copies
/// each character a constant number of times, not once for each step.
#[repr(C)]
pub(crate) struct AppendString<T: InternalStringType> {
    /// Embedded `VTable` - must be the first field for vtable dispatch.
    vtable: JsStringVTable,
    buffer: Rc<Buffer<T>>,
    refcount: Cell<usize>,
}

impl<T: InternalStringType> AppendString<T> {
    /// A new buffer with room for `capacity` characters, and the empty string at its start.
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        let buffer = Buffer {
            used: Cell::new(0),
            data: UnsafeCell::new(Box::new_uninit_slice(capacity)),
        };
        Self::new(Rc::new(buffer), 0)
    }

    fn new(buffer: Rc<Buffer<T>>, len: usize) -> Self {
        Self {
            vtable: JsStringVTable {
                clone: append_clone::<T>,
                drop: append_drop::<T>,
                as_str: append_as_str::<T>,
                code_points: append_code_points::<T>,
                refcount: append_refcount::<T>,
                len,
                kind: JsStringKind::Append,
            },
            buffer,
            refcount: Cell::new(1),
        }
    }

    /// Is there room for `count` characters, and no other string behind this one?
    pub(crate) fn has_room(&self, count: usize) -> bool {
        let len = self.vtable.len;
        // SAFETY: only the length of the box is read.
        let capacity = unsafe { (&*self.buffer.data.get()).len() };
        self.buffer.used.get() == len && count <= capacity - len
    }

    /// A second string over the same characters.
    pub(crate) fn fork(&self) -> Self {
        Self::new(self.buffer.clone(), self.vtable.len)
    }

    /// Adds to a string nobody else has yet.
    pub(crate) fn push(&mut self, more: JsStr<'_>) {
        assert!(self.has_room(more.len()));
        // SAFETY: there is room for `more` behind `len`, and as no string covers what is
        // behind `used`, nothing holds a reference to it.
        unsafe {
            let data = (&raw mut **self.buffer.data.get()).cast::<T::Byte>();
            T::write(more, data.add(self.vtable.len));
        }
        self.vtable.len += more.len();
        self.buffer.used.set(self.vtable.len);
    }

    pub(crate) fn into_js_string(self) -> JsString {
        let ptr = NonNull::from(Box::leak(Box::new(self))).cast();
        // SAFETY: the vtable is the first field of a `repr(C)` struct, and has a count of 1.
        unsafe { JsString::from_ptr(ptr) }
    }
}

#[inline]
fn append_clone<T: InternalStringType>(vtable: NonNull<JsStringVTable>) -> JsString {
    // SAFETY: This is part of the correct vtable which is validated on construction.
    let this: &AppendString<T> = unsafe { vtable.cast().as_ref() };
    let Some(strong) = this.refcount.get().checked_add(1) else {
        abort();
    };
    this.refcount.set(strong);
    // SAFETY: validated the string outside this function.
    unsafe { JsString::from_ptr(vtable) }
}

#[inline]
fn append_drop<T: InternalStringType>(vtable: NonNull<JsStringVTable>) {
    // SAFETY: This is part of the correct vtable which is validated on construction.
    let this: &AppendString<T> = unsafe { vtable.cast().as_ref() };
    let Some(new) = this.refcount.get().checked_sub(1) else {
        abort();
    };
    this.refcount.set(new);
    if new == 0 {
        // SAFETY: this was the last reference, and `into_js_string` made it from a box.
        unsafe { drop(Box::from_raw(vtable.cast::<AppendString<T>>().as_ptr())) };
    }
}

#[inline]
fn append_as_str<T: InternalStringType>(vtable: NonNull<JsStringVTable>) -> JsStr<'static> {
    // SAFETY: This is part of the correct vtable which is validated on construction.
    let this: &AppendString<T> = unsafe { vtable.cast().as_ref() };
    // SAFETY: the first `len` characters are written, never change, and the box is
    // neither moved nor freed while this string is there.
    T::str_ctor(unsafe {
        let data = (&raw const **this.buffer.data.get()).cast::<T::Byte>();
        std::slice::from_raw_parts(data, this.vtable.len)
    })
}

#[inline]
fn append_code_points<T: InternalStringType>(
    vtable: NonNull<JsStringVTable>,
) -> CodePointsIter<'static> {
    CodePointsIter::new(append_as_str::<T>(vtable))
}

#[inline]
#[allow(clippy::unnecessary_wraps)]
fn append_refcount<T: InternalStringType>(vtable: NonNull<JsStringVTable>) -> Option<usize> {
    // SAFETY: This is part of the correct vtable which is validated on construction.
    let this: &AppendString<T> = unsafe { vtable.cast().as_ref() };
    Some(this.refcount.get())
}
