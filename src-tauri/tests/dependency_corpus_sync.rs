use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use ngg::dependency_insights_commands::implementation::{
    AdvisoryCorpusSync, get_advisory_corpus_status_impl, initialize, sync_advisory_corpus_impl,
};
use providers::advisory::{
    AdvisoryDownload, AdvisoryResponse, AdvisoryTransport, BundleBody, BundleFuture, BundleRequest,
    OSV_BULK_ORIGIN_ALLOWLIST, download_bundle,
};
use providers::transport::conditional::ValidatorCache;
use reqwest::header::{ETAG, HeaderMap, HeaderValue, IF_NONE_MATCH};
use reqwest::{StatusCode, Url};
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::{
    AdvisoryFreshness, DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES, Ecosystem, MAX_ADVISORY_SUMMARY_BYTES,
    SyncAdvisoryCorpusRequest,
};
use store::advisory::AdvisoryStore;
use tempfile::TempDir;

const NPM_ARCHIVE: &[u8] = include_bytes!("fixtures/advisory-corpus/npm.zip");
const CARGO_ARCHIVE: &[u8] = include_bytes!("fixtures/advisory-corpus/cargo.zip");
const CHUNK_BYTES: usize = 31;
const MIN_RECORDS: u64 = 2;
const TEST_WAIT_SECONDS: u64 = 10;
const PUBLIC_PACKAGE: &str = "public-package";

struct Body {
    chunks: VecDeque<Vec<u8>>,
    interruption_detail: Option<String>,
}

impl BundleBody for Body {
    fn next_chunk(&mut self) -> BundleFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move {
            if let Some(chunk) = self.chunks.pop_front() {
                return Ok(Some(chunk));
            }
            if let Some(detail) = self.interruption_detail.take() {
                return Err(Error::DependencyInsights {
                    reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
                        identifier: "fixture".into(),
                        detail,
                    },
                });
            }
            Ok(None)
        })
    }
}

struct Transport {
    responses: Mutex<VecDeque<AdvisoryResponse>>,
    requests: Mutex<Vec<(Url, HeaderMap)>>,
}

struct BlockingTransport {
    inner: Transport,
    started: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
    release: Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

impl AdvisoryTransport for BlockingTransport {
    fn get(&self, url: Url, headers: HeaderMap) -> BundleFuture<'_, AdvisoryResponse> {
        Box::pin(async move {
            let started = self.started.lock().expect("started").take();
            let release = self.release.lock().expect("release").take();
            if let Some(started) = started {
                started.send(()).expect("start observed");
            }
            if let Some(release) = release {
                release.await.expect("manual sync released");
            }
            self.inner.get(url, headers).await
        })
    }
}

impl Transport {
    fn new(responses: Vec<AdvisoryResponse>) -> Self {
        Self { responses: Mutex::new(responses.into()), requests: Mutex::new(Vec::new()) }
    }
}

impl AdvisoryTransport for Transport {
    fn get(&self, url: Url, headers: HeaderMap) -> BundleFuture<'_, AdvisoryResponse> {
        Box::pin(async move {
            self.requests.lock().expect("requests").push((url, headers));
            Ok(self.responses.lock().expect("responses").pop_front().expect("expected request"))
        })
    }
}

fn response(bytes: &[u8], status: StatusCode, interrupted: bool) -> AdvisoryResponse {
    response_with_failure(bytes, status, interrupted.then(|| "interrupted".to_owned()))
}

fn response_with_failure(
    bytes: &[u8],
    status: StatusCode,
    interruption_detail: Option<String>,
) -> AdvisoryResponse {
    let mut headers = HeaderMap::new();
    headers.insert(ETAG, HeaderValue::from_static("\"fixture-revision\""));
    AdvisoryResponse {
        status,
        headers,
        content_length: Some(bytes.len() as u64),
        body: Box::new(Body {
            chunks: bytes.chunks(CHUNK_BYTES).map(<[u8]>::to_vec).collect(),
            interruption_detail,
        }),
    }
}

