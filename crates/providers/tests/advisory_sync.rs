use std::collections::VecDeque;
use std::io::{Cursor, Read, Write};
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

use providers::advisory::{
    AdvisoryDownload, AdvisoryResponse, AdvisoryTransport, BundleBody, BundleFuture, BundleRequest,
    MAX_ADVISORY_ARCHIVE_ENTRIES, MAX_ADVISORY_CENTRAL_DIRECTORY_BYTES,
    MAX_ADVISORY_COMPRESSION_RATIO, MAX_ADVISORY_JSON_DEPTH, MAX_ADVISORY_TOTAL_UNCOMPRESSED_BYTES,
    OSV_BULK_ORIGIN_ALLOWLIST, download_bundle, inspect_archive,
};
use providers::transport::conditional::ValidatorCache;
use reqwest::{
    StatusCode, Url,
    header::{ETAG, HeaderMap, HeaderValue, IF_NONE_MATCH},
};
use sha2::{Digest, Sha256};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    AdvisoryFreshness, AdvisoryProvenance, DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES, Ecosystem,
    MAX_ADVISORY_ARCHIVE_ENTRY_BYTES, MAX_ADVISORY_BUNDLE_BYTES, MAX_ADVISORY_FINDINGS,
};
use zip::write::SimpleFileOptions;

const RECORD: &[u8] = br#"{"id":"GHSA-1234-abcd-5678","modified":"2026-09-21T00:00:00Z","license":"CC0-1.0","affected":[{"package":{"ecosystem":"npm","name":"public-package"},"ranges":[{"type":"SEMVER","events":[{"introduced":"0"},{"fixed":"1.0.0"}]}]}]}"#;
const RECORD_NAME: &str = "GHSA-1234-abcd-5678.json";
const TIMESTAMP: i64 = 1_790_000_000_000;
const CHUNK_BYTES: usize = 31;
const MIN_FIXTURE_RECORDS: u64 = 1;
const MIN_PATH_CASES: usize = 6;
const ACCEPTED_RATIO_RECORDS: usize = 50;
const REJECTED_RATIO_RECORDS: usize = 49;
const MEASURED_NPM_BUNDLE_BYTES: u64 = 217_768_010;
const MEASURED_NPM_ENTRIES: usize = 229_998;
const MEASURED_NPM_UNCOMPRESSED_BYTES: u64 = 385_210_555;
const MEASURED_NPM_CENTRAL_DIRECTORY_BYTES: u64 = 15_043_582;
const MEASURED_NPM_MAX_ENTRY_BYTES: u64 = 1_148_610;
const MEASURED_NPM_MAX_RATIO_CEILING: u64 = 19;
const MEASURED_CRATES_BUNDLE_BYTES: u64 = 3_547_307;
const MEASURED_CRATES_ENTRIES: usize = 2_892;
const MEASURED_CRATES_UNCOMPRESSED_BYTES: u64 = 7_097_860;
const MEASURED_CRATES_CENTRAL_DIRECTORY_BYTES: u64 = 199_786;
const MEASURED_CRATES_MAX_ENTRY_BYTES: u64 = 146_124;
const MEASURED_CRATES_MAX_RATIO_CEILING: u64 = 23;
const MEASURED_NPM_MAX_PACKAGE_ADVISORIES: usize = 758;

