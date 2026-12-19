use std::cell::Cell;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use workspace_runtime::repository_watch::RepositoryWatchService;
use workspace_runtime::status_cache::{StatusLookup, read_status, status_cache_misses_for_test};

const INVALIDATION_DEADLINE: Duration = Duration::from_secs(20);
const POLL_INTERVAL: Duration = Duration::from_millis(50);
const UNTRACKED_FILE: &str = "untracked.txt";

fn read(path: &Path, lookup: StatusLookup, reads: &Cell<usize>) -> shared_types::RepositoryStatus {
    let path = path.to_str().expect("utf8 path");
    read_status(path, lookup, || {
        reads.set(reads.get() + 1);
        git_engine::get_repository_status(path)
    })
    .expect("status")
}

fn watched(path: &Path) -> RepositoryWatchService {
    let (sender, _receiver) = mpsc::channel();
    let service = RepositoryWatchService::new(move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("main", "main").expect("owner");
    let request = service.begin_subscription("main", "main").expect("begin").expect("request");
    service.subscribe("main", request, path.to_str().expect("utf8 path"), 1).expect("subscribe");
    service
}

#[test]
fn quiet_reads_are_served_from_cache_and_untracked_files_invalidate() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = directory.path().join("repository");
    git2::Repository::init(&repository).expect("init");
    let reads = Cell::new(0);
    let misses_before = status_cache_misses_for_test();

    read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    assert_eq!(reads.get(), 2);

    let service = watched(&repository);
    let baseline = reads.get();
    let clean = read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    read(&repository, StatusLookup::Use, &reads);
    assert_eq!(reads.get(), baseline + 1);
    assert!(clean.entries.is_empty());
    assert!(status_cache_misses_for_test() > misses_before);

    read(&repository, StatusLookup::Bypass, &reads);
    assert_eq!(reads.get(), baseline + 2);

    std::fs::write(repository.join(UNTRACKED_FILE), "new").expect("write");
    let deadline = Instant::now() + INVALIDATION_DEADLINE;
    let mut dirty = clean;
    while dirty.entries.is_empty() && Instant::now() < deadline {
        std::thread::sleep(POLL_INTERVAL);
        dirty = read(&repository, StatusLookup::Use, &reads);
    }
    assert_eq!(dirty.entries.len(), 1);
    assert!(reads.get() >= baseline + 3);
    service.shutdown().expect("shutdown");
}