fn request(force: bool) -> SyncAdvisoryCorpusRequest {
    SyncAdvisoryCorpusRequest {
        ecosystems: vec![Ecosystem::Npm, Ecosystem::CratesIo],
        budget_bytes: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
        force,
    }
}

fn now() -> i64 {
    i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).expect("clock").as_millis())
        .expect("timestamp")
}

#[tokio::test]
async fn due_sync_from_another_instance_rechecks_after_manual_sync_releases_the_lock() {
    let directory = TempDir::new().expect("directory");
    let sync = Arc::new(AdvisoryCorpusSync::new().expect("sync"));
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = tokio::sync::oneshot::channel();
    let transport = Arc::new(BlockingTransport {
        inner: Transport::new(vec![response(NPM_ARCHIVE, StatusCode::OK, false)]),
        started: Mutex::new(Some(started_tx)),
        release: Mutex::new(Some(release_rx)),
    });
    let request = SyncAdvisoryCorpusRequest {
        ecosystems: vec![Ecosystem::Npm],
        budget_bytes: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
        force: false,
    };
    let manual_sync = Arc::clone(&sync);
    let manual_transport = Arc::clone(&transport);
    let path = directory.path().to_owned();
    let manual_request = request.clone();
    let manual = tokio::spawn(async move {
        manual_sync.sync(path, manual_request, manual_transport.as_ref()).await
    });
    started_rx.await.expect("manual request started");
    let due_sync = Arc::new(AdvisoryCorpusSync::new().expect("separate sync"));
    let due_transport = Arc::clone(&transport);
    let path = directory.path().to_owned();
    let due = tokio::spawn(async move {
        due_sync
            .sync_if_due(
                path,
                request,
                shared_types::DEFAULT_ADVISORY_SYNC_CADENCE_HOURS,
                due_transport.as_ref(),
            )
            .await
    });
    tokio::task::yield_now().await;
    release_tx.send(()).expect("release manual sync");
    manual.await.expect("manual worker").expect("manual sync");
    assert!(due.await.expect("due worker").expect("due decision").is_none());
    assert_eq!(transport.inner.requests.lock().expect("requests").len(), 1);
}

#[tokio::test]
async fn sync_installs_both_corpora_and_explicit_failure_emits_no_background_event() {
    let directory = TempDir::new().expect("directory");
    let sync = AdvisoryCorpusSync::new().expect("sync");
    let transport = Transport::new(vec![
        response(NPM_ARCHIVE, StatusCode::OK, false),
        response(CARGO_ARCHIVE, StatusCode::OK, false),
    ]);
    let installed =
        sync.sync(directory.path().to_owned(), request(false), &transport).await.expect("install");
    assert!(installed.status.record_count >= MIN_RECORDS);
    assert!(installed.status.counts_by_ecosystem.len() >= 2);
    assert_eq!(installed.status.provenance.freshness, AdvisoryFreshness::Fresh);
    assert_eq!(installed.imported.len(), shared_types::DEPENDENCY_ECOSYSTEMS.len());
    assert!(installed.failures.is_empty());
    assert_eq!(
        installed.status.record_count,
        installed.status.counts_by_ecosystem.iter().map(|row| row.count).sum::<u64>()
    );
    let mut corpus = AdvisoryStore::open(directory.path()).expect("open");
    let mut state = store::advisory::StateConnection::open(
        &directory.path().join(store::SQL_DATABASE_FILE_NAME),
    )
    .expect("state");
    for ecosystem in shared_types::DEPENDENCY_ECOSYSTEMS {
        let findings =
            corpus.lookup(&mut state, ecosystem, PUBLIC_PACKAGE, now()).expect("published lookup");
        assert!(!findings.is_empty());
        assert_eq!(findings[0].identifier.primary, "GHSA-1234-abcd-5678");
    }
    let emissions = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&emissions);
    initialize(
        directory.path().to_owned(),
        Arc::new(store::open_app_sql_store(directory.path()).expect("settings")),
        Arc::new(move |_| {
            observed.fetch_add(1, Ordering::SeqCst);
        }),
    )
    .expect("initialize");
    assert_eq!(get_advisory_corpus_status_impl().await.expect("status command"), installed.status);
    sync_advisory_corpus_impl(SyncAdvisoryCorpusRequest {
        ecosystems: Vec::new(),
        budget_bytes: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
        force: false,
    })
    .await
    .expect_err("empty explicit sync rejected");
    assert_eq!(emissions.load(Ordering::SeqCst), 0);
    let requests = transport.requests.lock().expect("requests");
    assert!(requests.len() >= 2);
    assert_eq!(
        requests[0].0.as_str(),
        "https://storage.googleapis.com/osv-vulnerabilities/npm/all.zip"
    );
    assert_eq!(
        requests[1].0.as_str(),
        "https://storage.googleapis.com/osv-vulnerabilities/crates.io/all.zip"
    );
    assert!(requests.iter().all(|(url, _)| !url.as_str().contains(PUBLIC_PACKAGE)));
    let files: Vec<_> = std::fs::read_dir(directory.path())
        .expect("files")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    assert!(files.len() >= 2);
    assert!(files.iter().all(|name| !name.to_string_lossy().ends_with(".zip")));
}