#[test]
fn october_2026_osv_exports_fit_every_archive_and_default_corpus_envelope() {
    const { assert!(MEASURED_NPM_ENTRIES > MEASURED_CRATES_ENTRIES) };
    const { assert!(MEASURED_NPM_BUNDLE_BYTES > MEASURED_CRATES_BUNDLE_BYTES) };
    const { assert!(MAX_ADVISORY_BUNDLE_BYTES >= MEASURED_NPM_BUNDLE_BYTES) };
    const { assert!(MAX_ADVISORY_BUNDLE_BYTES >= MEASURED_CRATES_BUNDLE_BYTES) };
    const { assert!(MAX_ADVISORY_ARCHIVE_ENTRIES >= MEASURED_NPM_ENTRIES) };
    const { assert!(MAX_ADVISORY_ARCHIVE_ENTRIES >= MEASURED_CRATES_ENTRIES) };
    const { assert!(MAX_ADVISORY_TOTAL_UNCOMPRESSED_BYTES >= MEASURED_NPM_UNCOMPRESSED_BYTES) };
    const { assert!(MAX_ADVISORY_TOTAL_UNCOMPRESSED_BYTES >= MEASURED_CRATES_UNCOMPRESSED_BYTES) };
    const { assert!(MAX_ADVISORY_CENTRAL_DIRECTORY_BYTES >= MEASURED_NPM_CENTRAL_DIRECTORY_BYTES) };
    const { assert!(MAX_ADVISORY_CENTRAL_DIRECTORY_BYTES >= MEASURED_CRATES_CENTRAL_DIRECTORY_BYTES) };
    const { assert!(MAX_ADVISORY_ARCHIVE_ENTRY_BYTES >= MEASURED_NPM_MAX_ENTRY_BYTES) };
    const { assert!(MAX_ADVISORY_ARCHIVE_ENTRY_BYTES >= MEASURED_CRATES_MAX_ENTRY_BYTES) };
    const { assert!(MAX_ADVISORY_COMPRESSION_RATIO >= MEASURED_NPM_MAX_RATIO_CEILING) };
    const { assert!(MAX_ADVISORY_COMPRESSION_RATIO >= MEASURED_CRATES_MAX_RATIO_CEILING) };
    const { assert!(DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES >= MEASURED_NPM_UNCOMPRESSED_BYTES) };
    const { assert!(MAX_ADVISORY_FINDINGS >= MEASURED_NPM_MAX_PACKAGE_ADVISORIES) };
}

#[test]
fn zip64_directory_with_classic_entry_counts_at_the_sentinel_is_accepted() {
    for sentinel_offsets in [false, true] {
        let inspection =
            inspect_archive(Cursor::new(zip64_bundle(sentinel_offsets)), Ecosystem::Npm)
                .expect("ZIP64 inspection");
        assert!(inspection.accepted_records >= MIN_FIXTURE_RECORDS);
    }
}

fn zip64_bundle(sentinel_offsets: bool) -> Vec<u8> {
    const END_BYTES: usize = 22;
    const COUNT_OFFSET: usize = 8;
    const CENTRAL_SIZE_OFFSET: usize = 12;
    const CENTRAL_START_OFFSET: usize = 16;
    const CENTRAL_END_OFFSET: usize = 20;
    const ZIP64_RECORD_SIZE: u64 = 44;
    const ZIP64_VERSION: u16 = 45;
    const SINGLE_DISK: u32 = 1;
    let mut bytes = valid_bundle();
    let end = bytes.len() - END_BYTES;
    let mut footer = bytes.split_off(end);
    let central_size = u32::from_le_bytes(
        footer[CENTRAL_SIZE_OFFSET..CENTRAL_START_OFFSET].try_into().expect("central size"),
    );
    let central_start = u32::from_le_bytes(
        footer[CENTRAL_START_OFFSET..CENTRAL_END_OFFSET].try_into().expect("central start"),
    );
    let record_offset = bytes.len() as u64;
    bytes.extend_from_slice(b"PK\x06\x06");
    bytes.extend_from_slice(&ZIP64_RECORD_SIZE.to_le_bytes());
    bytes.extend_from_slice(&ZIP64_VERSION.to_le_bytes());
    bytes.extend_from_slice(&ZIP64_VERSION.to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u64.to_le_bytes());
    bytes.extend_from_slice(&1_u64.to_le_bytes());
    bytes.extend_from_slice(&u64::from(central_size).to_le_bytes());
    bytes.extend_from_slice(&u64::from(central_start).to_le_bytes());
    bytes.extend_from_slice(b"PK\x06\x07");
    bytes.extend_from_slice(&0_u32.to_le_bytes());
    bytes.extend_from_slice(&record_offset.to_le_bytes());
    bytes.extend_from_slice(&SINGLE_DISK.to_le_bytes());
    footer[COUNT_OFFSET..CENTRAL_SIZE_OFFSET].copy_from_slice(&u32::MAX.to_le_bytes());
    if sentinel_offsets {
        footer[CENTRAL_SIZE_OFFSET..CENTRAL_END_OFFSET].copy_from_slice(&u64::MAX.to_le_bytes());
    }
    bytes.extend_from_slice(&footer);
    bytes
}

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

