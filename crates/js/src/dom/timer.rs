//! Bounded virtual-time timers: `setTimeout` / `setInterval` / `clearTimeout` /
//! `clearInterval` enqueue into OUR queue (Boa has no host timer). The queue is
//! drained by the run-to-quiescence loop (`lib.rs`) in virtual-time order with
//! no real sleeping; `setInterval` is bounded by a callback-count cap AND a
//! virtual-clock ceiling so it can never hang.

use boa_engine::realm::Realm;
use boa_engine::{Context, Finalize, JsObject, JsResult, JsValue, Trace};

use super::DomState;

/// Total timer callbacks run before the drain gives up.
pub(crate) const MAX_TIMER_CALLBACKS: u32 = 10_000;
/// E139-M9: those of the animations (`wake`), which are not among them.
pub(crate) const MAX_WAKES: u32 = 30_000;
/// Virtual-clock ceiling (10 virtual seconds); timers due past it are dropped.
pub(crate) const MAX_VIRTUAL_MS: u64 = 10_000;
/// Virtual frame interval for `requestAnimationFrame` (~60fps).
pub(crate) const RAF_FRAME_MS: u64 = 16;

/// One scheduled callback. `callback` is GC-traced; the scalars are plain data.
#[derive(Trace, Finalize)]
pub(crate) struct Timer {
    #[unsafe_ignore_trace]
    pub id: u64,
    /// Virtual time (ms) the callback is due.
    #[unsafe_ignore_trace]
    pub due_ms: u64,
    /// `Some(period)` for `setInterval`, `None` for one-shot `setTimeout`.
    #[unsafe_ignore_trace]
    pub interval: Option<u64>,
    /// `requestAnimationFrame` callback: receives a virtual timestamp arg.
    #[unsafe_ignore_trace]
    pub is_raf: bool,
    /// E147-M7: a task of the engine: a page that clears all its timers, by their
    /// numbers, does not clear it.
    #[unsafe_ignore_trace]
    pub own: bool,
    /// E139-M9: that of a realm's animations: see `wake`.
    #[unsafe_ignore_trace]
    pub wake: bool,
    pub callback: JsObject,
    /// E144-M10: the realm of the window that set it.
    pub realm: Realm,
    /// E145-M10: and the window whose script did.
    pub by: Option<JsObject>,
    /// E105-M2: what the callback is called with (`setTimeout(f, ms, ...args)`).
    pub args: Vec<JsValue>,
}

/// The bounded virtual-time timer queue (lives inside `DomState`).
#[derive(Trace, Finalize, Default)]
pub(crate) struct TimerQueue {
    pub timers: Vec<Timer>,
    #[unsafe_ignore_trace]
    pub next_id: u64,
    /// The virtual clock (ms), starts at 0, advances only to the next due timer.
    #[unsafe_ignore_trace]
    pub now_ms: u64,
    /// E190-M6: how often a script read the clock at this time of it.
    #[unsafe_ignore_trace]
    pub reads: (u64, u32),
    /// Bound counter (§3.4).
    #[unsafe_ignore_trace]
    pub callbacks_run: u32,
    /// E139-M9: the same for `wake`.
    #[unsafe_ignore_trace]
    pub wakes_run: u32,
    /// E78-M1: virtual time the current drain started at; the `MAX_VIRTUAL_MS`
    /// ceiling is relative to it (0 for the load-time drain).
    #[unsafe_ignore_trace]
    pub budget_base_ms: u64,
    /// E79-M3: `Some(clock)` in real-time mode — only timers due at or before it
    /// run; `ScriptSession::advance` moves it. `None`: drain to quiescence.
    #[unsafe_ignore_trace]
    pub deadline_ms: Option<u64>,
    /// E144-M13: `set_realtime` was called: an embedder is there.
    #[unsafe_ignore_trace]
    pub realtime: bool,
    /// E79-M3: real-time mode runs only `requestAnimationFrame` callbacks with an
    /// id up to this (those pending when the current `advance` began; else 0).
    #[unsafe_ignore_trace]
    pub raf_cutoff_id: u64,
    /// E161-M4: a worker's: the clock is the time since then.
    #[unsafe_ignore_trace]
    pub started: Option<std::time::Instant>,
    /// E79-M3: sub-millisecond remainder of the time given to `advance`.
    #[unsafe_ignore_trace]
    pub frac_ms: f64,
}

