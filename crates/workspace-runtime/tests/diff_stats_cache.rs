use shared_types::{DiffFileStats, DiffTarget};
use std::cell::Cell;
use workspace_runtime::diff_stats_cache::{DIFF_STATS_CACHE_CAPACITY, DiffStatsCache};

const REPOSITORY: &str = "/repository";
const OLD_SHA: &str = "1111111111111111111111111111111111111111";
const NEW_SHA: &str = "2222222222222222222222222222222222222222";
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

fn tree_to_tree(new_sha: &str) -> DiffTarget {
    DiffTarget::TreeToTree { old_sha: OLD_SHA.to_owned(), new_sha: new_sha.to_owned() }
}

#[test]
fn two_reads_of_the_same_commit_run_one_computation() {
    let cache = DiffStatsCache::default();
    let computations = Cell::new(0_usize);
    let target = tree_to_tree(NEW_SHA);
    let read = || {
        cache.get_or_compute(REPOSITORY, &target, &[], || {
            computations.set(computations.get() + 1);
            Ok(stats())
        })
    };

    let first = read().expect("first read");
    let second = read().expect("second read");

    assert_eq!(computations.get(), 1);
    assert_eq!(first.len(), second.len());
    assert!(!first.is_empty());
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

#[test]
fn results_with_unavailable_rows_are_never_cached() {
    let cache = DiffStatsCache::default();
    let computations = Cell::new(0_usize);
    let target = tree_to_tree(NEW_SHA);
    for _ in 0..2 {
        cache
            .get_or_compute(REPOSITORY, &target, &[], || {
                computations.set(computations.get() + 1);
                Ok(vec![DiffFileStats::Unavailable {
                    path: STATS_PATH.to_owned(),
                    reason: "commit missing".to_owned(),
                }])
            })
            .expect("read");
    }

    assert_eq!(computations.get(), 2);
}

#[test]
fn least_recently_used_entry_is_evicted_at_capacity() {
    let cache = DiffStatsCache::default();
    let computations = Cell::new(0_usize);
    let read = |sha: &str| {
        cache
            .get_or_compute(REPOSITORY, &tree_to_tree(sha), &[], || {
                computations.set(computations.get() + 1);
                Ok(stats())
            })
            .expect("read")
    };
    for index in 0..=DIFF_STATS_CACHE_CAPACITY {
        read(&format!("{index:040}"));
    }
    let before = computations.get();

    read(&format!("{:040}", 0));

    assert_eq!(computations.get(), before + 1);
}
