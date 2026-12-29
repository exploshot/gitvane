use providers::advisory::{
    AdvisoryDownload, AdvisoryResponse, AdvisoryTransport, BundleBody, BundleFuture, BundleRequest,
    OSV_BULK_ORIGIN_ALLOWLIST, download_bundle, inspect_archive,
};
use providers::transport::conditional::ValidatorCache;
use reqwest::{
    StatusCode, Url,
    header::{ETAG, HeaderMap, HeaderValue},
};
use sha2::{Digest, Sha256};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    AdvisoryFreshness, AdvisoryProvenance, Ecosystem, MAX_ADVISORY_ARCHIVE_ENTRY_BYTES,
    MAX_ADVISORY_BUNDLE_BYTES,
};
use std::collections::VecDeque;
use std::io::{Cursor, Read, Write};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use zip::write::SimpleFileOptions;

const RECORD: &[u8] = br#"{"id":"GHSA-1234-abcd-5678","modified":"2026-09-21T00:00:00Z","license":"CC0-1.0","affected":[{"package":{"ecosystem":"npm","name":"public-package"},"ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"1.0.0"}]}]}]}"#;
const RECORD_NAME: &str = "GHSA-1234-abcd-5678.json";
const TIMESTAMP: i64 = 1_790_000_000_000;
const CHUNK_BYTES: usize = 31;
const MIN_FIXTURE_RECORDS: u64 = 1;
const MIN_PATH_CASES: usize = 6;
const ACCEPTED_RATIO_RECORDS: usize = 50;

struct Body {
    chunks: VecDeque<Vec<u8>>,
    fail_at_end: bool,
}

impl BundleBody for Body {
    fn next_chunk(&mut self) -> BundleFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move {
            if let Some(chunk) = self.chunks.pop_front() {
                return Ok(Some(chunk));
            }
            if self.fail_at_end {
                return Err(Error::DependencyInsights {
                    reason: DependencyInsightsRejection::AdvisoryRecordInvalid {
                        identifier: "fixture".into(),
                        detail: "interrupted".into(),
                    },
                });
            }
            Ok(None)
        })
    }
}

struct FakeTransport {
    response: Mutex<Option<AdvisoryResponse>>,
    requests: Mutex<Vec<(Url, HeaderMap)>>,
    calls: AtomicUsize,
}

impl FakeTransport {
    fn new(bytes: &[u8], status: StatusCode, length: Option<u64>, fail_at_end: bool) -> Self {
        let mut headers = HeaderMap::new();
        headers.insert(ETAG, HeaderValue::from_static("\"revision-one\""));
        Self {
            response: Mutex::new(Some(AdvisoryResponse {
                status,
                headers,
                content_length: length,
                body: Box::new(Body {
                    chunks: bytes.chunks(CHUNK_BYTES).map(<[u8]>::to_vec).collect(),
                    fail_at_end,
                }),
            })),
            requests: Mutex::new(Vec::new()),
            calls: AtomicUsize::new(0),
        }
    }
}

impl AdvisoryTransport for FakeTransport {
    fn get(&self, url: Url, headers: HeaderMap) -> BundleFuture<'_, AdvisoryResponse> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.requests.lock().expect("request lock").push((url, headers));
            Ok(self.response.lock().expect("response lock").take().expect("one request"))
        })
    }
}

fn bundle(name: &str, bytes: &[u8], method: zip::CompressionMethod) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .start_file(name, SimpleFileOptions::default().compression_method(method))
        .expect("entry");
    writer.write_all(bytes).expect("content");
    writer.finish().expect("finish").into_inner()
}

fn valid_bundle() -> Vec<u8> {
    bundle(RECORD_NAME, RECORD, zip::CompressionMethod::Stored)
}

fn mixed_bundle(records: usize) -> Vec<u8> {
    mixed_bundle_with_rejected(records, b"{}")
}

fn mixed_bundle_with_rejected(records: usize, rejected: &[u8]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..records {
        writer
            .start_file(
                format!("record-{index}.json"),
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
            )
            .expect("entry");
        writer.write_all(if index == 0 { rejected } else { RECORD }).expect("content");
    }
    writer.finish().expect("finish").into_inner()
}

fn request(previous: Option<&AdvisoryProvenance>) -> BundleRequest<'_> {
    BundleRequest {
        origin: OSV_BULK_ORIGIN_ALLOWLIST[0],
        ecosystem: Ecosystem::Npm,
        byte_budget: MAX_ADVISORY_BUNDLE_BYTES,
        fetched_at_millis: TIMESTAMP,
        previous,
        expected_sha256: None,
    }
}

