//! Bounded least-recently-used cache with weight accounting.
//!
//! The CPU keeps decoded RGBA bytes here, and the renderer mirrors the same
//! budget for GPU textures. The cache owns evicted values so the caller can
//! free the matching GPU resources. No `unsafe`, no background threads: every
//! method is `O(log n)` on a `BTreeSet` of access stamps.

use std::collections::{BTreeSet, HashMap};
use std::hash::Hash;

/// LRU cache keyed by `K`, bounded by total value weight in bytes.
#[derive(Debug)]
pub struct LruCache<K, V>
where
    K: Eq + Hash + Ord + Clone,
{
    entries: HashMap<K, (V, u64, usize)>,
    order: BTreeSet<(u64, K)>,
    stamp: u64,
    used: usize,
    budget: usize,
}

impl<K, V> LruCache<K, V>
where
    K: Eq + Hash + Ord + Clone,
{
    /// Create a cache with a byte budget. Zero means "evict almost always".
    pub fn new(budget: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: BTreeSet::new(),
            stamp: 0,
            used: 0,
            budget,
        }
    }

    fn next_stamp(&mut self) -> u64 {
        self.stamp = self.stamp.wrapping_add(1);
        self.stamp
    }

    pub fn budget(&self) -> usize {
        self.budget
    }

    pub fn used(&self) -> usize {
        self.used
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, key: &K) -> bool {
        self.entries.contains_key(key)
    }

    /// Change the budget and evict if needed.
    pub fn set_budget(&mut self, budget: usize) -> Vec<(K, V)> {
        self.budget = budget;
        let mut evicted = Vec::new();
        while self.used > self.budget {
            let Some(oldest) = self.order.iter().next().cloned() else {
                break;
            };
            if let Some(value) = self.remove(&oldest.1) {
                evicted.push((oldest.1, value));
            } else {
                self.order.remove(&oldest);
            }
        }
        evicted
    }

    /// Borrow an entry and mark it as recently used.
    pub fn get(&mut self, key: &K) -> Option<&V> {
        let stamp = self.next_stamp();
        let old = {
            let entry = self.entries.get_mut(key)?;
            let old = entry.1;
            entry.1 = stamp;
            old
        };
        self.order.remove(&(old, key.clone()));
        self.order.insert((stamp, key.clone()));
        self.entries.get(key).map(|(v, _, _)| v)
    }

    /// Borrow without changing the recency order.
    pub fn peek(&self, key: &K) -> Option<&V> {
        self.entries.get(key).map(|(v, _, _)| v)
    }

    /// Insert a weighted value. Returns the evicted values, newest last.
    pub fn insert(&mut self, key: K, value: V, weight: usize) -> Vec<(K, V)> {
        let mut evicted = self
            .remove(&key)
            .into_iter()
            .collect::<Vec<V>>()
            .into_iter()
            .map(|v| (key.clone(), v))
            .collect::<Vec<(K, V)>>();
        // The entry was replaced, not evicted: do not report it twice.
        evicted.clear();
        let stamp = self.next_stamp();
        self.used = self.used.saturating_add(weight);
        self.entries.insert(key.clone(), (value, stamp, weight));
        self.order.insert((stamp, key));
        while self.used > self.budget {
            if self.entries.len() <= 1 {
                // Keep at least one item so callers can still show something.
                break;
            }
            let Some((_, oldest)) = self.order.iter().next().cloned() else {
                break;
            };
            if let Some(value) = self.remove(&oldest) {
                evicted.push((oldest, value));
            } else {
                self.order.remove(&(self.stamp, oldest));
            }
        }
        evicted
    }

    /// Remove one entry and return it.
    pub fn remove(&mut self, key: &K) -> Option<V> {
        let (value, stamp, weight) = self.entries.remove(key)?;
        self.order.remove(&(stamp, key.clone()));
        self.used = self.used.saturating_sub(weight);
        Some(value)
    }

    /// Drop everything and return the values.
    pub fn clear(&mut self) -> Vec<(K, V)> {
        self.order.clear();
        self.used = 0;
        self.entries.drain().map(|(k, (v, _, _))| (k, v)).collect()
    }

    /// Keys ordered from least to most recently used.
    pub fn keys_lru(&self) -> Vec<K> {
        self.order.iter().map(|(_, k)| k.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_the_least_recently_used() {
        let mut cache: LruCache<u32, Vec<u8>> = LruCache::new(10);
        assert!(cache.insert(1, vec![0; 4], 4).is_empty());
        assert!(cache.insert(2, vec![0; 4], 4).is_empty());
        let _ = cache.get(&1);
        let evicted = cache.insert(3, vec![0; 4], 4);
        assert_eq!(evicted.len(), 1);
        assert_eq!(evicted.first().map(|(k, _)| *k), Some(2));
        assert!(cache.contains(&1));
        assert!(!cache.contains(&2));
    }

    #[test]
    fn weight_is_tracked() {
        let mut cache: LruCache<u8, u8> = LruCache::new(100);
        let _ = cache.insert(1, 1, 30);
        let _ = cache.insert(2, 2, 40);
        assert_eq!(cache.used(), 70);
        let _ = cache.remove(&1);
        assert_eq!(cache.used(), 40);
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn shrinking_budget_evicts() {
        let mut cache: LruCache<u8, u8> = LruCache::new(100);
        let _ = cache.insert(1, 1, 40);
        let _ = cache.insert(2, 2, 40);
        let evicted = cache.set_budget(50);
        assert_eq!(evicted.len(), 1);
        assert!(cache.used() <= 50);
    }

    #[test]
    fn replacement_does_not_leak_weight() {
        let mut cache: LruCache<u8, u8> = LruCache::new(100);
        let _ = cache.insert(1, 1, 40);
        let _ = cache.insert(1, 2, 10);
        assert_eq!(cache.used(), 10);
        assert_eq!(cache.peek(&1).copied(), Some(2));
    }

    #[test]
    fn clear_returns_every_value() {
        let mut cache: LruCache<u8, u8> = LruCache::new(100);
        let _ = cache.insert(1, 1, 1);
        let _ = cache.insert(2, 2, 1);
        assert_eq!(cache.clear().len(), 2);
        assert!(cache.is_empty());
        assert_eq!(cache.used(), 0);
    }
}
