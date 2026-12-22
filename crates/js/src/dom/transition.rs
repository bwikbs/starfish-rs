//! E139-M9: the CSS transitions (CSS Transitions 1 §3, 2 §2.1) no script has in
//! hand. Most pages never look at one: a list with `transition: all` starts one
//! for each item, and a script that moves a hundred elements replaces hundreds
//! a frame, which is too much to make objects for. They run here, as
//! `animation.js` would run them; it takes one over (`take`) when a script asks
//! for it (`getAnimations()`, `event.animation`), and has those of that target
//! from then on.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use starfish_dom::NodeId;
use starfish_style::{
    AnimDirection, AnimFillMode, Changed, Composite, Easing, Frame, Playing, PseudoElement,
    StyleWatch, Target, Timing, Transition,
};

use super::animation::{milliseconds, Records, Snapshot};

#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub(super) enum Stage {
    /// No event was sent.
    New,
    Before,
    Active,
    After,
}

#[derive(Clone, Debug)]
pub(super) struct Running {
    pub target: Target,
    pub prop: String,
    pub from: String,
    pub to: String,
    /// The reversing-adjusted start value, and the shortening factor.
    pub start: String,
    pub factor: f64,
    pub duration: f64,
    pub delay: f64,
    pub easing: Easing,
    /// The style change that started it.
    pub generation: u64,
    /// When it began to run on the timeline; `None`: it is about to.
    pub since: Option<f64>,
    pub stage: Stage,
}

/// An event of one.
#[derive(Clone, Debug)]
pub(super) struct Sent {
    pub id: u64,
    pub target: Target,
    pub prop: String,
    pub kind: &'static str,
    pub elapsed: f64,
    pub when: f64,
    pub generation: u64,
}

/// A target, as a key.
type Key = (NodeId, Option<std::mem::Discriminant<PseudoElement>>);

fn key((id, side): &Target) -> Key {
    (*id, side.as_ref().map(std::mem::discriminant))
}

#[derive(Default)]
pub(super) struct Transitions {
    pub running: BTreeMap<u64, Running>,
    by_target: HashMap<Key, BTreeMap<String, u64>>,
    /// Those whose stage may be another.
    look: Vec<u64>,
    pub sent: Vec<Sent>,
    /// The ones that ended with the events last given out.
    ended: Vec<(u64, Running)>,
    /// The targets animation.js has the transitions of.
    taken: HashSet<Key>,
}

impl Running {
    fn end(&self) -> f64 {
        self.delay + self.duration
    }

    fn stage(&self, now: f64) -> Stage {
        let t = self.since.map_or(0.0, |s| now - s);
        if t < self.delay {
            Stage::Before
        } else if t < self.end() {
            Stage::Active
        } else {
            Stage::After
        }
    }

    /// The next moment it is in another stage.
    fn next(&self, now: f64) -> Option<f64> {
        let since = self.since?;
        match self.stage(now) {
            Stage::Before => Some(since + self.delay),
            Stage::Active => Some(since + self.end()),
            _ => None,
        }
    }

    /// How far it is (eased), `None` once it is over.
    fn progress(&self, now: f64) -> Option<f64> {
        let state = self.snapshot().state;
        let at = self.since.map_or(0.0, |s| now - s);
        starfish_style::compute(&state.timing, Some(at), false).progress
    }

    /// What the render samples.
    pub fn snapshot(&self) -> Snapshot {
        let frame = |offset, value: &String| Frame {
            offset,
            easing: Easing::Linear,
            composite: None,
            decls: vec![(self.prop.clone(), value.clone())],
        };
        Snapshot {
            target: self.target.clone(),
            level: (0, 0),
            state: Playing {
                start: self.since,
                hold: self.since.is_none().then_some(0.0),
                rate: 1.0,
                timing: Timing {
                    delay: self.delay,
                    end_delay: 0.0,
                    fill: AnimFillMode::Backwards,
                    iteration_start: 0.0,
                    iterations: 1.0,
                    duration: self.duration,
                    direction: AnimDirection::Normal,
                    easing: self.easing.clone(),
                },
                composite: Composite::Replace,
                accumulate: false,
                frames: Rc::new(vec![frame(0.0, &self.from), frame(1.0, &self.to)]),
            },
        }
    }
}