#[tokio::test]
async fn failed_npm_sync_still_publishes_crates_io_and_returns_typed_failure() {
    let directory = TempDir::new().expect("directory");
    let sync = AdvisoryCorpusSync::new().expect("sync");
    let transport = Transport::new(vec![
        response(&[], StatusCode::INTERNAL_SERVER_ERROR, false),
        response(CARGO_ARCHIVE, StatusCode::OK, false),
    ]);
    let outcome = sync
        .sync(directory.path().to_owned(), request(false), &transport)
        .await
        .expect("partial sync reported");
    assert_eq!(outcome.imported, vec![Ecosystem::CratesIo]);
    assert_eq!(outcome.failures.len(), 1);
    assert_eq!(outcome.failures[0].ecosystem, Ecosystem::Npm);
    assert_eq!(outcome.failures[0].reason, shared_types::CorpusSyncFailureReason::Download);
    assert!(outcome.failures[0].message.contains("unexpected HTTP status"));
    assert_eq!(outcome.ecosystems.len(), shared_types::DEPENDENCY_ECOSYSTEMS.len());
    assert_eq!(outcome.ecosystems[0].ecosystem, Ecosystem::Npm);
    assert_eq!(outcome.ecosystems[0].status.provenance.freshness, AdvisoryFreshness::Absent);
    assert_eq!(outcome.ecosystems[1].ecosystem, Ecosystem::CratesIo);
    assert_eq!(outcome.ecosystems[1].status.provenance.freshness, AdvisoryFreshness::Fresh);
    let lines =
        ngg::dependency_insights_commands::implementation::advisory_corpus_sync_log_lines(&outcome);
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "advisory corpus synced: cratesIo=fresh");
    assert!(lines[1].starts_with("advisory corpus sync failed: npm: "));
    assert!(lines[1].contains("unexpected HTTP status"));
    let scheduler =
        ngg::dependency_insights_commands::implementation::AdvisorySchedulerStatus::default();
    let snapshot = scheduler.record(&Ok(outcome.clone())).expect("record partial sync");
    assert_eq!(snapshot.outcome, Some(outcome));
    assert!(snapshot.error.is_none());
    let requests = transport.requests.lock().expect("requests");
    assert_eq!(requests.len(), shared_types::DEPENDENCY_ECOSYSTEMS.len());
    assert!(requests[1].0.as_str().contains("crates.io"));
    let mut corpus = AdvisoryStore::open(directory.path()).expect("open");
    let cargo_status = corpus
        .status_for_ecosystems(now(), &[Ecosystem::CratesIo])
        .expect("published cargo status");
    assert_eq!(cargo_status.provenance.freshness, AdvisoryFreshness::Fresh);
    assert!(cargo_status.record_count > 0);
    let npm_status = corpus.status_for_ecosystems(now(), &[Ecosystem::Npm]).expect("npm status");
    assert_eq!(npm_status.provenance.freshness, AdvisoryFreshness::Absent);
    let mut state = store::advisory::StateConnection::open(
        &directory.path().join(store::SQL_DATABASE_FILE_NAME),
    )
    .expect("state");
    let findings = corpus
        .lookup(&mut state, Ecosystem::CratesIo, PUBLIC_PACKAGE, now())
        .expect("published cargo lookup");
    assert!(!findings.is_empty());
}

