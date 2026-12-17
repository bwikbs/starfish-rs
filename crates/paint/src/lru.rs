//! E104-M3: a bounded cache that keeps what is still used when it fills up.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::Hash;

/// Two generations of entries, each with half of the budget. A hit in the old
/// one moves the entry to the new one; when the new one is full it becomes
/// the old one and what was left there — not used for at least half a budget
/// of other entries — is dropped.
// shortcut: least-recently-used by generation, not by entry: a working set
// between half the budget and all of it is partly made again each round;
// keep an order per entry if a profile shows that.
pub(crate) struct Lru<K, V> {
    new: HashMap<K, (V, usize)>,
    old: HashMap<K, (V, usize)>,
    /// Summed cost of `new` and of `old`.
    cost: [usize; 2],
    budget: usize,
}

impl<K: Hash + Eq, V> Lru<K, V> {
    pub fn new(budget: usize) -> Lru<K, V> {
        Lru { new: HashMap::new(), old: HashMap::new(), cost: [0; 2], budget }
    }

    /// `read` of the value under `key`, which counts as used now.
    pub fn get<Q, R>(&mut self, key: &Q, read: impl FnOnce(&V) -> R) -> Option<R>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        if let Some((value, _)) = self.new.get(key) {
            return Some(read(value));
        }
        let (key, (value, cost)) = self.old.remove_entry(key)?;
        self.cost[1] -= cost;
        let out = read(&value);
        self.insert(key, value, cost);
        Some(out)
    }

    /// File `value` under `key`, replacing what is there. An entry above half
    /// the budget is not kept.
    pub fn insert(&mut self, key: K, value: V, cost: usize) {
        self.remove(&key);
        if cost > self.budget / 2 {
            return;
        }
        if self.cost[0] + cost > self.budget / 2 {
            self.old = std::mem::take(&mut self.new);
            self.cost = [0, self.cost[0]];
        }
        self.new.insert(key, (value, cost));
        self.cost[0] += cost;
    }

    pub fn remove<Q>(&mut self, key: &Q) -> Option<V>
    where
        K: Borrow<Q>,
        Q: Hash + Eq + ?Sized,
    {
        for (i, map) in [&mut self.new, &mut self.old].into_iter().enumerate() {
            if let Some((value, cost)) = map.remove(key) {
                self.cost[i] -= cost;
                return Some(value);
            }
        }
        None
    }

    pub fn clear(&mut self) {
        *self = Lru::new(self.budget);
    }

    /// Summed cost of the entries, never above the budget.
    pub fn cost(&self) -> usize {
        self.cost[0] + self.cost[1]
    }

    pub fn iter(&self) -> impl Iterator<Item = (&K, &V)> {
        self.new.iter().chain(&self.old).map(|(k, (v, _))| (k, v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_budget_holds_and_used_entries_outlive_unused_ones() {
        let mut cache = Lru::new(100);
        for i in 0..1000 {
            cache.insert(i, i * 2, 10);
            // 0 is used all the time, the others never again.
            assert_eq!(cache.get(&0, |v| *v), Some(0), "after {i}");
            assert!(cache.cost() <= 100);
            assert_eq!(cache.cost(), cache.iter().count() * 10);
        }
        assert_eq!(cache.get(&1, |v| *v), None);
        assert_eq!(cache.get(&999, |v| *v), Some(1998));
        cache.insert(999, 7, 20); // replaces, with its new cost
        assert_eq!(cache.get(&999, |v| *v), Some(7));
        assert_eq!(cache.iter().filter(|e| *e.0 == 999).count(), 1);
        cache.insert(5, 5, 51); // above half the budget
        assert_eq!(cache.get(&5, |v| *v), None);
        assert_eq!(cache.remove(&0), Some(0));
        assert_eq!(cache.get(&0, |v| *v), None);
        cache.clear();
        assert_eq!((cache.cost(), cache.iter().count()), (0, 0));
    }
}
