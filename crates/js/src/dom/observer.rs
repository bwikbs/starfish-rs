//! E19-M3 `MutationObserver` — a coarse-grained, microtask-delivered DOM
//! mutation observer. Every JS DOM mutator calls a `record_*` hook AFTER it
//! succeeds; the hook fans the change out to interested observers' queues and
//! schedules a single delivery microtask. Delivery rides the existing
//! `ctx.run_jobs()` checkpoint in the run-to-quiescence loop.
//!
//! E109-M2: the old values and the siblings a removed node had come from the
//! document's journal (`Document::set_journal`, on once something observes):
//! each hook takes what its mutation replaced. A node moved from another
//! parent is a removal record there first.
//! shortcut: no transient registrations (a node removed from an observed
//! subtree is not watched until the next delivery); add them when a page
//! observes a subtree whose nodes it detaches and edits.

use boa_engine::class::{Class, ClassBuilder};
use boa_engine::job::{Job, PromiseJob};
use boa_engine::object::builtins::JsArray;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{
    js_string, Context, Finalize, JsData, JsNativeError, JsObject, JsResult, JsString, JsValue,
    Trace,
};
use starfish_dom::{Change, NodeId};

use super::{wrap_node, DomState, NodeHandle};

/// The kind of a recorded mutation.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum RecordKind {
    ChildList,
    Attributes,
    CharacterData,
}

/// One coarse mutation record (plain data, no GC pointers).
#[derive(Clone)]
pub(crate) struct RecordData {
    pub kind: RecordKind,
    pub target: NodeId,
    pub added: Vec<NodeId>,
    pub removed: Vec<NodeId>,
    pub attribute_name: Option<String>,
    /// E144-M3: its namespace, `None` for none.
    pub attribute_ns: Option<String>,
    pub prev: Option<NodeId>,
    pub next: Option<NodeId>,
    /// Given only to registrations that asked for it.
    pub old_value: Option<String>,
}

/// One `observe(target, options)` registration on an observer (plain data).
pub(crate) struct Registration {
    /// `NodeId.index()` of the observed target.
    pub target: u32,
    pub child_list: bool,
    pub attributes: bool,
    pub character_data: bool,
    pub subtree: bool,
    pub attribute_old_value: bool,
    pub character_data_old_value: bool,
    pub attribute_filter: Option<Vec<String>>,
}

/// A single live observer: its JS callback (traced) + its registrations + its
/// pending record queue.
#[derive(Trace, Finalize)]
pub(crate) struct ObserverReg {
    #[unsafe_ignore_trace]
    pub id: u32,
    pub callback: JsObject,
    /// The `MutationObserver` object (the callback's `this`), once it observes.
    pub this: Option<JsObject>,
    #[unsafe_ignore_trace]
    pub targets: Vec<Registration>,
    #[unsafe_ignore_trace]
    pub queue: Vec<RecordData>,
}

/// All live observers + the next id to hand out.
#[derive(Trace, Finalize, Default)]
pub(crate) struct ObserverRegistry {
    pub observers: Vec<ObserverReg>,
    #[unsafe_ignore_trace]
    pub next_id: u32,
}

/// Native data on a `MutationObserver` instance: just its registry id.
#[derive(Trace, Finalize, JsData)]
pub(crate) struct MutationObserver {
    #[unsafe_ignore_trace]
    id: u32,
}

impl Class for MutationObserver {
    const NAME: &'static str = "MutationObserver";
    const LENGTH: usize = 1;

    fn data_constructor(
        _new_target: &JsValue,
        args: &[JsValue],
        ctx: &mut Context,
    ) -> JsResult<Self> {
        let cb = args
            .first()
            .and_then(JsValue::as_object)
            .filter(|o| o.is_callable())
            .ok_or_else(|| {
                JsNativeError::typ().with_message("MutationObserver requires a callback")
            })?
            .clone();
        let host = ctx.realm().host_defined();
        let Some(state) = host.get::<DomState>() else {
            return Err(JsNativeError::typ()
                .with_message("DOM not initialized")
                .into());
        };
        let mut reg = state.observers.borrow_mut();
        reg.next_id += 1;
        let id = reg.next_id;
        reg.observers.push(ObserverReg {
            id,
            callback: cb,
            this: None,
            targets: Vec::new(),
            queue: Vec::new(),
        });
        Ok(MutationObserver { id })
    }