async fn normalized_fixture(
    record: serde_json::Value,
    ecosystem: Ecosystem,
) -> Vec<shared_types::dependency_insights::AdvisoryPackage> {
    let bytes = bundle(
        RECORD_NAME,
        &serde_json::to_vec(&record).expect("fixture JSON"),
        zip::CompressionMethod::Stored,
    );
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let mut options = request(None);
    options.ecosystem = ecosystem;
    let AdvisoryDownload::Staged(mut staged) =
        download_bundle(&transport, &ValidatorCache::new().expect("cache"), options)
            .await
            .expect("download")
    else {
        panic!("staged fixture expected");
    };
    let packages: Vec<_> =
        staged.packages().expect("verified archive").collect::<Result<_>>().expect("packages");
    assert!(!packages.is_empty());
    packages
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
    let mut downloaded = Vec::new();
    staged.into_reader().expect("reader").read_to_end(&mut downloaded).expect("read");
    assert_eq!(downloaded, bytes);
    let different = format!("{:x}", Sha256::digest(b"different bundle"));
    let mut options = request(None);
    options.expected_sha256 = Some(&different);
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let error = download_bundle(&transport, &cache, options).await.expect_err("digest");
    assert!(matches!(rejection(error), DependencyInsightsRejection::BundleDigestMismatch { .. }));
    assert!(cache.is_empty().expect("cache remains uncommitted"));
}

#[tokio::test]
async fn sync_accepts_uppercase_expected_digest_for_matching_bundle() {
    let bytes = valid_bundle();
    let digest = format!("{:x}", Sha256::digest(&bytes));
    let expected = digest.to_ascii_uppercase();
    assert_ne!(expected, digest);
    let mut options = request(None);
    options.expected_sha256 = Some(&expected);
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let result = download_bundle(&transport, &ValidatorCache::new().expect("cache"), options)
        .await
        .expect("matching digest");
    let AdvisoryDownload::Staged(staged) = result else { panic!("staged expected") };
    assert!(staged.inspection.accepted_records >= MIN_FIXTURE_RECORDS);
    assert_eq!(staged.provenance.bundle_revision_sha256.as_deref(), Some(digest.as_str()));
}