/// E190-M6: a script that reads the clock more often than this waits for it.
const WAITS: u32 = 10_000;

impl TimerQueue {
    /// E190-M6: the clock for a script. It stands while one runs, so a script that
    /// waits in a loop moves it by a millisecond a read, or it would wait for ever.
    fn read(&mut self) -> u64 {
        let (at, reads) = self.reads;
        self.reads = (self.now_ms, if at == self.now_ms { reads + 1 } else { 0 });
        if self.reads.1 >= WAITS {
            self.now_ms += 1;
            self.reads = (self.now_ms, WAITS);
            self.deadline_ms = self.deadline_ms.map(|d| d.max(self.now_ms));
        }
        self.now_ms
    }

    /// The clock (ms). What is due by it may run if it is that of a worker.
    fn now(&mut self) -> u64 {
        if let Some(t) = self.started {
            self.now_ms = t.elapsed().as_millis() as u64;
            self.deadline_ms = Some(self.now_ms);
        }
        self.now_ms
    }
}

/// E161-M4: run the timers of this worker in real time from now on.
#[cfg(feature = "workers")]
pub(crate) fn start_clock(ctx: &Context) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        let mut q = state.timers.borrow_mut();
        (q.started, q.raf_cutoff_id) = (Some(std::time::Instant::now()), u64::MAX);
    }
}

/// E161-M4: how long until the next timer of this worker is due.
#[cfg(feature = "workers")]
pub(crate) fn next_due_in(ctx: &Context) -> Option<std::time::Duration> {
    let host = ctx.realm().host_defined();
    let mut q = host.get::<DomState>()?.timers.borrow_mut();
    let now = q.now();
    let due = q.timers.iter().map(|t| t.due_ms).min()?;
    Some(std::time::Duration::from_millis(due.saturating_sub(now)))
}

/// A drained timer step: the callback to invoke (the queue borrow is already
/// dropped, so the caller may freely re-enter JS).
pub(crate) struct TimerStep {
    pub callback: JsObject,
    /// A `requestAnimationFrame` callback's timestamp, or a timer's own.
    pub args: Vec<JsValue>,
    pub is_raf: bool,
    pub realm: Realm,
    pub by: Option<JsObject>,
}

fn callable_arg(args: &[JsValue], i: usize) -> Option<JsObject> {
    args.get(i)
        .and_then(boa_engine::JsValue::as_object)
        .filter(boa_engine::JsObject::is_callable)
}

/// E102-M5: a timer handler — a callable, or a string compiled as a function
/// body by `Function` (so CSP `'unsafe-eval'` gates it). A blocked or bad
/// string → `None`.
fn handler_arg(args: &[JsValue], ctx: &mut Context) -> Option<JsObject> {
    let Some(code) = args.first().and_then(JsValue::as_string) else {
        return callable_arg(args, 0);
    };
    let function = ctx.intrinsics().constructors().function().constructor();
    function.construct(&[code.clone().into()], None, ctx).ok()
}

/// Coerce a `ms`/id argument to a non-negative `u64` (NaN/negative/missing → 0).
fn num_arg(args: &[JsValue], i: usize, ctx: &mut Context) -> u64 {
    match args.get(i) {
        Some(v) => v.to_number(ctx).unwrap_or(0.0).max(0.0) as u64,
        None => 0,
    }
}

/// Queue a task of the engine in the current realm's queue.
pub(crate) fn enqueue(
    ctx: &mut Context,
    cb: JsObject,
    delay_ms: u64,
    interval: Option<u64>,
    is_raf: bool,
    args: &[JsValue],
) -> u64 {
    let (own, realm) = (ctx.global_object(), ctx.realm().clone());
    crate::frames::run_as(Some(&own), ctx, |ctx| {
        push(ctx, &realm, cb, delay_ms, (interval, is_raf, true), args)
    })
}

