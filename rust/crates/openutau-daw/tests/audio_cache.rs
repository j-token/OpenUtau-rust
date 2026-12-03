//! The bounded hash → PCM store behind `getAudio`.

use std::collections::HashSet;
use std::sync::Arc;

use openutau_daw::manager::DawAudioCache;

fn bytes(length: usize) -> Arc<Vec<u8>> {
    Arc::new(vec![0u8; length])
}

#[test]
fn put_then_get_returns_the_same_bytes_and_counts_them() {
    let cache = DawAudioCache::new(100);

    cache.put("1", Arc::new(vec![1, 2, 3]));

    assert_eq!(*cache.try_get("1").unwrap(), [1, 2, 3]);
    assert_eq!(cache.try_get("2"), None);
    assert_eq!((cache.count(), cache.size_bytes()), (1, 3));
}

#[test]
fn over_capacity_evicts_the_least_recently_used_entry() {
    let cache = DawAudioCache::new(100);
    cache.put("old", bytes(40));
    cache.put("used", bytes(40));
    cache.try_get("old");

    cache.put("new", bytes(40));

    assert!(cache.try_get("old").is_some());
    assert!(cache.try_get("used").is_none());
    assert_eq!(cache.size_bytes(), 80);
}

#[test]
fn an_entry_larger_than_the_capacity_is_still_kept_alone() {
    let cache = DawAudioCache::new(100);
    cache.put("small", bytes(10));

    cache.put("huge", bytes(500));

    assert_eq!(cache.count(), 1);
    assert!(cache.try_get("huge").is_some());
}

#[test]
fn replacing_a_hash_does_not_double_count_its_size() {
    let cache = DawAudioCache::new(100);
    cache.put("1", bytes(30));

    cache.put("1", bytes(50));

    assert_eq!((cache.count(), cache.size_bytes()), (1, 50));
}

#[test]
fn retain_drops_hashes_the_layout_no_longer_advertises() {
    let cache = DawAudioCache::new(100);
    cache.put("1", bytes(10));
    cache.put("2", bytes(20));

    cache.retain(&HashSet::from(["2".to_string()]));

    assert!(cache.try_get("1").is_none());
    assert_eq!((cache.count(), cache.size_bytes()), (1, 20));
}

#[test]
fn clear_empties_the_cache() {
    let cache = DawAudioCache::new(100);
    cache.put("1", bytes(10));

    cache.clear();

    assert_eq!((cache.count(), cache.size_bytes()), (0, 0));
}

#[test]
fn default_capacity_is_256_mib() {
    assert_eq!(DawAudioCache::DEFAULT_CAPACITY_BYTES, 268_435_456);
}