#[tokio::test]
async fn conditional_resync_skips_unchanged_bundle_on_not_modified() {
    let bytes = valid_bundle();
    let cache = ValidatorCache::new().expect("cache");
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let AdvisoryDownload::Staged(staged) =
        download_bundle(&transport, &cache, request(None)).await.expect("download")
    else {
        panic!("staged expected")
    };
    assert!(staged.inspection.accepted_records >= MIN_FIXTURE_RECORDS);
    cache
        .commit(
            staged.pending_validator.account_scope(),
            std::slice::from_ref(&staged.pending_validator),
        )
        .expect("simulate post-install commit");
    let transport = FakeTransport::new(&[], StatusCode::NOT_MODIFIED, None, true);
    let AdvisoryDownload::NotModified { provenance, transferred_bytes } =
        download_bundle(&transport, &cache, request(Some(&staged.provenance)))
            .await
            .expect("not modified")
    else {
        panic!("not modified expected")
    };
    assert_eq!(transferred_bytes, 0);
    assert_eq!(provenance, staged.provenance);
    {
        let requests = transport.requests.lock().expect("requests");
        assert!(!requests.is_empty());
        assert_eq!(
            requests[0].1.get(IF_NONE_MATCH).expect("conditional header"),
            "\"revision-one\""
        );
    }
    let expected = staged
        .provenance
        .bundle_revision_sha256
        .as_deref()
        .expect("download digest")
        .to_ascii_uppercase();
    let mut options = request(Some(&staged.provenance));
    options.expected_sha256 = Some(&expected);
    let transport = FakeTransport::new(&[], StatusCode::NOT_MODIFIED, None, true);
    let result =
        download_bundle(&transport, &cache, options).await.expect("uppercase revalidation");
    let AdvisoryDownload::NotModified { provenance, .. } = result else {
        panic!("not modified expected")
    };
    assert_eq!(provenance.bundle_revision_sha256, staged.provenance.bundle_revision_sha256);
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
async fn invalid_records_are_counted_and_never_fresh() {
    let bytes = bundle(RECORD_NAME, b"{}", zip::CompressionMethod::Stored);
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let AdvisoryDownload::Staged(staged) =
        download_bundle(&transport, &ValidatorCache::new().expect("cache"), request(None))
            .await
            .expect("inspection")
    else {
        panic!("staged expected")
    };
    assert!(
        staged.inspection.accepted_records + staged.inspection.rejected_records
            >= MIN_FIXTURE_RECORDS
    );
    assert_eq!(staged.inspection.rejected_records, 1);
    assert_eq!(staged.inspection.rejection_samples.len(), 1);
    assert_eq!(staged.provenance.freshness, AdvisoryFreshness::Invalid);
}

#[test]
fn excessive_json_depth_is_a_counted_record_rejection() {
    let bytes = format!(
        "{}0{}",
        "[".repeat(MAX_ADVISORY_JSON_DEPTH + 1),
        "]".repeat(MAX_ADVISORY_JSON_DEPTH + 1)
    );
    let result = inspect_archive(
        Cursor::new(bundle(RECORD_NAME, bytes.as_bytes(), zip::CompressionMethod::Stored)),
        Ecosystem::Npm,
    )
    .expect("inspection");
    assert!(result.accepted_records + result.rejected_records >= MIN_FIXTURE_RECORDS);
    assert_eq!(result.rejected_records, 1);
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

#[test]
fn duplicate_record_fields_are_counted_as_invalid() {
    let record = String::from_utf8(RECORD.to_vec())
        .expect("fixture")
        .replace("\"modified\":", "\"id\":\"DUPLICATE\",\"modified\":");
    let bytes = bundle(RECORD_NAME, record.as_bytes(), zip::CompressionMethod::Stored);
    let result = inspect_archive(Cursor::new(bytes), Ecosystem::Npm).expect("inspection");
    assert!(result.accepted_records + result.rejected_records >= MIN_FIXTURE_RECORDS);
    assert_eq!(result.rejected_records, 1);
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
fn inspection_rejects_records_without_a_normalizable_licence() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record.as_object_mut().expect("object").remove("license").expect("license");
    record["id"] = serde_json::json!("OTHER-1234");
    let bytes = bundle(
        RECORD_NAME,
        &serde_json::to_vec(&record).expect("json"),
        zip::CompressionMethod::Stored,
    );
    let inspection = inspect_archive(Cursor::new(bytes), Ecosystem::Npm).expect("inspection");
    assert!(inspection.accepted_records + inspection.rejected_records >= MIN_FIXTURE_RECORDS);
    assert_eq!(inspection.accepted_records, 0);
    assert_eq!(inspection.rejected_records, 1);
}

#[tokio::test]
async fn ghsa_without_licence_uses_source_attribution() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record.as_object_mut().expect("object").remove("license").expect("license");
    let packages = normalized_fixture(record, Ecosystem::Npm).await;
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].finding.source_licence, "CC-BY-4.0");
}

#[tokio::test]
async fn rustsec_without_licence_uses_source_attribution() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["id"] = serde_json::json!("RUSTSEC-2026-0001");
    record.as_object_mut().expect("object").remove("license").expect("license");
    let packages = normalized_fixture(record, Ecosystem::Npm).await;
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].finding.source_licence, "CC0-1.0");
}

#[tokio::test]
async fn mal_without_licence_uses_openssf_attribution() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["id"] = serde_json::json!("MAL-2026-0001");
    record.as_object_mut().expect("object").remove("license").expect("license");
    let packages = normalized_fixture(record, Ecosystem::Npm).await;
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].finding.source_licence, "Apache-2.0");
}

#[tokio::test]
async fn duplicate_affected_package_unites_ranges_and_versions() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["affected"].as_array_mut().expect("affected").push(serde_json::json!({
        "package": {"ecosystem": "npm", "name": "public-package"},
        "versions": ["2.5.0"],
        "ranges": [{"type": "SEMVER", "events": [
            {"introduced": "2.0.0"}, {"fixed": "3.0.0"}
        ]}]
    }));
    let packages = normalized_fixture(record, Ecosystem::Npm).await;
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].finding.affected_ranges.len(), 2);
    assert_eq!(packages[0].finding.affected_versions, ["2.5.0"]);
    assert_eq!(packages[0].finding.fixed_versions, ["1.0.0", "3.0.0"]);
}

#[tokio::test]
async fn multiple_severity_vectors_choose_v4_then_lexical_vector() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["severity"] = serde_json::json!([
        {"type": "CVSS_V3", "score": "CVSS:3.1/Z"},
        {"type": "CVSS_V4", "score": "CVSS:4.0/Z"},
        {"type": "CVSS_V4", "score": "CVSS:4.0/A"}
    ]);
    let packages = normalized_fixture(record, Ecosystem::Npm).await;
    assert_eq!(packages.len(), 1);
    assert_eq!(
        packages[0].finding.severity,
        shared_types::AdvisorySeverity::Known {
            scale: shared_types::AdvisorySeverityScale::Cvss4,
            vector: "CVSS:4.0/A".into(),
        }
    );
}

