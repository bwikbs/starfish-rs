//! E161-M1: ports between threads. A `MessagePort` and its peer are records of
//! `message.js` that know each other as long as both are in one context. When one
//! goes to a worker, or comes from one, each gets an [`End`] in place of the other: a
//! queue it reads and the queue its peer reads. What is in a queue is plain data
//! ([`Sent`]), ends of other ports included, so it can go through any number of them.
//!
//! A `BroadcastChannel` has such a queue for what comes from the other threads of its
//! page (E161-M2).

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::thread::ThreadId;

use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, Finalize, JsData, JsObject, JsResult, JsValue, Trace};

use super::message::Packed;
use super::type_err;
use crate::tasks::Task;
use crate::worker::clone::Cloned;
use crate::worker::ToWorker;

/// A message between threads. The first `ports` of `ends` are of ports it transfers, the
/// others of ports that carry a stream each.
pub(crate) struct Sent {
    message: Cloned,
    ports: usize,
    ends: Vec<End>,
    /// E235-M1: of the canvases it transfers (`pack` of `message.js`), whose ends are last.
    canvases: Vec<f64>,
}

#[derive(Default)]
struct Queue {
    /// Each with its place among all that are sent.
    messages: VecDeque<(u64, Sent)>,
    /// Its reader is gone: nothing more goes in.
    closed: bool,
    /// Wakes the worker that reads it, if one does.
    bell: Option<Bell>,
}

/// The way to a worker.
#[derive(Clone)]
pub(crate) struct Bell {
    to: Sender<ToWorker>,
    busy: Busy,
}

impl Bell {
    #[cfg(feature = "workers")]
    pub fn new(to: Sender<ToWorker>, busy: Busy) -> Bell {
        Bell { to, busy }
    }

    pub fn send(&self, message: ToWorker) {
        self.busy.add(1);
        if self.to.send(message).is_err() {
            self.busy.done(1); // the worker is gone
        }
    }
}

/// E187-M2: how much the workers of a page have to do: one for each that runs, and one for
/// each message on its way to one. A worker sends all it has to say before it takes back its
/// own, so with none left no more comes from any of them until the page speaks to one.
#[derive(Clone, Default)]
pub(crate) struct Busy(Arc<AtomicUsize>);

impl Busy {
    pub fn add(&self, n: usize) {
        self.0.fetch_add(n, Ordering::SeqCst);
    }

    pub fn done(&self, n: usize) {
        self.0.fetch_sub(n, Ordering::SeqCst);
    }

    pub fn rests(&self) -> bool {
        self.0.load(Ordering::SeqCst) == 0
    }
}

#[derive(Default)]
struct Mailbox(Mutex<Queue>);

impl Mailbox {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn put(&self, sent: Sent) {
        let mut q = self.lock();
        if q.closed {
            drop(q); // `sent` may hold an end of this very queue
            return;
        }
        static PLACE: AtomicU64 = AtomicU64::new(0);
        q.messages.push_back((PLACE.fetch_add(1, Ordering::Relaxed), sent));
        if let Some(bell) = q.bell.as_ref().filter(|_| q.messages.len() == 1) {
            bell.send(ToWorker::Wake);
        }
    }
}

/// One of two entangled ports. Dropped, it is closed: what it sent still arrives.
pub(crate) struct End {
    inbox: Arc<Mailbox>,
    outbox: Arc<Mailbox>,
}

thread_local! {
    /// What was in the queues of dropped ends. (Ends in messages for ends in messages …
    /// can be nested without a limit, so they are not dropped by recursion.)
    static TRASH: RefCell<(bool, Vec<Sent>)> = const { RefCell::new((false, Vec::new())) };
    /// How others wake this thread, if it is a worker's.
    static BELL: RefCell<Option<Bell>> = const { RefCell::new(None) };
    /// The page this thread works for: its workers have the same number.
    static PAGE: Cell<u64> = const { Cell::new(0) };
    /// E187-M2: the page's workers.
    static BUSY: RefCell<Busy> = RefCell::default();
}