fn rejection(error: Error) -> DependencyInsightsRejection {
    match error {
        Error::DependencyInsights { reason } => reason,
        other => panic!("unexpected rejection: {other}"),
    }
}

#[tokio::test]
async fn sync_rejects_bundle_exceeding_the_byte_budget_before_completion() {
    let bytes = valid_bundle();
    assert!(
        inspect_archive(Cursor::new(&bytes), Ecosystem::Npm).expect("fixture").accepted_records
            >= MIN_FIXTURE_RECORDS
    );
    let limit = bytes.len() as u64 - 1;
    for length in [Some(bytes.len() as u64), None] {
        let transport = FakeTransport::new(&bytes, StatusCode::OK, length, false);
        let mut options = request(None);
        options.byte_budget = limit;
        let error = download_bundle(&transport, &ValidatorCache::new().expect("cache"), options)
            .await
            .expect_err("budget");
        assert!(matches!(rejection(error), DependencyInsightsRejection::BundleOverBudget { .. }));
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
    }
}

#[tokio::test]
async fn sync_rejects_non_allowlisted_origin() {
    let transport = FakeTransport::new(&[], StatusCode::OK, None, false);
    let mut options = request(None);
    options.origin = "https://attacker.invalid/osv-vulnerabilities";
    let error = download_bundle(&transport, &ValidatorCache::new().expect("cache"), options)
        .await
        .expect_err("origin");
    assert!(matches!(rejection(error), DependencyInsightsRejection::BundleOriginRejected { .. }));
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn sync_records_digest_and_refuses_mismatched_repeat_import() {
    let bytes = valid_bundle();
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let cache = ValidatorCache::new().expect("cache");
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let result = download_bundle(&transport, &cache, request(None)).await.expect("download");
    let AdvisoryDownload::Staged(staged) = result else { panic!("staged expected") };
    assert!(staged.inspection.accepted_records >= MIN_FIXTURE_RECORDS);
    assert_eq!(staged.provenance.bundle_revision_sha256.as_deref(), Some(digest.as_str()));
    assert_eq!(staged.provenance.freshness, AdvisoryFreshness::Fresh);
    let different = format!("{:x}", Sha256::digest(b"different bundle"));
    let mut options = request(None);
    options.expected_sha256 = Some(&different);
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let error = download_bundle(&transport, &cache, options).await.expect_err("digest");
    assert!(matches!(rejection(error), DependencyInsightsRejection::BundleDigestMismatch { .. }));
    assert!(cache.is_empty().expect("cache remains uncommitted"));
}

#[tokio::test]
async fn interrupted_sync_leaves_the_previous_bundle_intact() {
    let bytes = valid_bundle();
    let mut previous = tempfile::tempfile().expect("previous corpus fixture");
    previous.write_all(&bytes).expect("previous content");
    let cache = ValidatorCache::new().expect("cache");
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let AdvisoryDownload::Staged(staged) =
        download_bundle(&transport, &cache, request(None)).await.expect("initial download")
    else {
        panic!("staged expected")
    };
    assert!(staged.inspection.accepted_records >= MIN_FIXTURE_RECORDS);
    cache
        .commit(
            staged.pending_validator.account_scope(),
            std::slice::from_ref(&staged.pending_validator),
        )
        .expect("commit");
    let before = cache.records(staged.pending_validator.account_scope()).expect("records");
    assert!(!before.is_empty());
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, true);
    download_bundle(&transport, &cache, request(Some(&staged.provenance)))
        .await
        .expect_err("interruption");
    assert_eq!(cache.records(staged.pending_validator.account_scope()).expect("records"), before);
    use std::io::Seek;
    previous.rewind().expect("rewind");
    let mut after = Vec::new();
    previous.read_to_end(&mut after).expect("read previous");
    assert_eq!(after, bytes);
}

#[test]
fn zip_entry_with_traversal_path_is_rejected() {
    let paths = [
        "../escape.json",
        "/absolute.json",
        "a/../escape.json",
        "a\\escape.json",
        "a/%2fescape.json",
        "C:escape.json",
    ];
    let cases: Vec<Vec<u8>> =
        paths.iter().map(|name| bundle(name, RECORD, zip::CompressionMethod::Stored)).collect();
    assert!(cases.len() >= MIN_PATH_CASES);
    for bytes in cases {
        let error = inspect_archive(Cursor::new(bytes), Ecosystem::Npm).expect_err("unsafe name");
        assert!(matches!(
            rejection(error),
            DependencyInsightsRejection::ArchiveEntryPathRejected { .. }
        ));
    }
}