#[tokio::test]
async fn foreign_ecosystem_affected_entry_is_skipped() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["affected"][0]["package"]["ecosystem"] = serde_json::json!("crates.io");
    record["affected"].as_array_mut().expect("affected").push(serde_json::json!({
        "package": {"ecosystem": "npm", "name": "foreign-package"},
        "versions": ["1.0.0"]
    }));
    let packages = normalized_fixture(record, Ecosystem::CratesIo).await;
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].name, "public-package");
}

#[test]
fn record_without_matching_ecosystem_is_counted_as_rejected() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["affected"][0]["package"]["ecosystem"] = serde_json::json!("crates.io");
    let bytes = bundle(
        RECORD_NAME,
        &serde_json::to_vec(&record).expect("fixture JSON"),
        zip::CompressionMethod::Stored,
    );
    let inspection = inspect_archive(Cursor::new(bytes), Ecosystem::Npm).expect("inspection");
    assert_eq!(inspection.accepted_records + inspection.rejected_records, 1);
    assert_eq!(inspection.rejected_records, 1);
}

#[tokio::test]
async fn ecosystem_range_normalizes_two_part_version_text() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["affected"][0]["package"]["ecosystem"] = serde_json::json!("crates.io");
    record["affected"][0]["package"]["name"] = serde_json::json!("gix");
    record["affected"][0]["ranges"] = serde_json::json!([{
        "type": "ECOSYSTEM", "events": [{"introduced": "0"}, {"fixed": "0.62"}]
    }]);
    let packages = normalized_fixture(record, Ecosystem::CratesIo).await;
    assert_eq!(packages.len(), 1);
    assert_eq!(packages[0].name, "gix");
    assert_eq!(packages[0].finding.affected_ranges[0].fixed.as_deref(), Some("0.62.0"));
}

#[tokio::test]
async fn ecosystem_range_normalizes_every_bounded_endpoint() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["affected"][0]["ranges"] = serde_json::json!([{
        "type": "ECOSYSTEM", "events": [
            {"introduced": "0.61"}, {"last_affected": "0.62"}, {"limit": "0.63"}
        ]
    }]);
    let packages = normalized_fixture(record, Ecosystem::Npm).await;
    assert_eq!(packages.len(), 1);
    let ranges = &packages[0].finding.affected_ranges;
    assert_eq!(ranges.len(), 1);
    assert_eq!(ranges[0].introduced, "0.61.0");
    assert_eq!(ranges[0].last_affected.as_deref(), Some("0.62.0"));
    assert_eq!(ranges[0].limit.as_deref(), Some("0.63.0"));
}

#[tokio::test]
async fn bounded_rejections_publish_every_accepted_record() {
    let bytes = mixed_bundle(ACCEPTED_RATIO_RECORDS);
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let AdvisoryDownload::Staged(mut staged) =
        download_bundle(&transport, &ValidatorCache::new().expect("cache"), request(None))
            .await
            .expect("download")
    else {
        panic!("staged archive expected");
    };
    assert_eq!(staged.inspection.accepted_records, (ACCEPTED_RATIO_RECORDS - 1) as u64);
    assert_eq!(staged.inspection.rejected_records, 1);
    assert_eq!(staged.inspection.rejection_samples.len(), 1);
    assert_eq!(staged.provenance.freshness, AdvisoryFreshness::Fresh);
    let packages: Vec<_> =
        staged.packages().expect("verified").collect::<Result<_>>().expect("accepted");
    assert_eq!(packages.len(), ACCEPTED_RATIO_RECORDS - 1);
}