impl Drop for End {
    fn drop(&mut self) {
        let left = {
            let mut q = self.inbox.lock();
            q.closed = true;
            q.bell = None;
            std::mem::take(&mut q.messages)
        };
        if left.is_empty() {
            return;
        }
        // (No `TRASH` any more: the thread ends, and what is left with it.)
        let _ = TRASH.try_with(|t| {
            t.borrow_mut().1.extend(left.into_iter().map(|(_, sent)| sent));
            if std::mem::replace(&mut t.borrow_mut().0, true) {
                return;
            }
            while let Some(sent) = { let next = t.borrow_mut().1.pop(); next } {
                drop(sent);
            }
            t.borrow_mut().0 = false;
        });
    }
}

/// The number of the page this thread works for, for [`enter_worker`].
pub(crate) fn page() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    if PAGE.get() == 0 {
        PAGE.set(NEXT.fetch_add(1, Ordering::Relaxed));
    }
    PAGE.get()
}

/// The workers of the page this thread works for.
pub(crate) fn busy() -> Busy {
    BUSY.with_borrow(Clone::clone)
}

#[cfg(feature = "workers")]
/// This thread is that of a worker of `page`, which `bell` wakes.
pub(crate) fn enter_worker(page: u64, bell: Bell) {
    PAGE.set(page);
    BUSY.set(bell.busy.clone());
    BELL.set(Some(bell));
}

/// What `message.js` holds of an [`End`], or of a [`Sent`] on its way in or out.
#[derive(Trace, Finalize, JsData)]
struct Held<T: 'static>(#[unsafe_ignore_trace] RefCell<Option<T>>);

fn hold<T: 'static>(v: T) -> JsObject {
    JsObject::from_proto_and_data(None, Held(RefCell::new(Some(v))))
}

fn held<T: 'static, R>(v: Option<&JsValue>, f: impl FnOnce(&mut Option<T>) -> R) -> JsResult<R> {
    let o = v.and_then(JsValue::as_object).ok_or_else(|| type_err("not of a port"))?;
    let h = o.downcast_ref::<Held<T>>().ok_or_else(|| type_err("not of a port"))?;
    let r = f(&mut h.0.borrow_mut());
    Ok(r)
}

/// Take the message of [`seal`] out of its object.
pub(crate) fn sent_of(v: Option<&JsValue>) -> JsResult<Sent> {
    held(v, Option::take)?.ok_or_else(|| type_err("sent before"))
}

/// The message as an object for `open` of `message.js`.
pub(crate) fn arrived(sent: Sent) -> JsValue {
    hold(sent).into()
}

/// What of this realm waits for messages of other threads.
#[derive(Trace, Finalize, JsData)]
struct Ports {
    /// `message.js`'s `arrive(id, sent)`.
    arrive: JsObject,
    #[unsafe_ignore_trace]
    open: RefCell<Vec<(u32, Weak<Mailbox>)>>,
}

pub(crate) fn install(ctx: &mut Context, arrive: JsObject) {
    let open = RefCell::default();
    ctx.realm().host_defined_mut().insert(Ports { arrive, open });
}

/// The messages that came for this realm, a task for each, in the order they were sent.
pub(crate) fn poll(ctx: &Context) -> Vec<Task> {
    let host = ctx.realm().host_defined();
    let Some(ports) = host.get::<Ports>() else { return Vec::new() };
    let mut tasks: Vec<(u64, Task)> = Vec::new();
    ports.open.borrow_mut().retain(|(id, inbox)| {
        let Some(inbox) = inbox.upgrade() else { return false };
        for (place, _) in &inbox.lock().messages {
            let (id, inbox) = (*id, inbox.clone());
            tasks.push((*place, Box::new(move |ctx| arrive(ctx, id, &inbox))));
        }
        true
    });
    tasks.sort_by_key(|(place, _)| *place);
    tasks.into_iter().map(|(_, task)| task).collect()
}

fn arrive(ctx: &mut Context, id: u32, inbox: &Mailbox) {
    let realm = ctx.realm().clone();
    let of = |p: &Ports| p.open.borrow().iter().any(|o| o.0 == id).then(|| p.arrive.clone());
    // Closed, or gone elsewhere, by an earlier task.
    let Some(arrive) = realm.host_defined().get::<Ports>().and_then(of) else { return };
    let Some((_, sent)) = inbox.lock().messages.pop_front() else { return };
    let _ = arrive.call(&JsValue::undefined(), &[id.into(), arrived(sent)], ctx);
}

// --- natives of `message.js` ---