/// E145-M10: a task of this window that the engine queues, whoever caused it.
pub(crate) fn task(ctx: &mut Context, cb: JsObject) {
    let own = ctx.global_object();
    let top = top(ctx);
    crate::frames::run_as(Some(&own), ctx, |ctx| {
        push(ctx, &top, cb, 0, (None, false, true), &[])
    });
}

fn push(
    ctx: &Context,
    queue: &Realm,
    cb: JsObject,
    delay_ms: u64,
    (interval, is_raf, own): (Option<u64>, bool, bool),
    args: &[JsValue],
) -> u64 {
    let hd = queue.host_defined();
    let Some(state) = hd.get::<DomState>() else {
        return 0;
    };
    let mut q = state.timers.borrow_mut();
    q.next_id += 1;
    let id = q.next_id;
    let due = q.now().saturating_add(delay_ms);
    q.timers.push(Timer {
        id,
        due_ms: due,
        interval,
        is_raf,
        own,
        wake: false,
        callback: cb,
        realm: ctx.realm().clone(),
        by: crate::frames::registrant(ctx),
        args: args.to_vec(),
    });
    id
}

/// E144-M10: queue a script's timer. One event loop for the page: a frame's
/// timers go to the top window's queue (one clock, one budget).
pub(crate) fn schedule(
    ctx: &mut Context,
    cb: JsObject,
    delay_ms: u64,
    interval: Option<u64>,
    is_raf: bool,
    args: &[JsValue],
) -> u64 {
    push(ctx, &top(ctx), cb, delay_ms, (interval, is_raf, false), args)
}

fn top(ctx: &Context) -> Realm {
    crate::frames::top_of(ctx.realm())
}

/// E139-M9: call `cb`, what the animations of this realm wait for, at `due` ms
/// (`None`: not at all) and no more when it was asked to before. It is not one
/// of the page's timers, which would get none of their budget otherwise.
pub(crate) fn wake(ctx: &Context, cb: &JsObject, due: Option<u64>) {
    let page = top(ctx);
    let hd = page.host_defined();
    let Some(state) = hd.get::<DomState>() else { return };
    let (now, own) = {
        let mut q = state.timers.borrow_mut();
        q.timers.retain(|t| !(t.wake && t.realm == *ctx.realm()));
        (q.now_ms, q.timers.len())
    };
    if let Some(due) = due {
        push(ctx, &page, cb.clone(), due.saturating_sub(now), (None, false, true), &[]);
        state.timers.borrow_mut().timers[own].wake = true;
    }
}

/// E139-M13: when the time of the page is up (ms).
pub(crate) fn end(ctx: &Context) -> u64 {
    let base = top(ctx).host_defined().get::<DomState>().map(|s| s.timers.borrow().budget_base_ms);
    base.unwrap_or(0).saturating_add(MAX_VIRTUAL_MS)
}

/// E139-M9: the clock of the page (ms): one for all its realms.
pub(crate) fn clock(ctx: &Context) -> u64 {
    top(ctx).host_defined().get::<DomState>().map_or(0, |s| s.timers.borrow_mut().now())
}

/// `setTimeout(fn, ms)` (or `setTimeout("code", ms)`, E102-M5). A
/// non-callable first arg, or code CSP blocks, → no-op returning id 0.
pub(crate) fn set_timeout(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(cb) = handler_arg(args, ctx) else {
        return Ok(JsValue::from(0));
    };
    let ms = num_arg(args, 1, ctx);
    let id = schedule(ctx, cb, ms, None, false, args.get(2..).unwrap_or_default());
    Ok(JsValue::from(id as f64))
}

/// `setInterval(fn, ms)`. Same as `setTimeout` but re-enqueues each fire.
pub(crate) fn set_interval(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let Some(cb) = handler_arg(args, ctx) else {
        return Ok(JsValue::from(0));
    };
    let ms = num_arg(args, 1, ctx);
    let id = schedule(ctx, cb, ms, Some(ms), false, args.get(2..).unwrap_or_default());
    Ok(JsValue::from(id as f64))
}

