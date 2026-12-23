//! starfish: how much is left of the thread's stack, so that deep nesting in a page is an
//! error for the page and does not end the process.

use std::cell::Cell;

/// Kept for what does not ask before it goes on.
const RESERVE: usize = 256 * 1024;

/// What the visitors and the bytecompiler use for one unit of the height of an
/// expression, at most: see `Cursor::nested` of the parser.
const BYTES_PER_UNIT: usize = 512;

thread_local! {
    /// The lowest address the stack may reach.
    static LIMIT: Cell<Option<usize>> = const { Cell::new(None) };
}

/// How many bytes are left.
fn left() -> usize {
    let on_the_stack = 0_u8;
    let here = std::ptr::from_ref(&on_the_stack).addr();
    let limit = LIMIT.get().unwrap_or_else(|| {
        // Without the bounds: what a thread has by default, 2 MB, but what is in use.
        let end = lowest().unwrap_or_else(|| here.saturating_sub(3 << 19));
        LIMIT.set(Some(end + RESERVE));
        end + RESERVE
    });
    here.saturating_sub(limit)
}

/// Is the stack used up? The caller gives an error up.
#[must_use]
pub fn is_low() -> bool {
    left() == 0
}

/// How high a syntax tree may be for the passes over it.
#[must_use]
pub fn max_height() -> usize {
    left() / BYTES_PER_UNIT
}

/// The lowest address of the thread's stack.
#[cfg(target_os = "linux")]
fn lowest() -> Option<usize> {
    use std::ffi::{c_int, c_ulong, c_void};
    // SAFETY: as declared in <pthread.h>.
    unsafe extern "C" {
        fn pthread_self() -> c_ulong;
        fn pthread_getattr_np(thread: c_ulong, attributes: *mut c_void) -> c_int;
        fn pthread_attr_getstack(
            attributes: *const c_void,
            address: *mut *mut c_void,
            size: *mut usize,
        ) -> c_int;
        fn pthread_attr_destroy(attributes: *mut c_void) -> c_int;
    }
    // `pthread_attr_t` has at most 64 bytes, in every libc for Linux.
    let mut attributes = [0_u64; 16];
    let attributes = attributes.as_mut_ptr().cast();
    let (mut address, mut size) = (std::ptr::null_mut(), 0);
    // SAFETY: all pointers are to live values that are large enough, and the attributes
    // are only used, and destroyed, when they were set.
    unsafe {
        if pthread_getattr_np(pthread_self(), attributes) != 0 {
            return None;
        }
        let failed = pthread_attr_getstack(attributes, &raw mut address, &raw mut size);
        pthread_attr_destroy(attributes);
        (failed == 0 && size > 0).then(|| address.addr())
    }
}

#[cfg(not(target_os = "linux"))]
fn lowest() -> Option<usize> {
    None
}