/// `pipe()`: the ends of two entangled ports.
pub(crate) fn pipe(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let (a, b) = (Arc::<Mailbox>::default(), Arc::<Mailbox>::default());
    let ends = [
        End { inbox: a.clone(), outbox: b.clone() },
        End { inbox: b, outbox: a },
    ];
    Ok(JsArray::from_iter(ends.map(|e| hold(e).into()), ctx).into())
}

/// `seal(packed, ports, ends, canvases)`: the message of `write`, with the ends of the ports
/// it transfers, which it takes.
pub(crate) fn seal(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let packed = args.first().and_then(JsValue::as_object);
    let packed = packed.ok_or_else(|| type_err("no message"))?;
    let mut packed = packed.downcast_mut::<Packed>().ok_or_else(|| type_err("no message"))?;
    let message = std::mem::replace(&mut packed.0, Cloned::Undefined);
    let ports = args.get(1).cloned().unwrap_or_default().to_length(ctx)? as usize;
    let mut ends = Vec::new();
    for end in super::message::objects(args.get(2), ctx)? {
        ends.extend(held::<End, _>(Some(&end.into()), Option::take)?);
    }
    // Whoever gets an end says anew who reads it.
    ends.iter().for_each(|e| e.inbox.lock().bell = None);
    let mut canvases = Vec::new();
    if let Some(list) = args.get(3).and_then(JsValue::as_object) {
        let list = JsArray::from_object(list.clone())?;
        for i in 0..list.length(ctx)? {
            canvases.push(list.at(i as i64, ctx)?.to_number(ctx)?);
        }
    }
    Ok(hold(Sent { message, ports, ends, canvases }).into())
}

/// `unseal(sent)`: `{ data, ports, ends, canvases }`.
pub(crate) fn unseal(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let sent = sent_of(args.first())?;
    let data = JsObject::from_proto_and_data(None, Packed(sent.message));
    let ends = JsArray::from_iter(sent.ends.into_iter().map(|e| hold(e).into()), ctx);
    let canvases = JsArray::from_iter(sent.canvases.into_iter().map(JsValue::from), ctx);
    let all = Attribute::all();
    let made = ObjectInitializer::new(ctx)
        .property(js_string!("canvases"), canvases, all)
        .property(js_string!("data"), data, all)
        .property(js_string!("ports"), sent.ports as u32, all)
        .property(js_string!("ends"), ends, all)
        .build();
    Ok(made.into())
}

/// `put(end, sent)`: send it to the other end; `put(end, sent, true)`: to this one.
pub(crate) fn put(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let sent = sent_of(args.get(1))?;
    let own = args.get(2).is_some_and(JsValue::to_boolean);
    let to = |e: &mut Option<End>| e.as_ref().map(|e| if own { &e.inbox } else { &e.outbox }.clone());
    if let Some(to) = held(args.first(), to)? {
        to.put(sent);
    }
    Ok(JsValue::undefined())
}

/// `entangled(a, b)`: whether two ends are of one channel.
pub(crate) fn entangled(_t: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let of = |e: &mut Option<End>| e.as_ref().map(|e| (e.inbox.clone(), e.outbox.clone()));
    let (a, b) = (held(args.first(), of)?, held(args.get(1), of)?);
    Ok(a.zip(b).is_some_and(|(a, b)| Arc::ptr_eq(&a.0, &b.1)).into())
}

/// `listen(id, end)`: from now on what comes to the end arrives, as `arrive(id, sent)`.
pub(crate) fn listen(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = args.first().cloned().unwrap_or_default().to_u32(ctx)?;
    let inbox = held(args.get(1), |e: &mut Option<End>| e.as_ref().map(|e| e.inbox.clone()))?;
    if let (Some(inbox), Some(ports)) = (inbox, ctx.realm().host_defined().get::<Ports>()) {
        inbox.lock().bell = BELL.with_borrow(Clone::clone);
        ports.open.borrow_mut().push((id, Arc::downgrade(&inbox)));
    }
    Ok(JsValue::undefined())
}