/// `requestAnimationFrame(fn)`. Enqueues `fn` to run one virtual frame
/// (~16ms) ahead; the drain passes it a virtual timestamp. Returns a handle id.
pub(crate) fn request_animation_frame(
    _t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let Some(cb) = callable_arg(args, 0) else {
        return Ok(JsValue::from(0));
    };
    let id = schedule(ctx, cb, RAF_FRAME_MS, None, true, &[]);
    Ok(JsValue::from(id as f64))
}

/// `cancelAnimationFrame(id)` — same id space as the other timers.
pub(crate) fn cancel_animation_frame(
    t: &JsValue,
    args: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    clear_timer(t, args, ctx)
}

/// `clearTimeout(id)` — also serves `clearInterval` (one id space). Unknown id
/// → no-op.
pub(crate) fn clear_timer(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = num_arg(args, 0, ctx);
    if let Some(state) = top(ctx).host_defined().get::<DomState>() {
        state.timers.borrow_mut().timers.retain(|t| t.own || t.wake || t.id != id);
    }
    Ok(JsValue::undefined())
}

/// E80-M1: `performance.now()` — the virtual script clock (ms), the same clock
/// animation-frame timestamps come from. Never the wall clock, but in a worker (to 0.1 ms).
pub(crate) fn performance_now(
    _t: &JsValue,
    _a: &[JsValue],
    ctx: &mut Context,
) -> JsResult<JsValue> {
    let started = ctx.realm().host_defined().get::<DomState>().and_then(|s| s.timers.borrow().started);
    let exact = |t: std::time::Instant| (t.elapsed().as_micros() / 100) as f64 / 10.0;
    if let Some(t) = started {
        return Ok(exact(t).into());
    }
    let page = top(ctx);
    let read = page.host_defined().get::<DomState>().map(|s| s.timers.borrow_mut().read());
    Ok(JsValue::from(read.unwrap_or_default() as f64))
}

/// E78-M1: give the next drain (one host event) a fresh callback-count and
/// virtual-time budget, so timers set by a handler run even after the load-time
/// drain used its budget up. The virtual clock itself stays monotonic.
pub(crate) fn reset_budget(ctx: &mut Context) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        let mut q = state.timers.borrow_mut();
        (q.callbacks_run, q.wakes_run) = (0, 0);
        q.budget_base_ms = q.now_ms;
    }
}

/// E79-M3: switch the queue to real-time mode with the clock at 0.
pub(crate) fn set_realtime(ctx: &mut Context) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        let mut q = state.timers.borrow_mut();
        (q.deadline_ms, q.realtime) = (Some(0), true);
    }
}

/// E144-M13: whether the page runs to its end by itself, without an embedder.
pub(crate) fn alone(ctx: &Context) -> bool {
    let page = top(ctx);
    let hd = page.host_defined();
    hd.get::<DomState>().is_some_and(|s| !s.timers.borrow().realtime)
}

/// E102-M1: the virtual clock, or `None` in real-time mode (or without a
/// document).
pub(crate) fn load_clock(ctx: &Context) -> Option<u64> {
    let hd = ctx.realm().host_defined();
    let q = hd.get::<DomState>()?.timers.borrow();
    q.deadline_ms.is_none().then_some(q.now_ms)
}

/// E102-M1: pace the load-time drain by real time while an external source
/// is live — only timers (animation frames included) due by `limit` run;
/// `None` drains to quiescence again.
pub(crate) fn pace(ctx: &Context, limit: Option<u64>) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        let mut q = state.timers.borrow_mut();
        q.deadline_ms = limit;
        q.raf_cutoff_id = if limit.is_some() { u64::MAX } else { 0 };
    }
}