#[test]
fn rejected_named_record_keeps_a_package_marker() {
    let invalid = br#"{"id":"OSV-rejected","modified":"2026-09-21T00:00:00Z","affected":[{"package":{"ecosystem":"npm","name":"only-rejected"},"versions":["1.0.0"]}]}"#;
    let bytes = mixed_bundle_with_rejected(ACCEPTED_RATIO_RECORDS, invalid);
    let inspection = inspect_archive(Cursor::new(bytes), Ecosystem::Npm).expect("inspect");
    assert_eq!(inspection.rejected_records, 1);
    assert_eq!(inspection.rejected_packages.len(), 1);
    assert_eq!(inspection.rejected_packages[0].name, "only-rejected");
    assert_eq!(inspection.rejected_packages[0].identifier, "OSV-rejected");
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
async fn excess_rejections_keep_bundle_invalid() {
    let bytes = mixed_bundle(REJECTED_RATIO_RECORDS);
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let AdvisoryDownload::Staged(mut staged) =
        download_bundle(&transport, &ValidatorCache::new().expect("cache"), request(None))
            .await
            .expect("download")
    else {
        panic!("staged archive expected");
    };
    assert_eq!(staged.inspection.accepted_records, (REJECTED_RATIO_RECORDS - 1) as u64);
    assert_eq!(staged.inspection.rejected_records, 1);
    assert_eq!(staged.provenance.freshness, AdvisoryFreshness::Invalid);
    assert!(staged.packages().is_err());
}

#[tokio::test]
async fn unknown_severity_does_not_erase_a_supported_cvss_vector() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["license"] = serde_json::json!("CC0-1.0");
    record["severity"] = serde_json::json!([
        {"type": "CVSS_V3", "score": "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H"},
        {"type": "VENDOR", "score": "critical"}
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
            vector: "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H".into(),
        }
    );
}

#[tokio::test]
async fn normalized_osv_records_preserve_exact_versions_last_affected_and_limits() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["license"] = serde_json::json!("CC0-1.0");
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
    let finding = &packages[0].finding;
    assert_eq!(finding.affected_versions, ["9.0.0"]);
    assert!(finding.affected_ranges.len() >= 3);
    assert_eq!(finding.affected_ranges[0].kind, shared_types::AdvisoryRangeKind::Ecosystem);
    assert_eq!(finding.affected_ranges[0].last_affected.as_deref(), Some("2.0.0"));
    assert_eq!(finding.affected_ranges[1].limit.as_deref(), Some("4.0.0"));
    assert_eq!(finding.affected_ranges[2].limit.as_deref(), Some("3.0.0"));
    assert!(finding.fixed_versions.is_empty());
}

#[tokio::test]
async fn exact_version_only_record_is_ingested_without_inventing_a_range() {
    let mut record: serde_json::Value = serde_json::from_slice(RECORD).expect("record");
    record["license"] = serde_json::json!("CC0-1.0");
    record["affected"][0]["versions"] = serde_json::json!(["1.0.0"]);
    record["affected"][0]["ranges"] = serde_json::json!([]);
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
    assert_eq!(packages[0].finding.affected_versions, ["1.0.0"]);
    assert!(packages[0].finding.affected_ranges.is_empty());
}

#[tokio::test]
async fn conditional_revalidation_refreshes_timestamp_without_reading_a_body() {
    let cache = ValidatorCache::new().expect("cache");
    let bytes = valid_bundle();
    let transport = FakeTransport::new(&bytes, StatusCode::OK, None, false);
    let AdvisoryDownload::Staged(staged) =
        download_bundle(&transport, &cache, request(None)).await.expect("download")
    else {
        panic!("staged")
    };
    assert!(staged.inspection.accepted_records >= MIN_FIXTURE_RECORDS);
    cache
        .commit(
            staged.pending_validator.account_scope(),
            std::slice::from_ref(&staged.pending_validator),
        )
        .expect("installed");
    let mut previous = staged.provenance;
    previous.freshness = AdvisoryFreshness::Stale;
    let mut options = request(Some(&previous));
    options.fetched_at_millis += 1;
    let transport = FakeTransport::new(&[], StatusCode::NOT_MODIFIED, None, true);
    let AdvisoryDownload::NotModified { provenance, transferred_bytes } =
        download_bundle(&transport, &cache, options).await.expect("revalidated")
    else {
        panic!("304")
    };
    assert_eq!(transferred_bytes, 0);
    assert_eq!(provenance.freshness, AdvisoryFreshness::Fresh);
    assert_eq!(provenance.fetched_at_millis, Some(TIMESTAMP + 1));
    assert_eq!(provenance.bundle_revision_sha256, previous.bundle_revision_sha256);
    let transport = FakeTransport::new(&[], StatusCode::NOT_MODIFIED, None, true);
    let mut options = request(Some(&previous));
    options.fetched_at_millis -= 1;
    download_bundle(&transport, &cache, options).await.expect_err("time reversal");
}
