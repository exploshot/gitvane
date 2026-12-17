use gitvane_gpui::lru::Lru;

const BUDGET: usize = 100;
const ENTRY_BYTES: usize = 40;

#[test]
fn exceeding_the_byte_budget_evicts_the_oldest_unprotected_entries() {
    let mut cache: Lru<u32, (usize, bool)> = Lru::new();
    let mut evicted = Vec::new();
    for key in 0..4u32 {
        cache.insert(key, (ENTRY_BYTES, false));
        evicted.extend(cache.trim_bytes(BUDGET, |entry| entry.0, |entry| entry.1));
    }
    assert_eq!(evicted, vec![0, 1]);
    assert!(!cache.contains(&0) && cache.contains(&3));
}

#[test]
fn protected_entries_are_kept_even_above_the_budget() {
    let mut cache: Lru<u32, (usize, bool)> = Lru::new();
    cache.insert(1, (BUDGET + 1, true));
    cache.insert(2, (ENTRY_BYTES, true));
    assert!(cache.trim_bytes(BUDGET, |entry| entry.0, |entry| entry.1).is_empty());
    assert!(cache.contains(&1) && cache.contains(&2));
}