/// E79-M3: open an `advance(ms)` window — fresh budget, the clock limit moved
/// `ms` ahead, and every pending animation-frame callback made due at the end
/// of it (one call = one frame). `false` (nothing done) outside real-time mode.
pub(crate) fn begin_advance(ctx: &mut Context, ms: f64) -> bool {
    reset_budget(ctx);
    let hd = ctx.realm().host_defined();
    let Some(state) = hd.get::<DomState>() else {
        return false;
    };
    let mut q = state.timers.borrow_mut();
    let Some(clock) = q.deadline_ms else {
        return false;
    };
    let total = q.frac_ms + if ms.is_finite() { ms.max(0.0) } else { 0.0 };
    let whole = total as u64;
    q.frac_ms = total - whole as f64;
    let deadline = clock.saturating_add(whole);
    q.deadline_ms = Some(deadline);
    q.raf_cutoff_id = q.next_id;
    for t in q.timers.iter_mut().filter(|t| t.is_raf) {
        t.due_ms = deadline;
    }
    true
}

/// E79-M3: close the `advance` window, leaving the clock at its end.
pub(crate) fn end_advance(ctx: &mut Context) {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        let mut q = state.timers.borrow_mut();
        q.now_ms = q.deadline_ms.unwrap_or(q.now_ms);
        q.raf_cutoff_id = 0;
    }
}

/// E139-M1: nothing is left to run at this time of the clock: the next frame
/// shows the page as it is.
pub(crate) fn quiet(ctx: &Context) -> bool {
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else { return false };
    let q = state.timers.borrow();
    let asleep = q.wakes_run >= MAX_WAKES; // E139-M9
    !q.timers.iter().any(|t| t.due_ms <= q.now_ms && !(asleep && t.wake))
}

/// Pick the next due timer in virtual-time order (ties: lowest id), advance the
/// virtual clock to it, consume (one-shot) or re-enqueue (interval), and hand
/// back its callback. Returns `None` when the queue is empty or a bound is hit
/// — guaranteeing termination. The queue borrow is dropped before returning so
/// the caller can re-enter JS.
pub(crate) fn next_due_timer(ctx: &mut Context) -> Option<TimerStep> {
    let state = ctx.realm().host_defined();
    let state = state.get::<DomState>()?;
    let mut q = state.timers.borrow_mut();
    if q.callbacks_run >= MAX_TIMER_CALLBACKS {
        return None;
    }
    q.now();
    let (deadline, raf_cutoff) = (q.deadline_ms, q.raf_cutoff_id);
    let asleep = q.wakes_run >= MAX_WAKES; // E139-M9
    let idx = q
        .timers
        .iter()
        .enumerate()
        .filter(|(_, t)| !(asleep && t.wake))
        .filter(|(_, t)| !(t.is_raf && super::view_transition::suppressed(&t.realm))) // E234-M5
        // E79-M3: real-time mode runs only what is due by the clock limit.
        .filter(|(_, t)| match deadline {
            Some(d) => t.due_ms <= d && (!t.is_raf || t.id <= raf_cutoff),
            None => true,
        })
        .min_by_key(|(_, t)| (t.due_ms, t.id))?
        .0;
    // The real-time clock limit already bounds virtual time.
    if deadline.is_none() && q.timers[idx].due_ms > q.budget_base_ms.saturating_add(MAX_VIRTUAL_MS)
    {
        return None;
    }
    let cb = q.timers[idx].callback.clone();
    let is_raf = q.timers[idx].is_raf;
    let realm = q.timers[idx].realm.clone();
    let by = q.timers[idx].by.clone();
    let args = if is_raf {
        vec![JsValue::from(q.timers[idx].due_ms as f64)]
    } else {
        q.timers[idx].args.clone()
    };
    // `max`: a timer left overdue by a budget-capped `advance` must not move the
    // clock back (a no-op outside real-time mode, where due >= now).
    q.now_ms = q.now_ms.max(q.timers[idx].due_ms);
    match q.timers[idx].wake {
        true => q.wakes_run += 1, // E139-M9
        false => q.callbacks_run += 1,
    }
    match q.timers[idx].interval {
        // `period.max(1)` floors a zero-delay interval so the virtual clock also
        // creeps up (belt-and-suspenders with the callback-count cap).
        Some(period) => {
            let due = q.now_ms.saturating_add(period.max(1));
            q.timers[idx].due_ms = due;
        }
        None => {
            q.timers.remove(idx);
        }
    }
    Some(TimerStep {
        callback: cb,
        args,
        is_raf,
        realm,
        by,
    })
}
