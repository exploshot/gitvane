use std::time::Duration;

use gitvane_gpui::byte_lru::ByteLru;

const BUDGET: usize = 100;
const ENTRY_BYTES: usize = 40;
const TTL: Duration = Duration::from_secs(300);

#[test]
fn exceeding_the_byte_budget_evicts_the_oldest_entries() {
    let mut cache = ByteLru::new(16, BUDGET, TTL);
    let mut evicted = Vec::new();
    for key in 0..4u32 {
        evicted.extend(cache.touch(&key));
        evicted.extend(cache.record(&key, ENTRY_BYTES));
        assert!(cache.total_bytes() <= BUDGET);
    }
    assert_eq!(evicted, vec![0, 1]);
    assert_eq!(cache.total_bytes(), 2 * ENTRY_BYTES);
}

#[test]
fn an_image_larger_than_the_budget_is_dropped_not_cached() {
    let mut cache = ByteLru::new(16, BUDGET, TTL);
    cache.touch(&7u32);
    assert_eq!(cache.record(&7, BUDGET + 1), vec![7]);
    assert!(cache.is_oversized(&7));
    assert_eq!(cache.total_bytes(), 0);
}