    fn init(class: &mut ClassBuilder<'_>) -> JsResult<()> {
        super::method(class, "observe", 2, observe);
        super::method(class, "disconnect", 0, disconnect);
        super::method(class, "takeRecords", 0, take_records);
        Ok(())
    }
}

/// The registry id stored on `this`.
fn this_id(this: &JsValue) -> JsResult<u32> {
    this.as_object()
        .and_then(|o| o.downcast_ref::<MutationObserver>().map(|m| m.id))
        .ok_or_else(|| {
            JsNativeError::typ()
                .with_message("not a MutationObserver")
                .into()
        })
}

/// A dictionary member: `None` when it is absent (undefined).
fn member(opts: Option<&JsObject>, key: &str, ctx: &mut Context) -> JsResult<Option<JsValue>> {
    let Some(o) = opts else { return Ok(None) };
    let v = o.get(JsString::from(key), ctx)?;
    Ok((!v.is_undefined()).then_some(v))
}

/// `observe(target, options)` (DOM §4.3.1): check the options, then add a
/// registration, or replace this observer's on the same target.
fn observe(this: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = this_id(this)?;
    let target = NodeHandle::from_this(args.first().unwrap_or(&JsValue::undefined()))?;
    let opts = args.get(1).and_then(JsValue::as_object);
    let flag = |v: &Option<JsValue>| v.as_ref().is_some_and(JsValue::to_boolean);
    let child_list = flag(&member(opts.as_ref(), "childList", ctx)?);
    let attributes = member(opts.as_ref(), "attributes", ctx)?;
    let character_data = member(opts.as_ref(), "characterData", ctx)?;
    let subtree = flag(&member(opts.as_ref(), "subtree", ctx)?);
    let attribute_old_value = member(opts.as_ref(), "attributeOldValue", ctx)?;
    let character_data_old_value = member(opts.as_ref(), "characterDataOldValue", ctx)?;
    let attribute_filter = match member(opts.as_ref(), "attributeFilter", ctx)? {
        Some(v) => {
            let list = v.as_object().filter(|o| o.is_array()).ok_or_else(|| JsNativeError::typ().with_message("attributeFilter is not a sequence"))?;
            let n = list.get(js_string!("length"), ctx)?.to_length(ctx)?;
            let mut names = Vec::new();
            for i in 0..n {
                names.push(list.get(i, ctx)?.to_string(ctx)?.to_std_string_escaped());
            }
            Some(names)
        }
        None => None,
    };
    // An old value or a filter implies the kind they belong to.
    let attributes = attributes.map_or(attribute_old_value.is_some() || attribute_filter.is_some(), |v| v.to_boolean());
    let character_data = character_data.map_or(character_data_old_value.is_some(), |v| v.to_boolean());
    let fail = |m: &str| -> JsResult<JsValue> { Err(JsNativeError::typ().with_message(format!("Failed to execute 'observe' on 'MutationObserver': {m}")).into()) };
    if !child_list && !attributes && !character_data {
        return fail("The options must set 'childList', 'attributes' or 'characterData' to true.");
    }
    if !attributes && (flag(&attribute_old_value) || attribute_filter.is_some()) {
        return fail("'attributeOldValue' or 'attributeFilter' needs 'attributes'.");
    }
    if flag(&character_data_old_value) && !character_data {
        return fail("'characterDataOldValue' needs 'characterData'.");
    }
    let reg = Registration {
        target: target.id.index(),
        child_list,
        attributes,
        character_data,
        subtree,
        attribute_old_value: flag(&attribute_old_value),
        character_data_old_value: flag(&character_data_old_value),
        attribute_filter,
    };
    target.shared.borrow_mut().set_journal(true);
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        if let Some(ob) = state.observers.borrow_mut().observers.iter_mut().find(|o| o.id == id) {
            ob.this = this.as_object();
            match ob.targets.iter_mut().find(|r| r.target == reg.target) {
                Some(r) => *r = reg,
                None => ob.targets.push(reg),
            }
        }
    }
    Ok(JsValue::undefined())
}

/// `disconnect()` — drop this observer's registrations + queued records.
fn disconnect(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = this_id(this)?;
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        if let Some(ob) = state
            .observers
            .borrow_mut()
            .observers
            .iter_mut()
            .find(|o| o.id == id)
        {
            ob.targets.clear();
            ob.queue.clear();
        }
    }
    Ok(JsValue::undefined())
}