/// What a change did to one: its state for the render, and when to look again.
pub(super) type Step = (u64, Option<Snapshot>, Option<f64>);

impl Transitions {
    pub fn has(&self, target: &Target, prop: &str) -> bool {
        self.by_target
            .get(&key(target))
            .is_some_and(|t| t.contains_key(prop))
    }

    /// Whether any of them, or of those of animation.js, is on the target.
    pub fn on(&self, target: &Target) -> bool {
        self.taken(target) || self.by_target.contains_key(&key(target))
    }

    pub fn taken(&self, target: &Target) -> bool {
        self.taken.contains(&key(target))
    }

    /// Something is to be done as soon as the task is over.
    pub fn due(&self) -> bool {
        !self.look.is_empty() || !self.sent.is_empty()
    }

    pub fn start(&mut self, id: u64, t: Running) -> Step {
        let own = self.by_target.entry(key(&t.target)).or_default();
        own.insert(t.prop.clone(), id);
        self.look.push(id);
        let step = (id, Some(t.snapshot()), None);
        self.running.insert(id, t);
        step
    }

    pub fn remove(&mut self, id: u64) -> Option<Running> {
        let t = self.running.remove(&id)?;
        if let Some(own) = self.by_target.get_mut(&key(&t.target)) {
            own.remove(&t.prop);
            if own.is_empty() {
                self.by_target.remove(&key(&t.target));
            }
        }
        Some(t)
    }

    /// §3: where those of `target` are after a style change (`watch`) at `now`.
    /// `records`: every animation, as it is; `id`: gives a new one.
    pub fn change(
        &mut self,
        target: &Target,
        watch: &StyleWatch,
        current: &mut dyn FnMut(&str, &str) -> Option<(String, bool)>,
        (now, generation): (f64, u64),
        mut id: impl FnMut() -> u64,
    ) -> Vec<Step> {
        let own: Vec<(String, u64)> = match self.by_target.get(&key(target)) {
            Some(own) => own.iter().map(|(p, id)| (p.clone(), *id)).collect(),
            None => return Vec::new(),
        };
        let other = own.into_iter().filter_map(|(prop, old)| {
            let next = watch.transition(target, &prop);
            let same = next.as_ref().is_some_and(|n| n.0 == self.running[&old].to);
            let at = |(to, t): (String, Transition)| {
                let at = current(&prop, &to)?;
                Some((to, t, at))
            };
            (!same).then(|| (old, next.and_then(at)))
        });
        let other: Vec<_> = other.collect();
        let mut steps = Vec::new();
        for (old, next) in other {
            let Some(was) = self.remove(old) else {
                continue;
            };
            let progress = was.progress(now).unwrap_or(1.0);
            steps.push((old, None, None));
            self.cancelled(old, &was, now);
            let Some((to, t, (from, turns))) = next else {
                continue;
            };
            let (duration, delay) = (milliseconds(t.duration_s), milliseconds(t.delay_s));
            let nothing = duration.max(0.0) + delay <= 0.0 || from == to;
            if nothing || !turns && !t.discrete {
                continue;
            }
            let mut new = Running {
                target: target.clone(),
                prop: was.prop,
                start: from.clone(),
                from,
                factor: 1.0,
                duration: duration.max(0.0),
                delay,
                easing: t.timing,
                generation,
                since: None,
                stage: Stage::New,
                to,
            };
            if was.start == new.to {
                let f = (progress * was.factor + 1.0 - was.factor)
                    .abs()
                    .clamp(0.0, 1.0);
                (new.factor, new.start) = (f, was.to);
                new.duration *= f;
                new.delay *= if delay < 0.0 { f } else { 1.0 };
            }
            steps.push(self.start(id(), new));
        }
        steps
    }

    /// `c` starts one.
    pub fn begin(&mut self, id: u64, c: Changed, generation: u64) -> Step {
        let new = Running {
            target: c.target,
            prop: c.property,
            start: c.from.clone(),
            from: c.from,
            to: c.to,
            factor: 1.0,
            duration: milliseconds(c.transition.duration_s).max(0.0),
            delay: milliseconds(c.transition.delay_s),
            easing: c.transition.timing,
            generation,
            since: None,
            stage: Stage::New,
        };
        self.start(id, new)
    }