#[tokio::test]
async fn oversized_download_failure_is_bounded_while_other_ecosystem_imports() {
    let directory = TempDir::new().expect("directory");
    let sync = AdvisoryCorpusSync::new().expect("sync");
    let detail = format!("first\nsecond\r{}", "é".repeat(MAX_ADVISORY_SUMMARY_BYTES));
    let transport = Transport::new(vec![
        response_with_failure(&[], StatusCode::OK, Some(detail)),
        response(CARGO_ARCHIVE, StatusCode::OK, false),
    ]);
    let outcome = sync
        .sync(directory.path().to_owned(), request(false), &transport)
        .await
        .expect("partial sync");
    assert_eq!(outcome.imported, vec![Ecosystem::CratesIo]);
    assert_eq!(outcome.failures.len(), 1);
    assert_eq!(outcome.failures[0].ecosystem, Ecosystem::Npm);
    assert_eq!(outcome.failures[0].reason, shared_types::CorpusSyncFailureReason::Download);
    assert!(outcome.failures[0].message.contains("first second "));
    assert!(outcome.failures[0].message.len() <= MAX_ADVISORY_SUMMARY_BYTES);
    assert!(!outcome.failures[0].message.chars().any(char::is_control));
    assert_eq!(outcome.ecosystems.len(), shared_types::DEPENDENCY_ECOSYSTEMS.len());
    assert_eq!(outcome.ecosystems[1].status.provenance.freshness, AdvisoryFreshness::Fresh);
    let lines =
        ngg::dependency_insights_commands::implementation::advisory_corpus_sync_log_lines(&outcome);
    assert_eq!(lines.len(), 2);
    assert!(lines[1].contains(&outcome.failures[0].message));
    assert!(!lines[1].chars().any(char::is_control));
}

#[tokio::test]
async fn interrupted_or_invalid_sync_preserves_installed_status_and_lookup() {
    let directory = TempDir::new().expect("directory");
    let sync = AdvisoryCorpusSync::new().expect("sync");
    let initial = Transport::new(vec![
        response(NPM_ARCHIVE, StatusCode::OK, false),
        response(CARGO_ARCHIVE, StatusCode::OK, false),
    ]);
    let before =
        sync.sync(directory.path().to_owned(), request(false), &initial).await.expect("initial");
    assert!(before.status.record_count >= MIN_RECORDS);
    let mut npm_only = request(true);
    npm_only.ecosystems = vec![Ecosystem::Npm];
    for failed in [
        response(NPM_ARCHIVE, StatusCode::OK, true),
        response(b"invalid zip", StatusCode::OK, false),
    ] {
        let transport = Transport::new(vec![failed]);
        sync.sync(directory.path().to_owned(), npm_only.clone(), &transport)
            .await
            .expect_err("refuse");
        let mut corpus = AdvisoryStore::open(directory.path()).expect("open");
        assert_eq!(corpus.status(now()).expect("snapshot"), before.status);
        let mut state = store::advisory::StateConnection::open(
            &directory.path().join(store::SQL_DATABASE_FILE_NAME),
        )
        .expect("state");
        let findings =
            corpus.lookup(&mut state, Ecosystem::Npm, PUBLIC_PACKAGE, now()).expect("old pointer");
        assert!(!findings.is_empty());
    }
}

