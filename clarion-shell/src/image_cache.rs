// SPDX-License-Identifier: GPL-3.0-or-later
//! Small byte-budgeted LRU used by the shell's image caches.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Instant;

pub(crate) struct ByteCache<K, V> {
    entries: HashMap<K, (V, usize, Instant)>,
    bytes: usize,
    limit: usize,
    max_entries: usize,
    evicted: Vec<V>,
}

impl<K: Eq + Hash + Clone, V> ByteCache<K, V> {
    pub(crate) fn new(limit: usize, max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            limit,
            max_entries,
            evicted: Vec::new(),
        }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<V>
    where
        V: Clone,
    {
        let (value, _, at) = self.entries.get_mut(key)?;
        *at = Instant::now();
        Some(value.clone())
    }

    pub(crate) fn insert(&mut self, key: K, value: V, bytes: usize) {
        if let Some((old, old_bytes, _)) = self.entries.remove(&key) {
            self.bytes = self.bytes.saturating_sub(old_bytes);
            self.evicted.push(old);
        }
        self.entries.insert(key, (value, bytes, Instant::now()));
        self.bytes = self.bytes.saturating_add(bytes);
        self.evict();
    }

    pub(crate) fn remove_where(&mut self, mut keep: impl FnMut(&K) -> bool) -> Vec<V> {
        let keys: Vec<K> = self
            .entries
            .keys()
            .filter(|key| !keep(key))
            .cloned()
            .collect();
        let mut removed = Vec::with_capacity(keys.len());
        for key in keys {
            if let Some((value, bytes, _)) = self.entries.remove(&key) {
                self.bytes = self.bytes.saturating_sub(bytes);
                removed.push(value);
            }
        }
        removed
    }

    pub(crate) fn take_evicted(&mut self) -> Vec<V> {
        std::mem::take(&mut self.evicted)
    }

    fn evict(&mut self) {
        while self.bytes > self.limit || self.entries.len() > self.max_entries {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, _, at))| *at)
                .map(|(key, _)| key.clone())
            else {
                return;
            };
            if let Some((value, bytes, _)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(bytes);
                self.evicted.push(value);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_when_the_entry_count_is_over_the_cap_even_with_zero_bytes() {
        let mut cache = ByteCache::new(usize::MAX, 2);
        cache.insert("a", 1, 0);
        cache.insert("b", 2, 0);
        cache.insert("c", 3, 0);
        assert_eq!(cache.get(&"a"), None);
        assert_eq!(cache.get(&"b"), Some(2));
        assert_eq!(cache.get(&"c"), Some(3));
        assert_eq!(cache.take_evicted(), vec![1]);
    }

    #[test]
    fn evicts_least_recently_used_entries_until_under_budget() {
        let mut cache = ByteCache::new(10, 8);
        cache.insert("a", 1, 4);
        cache.insert("b", 2, 4);
        assert_eq!(cache.get(&"a"), Some(1));
        cache.insert("c", 3, 4);
        assert_eq!(cache.get(&"b"), None);
        assert_eq!(cache.get(&"a"), Some(1));
        assert_eq!(cache.get(&"c"), Some(3));
        assert_eq!(cache.take_evicted(), vec![2]);
    }

    #[test]
    fn removes_matching_entries_and_returns_them_for_cleanup() {
        let mut cache = ByteCache::new(100, 8);
        cache.insert("surface:a", 1, 1);
        cache.insert("surface:b", 2, 1);
        cache.insert("hot:c", 3, 1);
        let removed = cache.remove_where(|key| !key.starts_with("surface:"));
        assert_eq!(removed.len(), 2);
        assert_eq!(cache.get(&"surface:a"), None);
        assert_eq!(cache.get(&"hot:c"), Some(3));
    }
}