    fn cancelled(&mut self, id: u64, t: &Running, now: f64) {
        if !matches!(t.stage, Stage::New | Stage::After) {
            let active = t.since.map_or(0.0, |s| now - s) - t.delay;
            let elapsed = active.clamp(0.0, t.duration);
            self.send(id, t, "transitioncancel", elapsed, now);
        }
    }

    fn send(&mut self, id: u64, t: &Running, kind: &'static str, elapsed: f64, when: f64) {
        self.sent.push(Sent {
            id,
            target: t.target.clone(),
            prop: t.prop.clone(),
            kind,
            elapsed,
            when,
            generation: t.generation,
        });
    }

    /// The time of `id` has come: look at it.
    pub fn wake(&mut self, id: u64) -> bool {
        let own = self.running.contains_key(&id);
        if own {
            self.look.push(id);
        }
        own
    }

    /// Those that are about to run do, and the ones in another stage send what
    /// that is for (CSS Transitions 2 §6).
    pub fn advance(&mut self, now: f64) -> Vec<Step> {
        let mut steps = Vec::new();
        for id in std::mem::take(&mut self.look) {
            let Some(mut t) = self.running.get(&id).cloned() else {
                continue;
            };
            let begins = t.since.is_none();
            t.since.get_or_insert(now);
            let (was, stage) = (t.stage, t.stage(now));
            let first = (-t.delay).clamp(0.0, t.duration);
            let since = t.since.unwrap_or(now) + t.delay;
            if was == Stage::New {
                self.send(id, &t, "transitionrun", first, since + first);
            }
            if was < Stage::Active && stage > Stage::Before {
                self.send(id, &t, "transitionstart", first, since + first);
            }
            t.stage = stage;
            if stage == Stage::After {
                self.send(id, &t, "transitionend", t.duration, since + t.duration);
                steps.push((id, None, None));
                self.remove(id);
                self.ended.push((id, t));
                continue;
            }
            let next = t.next(now);
            steps.push((id, begins.then(|| t.snapshot()), next));
            self.running.insert(id, t);
        }
        steps
    }

    /// The events, and which transitions ended with them: `take` still has these
    /// until the next call.
    pub fn events(&mut self) -> Vec<Sent> {
        let last: HashSet<u64> = self.sent.iter().map(|s| s.id).collect();
        self.ended.retain(|(id, _)| last.contains(id));
        std::mem::take(&mut self.sent)
    }

    /// Nobody listens.
    pub fn quiet(&mut self) {
        self.sent.clear();
        self.ended.clear();
    }

    /// Those on `element` (or `id`, or all) are animation.js's from now on.
    pub fn take(&mut self, element: Option<NodeId>, id: Option<u64>) -> Vec<(u64, Running)> {
        let mut out: Vec<(u64, Running)> = Vec::new();
        if let Some(i) = self.ended.iter().position(|e| Some(e.0) == id) {
            out.push(self.ended.swap_remove(i));
        }
        let on = |(i, t): &(&u64, &Running)| {
            id.is_none_or(|id| **i == id) && element.is_none_or(|e| t.target.0 == e)
        };
        let targets: HashSet<Key> = self
            .running
            .iter()
            .filter(on)
            .map(|(_, t)| key(&t.target))
            .collect();
        // All of a target: one style change is not for both to look at.
        let ids: Vec<u64> = targets
            .iter()
            .filter_map(|t| self.by_target.get(t))
            .flat_map(|own| own.values().copied())
            .collect();
        out.extend(
            ids.into_iter()
                .filter_map(|id| Some((id, self.remove(id)?))),
        );
        out.sort_by_key(|t| t.0);
        self.taken.extend(targets);
        out
    }
}

/// The effects of the transitions among `ids` on `target` at `now`.
pub(super) fn effects(
    records: &Records,
    ids: &[u64],
    target: &Target,
    now: f64,
) -> Vec<starfish_style::OverrideEffect> {
    let mut effects = Vec::new();
    for id in ids {
        #[cfg(test)]
        super::animation::WORK.set(super::animation::WORK.get() + 1);
        let last = records.get(id).and_then(|r| r.last());
        if let Some(s) = last.filter(|s| s.level.0 == 0 && s.target == *target) {
            starfish_style::sample(&s.state, now, &None, &mut effects);
        }
    }
    effects
}