#[tokio::test]
async fn conditional_sync_revalidates_installed_revision_and_force_bypasses_validators() {
    let directory = TempDir::new().expect("directory");
    let sync = AdvisoryCorpusSync::new().expect("sync");
    let initial = Transport::new(vec![
        response(NPM_ARCHIVE, StatusCode::OK, false),
        response(CARGO_ARCHIVE, StatusCode::OK, false),
    ]);
    let before =
        sync.sync(directory.path().to_owned(), request(false), &initial).await.expect("initial");
    assert!(before.status.record_count >= MIN_RECORDS);
    let mut corpus = AdvisoryStore::open(directory.path()).expect("corpus");
    for (ecosystem, archive) in
        [(Ecosystem::Npm, NPM_ARCHIVE), (Ecosystem::CratesIo, CARGO_ARCHIVE)]
    {
        let fixture = Transport::new(vec![response(archive, StatusCode::OK, false)]);
        let expected = download_bundle(
            &fixture,
            &ValidatorCache::new().expect("validators"),
            BundleRequest {
                origin: OSV_BULK_ORIGIN_ALLOWLIST[0],
                ecosystem,
                byte_budget: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
                fetched_at_millis: now(),
                previous: None,
                expected_sha256: None,
            },
        )
        .await
        .expect("fixture digest");
        let AdvisoryDownload::Staged(expected) = expected else {
            panic!("fixture must produce a staged bundle");
        };
        assert_eq!(
            corpus
                .provenance(ecosystem, now())
                .expect("installed provenance")
                .bundle_revision_sha256,
            expected.provenance.bundle_revision_sha256
        );
    }
    let transport = Transport::new(vec![
        response(&[], StatusCode::NOT_MODIFIED, true),
        response(&[], StatusCode::NOT_MODIFIED, true),
    ]);
    let after = sync
        .sync(directory.path().to_owned(), request(false), &transport)
        .await
        .expect("conditional");
    assert_eq!(after.status.record_count, before.status.record_count);
    assert_eq!(
        after.status.provenance.bundle_revision_sha256,
        before.status.provenance.bundle_revision_sha256
    );
    assert_eq!(after.status.counts_by_ecosystem, before.status.counts_by_ecosystem);
    assert_eq!(after.status.provenance.freshness, AdvisoryFreshness::Fresh);
    assert!(
        after.status.provenance.fetched_at_millis >= before.status.provenance.fetched_at_millis
    );
    {
        let requests = transport.requests.lock().expect("requests");
        assert!(requests.len() >= 2);
        assert!(requests.iter().all(|(_, headers)| headers.contains_key(IF_NONE_MATCH)));
    }
    let forced = Transport::new(vec![
        response(NPM_ARCHIVE, StatusCode::OK, false),
        response(CARGO_ARCHIVE, StatusCode::OK, false),
    ]);
    sync.sync(directory.path().to_owned(), request(true), &forced).await.expect("forced");
    let requests = forced.requests.lock().expect("requests");
    assert!(requests.len() >= 2);
    assert!(requests.iter().all(|(_, headers)| !headers.contains_key(IF_NONE_MATCH)));
}

#[tokio::test]
async fn invalid_sync_requests_never_contact_the_transport() {
    let directory = TempDir::new().expect("directory");
    let sync = AdvisoryCorpusSync::new().expect("sync");
    let transport = Transport::new(Vec::new());
    let mut invalid = request(false);
    invalid.ecosystems.clear();
    sync.sync(directory.path().to_owned(), invalid, &transport).await.expect_err("empty");
    let mut invalid = request(false);
    invalid.ecosystems.reverse();
    sync.sync(directory.path().to_owned(), invalid, &transport).await.expect_err("noncanonical");
    let mut invalid = request(false);
    invalid.budget_bytes = 0;
    sync.sync(directory.path().to_owned(), invalid, &transport).await.expect_err("budget");
    assert!(transport.requests.lock().expect("requests").is_empty());
    let populated = Transport::new(vec![
        response(NPM_ARCHIVE, StatusCode::OK, false),
        response(CARGO_ARCHIVE, StatusCode::OK, false),
    ]);
    let result = sync
        .sync(directory.path().to_owned(), request(false), &populated)
        .await
        .expect("valid control");
    assert!(result.status.record_count >= MIN_RECORDS);
    assert!(populated.requests.lock().expect("control requests").len() >= 2);
}

