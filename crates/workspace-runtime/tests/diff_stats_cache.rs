use shared_types::{DiffFileStats, DiffTarget};
use std::cell::Cell;
use workspace_runtime::diff_stats_cache::DiffStatsCache;

const REPOSITORY: &str = "/repository";
const STATS_PATH: &str = "src/lib.rs";

fn stats() -> Vec<DiffFileStats> {
    vec![DiffFileStats::Ready {
        path: STATS_PATH.to_owned(),
        additions: 3,
        deletions: 1,
        binary: false,
        old_bytes: 10,
        new_bytes: 12,
    }]
}

#[test]
fn working_tree_targets_are_never_cached() {
    let cache = DiffStatsCache::default();
    let computations = Cell::new(0_usize);
    for _ in 0..2 {
        cache
            .get_or_compute(REPOSITORY, &DiffTarget::WorkdirToIndex, &[], || {
                computations.set(computations.get() + 1);
                Ok(stats())
            })
            .expect("read");
    }

    assert_eq!(computations.get(), 2);
}
