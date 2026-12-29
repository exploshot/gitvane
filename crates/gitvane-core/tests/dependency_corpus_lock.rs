use std::fs::OpenOptions;
use std::time::{SystemTime, UNIX_EPOCH};

use gitvane_core::dependency_corpus::{AdvisoryCorpusSync, run_corpus_refresh};
use providers::advisory::{AdvisoryResponse, AdvisoryTransport, BundleFuture};
use reqwest::{Url, header::HeaderMap};
use shared_errors::Error;
use shared_types::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, AdvisoryFinding, AdvisoryIdentifier, AdvisorySeverity,
    DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES, DependencyInsightSettings, Ecosystem,
    SyncAdvisoryCorpusRequest,
};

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

struct RefusingTransport;

impl AdvisoryTransport for RefusingTransport {
    fn get(&self, _url: Url, _headers: HeaderMap) -> BundleFuture<'_, AdvisoryResponse> {
        Box::pin(async { Err(Error::Validation { reason: "bundle host refused".to_owned() }) })
    }
}

#[tokio::test]
async fn a_failing_npm_bundle_leaves_the_crates_io_corpus_checked() {
    let directory = tempfile::tempdir().expect("directory");
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock");
    let now = i64::try_from(elapsed.as_millis()).expect("timestamp");
    let mut corpus = store::advisory::AdvisoryStore::open(directory.path()).expect("corpus");
    let package = store::advisory::AdvisoryPackage {
        name: "fixture".to_owned(),
        finding: AdvisoryFinding {
            identifier: AdvisoryIdentifier::canonical("GHSA-fixture", []),
            affected_versions: vec!["1.0.0".to_owned()],
            affected_ranges: Vec::new(),
            fixed_versions: Vec::new(),
            severity: AdvisorySeverity::Unavailable,
            summary: "fixture".to_owned(),
            links: Vec::new(),
            source_licence: "CC0-1.0".to_owned(),
            withdrawn: false,
        },
    };
    let revision = "a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH);
    corpus
        .replace_ecosystem(Ecosystem::CratesIo, &revision, now, [Ok(package)], &[])
        .expect("crates.io corpus");
    corpus.update_pointer(now).expect("published corpus");
    drop(corpus);
    let sync = AdvisoryCorpusSync::new().expect("sync");
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let mut settled = Vec::new();
    run_corpus_refresh(
        stopped,
        &sync,
        directory.path().to_owned(),
        || async {
            Ok(DependencyInsightSettings {
                network_mode: shared_types::DependencyNetworkMode::Offline,
                ..DependencyInsightSettings::default()
            })
        },
        || Ok(RefusingTransport),
        |ecosystem, result| {
            settled.push((ecosystem, result));
            if ecosystem == Some(Ecosystem::Npm) {
                stop.send(true).expect("refresh listens");
            }
        },
    )
    .await;
    assert_eq!(settled.len(), 6);
    assert!(matches!(settled[0], (Some(Ecosystem::CratesIo), Ok(None))));
    assert!(matches!(settled[1], (Some(Ecosystem::NuGet), Err(Error::DependencyInsights { .. }))));
    assert!(matches!(settled[2], (Some(Ecosystem::Go), Err(Error::DependencyInsights { .. }))));
    assert!(matches!(settled[3], (Some(Ecosystem::Maven), Err(Error::DependencyInsights { .. }))));
    assert!(matches!(settled[4], (Some(Ecosystem::PyPi), Err(Error::DependencyInsights { .. }))));
    assert!(matches!(settled[5], (Some(Ecosystem::Npm), Err(Error::DependencyInsights { .. }))));
}