#[tokio::test]
async fn changed_installed_revision_cannot_reuse_an_older_http_validator() {
    let directory = TempDir::new().expect("directory");
    let sync = AdvisoryCorpusSync::new().expect("sync");
    let initial = Transport::new(vec![
        response(NPM_ARCHIVE, StatusCode::OK, false),
        response(CARGO_ARCHIVE, StatusCode::OK, false),
    ]);
    let before =
        sync.sync(directory.path().to_owned(), request(false), &initial).await.expect("initial");
    assert!(before.status.record_count >= MIN_RECORDS);
    let mut corpus = AdvisoryStore::open(directory.path()).expect("open");
    let mut state = store::advisory::StateConnection::open(
        &directory.path().join(store::SQL_DATABASE_FILE_NAME),
    )
    .expect("state");
    let findings =
        corpus.lookup(&mut state, Ecosystem::Npm, PUBLIC_PACKAGE, now()).expect("lookup");
    assert!(!findings.is_empty());
    let changed_revision = "a".repeat(shared_types::ADVISORY_BUNDLE_DIGEST_HEX_LENGTH);
    corpus
        .replace_ecosystem(
            Ecosystem::Npm,
            &changed_revision,
            now(),
            findings.into_iter().map(|finding| {
                Ok(store::advisory::AdvisoryPackage { name: PUBLIC_PACKAGE.to_owned(), finding })
            }),
            &[],
        )
        .expect("external replacement");
    corpus.update_pointer(&mut state, now()).expect("publish replacement");
    let transport = Transport::new(vec![
        response(NPM_ARCHIVE, StatusCode::OK, false),
        response(&[], StatusCode::NOT_MODIFIED, true),
    ]);
    sync.sync(directory.path().to_owned(), request(false), &transport).await.expect("resync");
    let requests = transport.requests.lock().expect("requests");
    assert!(requests.len() >= 2);
    assert!(!requests[0].1.contains_key(IF_NONE_MATCH));
    assert!(requests[1].1.contains_key(IF_NONE_MATCH));
}

struct WaitingTransport {
    started: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl AdvisoryTransport for WaitingTransport {
    fn get(&self, _url: Url, _headers: HeaderMap) -> BundleFuture<'_, AdvisoryResponse> {
        Box::pin(async move {
            self.started.notify_one();
            self.release.notified().await;
            Ok(response(NPM_ARCHIVE, StatusCode::OK, false))
        })
    }
}

#[tokio::test]
async fn concurrent_sync_is_refused_and_cancellation_releases_the_download_lease() {
    let directory = TempDir::new().expect("directory");
    let sync = Arc::new(AdvisoryCorpusSync::new().expect("sync"));
    let transport = Arc::new(WaitingTransport {
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let task = {
        let sync = Arc::clone(&sync);
        let transport = Arc::clone(&transport);
        let directory = directory.path().to_owned();
        tokio::spawn(async move { sync.sync(directory, request(false), transport.as_ref()).await })
    };
    tokio::time::timeout(
        std::time::Duration::from_secs(TEST_WAIT_SECONDS),
        transport.started.notified(),
    )
    .await
    .expect("download started");
    let unused = Transport::new(Vec::new());
    sync.sync(directory.path().to_owned(), request(false), &unused).await.expect_err("busy");
    task.abort();
    assert!(task.await.expect_err("cancelled").is_cancelled());
    let populated = Transport::new(vec![
        response(NPM_ARCHIVE, StatusCode::OK, false),
        response(CARGO_ARCHIVE, StatusCode::OK, false),
    ]);
    let installed = sync
        .sync(directory.path().to_owned(), request(false), &populated)
        .await
        .expect("lease released");
    assert!(installed.status.record_count >= MIN_RECORDS);
    assert!(populated.requests.lock().expect("control requests").len() >= 2);
    assert!(unused.requests.lock().expect("unused requests").is_empty());
}
