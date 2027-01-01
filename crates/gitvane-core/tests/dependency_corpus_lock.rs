use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use gitvane_core::dependency_corpus::{AdvisoryCorpusSync, run_corpus_refresh};
use providers::advisory::{AdvisoryResponse, AdvisoryTransport, BundleBody, BundleFuture};
use reqwest::{StatusCode, Url, header::HeaderMap};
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
    let sync = AdvisoryCorpusSync::default();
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
            notice: None,
        },
    };
    let revision = "a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH);
    corpus
        .replace_ecosystem(Ecosystem::CratesIo, &revision, now, [Ok(package)], &[])
        .expect("crates.io corpus");
    corpus.update_pointer(now).expect("published corpus");
    drop(corpus);
    let sync = AdvisoryCorpusSync::default();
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

struct ListedBody(Option<Vec<u8>>);

impl BundleBody for ListedBody {
    fn next_chunk(&mut self) -> BundleFuture<'_, Option<Vec<u8>>> {
        let chunk = self.0.take();
        Box::pin(async { Ok(chunk) })
    }
}

struct ChangeTransport {
    files: BTreeMap<String, Vec<u8>>,
    missing: StatusCode,
    requests: Mutex<Vec<String>>,
}

impl AdvisoryTransport for ChangeTransport {
    fn get(&self, url: Url, _headers: HeaderMap) -> BundleFuture<'_, AdvisoryResponse> {
        let segment = url.path_segments().and_then(|mut segments| segments.next_back());
        let file = segment.expect("file name").to_owned();
        let body = self.files.get(&file).cloned();
        self.requests.lock().expect("request log").push(file);
        let missing = self.missing;
        Box::pin(async move {
            Ok(AdvisoryResponse {
                status: if body.is_some() { StatusCode::OK } else { missing },
                headers: HeaderMap::new(),
                content_length: None,
                body: Box::new(ListedBody(body)),
            })
        })
    }
}

fn now_millis() -> i64 {
    let elapsed = SystemTime::now().duration_since(UNIX_EPOCH).expect("clock");
    i64::try_from(elapsed.as_millis()).expect("timestamp")
}

const FILLER_RECORDS: u64 = 60;
const STORED_RECORDS: u64 = FILLER_RECORDS + 3;

fn stored_corpus(directory: &Path, fetched_at: i64) {
    let mut corpus = store::advisory::AdvisoryStore::open(directory).expect("corpus");
    let fillers = (0..FILLER_RECORDS).map(|index| ("filler", format!("GHSA-filler-{index}")));
    let matched = ["GHSA-changed", "GHSA-withdrawn", "GHSA-broken"]
        .map(|identifier| ("fixture", identifier.to_owned()));
    let packages = matched.into_iter().chain(fillers).map(|(name, identifier)| {
        Ok(store::advisory::AdvisoryPackage {
            name: name.to_owned(),
            finding: AdvisoryFinding {
                identifier: AdvisoryIdentifier::canonical(&identifier, []),
                affected_versions: vec!["1.0.0".to_owned()],
                affected_ranges: Vec::new(),
                fixed_versions: Vec::new(),
                severity: AdvisorySeverity::Unavailable,
                summary: "before".to_owned(),
                links: Vec::new(),
                source_licence: "CC0-1.0".to_owned(),
                withdrawn: false,
                notice: None,
            },
        })
    });
    let revision = "a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH);
    corpus
        .replace_ecosystem(Ecosystem::Npm, &revision, fetched_at, packages, &[])
        .expect("stored corpus");
    corpus.update_pointer(fetched_at).expect("published corpus");
}

fn record(identifier: &str, extra: &str) -> Vec<u8> {
    format!(
        r#"{{"id":"{identifier}","modified":"2026-01-01T00:00:00Z","summary":"after"{extra},"affected":[{{"package":{{"ecosystem":"npm","name":"fixture"}},"versions":["1.0.0"]}}]}}"#
    )
    .into_bytes()
}