#[test]
fn zip_bomb_ratio_and_entry_size_are_rejected() {
    let oversized = vec![b'x'; MAX_ADVISORY_ARCHIVE_ENTRY_BYTES as usize + 1];
    let error = inspect_archive(
        Cursor::new(bundle(RECORD_NAME, &oversized, zip::CompressionMethod::Stored)),
        Ecosystem::Npm,
    )
    .expect_err("entry size");
    assert!(matches!(rejection(error), DependencyInsightsRejection::ArchiveEntryOverCap { .. }));
    let bomb = vec![b' '; MAX_ADVISORY_ARCHIVE_ENTRY_BYTES as usize];
    let error = inspect_archive(
        Cursor::new(bundle(RECORD_NAME, &bomb, zip::CompressionMethod::Deflated)),
        Ecosystem::Npm,
    )
    .expect_err("ratio");
    assert!(matches!(rejection(error), DependencyInsightsRejection::ArchiveEntryOverCap { .. }));
}

#[tokio::test]
async fn redirects_and_unsolicited_not_modified_are_rejected() {
    for status in [StatusCode::FOUND, StatusCode::NOT_MODIFIED] {
        let transport = FakeTransport::new(&[], status, None, true);
        download_bundle(&transport, &ValidatorCache::new().expect("cache"), request(None))
            .await
            .expect_err("response rejected");
        assert_eq!(transport.calls.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn symlink_entries_are_rejected() {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .add_symlink(RECORD_NAME, "../outside", SimpleFileOptions::default())
        .expect("symlink fixture");
    let bytes = writer.finish().expect("finish").into_inner();
    assert_eq!(zip::ZipArchive::new(Cursor::new(&bytes)).expect("fixture").len(), 1);
    let error = inspect_archive(Cursor::new(bytes), Ecosystem::Npm).expect_err("symlink rejected");
    assert!(matches!(
        rejection(error),
        DependencyInsightsRejection::ArchiveEntryPathRejected { .. }
    ));
}

#[test]
fn forged_directory_population_is_rejected_before_archive_allocation() {
    const EOCD_BYTES: usize = 22;
    const TOTAL_ENTRIES_OFFSET: usize = 10;
    const DISK_ENTRIES_OFFSET: usize = 8;
    let mut bytes = valid_bundle();
    assert!(
        inspect_archive(Cursor::new(&bytes), Ecosystem::Npm).expect("fixture").accepted_records
            >= MIN_FIXTURE_RECORDS
    );
    let end = bytes.len() - EOCD_BYTES;
    bytes[end + TOTAL_ENTRIES_OFFSET..end + TOTAL_ENTRIES_OFFSET + size_of::<u16>()]
        .copy_from_slice(&u16::MAX.to_le_bytes());
    bytes[end + DISK_ENTRIES_OFFSET..end + DISK_ENTRIES_OFFSET + size_of::<u16>()]
        .copy_from_slice(&u16::MAX.to_le_bytes());
    inspect_archive(Cursor::new(bytes), Ecosystem::Npm).expect_err("directory bound");
}

#[tokio::test]
async fn lying_content_length_does_not_bypass_stream_budget() {
    let bytes = valid_bundle();
    assert!(
        inspect_archive(Cursor::new(&bytes), Ecosystem::Npm).expect("fixture").accepted_records
            >= MIN_FIXTURE_RECORDS
    );
    let transport = FakeTransport::new(&bytes, StatusCode::OK, Some(1), false);
    let mut options = request(None);
    options.byte_budget = CHUNK_BYTES as u64;
    let error = download_bundle(&transport, &ValidatorCache::new().expect("cache"), options)
        .await
        .expect_err("stream limit");
    assert!(matches!(rejection(error), DependencyInsightsRejection::BundleOverBudget { .. }));
}

#[tokio::test]
async fn verified_archive_yields_shared_ingestion_records() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record.as_object_mut().expect("object").remove("license").expect("license");
    record["database_specific"] = serde_json::json!({"license": "CC-BY-4.0"});
    record["aliases"] = serde_json::json!(["CVE-2026-1234", "CVE-2026-1234"]);
    let bytes = bundle(
        RECORD_NAME,
        &serde_json::to_vec(&record).expect("json"),
        zip::CompressionMethod::Stored,
    );
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let downloaded =
        download_bundle(&transport, &ValidatorCache::new().expect("cache"), request(None))
            .await
            .expect("download");
    let AdvisoryDownload::Staged(mut staged) = downloaded else {
        panic!("expected staged archive");
    };
    let records: Vec<shared_types::dependency_insights::AdvisoryPackage> = staged
        .packages()
        .expect("verified iterator")
        .collect::<Result<_>>()
        .expect("normalized records");
    assert!(records.len() as u64 >= MIN_FIXTURE_RECORDS);
    assert_eq!(records[0].name, "public-package");
    assert_eq!(records[0].finding.source_licence, "CC-BY-4.0");
    assert_eq!(records[0].finding.identifier.aliases, vec!["CVE-2026-1234"]);
    assert_eq!(records[0].finding.fixed_versions, vec!["1.0.0"]);
}

#[tokio::test]
async fn invalid_ranges_and_conflicting_licences_refuse_ingestion() {
    let mut population = 0;
    for extra in [
        serde_json::json!({"affected": [{"package": {"ecosystem": "npm", "name": "public-package"}, "ranges": [{"type": "SEMVER", "events": [{"fixed": "1.0.0"}]}]}]}),
        serde_json::json!({"license": "MIT", "database_specific": {"license": "CC0-1.0"}}),
    ] {
        let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
        record["license"] = serde_json::json!("CC0-1.0");
        for (key, value) in extra.as_object().expect("object") {
            record[key] = value.clone();
        }
        let bytes = bundle(
            RECORD_NAME,
            &serde_json::to_vec(&record).expect("json"),
            zip::CompressionMethod::Stored,
        );
        let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
        let downloaded =
            download_bundle(&transport, &ValidatorCache::new().expect("cache"), request(None))
                .await
                .expect("download");
        let AdvisoryDownload::Staged(mut staged) = downloaded else {
            panic!("expected staged archive");
        };
        assert!(matches!(
            staged.packages().err().expect("cannot normalize archive"),
            Error::DependencyInsights {
                reason: DependencyInsightsRejection::AdvisoryRecordInvalid { .. }
            }
        ));
        assert!(staged.inspection.rejected_records >= MIN_FIXTURE_RECORDS);
        population += 1;
    }
    assert!(population > 0);
}

#[test]
fn rejected_named_record_keeps_a_package_marker() {
    let invalid = br#"{"id":"TEST-rejected","modified":"2026-09-21T00:00:00Z","affected":[{"package":{"ecosystem":"npm","name":"only-rejected"},"versions":["1.0.0"]}]}"#;
    let bytes = mixed_bundle_with_rejected(ACCEPTED_RATIO_RECORDS, invalid);
    let inspection = inspect_archive(Cursor::new(bytes), Ecosystem::Npm).expect("inspect");
    assert_eq!(inspection.rejected_records, 1);
    assert_eq!(inspection.rejected_packages.len(), 1);
    assert_eq!(inspection.rejected_packages[0].name, "only-rejected");
    assert_eq!(inspection.rejected_packages[0].identifier, "TEST-rejected");
    assert_eq!(
        inspection.rejected_packages[0].reason_code,
        shared_types::AdvisoryRejectionCode::AdvisoryRecordInvalid,
    );
}

#[test]
fn rejected_package_marker_survives_missing_and_invalid_identifiers() {
    const UNKNOWN_IDENTIFIER: &str = "rejected-advisory-record";
    const INVALID_RECORDS: [&[u8]; 2] = [
        br#"{"modified":"2026-09-21T00:00:00Z","affected":[{"package":{"ecosystem":"npm","name":"only-rejected"},"versions":["1.0.0"]}]}"#,
        br#"{"id":"OSV-\u0001bad","modified":"2026-09-21T00:00:00Z","affected":[{"package":{"ecosystem":"npm","name":"only-rejected"},"versions":["1.0.0"]}]}"#,
    ];
    assert!(!INVALID_RECORDS.is_empty());
    for invalid in INVALID_RECORDS {
        let bytes = mixed_bundle_with_rejected(ACCEPTED_RATIO_RECORDS, invalid);
        let inspection = inspect_archive(Cursor::new(bytes), Ecosystem::Npm).expect("inspect");
        assert_eq!(inspection.rejected_records, 1);
        assert_eq!(inspection.rejected_packages.len(), 1);
        assert_eq!(inspection.rejected_packages[0].name, "only-rejected");
        assert_eq!(inspection.rejected_packages[0].identifier, UNKNOWN_IDENTIFIER);
    }
}

#[test]
fn rejection_before_package_identity_has_no_marker() {
    let bytes = mixed_bundle(ACCEPTED_RATIO_RECORDS);
    let inspection = inspect_archive(Cursor::new(bytes), Ecosystem::Npm).expect("inspect");
    assert_eq!(inspection.rejected_records, 1);
    assert!(inspection.accepted_records > 0);
    assert!(inspection.rejected_packages.is_empty());
}

#[tokio::test]
async fn a_record_with_several_cvss_vectors_keeps_the_highest_rated_one() {
    const LOW: &str = "CVSS:3.1/AV:L/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N";
    const HIGH: &str = "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H";
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["license"] = serde_json::json!("CC0-1.0");
    record["severity"] = serde_json::json!([
        {"type": "CVSS_V3", "score": LOW},
        {"type": "CVSS_V3", "score": HIGH},
        {"type": "CVSS_V4", "score": "CVSS:4.0/AV:N/AC:L/AT:N/PR:N/UI:N/VC:H/VI:H/VA:H/SC:N/SI:N/SA:N"}
    ]);
    let bytes = bundle(
        RECORD_NAME,
        &serde_json::to_vec(&record).expect("json"),
        zip::CompressionMethod::Stored,
    );
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let downloaded =
        download_bundle(&transport, &ValidatorCache::new().expect("cache"), request(None))
            .await
            .expect("download");
    let AdvisoryDownload::Staged(mut staged) = downloaded else {
        panic!("expected staged archive");
    };
    let packages: Vec<_> =
        staged.packages().expect("iterator").collect::<Result<_>>().expect("normalized");
    assert!(packages.len() as u64 >= MIN_FIXTURE_RECORDS);
    assert_eq!(
        packages[0].finding.severity,
        shared_types::AdvisorySeverity::Known {
            scale: shared_types::AdvisorySeverityScale::Cvss3,
            vector: HIGH.to_owned(),
        },
    );
}

#[tokio::test]
async fn normalized_osv_records_preserve_exact_versions_last_affected_and_limits() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["id"] = serde_json::json!("OSV-2026-1");
    record.as_object_mut().expect("object").remove("license").expect("license");
    record["references"] = (0..40)
        .map(|index| serde_json::json!({"url": format!("https://example.invalid/{index:02}")}))
        .collect();
    record["affected"][0]["package"]["ecosystem"] = serde_json::json!("PyPI");
    record["affected"].as_array_mut().expect("affected").push(serde_json::json!({
        "package": {"ecosystem": "PyPI", "name": "zz-commits-only"},
        "ranges": [{"type": "GIT", "events": [{"introduced": "0"}]}]
    }));
    record["affected"][0]["versions"] = serde_json::json!(["9.0.0"]);
    record["affected"][0]["ranges"] = serde_json::json!([
        {"type": "ECOSYSTEM", "events": [{"last_affected": "2.0.0"}, {"introduced": "1.0.0"}]},
        {"type": "SEMVER", "events": [{"limit": "4.0.0"}, {"introduced": "0"}, {"limit": "3.0.0"}]}
    ]);
    let bytes = bundle(
        RECORD_NAME,
        &serde_json::to_vec(&record).expect("json"),
        zip::CompressionMethod::Stored,
    );
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let options = BundleRequest { ecosystem: Ecosystem::PyPi, ..request(None) };
    let downloaded = download_bundle(&transport, &ValidatorCache::new().expect("cache"), options)
        .await
        .expect("download");
    let AdvisoryDownload::Staged(mut staged) = downloaded else {
        panic!("expected staged archive");
    };
    let packages: Vec<_> =
        staged.packages().expect("iterator").collect::<Result<_>>().expect("normalized");
    assert!(packages.len() as u64 >= MIN_FIXTURE_RECORDS);
    let finding = &packages[0].finding;
    assert_eq!((finding.source_licence.as_str(), finding.links.len()), ("CC-BY-4.0", 32));
    assert_eq!(finding.affected_versions, ["9.0.0"]);
    assert!(finding.affected_ranges.len() >= 3);
    assert_eq!(finding.affected_ranges[0].kind, shared_types::AdvisoryRangeKind::Ecosystem);
    assert_eq!(finding.affected_ranges[0].last_affected.as_deref(), Some("2.0.0"));
    assert_eq!(finding.affected_ranges[1].limit.as_deref(), Some("4.0.0"));
    assert_eq!(finding.affected_ranges[2].limit.as_deref(), Some("3.0.0"));
    assert!(finding.fixed_versions.is_empty());
    let unversioned = &packages[1].finding;
    assert!(unversioned.affected_ranges.is_empty() && unversioned.affected_versions.is_empty());
}
