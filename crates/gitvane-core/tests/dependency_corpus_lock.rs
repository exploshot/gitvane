use std::fs::OpenOptions;

use gitvane_core::dependency_corpus::AdvisoryCorpusSync;
use providers::advisory::{AdvisoryResponse, AdvisoryTransport, BundleFuture};
use reqwest::{Url, header::HeaderMap};
use shared_errors::Error;
use shared_types::{DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES, Ecosystem, SyncAdvisoryCorpusRequest};

const SYNC_LOCK_FILE: &str = "advisory-corpus-sync.lock";

struct UnexpectedTransport;

impl AdvisoryTransport for UnexpectedTransport {
    fn get(&self, _url: Url, _headers: HeaderMap) -> BundleFuture<'_, AdvisoryResponse> {
        Box::pin(async { panic!("sync reached the network while the process lock was held") })
    }
}

#[tokio::test]
async fn sync_refuses_an_advisory_lock_held_by_an_independent_file_handle() {
    let directory = tempfile::tempdir().expect("directory");
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(directory.path().join(SYNC_LOCK_FILE))
        .expect("lock file");
    lock.try_lock().expect("external owner holds lock");
    let sync = AdvisoryCorpusSync::new().expect("sync");
    let request = SyncAdvisoryCorpusRequest {
        ecosystems: vec![Ecosystem::Npm],
        budget_bytes: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
        force: false,
    };
    let result = sync.sync(directory.path().to_owned(), request, &UnexpectedTransport).await;
    assert!(matches!(result, Err(Error::AdvisoryCorpusSyncBusy)));
}