fn npm_request() -> SyncAdvisoryCorpusRequest {
    SyncAdvisoryCorpusRequest {
        ecosystems: vec![Ecosystem::Npm],
        budget_bytes: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
        force: false,
    }
}

#[tokio::test]
async fn a_refresh_of_a_stored_list_applies_only_the_changed_records() {
    let directory = tempfile::tempdir().expect("directory");
    stored_corpus(directory.path(), now_millis());
    let changes = "2999-01-01T00:00:00.5Z,GHSA-changed\n2999-01-01T00:00:00Z,GHSA-added\n\
                   2999-01-01T00:00:00Z,GHSA-withdrawn\n\
                   2999-01-01T00:00:00Z,GHSA-broken\n2000-01-01T00:00:00Z,GHSA-old\n";
    let transport = ChangeTransport {
        files: BTreeMap::from([
            ("modified_id.csv".to_owned(), changes.as_bytes().to_vec()),
            ("GHSA-changed.json".to_owned(), record("GHSA-changed", "")),
            ("GHSA-added.json".to_owned(), record("GHSA-added", "")),
            ("GHSA-broken.json".to_owned(), record("GHSA-broken", r#","aliases":[""]"#)),
            (
                "GHSA-withdrawn.json".to_owned(),
                record("GHSA-withdrawn", r#","withdrawn":"2026-01-02T00:00:00Z""#),
            ),
        ]),
        missing: StatusCode::NOT_FOUND,
        requests: Mutex::default(),
    };
    let sync = AdvisoryCorpusSync::default();

    let outcome = sync
        .sync(directory.path().to_owned(), npm_request(), &transport)
        .await
        .expect("incremental refresh");

    assert_eq!(outcome.imported, [Ecosystem::Npm]);
    assert_eq!(outcome.status.record_count, STORED_RECORDS);
    assert_eq!(transport.requests.lock().expect("request log").len(), 5);
    let corpus = store::advisory::AdvisoryStore::open(directory.path()).expect("corpus");
    let mut reader = corpus.reader(now_millis()).expect("reader");
    let rejected = reader.rejected_identifiers(Ecosystem::Npm, "fixture").expect("markers");
    assert_eq!(rejected, ["GHSA-broken"]);
    let found = reader.lookup(Ecosystem::Npm, "fixture").expect("lookup");
    let found: Vec<_> = found
        .iter()
        .map(|finding| (finding.identifier.primary.as_str(), finding.withdrawn))
        .collect();
    assert_eq!(found, [("GHSA-added", false), ("GHSA-changed", false), ("GHSA-withdrawn", true)]);
}

#[tokio::test]
async fn only_an_unusable_or_missing_change_loads_the_whole_archive() {
    for (id, missing, last) in [
        ("../GHSA-bad", StatusCode::NOT_FOUND, "all.zip"),
        ("GHSA-missing", StatusCode::NOT_FOUND, "all.zip"),
        ("GHSA-missing", StatusCode::SERVICE_UNAVAILABLE, "GHSA-missing.json"),
    ] {
        let directory = tempfile::tempdir().expect("directory");
        stored_corpus(directory.path(), now_millis());
        let changes = format!("2999-01-01T00:00:00Z,{id}\n2000-01-01T00:00:00Z,GHSA-old\n");
        let transport = ChangeTransport {
            files: BTreeMap::from([("modified_id.csv".to_owned(), changes.into_bytes())]),
            missing,
            requests: Mutex::default(),
        };
        let sync = AdvisoryCorpusSync::default();

        let result = sync.sync(directory.path().to_owned(), npm_request(), &transport).await;

        assert!(matches!(result, Err(Error::DependencyInsights { .. })));
        let requests = transport.requests.lock().expect("request log");
        assert_eq!(requests.last().map(String::as_str), Some(last), "{id} {missing}");
        let mut corpus = store::advisory::AdvisoryStore::open(directory.path()).expect("corpus");
        assert_eq!(corpus.status(now_millis()).expect("status").record_count, STORED_RECORDS);
    }
}
