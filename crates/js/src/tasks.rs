//! E102-M1: external task sources — events that come from outside the
//! script (a WebSocket / EventSource reader thread, a dedicated worker) and
//! are run by the page's event loop.
//!
//! A source lives on the script thread (Boa's `Context` is not `Send`); a
//! background thread hands it data over a channel, and [`TaskSource::poll`]
//! turns what arrived into tasks. The loop (`lib.rs`, `run_external`) polls
//! every registered source:
//!
//! - render / load (`run_to_quiescence`, `settle`): while a source is live
//!   (E187-M2: of workers, while one of them has something to do),
//!   timers run when due by real time (so a give-up timer doesn't beat the
//!   socket), until no source is live, or no task came for [`IDLE_MS`], or
//!   [`TOTAL_MS`] passed; then the rest of the timers in virtual time;
//! - real time (`ScriptSession::advance`, once per window frame): one poll,
//!   no waiting.
//!
//! After each task: microtasks, then due timers.

use std::cell::RefCell;

use boa_engine::{Context, Finalize, JsData, Trace};

/// One unit of work for the script thread.
pub type Task = Box<dyn FnOnce(&mut Context)>;

/// Something outside the script that produces tasks.
pub trait TaskSource {
    /// The tasks ready now, in order. Never blocks.
    fn poll(&mut self) -> Vec<Task>;
    /// Whether more tasks may still come (an open socket, a running worker).
    /// A source that is not live and has nothing to poll is dropped.
    fn is_live(&self) -> bool;
    /// E187-M2: it is a worker: what comes from it is over when all of them rest.
    fn is_worker(&self) -> bool {
        false
    }
}

/// Render waits at most this long for a live source's next task.
// shortcut: a fixed idle wait, so a page whose socket stays open but quiet
// renders after 4 s (a debug-build worker on a loaded machine needs more
// than 1 s to boot); make it configurable if a page needs longer.
pub const IDLE_MS: u64 = 4_000;
/// Render stops waiting for external tasks after this long in total.
pub const TOTAL_MS: u64 = 10_000;
/// E162-M3: the same for what the `load` event waits for: scripts, images, frames.
pub(crate) const LOAD_IDLE_MS: u64 = 10_000;
pub(crate) const LOAD_TOTAL_MS: u64 = 30_000;

/// The registered sources (realm host-defined; holds no GC pointers).
#[derive(Default, Trace, Finalize, JsData)]
struct Sources(#[unsafe_ignore_trace] RefCell<Vec<Box<dyn TaskSource>>>);

/// Register a source with the context's event loop.
pub fn register(ctx: &mut Context, source: Box<dyn TaskSource>) {
    let realm = ctx.realm().clone();
    let mut host = realm.host_defined_mut();
    if host.get::<Sources>().is_none() {
        host.insert(Sources::default());
    }
    if let Some(s) = host.get::<Sources>() {
        s.0.borrow_mut().push(source);
    }
}

/// Poll every source once: the tasks, and whether more may come by itself.
/// Sources that are not live are dropped after this poll. No borrow is held
/// while the caller runs the tasks, so a task may register new sources.
pub(crate) fn poll_all(ctx: &Context) -> (Vec<Task>, bool) {
    let realm = ctx.realm().clone();
    let host = realm.host_defined();
    // (Before the look at what came: what they said last is there then.)
    let rest = crate::dom::port::busy().rests(); // E187-M2
    let mut tasks = crate::dom::port::poll(ctx); // E161-M1
    let mut live = false;
    for (ready, waits) in [crate::dom::script::poll(ctx), crate::dom::resource::poll(ctx)] {
        tasks.extend(ready); // E162-M2
        live |= waits;
    }
    let Some(s) = host.get::<Sources>() else {
        return (tasks, live);
    };
    let mut sources = s.0.borrow_mut();
    tasks.extend(sources.iter_mut().flat_map(|s| s.poll()));
    sources.retain(|s| s.is_live());
    (tasks, live || sources.iter().any(|s| !(rest && s.is_worker())))
}