/// `takeRecords()` — drain + return this observer's queue as a record array.
fn take_records(this: &JsValue, _a: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let id = this_id(this)?;
    let drained: Vec<RecordData> = match ctx.realm().host_defined().get::<DomState>() {
        Some(state) => state
            .observers
            .borrow_mut()
            .observers
            .iter_mut()
            .find(|o| o.id == id)
            .map(|o| std::mem::take(&mut o.queue))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    Ok(records_array(&drained, ctx)?.into())
}

/// Whether a registration takes the record (`Some`), and with its old value.
fn wants(reg: &Registration, rec: &RecordData) -> Option<bool> {
    match rec.kind {
        RecordKind::ChildList => reg.child_list.then_some(false),
        RecordKind::Attributes => {
            let name = rec.attribute_name.as_deref().unwrap_or_default();
            let kept = reg.attribute_filter.as_ref().is_none_or(|f| f.iter().any(|n| n == name));
            (reg.attributes && kept).then_some(reg.attribute_old_value)
        }
        RecordKind::CharacterData => reg.character_data.then_some(reg.character_data_old_value),
    }
}

/// Fan `rec` out to every interested observer's queue, then (if anything was
/// queued and no delivery is pending) schedule the delivery microtask.
fn notify(ctx: &mut Context, rec: RecordData) {
    slot_mutation(ctx, &rec); // E112-M2
    let host = ctx.realm().host_defined();
    let Some(state) = host.get::<DomState>() else {
        return;
    };
    let shared = state.doc.clone();
    // Collect the ids of observers that want this record (matching pass first,
    // so we don't hold the registry borrow across the subtree `doc` borrow).
    let interested: Vec<(usize, bool)> = {
        let reg = state.observers.borrow();
        reg.observers
            .iter()
            .enumerate()
            .filter_map(|(i, ob)| {
                let takes = ob.targets.iter().filter(|r| matches_target(rec.target, r, &shared)).filter_map(|r| wants(r, &rec));
                takes.reduce(|a, b| a || b).map(|old| (i, old))
            })
            .collect()
    };
    if interested.is_empty() {
        return;
    }
    {
        let mut reg = state.observers.borrow_mut();
        for (i, old) in interested {
            let mut r = rec.clone();
            if !old {
                r.old_value = None;
            }
            reg.observers[i].queue.push(r);
        }
    }
    let already = state.mutation_pending.replace(true);
    drop(host);
    if !already {
        // E99-M3: in this realm (a frame's observers are its own).
        let realm = ctx.realm().clone();
        let run = |ctx: &mut Context| crate::frames::run_own(ctx, deliver); // E145-M10
        ctx.enqueue_job(Job::from(PromiseJob::with_realm(run, realm)));
    }
}

/// Subtree-aware match against an already-held `doc` (the `notify` fast path
/// avoids re-borrowing host-defined for each registration).
fn matches_target(target: NodeId, reg: &Registration, shared: &super::SharedDoc) -> bool {
    if reg.target == target.index() {
        return true;
    }
    if !reg.subtree {
        return false;
    }
    let doc = shared.borrow();
    let mut cur = doc.parent(target);
    while let Some(p) = cur {
        if p.index() == reg.target {
            return true;
        }
        cur = doc.parent(p);
    }
    false
}

/// Deliver queued records: for each observer with a non-empty queue, drain it,
/// build the record array, and invoke its callback. Callback throws are caught.
/// E112-M2: what `slotchange` compares against: each slot's assigned nodes
/// (with its host) when last looked, and the slots signalled since the last
/// delivery (DOM "signal slots").
#[derive(Default)]
pub struct SlotWatch {
    assigned: std::collections::HashMap<NodeId, (NodeId, Vec<NodeId>)>,
    signals: Vec<NodeId>,
}

/// E112-M2: a mutation that may change what slots get: a child list of a host
/// or in a shadow tree, a `slot` / `name` attribute. A slot with nothing
/// assigned whose own children change signals too (its fallback changed).
fn slot_mutation(ctx: &mut Context, rec: &RecordData) {
    let Ok(shared) = super::doc_state_shared(ctx) else {
        return;
    };
    let (hosts, fallback) = {
        let doc = shared.borrow();
        if !doc.has_shadow_trees() {
            return;
        }
        let t = rec.target;
        let root = doc.shadow_mode(t).map(|_| t).or_else(|| doc.enclosing_shadow_root(t));
        let tree_host = || root.and_then(|r| doc.parent(r));
        match (&rec.kind, rec.attribute_name.as_deref()) {
            (RecordKind::ChildList, _) => {
                let hosts = doc.shadow_root(t).map(|_| t).into_iter().chain(tree_host()).collect::<Vec<_>>();
                let fallback = doc.tag_name(t) == Some("slot") && tree_host().is_some() && doc.slot_assigned_nodes(t).is_empty();
                (hosts, fallback.then_some(t))
            }
            (RecordKind::Attributes, Some("slot")) => (doc.parent(t).filter(|&p| doc.shadow_root(p).is_some()).into_iter().collect(), None),
            (RecordKind::Attributes, Some("name")) if doc.tag_name(t) == Some("slot") => (tree_host().into_iter().collect(), None),
            _ => return,
        }
    };
    if hosts.is_empty() && fallback.is_none() {
        return;
    }
    slots_changed(ctx, Some(&hosts), fallback);
}

fn with_slots<R>(ctx: &mut Context, f: impl FnOnce(&mut SlotWatch) -> R) -> Option<R> {
    let host = ctx.realm().host_defined();
    let state = host.get::<DomState>()?;
    let r = f(&mut state.slots.borrow_mut());
    Some(r)
}

/// E112-M2: DOM "assign slottables for a tree" for the shadow trees of
/// `hosts` (`None`: every host): signal each slot whose assigned nodes
/// changed, and `fallback`; the signals fire after the mutation records.
pub(crate) fn slots_changed(ctx: &mut Context, hosts: Option<&[NodeId]>, fallback: Option<NodeId>) {
    let Ok(shared) = super::doc_state_shared(ctx) else {
        return;
    };
    let now: Vec<(NodeId, NodeId, Vec<NodeId>)> = {
        let doc = shared.borrow();
        let all = doc.shadow_hosts();
        let hosts = hosts.unwrap_or(&all);
        hosts.iter().flat_map(|&h| doc.shadow_slots(h).into_iter().map(move |s| (h, s)))
            .map(|(h, s)| (h, s, doc.slot_assigned_nodes(s)))
            .collect()
    };
    let all = hosts.is_none();
    let hosts = hosts.map(<[NodeId]>::to_vec).unwrap_or_default();
    let signalled = with_slots(ctx, |w| {
        let before = w.signals.len();
        let signal = |w: &mut SlotWatch, s: NodeId| {
            if !w.signals.contains(&s) {
                w.signals.push(s);
            }
        };
        let gone: Vec<NodeId> = w.assigned.iter()
            .filter(|(s, (h, _))| (all || hosts.contains(h)) && !now.iter().any(|(_, n, _)| n == *s))
            .map(|(s, _)| *s)
            .collect();
        for (host, slot, list) in now {
            let old = w.assigned.get(&slot).map(|(_, l)| l.as_slice()).unwrap_or_default();
            if old != list.as_slice() {
                signal(w, slot);
            }
            if list.is_empty() {
                w.assigned.remove(&slot);
            } else {
                w.assigned.insert(slot, (host, list));
            }
        }
        for s in gone {
            w.assigned.remove(&s);
            signal(w, s);
        }
        if let Some(s) = fallback {
            signal(w, s);
        }
        w.signals.len() > before
    });
    if signalled == Some(true) {
        queue_delivery(ctx);
    }
}

/// The mutation observer microtask, once per checkpoint.
fn queue_delivery(ctx: &mut Context) {
    let Some(already) = with_state(ctx, |s| s.mutation_pending.replace(true)) else {
        return;
    };
    if !already {
        let realm = ctx.realm().clone();
        let run = |ctx: &mut Context| crate::frames::run_own(ctx, deliver); // E145-M10
        ctx.enqueue_job(Job::from(PromiseJob::with_realm(run, realm)));
    }
}

fn with_state<R>(ctx: &mut Context, f: impl FnOnce(&DomState) -> R) -> Option<R> {
    let host = ctx.realm().host_defined();
    host.get::<DomState>().map(f)
}

/// E112-M2: `slotchange` (bubbling) at each of `slots`, in order.
fn fire_slotchange(ctx: &mut Context, slots: Vec<NodeId>) -> JsResult<()> {
    let Ok(shared) = super::doc_state_shared(ctx) else {
        return Ok(());
    };
    for slot in slots {
        let target = JsValue::from(super::wrap_node(slot, ctx)?);
        let ev = super::event::build_event("slotchange", true, ctx);
        let handle = super::NodeHandle { shared: shared.clone(), id: slot };
        super::event::dispatch(&target, slot.index(), Some(handle), &ev, ctx);
    }
    Ok(())
}

fn deliver(ctx: &mut Context) -> JsResult<JsValue> {
    if let Some(state) = ctx.realm().host_defined().get::<DomState>() {
        state.mutation_pending.set(false);
    }
    // E112-M2: the slots signalled so far; later ones wait for the next delivery.
    let slots = with_slots(ctx, |w| std::mem::take(&mut w.signals)).unwrap_or_default();
    // Snapshot (observer_obj-less): id, callback, drained records.
    let work: Vec<(JsObject, Option<JsObject>, Vec<RecordData>)> = match ctx.realm().host_defined().get::<DomState>()
    {
        Some(state) => {
            let mut reg = state.observers.borrow_mut();
            reg.observers
                .iter_mut()
                .filter(|o| !o.queue.is_empty())
                .map(|o| (o.callback.clone(), o.this.clone(), std::mem::take(&mut o.queue)))
                .collect()
        }
        None => Vec::new(),
    };
    for (callback, this, recs) in work {
        let arr = records_array(&recs, ctx)?;
        let observer_obj = JsValue::from(this.unwrap_or_else(|| callback.clone()));
        // E150-M6: a throw is reported, and the next observer goes on.
        if let Err(e) = callback.call(&observer_obj, &[arr.into(), observer_obj.clone()], ctx) {
            super::event::record_throw(&e, ctx);
        }
    }
    fire_slotchange(ctx, slots)?; // E112-M2: after the records (DOM "notify mutation observers")
    Ok(JsValue::undefined())
}

/// Build a `JsArray` of `MutationRecord` objects from drained record data.
fn records_array(recs: &[RecordData], ctx: &mut Context) -> JsResult<JsArray> {
    let arr = JsArray::new(ctx)?;
    for r in recs {
        let obj = build_record(r, ctx)?;
        arr.push(obj, ctx)?;
    }
    Ok(arr)
}

/// One `MutationRecord` object (MVP fields).
fn build_record(r: &RecordData, ctx: &mut Context) -> JsResult<JsValue> {
    let type_str = match r.kind {
        RecordKind::ChildList => "childList",
        RecordKind::Attributes => "attributes",
        RecordKind::CharacterData => "characterData",
    };
    let target = wrap_node(r.target, ctx)?;
    let added = node_array(&r.added, ctx)?;
    let removed = node_array(&r.removed, ctx)?;
    let attr_name = match &r.attribute_name {
        Some(n) => JsString::from(n.as_str()).into(),
        None => JsValue::null(),
    };
    let attr_ns = r.attribute_ns.as_deref();
    let attr_ns = attr_ns.map_or(JsValue::null(), |n| JsString::from(n).into());
    let old: JsValue = r.old_value.as_deref().map_or(JsValue::null(), |v| JsString::from(v).into());
    let prev = r.prev.map_or(Ok(JsValue::null()), |n| wrap_node(n, ctx).map(JsValue::from))?;
    let next = r.next.map_or(Ok(JsValue::null()), |n| wrap_node(n, ctx).map(JsValue::from))?;
    let obj = ObjectInitializer::new(ctx)
        .property(
            js_string!("type"),
            JsString::from(type_str),
            Attribute::all(),
        )
        .property(js_string!("target"), target, Attribute::all())
        .property(js_string!("addedNodes"), added, Attribute::all())
        .property(js_string!("removedNodes"), removed, Attribute::all())
        .property(js_string!("attributeName"), attr_name, Attribute::all())
        .property(js_string!("attributeNamespace"), attr_ns, Attribute::all())
        .property(js_string!("oldValue"), old, Attribute::all())
        .property(js_string!("previousSibling"), prev, Attribute::all())
        .property(js_string!("nextSibling"), next, Attribute::all())
        .build();
    if let Some(proto) = super::interfaces::proto(ctx, "MutationRecord") {
        obj.set_prototype(Some(proto)); // E108-M2
    }
    Ok(obj.into())
}

fn node_array(ids: &[NodeId], ctx: &mut Context) -> JsResult<JsValue> {
    let arr = JsArray::new(ctx)?;
    for &id in ids {
        let w = wrap_node(id, ctx)?;
        arr.push(w, ctx)?;
    }
    Ok(arr.into())
}

// --- mutator hooks (called by node.rs / style.rs) ---

/// Record an attribute mutation on `target` (`attr_name` already normalized).
pub(crate) fn record_attribute(ctx: &mut Context, target: NodeId, attr_name: &str) {
    super::members::refresh_attributes(ctx, target); // E144-M9
    let old = journal(ctx).into_iter().find_map(|c| match c {
        Change::Attr(n, name, old) if n == target && name.eq_ignore_ascii_case(attr_name) => Some(old),
        _ => None,
    });
    let ns = ctx.realm().host_defined().get::<DomState>().and_then(|s| {
        let table = s.attr_ns.borrow();
        if table.is_empty() {
            return None; // the common case
        }
        table.get(&(target.index(), attr_name.to_string())).cloned()
    });
    let (_, local) = super::interfaces::split_qname(attr_name, ns.is_some());
    notify(
        ctx,
        RecordData {
            kind: RecordKind::Attributes,
            target,
            added: Vec::new(),
            removed: Vec::new(),
            attribute_name: Some(local.to_string()),
            attribute_ns: ns,
            prev: None,
            next: None,
            old_value: old.flatten(),
        },
    );
    if attr_name == "src" {
        super::script::src_set(ctx, target); // E108-M1
    }
    super::resource::attribute_set(ctx, target, attr_name);
}

/// E107-M4: record a characterData mutation on text / comment `target`.
pub(crate) fn record_character_data(ctx: &mut Context, target: NodeId) {
    let old = journal(ctx).into_iter().find_map(|c| match c {
        Change::Data(n, old) if n == target => Some(old),
        _ => None,
    });
    notify(
        ctx,
        RecordData {
            kind: RecordKind::CharacterData,
            target,
            added: Vec::new(),
            removed: Vec::new(),
            attribute_name: None,
            attribute_ns: None,
            prev: None,
            next: None,
            old_value: old,
        },
    );
}

/// E153-M9: tell observers what the user's edits (`editing::apply`) changed.
pub(crate) fn record_edits(ctx: &mut Context) {
    let edits = with_state(ctx, |s| s.doc.borrow_mut().take_edited()).unwrap_or_default();
    for change in edits {
        let of = |kind, target, attribute_name, old_value| RecordData {
            kind,
            attribute_name,
            old_value,
            ..child_list(target, Vec::new(), Vec::new(), None, None)
        };
        let record = match change {
            Change::Attr(n, name, old) => of(RecordKind::Attributes, n, Some(name), old),
            Change::Data(n, old) => of(RecordKind::CharacterData, n, None, Some(old)),
            Change::Detached { parent, node, prev, next } => child_list(parent, Vec::new(), vec![node], prev, next),
            Change::Inserted { parent, node, prev, next } => child_list(parent, vec![node], Vec::new(), prev, next),
        };
        notify(ctx, record);
    }
}

/// E109-M2: what the document's mutations replaced since the last hook.
fn journal(ctx: &Context) -> Vec<Change> {
    let host = ctx.realm().host_defined();
    host.get::<DomState>().map(|s| s.doc.borrow_mut().take_journal()).unwrap_or_default()
}

fn child_list(target: NodeId, added: Vec<NodeId>, removed: Vec<NodeId>, prev: Option<NodeId>, next: Option<NodeId>) -> RecordData {
    RecordData {
        kind: RecordKind::ChildList,
        target,
        added,
        removed,
        attribute_name: None,
        attribute_ns: None,
        prev,
        next,
        old_value: None,
    }
}

/// E210-M1: what the document's own nodes were moved for is nobody's to know.
pub(crate) fn forget(ctx: &Context) {
    journal(ctx);
}

/// E210-M1: the parser put `added` at the end of `parent`, one after another.
pub(crate) fn parsed(ctx: &mut Context, parent: NodeId, added: Vec<NodeId>) {
    journal(ctx);
    let shared = ctx.realm().host_defined().get::<DomState>().map(|s| s.doc.clone());
    let Some(shared) = shared else { return };
    let observed = ctx.realm().host_defined().get::<DomState>().is_some_and(|s| !s.observers.borrow().observers.is_empty());
    if observed {
        // An element is there before what is in it.
        let mut stack: Vec<(NodeId, NodeId)> = added.iter().rev().map(|&n| (parent, n)).collect();
        while let Some((parent, n)) = stack.pop() {
            let prev = shared.borrow().prev_sibling(n);
            notify(ctx, child_list(parent, vec![n], Vec::new(), prev, None));
            stack.extend(shared.borrow().children(n).into_iter().rev().map(|c| (n, c)));
        }
    } else {
        notify(ctx, child_list(parent, added.clone(), Vec::new(), None, None)); // (for slots)
    }
    if super::custom_elements::active(ctx) {
        super::custom_elements::react_childlist(ctx, &added, &[]);
    }
}

/// Record a childList mutation on `parent` (coarse: the ids the mutator handled).
pub(crate) fn record_childlist(
    ctx: &mut Context,
    parent: NodeId,
    added: Vec<NodeId>,
    removed: Vec<NodeId>,
) {
    // E107-M4: every DOM insertion records here, so custom elements react here
    // (E144-M2: last, for their callbacks may change the tree again).
    let custom = super::custom_elements::active(ctx);
    let nodes = custom.then(|| (added.clone(), removed.clone()));
    note_childlist(ctx, parent, added, removed);
    if let Some((added, removed)) = nodes {
        super::custom_elements::react_childlist(ctx, &added, &removed);
    }
}

fn note_childlist(
    ctx: &mut Context,
    parent: NodeId,
    added: Vec<NodeId>,
    removed: Vec<NodeId>,
) {
    super::resource::inserted(ctx, &added); // E108-M1
    // E198-M1: what is put in a tree, or leaves it, is of the document of that.
    let owner = ctx.realm().host_defined().get::<DomState>().and_then(|s| {
        s.owners.borrow().as_ref()?;
        Some(super::node_document(ctx, &s.doc.borrow(), parent))
    });
    if let Some(owner) = owner {
        added.iter().chain(&removed).for_each(|&n| super::set_owner(ctx, n, owner));
    }
    // E108-M5: HTML's focus fixup: a focused element that left the document
    // takes the focus with it (no events).
    if !removed.is_empty() {
        let shared = ctx.realm().host_defined().get::<DomState>().map(|s| s.doc.clone());
        if let Some(shared) = shared {
            let gone = {
                let doc = shared.borrow();
                let root = doc.root();
                doc.interaction().focus.filter(|&f| !std::iter::successors(Some(f), |&n| doc.parent(n)).any(|n| n == root))
            };
            if gone.is_some() {
                {
                    let mut doc = shared.borrow_mut();
                    let mut i = doc.interaction();
                    i.focus = None;
                    doc.set_interaction(i);
                }
                super::navigation::request(ctx, crate::HostRequest::Focused(None));
            }
        }
    }
    // E109-M2: a node added here that left a parent is a removal there first
    // (one record for a fragment's children); the siblings are those the
    // added nodes have now, else those the removed ones had.
    let changes = journal(ctx);
    if added.is_empty() && removed.is_empty() {
        return; // nothing replaced nothing: no record
    }
    let detached = |n: NodeId| {
        changes.iter().find_map(|c| match *c {
            Change::Detached { parent: p, node, prev, next } if node == n => Some((p, prev, next)),
            _ => None,
        })
    };
    let shared = ctx.realm().host_defined().get::<DomState>().map(|s| s.doc.clone());
    let Some(shared) = shared else { return };
    let mut moves: Vec<RecordData> = Vec::new();
    for &n in &added {
        let Some((from, prev, next)) = detached(n) else { continue };
        let fragment = matches!(shared.borrow().kind(from), starfish_dom::NodeKind::DocumentFragment);
        match moves.last_mut() {
            Some(m) if fragment && m.target == from => m.removed.push(n),
            _ if fragment => moves.push(child_list(from, Vec::new(), vec![n], None, None)),
            _ => moves.push(child_list(from, Vec::new(), vec![n], prev, next)),
        }
    }
    let (prev, next) = match (added.first(), added.last()) {
        (Some(&first), Some(&last)) => {
            let doc = shared.borrow();
            (doc.prev_sibling(first), doc.next_sibling(last))
        }
        _ => (
            removed.first().and_then(|&n| detached(n)).and_then(|d| d.1),
            removed.last().and_then(|&n| detached(n)).and_then(|d| d.2),
        ),
    };
    for m in moves {
        notify(ctx, m);
    }
    notify(ctx, child_list(parent, added, removed, prev, next));
}