/// `unlisten(id, end)`: no more; and with `true`, close the end.
pub(crate) fn unlisten(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = args.first().cloned().unwrap_or_default().to_u32(ctx)?;
    if let Some(ports) = ctx.realm().host_defined().get::<Ports>() {
        ports.open.borrow_mut().retain(|o| o.0 != id);
    }
    if args.get(2).is_some_and(JsValue::to_boolean) {
        drop(held(args.get(1), Option::<End>::take)?);
    }
    Ok(JsValue::undefined())
}

// --- BroadcastChannel ---

/// A `BroadcastChannel` of any thread.
struct Channel {
    page: u64,
    thread: ThreadId,
    origin: String,
    name: Vec<u16>,
    inbox: Weak<Mailbox>,
}

/// All of them.
// shortcut: messages stay in one page, its frames and its workers; leave `page` out of
// the comparison when an embedder's pages of one origin should hear each other.
static CHANNELS: Mutex<Vec<Channel>> = Mutex::new(Vec::new());

/// The channels that are still there.
fn channels() -> MutexGuard<'static, Vec<Channel>> {
    let mut all = CHANNELS.lock().unwrap_or_else(PoisonError::into_inner);
    all.retain(|c| c.inbox.strong_count() > 0);
    all
}

fn text(args: &[JsValue], i: usize, ctx: &mut Context) -> JsResult<Vec<u16>> {
    Ok(args.get(i).cloned().unwrap_or_default().to_string(ctx)?.to_vec())
}

/// `originKey()`: what tells the origin of this realm from others.
pub(crate) fn origin_key(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let origin = crate::frames::asker(ctx.realm()).map_or("null".into(), |a| a.origin);
    Ok(boa_engine::JsString::from(origin).into())
}

/// An opaque origin (`null#1`) is one only in its thread.
fn shared(origin: &str) -> bool {
    !origin.starts_with("null")
}

/// `join(origin, name)`: the end that hears what other threads broadcast there.
pub(crate) fn join(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let origin = String::from_utf16_lossy(&text(args, 0, ctx)?);
    let name = text(args, 1, ctx)?;
    let inbox = Arc::<Mailbox>::default();
    let thread = std::thread::current().id();
    if shared(&origin) {
        channels().push(Channel { page: page(), thread, origin, name, inbox: Arc::downgrade(&inbox) });
    }
    Ok(hold(End { inbox, outbox: Arc::default() }).into())
}

/// `active()`: whether what this realm says on a channel counts, and what it hears: not
/// in a frame that is gone or in a worker that closes.
pub(crate) fn active(_t: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    #[cfg(feature = "workers")]
    if crate::worker::scope::closing(ctx) {
        return Ok(false.into());
    }
    Ok(crate::frames::attached(ctx.realm()).into())
}

/// `broadcast(origin, name, packed)`: to the channels of the other threads.
pub(crate) fn broadcast(_t: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let origin = String::from_utf16_lossy(&text(args, 0, ctx)?);
    let name = text(args, 1, ctx)?;
    let packed = args.get(2).and_then(JsValue::as_object);
    let packed = packed.ok_or_else(|| type_err("no message"))?;
    let packed = packed.downcast_ref::<Packed>().ok_or_else(|| type_err("no message"))?;
    if !shared(&origin) {
        return Ok(JsValue::undefined());
    }
    let (page, thread) = (page(), std::thread::current().id());
    let to = |c: &&Channel| c.page == page && c.thread != thread && c.origin == origin && c.name == name;
    let to: Vec<_> = channels().iter().filter(to).filter_map(|c| c.inbox.upgrade()).collect();
    for inbox in to {
        inbox.put(Sent { message: packed.0.clone(), ports: 0, ends: Vec::new(), canvases: Vec::new() });
    }
    Ok(JsValue::undefined())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ends_in_ends_are_dropped_without_recursion() {
        let stay = Arc::<Mailbox>::default();
        let mut end = End { inbox: Arc::default(), outbox: stay.clone() };
        let sent = |ends| Sent { message: Cloned::Null, ports: 1, ends, canvases: Vec::new() };
        for _ in 0..200_000 {
            let inbox = Arc::<Mailbox>::default();
            inbox.put(sent(vec![end]));
            end = End { inbox, outbox: stay.clone() };
        }
        let last = end.inbox.clone();
        drop(end);
        assert!(last.lock().closed && last.lock().messages.is_empty());
        last.put(sent(Vec::new())); // nobody reads it
        assert!(last.lock().messages.is_empty());
    }
}
