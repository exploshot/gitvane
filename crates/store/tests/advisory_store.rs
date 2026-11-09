use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, ADVISORY_FRESHNESS_HORIZON_HOURS, AdvisoryFinding,
    AdvisoryFreshness, AdvisoryIdentifier, AdvisorySeverity, AdvisoryVersionRange, Ecosystem,
    MAX_ADVISORY_LINKS, MAX_ADVISORY_SUMMARY_BYTES, MIN_ADVISORY_CORPUS_BYTES,
};
use store::advisory::{AdvisoryPackage, AdvisoryStore, MILLIS_PER_HOUR};
use tempfile::TempDir;

const FETCHED_AT: i64 = 1_000_000;
const LARGE_CORPUS_RECORDS: usize = 600;
const OVERSIZED_CORPUS_RECORDS: usize = 1_200;
const LINK_BYTES: usize = 2_048;
const PACKAGE_NAME: &str = "example";
const FIRST_DIGEST_BYTE: &str = "a";
const SECOND_DIGEST_BYTE: &str = "b";
const THIRD_DIGEST_BYTE: &str = "c";

fn revision(value: &str) -> String {
    value.repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)
}

fn package(index: usize, large: bool) -> AdvisoryPackage {
    AdvisoryPackage {
        name: format!("{PACKAGE_NAME}-{index}"),
        finding: AdvisoryFinding {
            identifier: AdvisoryIdentifier {
                primary: format!("GHSA-fixture-{index}"),
                aliases: vec![format!("CVE-fixture-{index}")],
            },
            affected_versions: Vec::new(),
            affected_ranges: vec![AdvisoryVersionRange {
                kind: shared_types::AdvisoryRangeKind::Semver,
                last_affected: None,
                limit: None,
                introduced: "0".into(),
                fixed: Some("1.2.3".into()),
            }],
            fixed_versions: vec!["1.2.3".into()],
            severity: AdvisorySeverity::Unavailable,
            summary: if large {
                "s".repeat(MAX_ADVISORY_SUMMARY_BYTES)
            } else {
                "fixture advisory".into()
            },
            links: if large {
                vec!["x".repeat(LINK_BYTES); MAX_ADVISORY_LINKS]
            } else {
                vec!["https://example.test/advisory".into()]
            },
            source_licence: "CC0-1.0".into(),
            withdrawn: false,
        },
    }
}

fn corpus(count: usize, large: bool) -> impl Iterator<Item = Result<AdvisoryPackage>> {
    (0..count).map(move |index| Ok(package(index, large)))
}

#[test]
fn corpus_refuses_combined_budget_without_evicting_installed_ecosystem() {
    let dir = TempDir::new().expect("tempdir");
    let mut store =
        AdvisoryStore::open_with_budget(dir.path(), MIN_ADVISORY_CORPUS_BYTES).expect("open");
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(LARGE_CORPUS_RECORDS, true),
            &[],
        )
        .expect("first corpus");
    let before = store.occupied_bytes().expect("bytes");
    assert!(before > MIN_ADVISORY_CORPUS_BYTES / 2);
    let error = store
        .replace_ecosystem(
            Ecosystem::CratesIo,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT + 1,
            corpus(LARGE_CORPUS_RECORDS, true),
            &[],
        )
        .expect_err("combined budget refusal");
    assert!(matches!(
        error,
        Error::DependencyInsights { reason: DependencyInsightsRejection::BundleOverBudget { .. } }
    ));
    assert_eq!(store.occupied_bytes().expect("bytes"), before);
    drop(store);
    let mut store =
        AdvisoryStore::open_with_budget(dir.path(), MIN_ADVISORY_CORPUS_BYTES).expect("reopen");
    assert_eq!(store.occupied_bytes().expect("bytes"), before);
    assert_eq!(
        store.provenance(Ecosystem::Npm, FETCHED_AT + 1).expect("installed").freshness,
        AdvisoryFreshness::Fresh
    );
    assert_eq!(
        store.provenance(Ecosystem::CratesIo, FETCHED_AT + 1).expect("absent").freshness,
        AdvisoryFreshness::Absent
    );
    let first = lookup(&mut store, Ecosystem::Npm, &package(0, true).name, FETCHED_AT + 1)
        .expect("installed first record");
    let last = lookup(
        &mut store,
        Ecosystem::Npm,
        &package(LARGE_CORPUS_RECORDS - 1, true).name,
        FETCHED_AT + 1,
    )
    .expect("installed last record");
    assert_eq!(first[0], package(0, true).finding);
    assert_eq!(last[0], package(LARGE_CORPUS_RECORDS - 1, true).finding);
    let error = store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(THIRD_DIGEST_BYTE),
            FETCHED_AT + 2,
            corpus(OVERSIZED_CORPUS_RECORDS, true),
            &[],
        )
        .expect_err("budget refusal");
    assert!(matches!(
        error,
        Error::DependencyInsights { reason: DependencyInsightsRejection::BundleOverBudget { .. } }
    ));
    assert_eq!(
        store.provenance(Ecosystem::Npm, FETCHED_AT + 2).expect("rollback").bundle_revision_sha256,
        Some(revision(FIRST_DIGEST_BYTE))
    );
    assert_eq!(
        store.provenance(Ecosystem::CratesIo, FETCHED_AT + 2).expect("no partial corpus").freshness,
        AdvisoryFreshness::Absent
    );
}

#[test]
fn corpus_budget_stops_grouping_before_consuming_the_iterator() {
    let dir = TempDir::new().expect("tempdir");
    let mut store =
        AdvisoryStore::open_with_budget(dir.path(), MIN_ADVISORY_CORPUS_BYTES).expect("open");
    let consumed = std::cell::Cell::new(0usize);
    let packages = (0..OVERSIZED_CORPUS_RECORDS).map(|index| {
        consumed.set(consumed.get() + 1);
        Ok(package(index, true))
    });
    let error = store
        .replace_ecosystem(Ecosystem::Npm, &revision(FIRST_DIGEST_BYTE), FETCHED_AT, packages, &[])
        .expect_err("grouping budget");
    assert!(matches!(
        error,
        Error::DependencyInsights { reason: DependencyInsightsRejection::BundleOverBudget { .. } }
    ));
    assert!(consumed.get() > 0);
    assert!(consumed.get() < OVERSIZED_CORPUS_RECORDS);
}

#[test]
fn stale_bundle_past_freshness_horizon_reports_stale() {
    let dir = TempDir::new().expect("tempdir");
    let mut store = AdvisoryStore::open(dir.path()).expect("open");
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[],
        )
        .expect("ingest");
    let boundary = FETCHED_AT + i64::from(ADVISORY_FRESHNESS_HORIZON_HOURS) * MILLIS_PER_HOUR;
    let findings =
        lookup(&mut store, Ecosystem::Npm, &package(0, false).name, boundary).expect("fresh");
    assert!(!findings.is_empty());
    assert_eq!(findings[0], package(0, false).finding);
    assert_eq!(
        store.provenance(Ecosystem::Npm, boundary + 1).expect("stale").freshness,
        AdvisoryFreshness::Stale
    );
    assert!(matches!(
        lookup(&mut store, Ecosystem::Npm, &package(0, false).name, boundary + 1)
            .expect_err("stale lookup"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::CorpusStaleBeyondHorizon { .. }
        }
    ));
}

#[test]
fn bundle_revision_identity_is_recorded_per_ecosystem() {
    let dir = TempDir::new().expect("tempdir");
    {
        let mut store = AdvisoryStore::open(dir.path()).expect("open");
        store
            .replace_ecosystem(
                Ecosystem::Npm,
                &revision(FIRST_DIGEST_BYTE),
                FETCHED_AT,
                corpus(1, false),
                &[],
            )
            .expect("npm");
        store
            .replace_ecosystem(
                Ecosystem::CratesIo,
                &revision(SECOND_DIGEST_BYTE),
                FETCHED_AT + 1,
                corpus(1, false),
                &[],
            )
            .expect("cargo");
    }
    let mut store = AdvisoryStore::open(dir.path()).expect("reopen");
    assert_eq!(
        store
            .provenance(Ecosystem::Npm, FETCHED_AT + 1)
            .expect("npm provenance")
            .bundle_revision_sha256,
        Some(revision(FIRST_DIGEST_BYTE))
    );
    assert_eq!(
        store
            .provenance(Ecosystem::CratesIo, FETCHED_AT + 1)
            .expect("cargo provenance")
            .bundle_revision_sha256,
        Some(revision(SECOND_DIGEST_BYTE))
    );
    let findings = lookup(&mut store, Ecosystem::CratesIo, &package(0, false).name, FETCHED_AT + 1)
        .expect("lookup");
    assert!(!findings.is_empty());
    assert_eq!(findings[0], package(0, false).finding);
}

#[test]
fn failed_ingest_preserves_previous_corpus() {
    let dir = TempDir::new().expect("tempdir");
    let mut store = AdvisoryStore::open(dir.path()).expect("open");
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[],
        )
        .expect("original");
    let input = [
        Ok(package(1, false)),
        Err(Error::DependencyInsights { reason: DependencyInsightsRejection::CorpusAbsent }),
    ];
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT + 1,
            input,
            &[],
        )
        .expect_err("interrupted");
    let findings = lookup(&mut store, Ecosystem::Npm, &package(0, false).name, FETCHED_AT + 1)
        .expect("preserved");
    assert!(!findings.is_empty());
    assert_eq!(findings[0], package(0, false).finding);
    assert_eq!(
        store.provenance(Ecosystem::Npm, FETCHED_AT + 1).expect("revision").bundle_revision_sha256,
        Some(revision(FIRST_DIGEST_BYTE))
    );
}

#[test]
fn pointer_records_bytes_and_conservative_coverage() {
    let dir = TempDir::new().expect("tempdir");
    let mut corpus_store = AdvisoryStore::open(dir.path()).expect("corpus");
    corpus_store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[],
        )
        .expect("ingest");
    corpus_store.update_pointer(FETCHED_AT).expect("pointer");
    let partial = corpus_store.status(FETCHED_AT).expect("status");
    assert_eq!(partial.provenance.freshness, AdvisoryFreshness::Absent);
    assert!(partial.record_count > 0);
    assert_eq!(partial.occupied_bytes, corpus_store.occupied_bytes().expect("bytes"));
    corpus_store
        .replace_ecosystem(
            Ecosystem::CratesIo,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[],
        )
        .expect("ingest cargo");
    corpus_store.update_pointer(FETCHED_AT).expect("pointer");
    let complete = corpus_store.status(FETCHED_AT).expect("status");
    let digest = complete.provenance.bundle_revision_sha256;
    assert_eq!(complete.provenance.freshness, AdvisoryFreshness::Fresh);
    assert!(digest.is_some());
    assert_ne!(digest, Some(revision(FIRST_DIGEST_BYTE)));
    assert_ne!(digest, Some(revision(SECOND_DIGEST_BYTE)));
}

#[test]
fn invalid_budget_and_absent_corpus_are_refused() {
    let dir = TempDir::new().expect("tempdir");
    assert!(matches!(
        AdvisoryStore::open_with_budget(dir.path(), MIN_ADVISORY_CORPUS_BYTES - 1),
        Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::CorpusBudgetOutOfRange { .. }
        })
    ));
    let mut store = AdvisoryStore::open(dir.path()).expect("open");
    assert!(matches!(
        lookup(&mut store, Ecosystem::Npm, PACKAGE_NAME, FETCHED_AT).expect_err("absent"),
        Error::DependencyInsights { reason: DependencyInsightsRejection::CorpusAbsent }
    ));
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            std::iter::empty(),
            &[],
        )
        .expect_err("empty input cannot establish coverage");
    assert_eq!(
        store.provenance(Ecosystem::Npm, FETCHED_AT).expect("absent provenance").freshness,
        AdvisoryFreshness::Absent
    );
}

fn lookup(
    store: &mut AdvisoryStore,
    ecosystem: Ecosystem,
    name: &str,
    now: i64,
) -> Result<Vec<AdvisoryFinding>> {
    store.update_pointer(now)?;
    store.lookup(ecosystem, name, now)
}

#[test]
fn crash_between_corpus_commit_and_pointer_publication_refuses_lookup() {
    let dir = TempDir::new().expect("tempdir");
    let mut store = AdvisoryStore::open(dir.path()).expect("corpus");
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[],
        )
        .expect("initial");
    store
        .replace_ecosystem(
            Ecosystem::CratesIo,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[],
        )
        .expect("second ecosystem");
    store.update_pointer(FETCHED_AT).expect("publish");
    let before =
        store.lookup(Ecosystem::Npm, &package(0, false).name, FETCHED_AT).expect("initial lookup");
    assert!(!before.is_empty());
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(THIRD_DIGEST_BYTE),
            FETCHED_AT + 1,
            corpus(2, false),
            &[],
        )
        .expect("committed replacement");
    drop(store);
    let mut store = AdvisoryStore::open(dir.path()).expect("restart after crash");
    assert!(matches!(
        store
            .lookup(Ecosystem::Npm, &package(0, false).name, FETCHED_AT + 1)
            .expect_err("stale pointer"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::AdvisoryRecordInvalid { .. }
        }
    ));
    store.update_pointer(FETCHED_AT + 1).expect("recover publication");
    let after =
        store.lookup(Ecosystem::Npm, &package(1, false).name, FETCHED_AT + 1).expect("new lookup");
    assert!(!after.is_empty());
    assert_eq!(after[0], package(1, false).finding);
    store
        .revalidate_ecosystem(Ecosystem::CratesIo, &revision(SECOND_DIGEST_BYTE), FETCHED_AT + 2)
        .expect("simulate timestamp disagreement");
    store
        .lookup(Ecosystem::Npm, &package(1, false).name, FETCHED_AT + 2)
        .expect_err("timestamp mismatch");
}

#[test]
fn shared_ingestion_records_are_consumed_without_provider_dependency() {
    let dir = TempDir::new().expect("tempdir");
    let mut store = AdvisoryStore::open(dir.path()).expect("corpus");
    let record: shared_types::dependency_insights::AdvisoryPackage = package(0, false);
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            std::iter::once(Ok(record.clone())),
            &[],
        )
        .expect("shared record sink");
    let found = lookup(&mut store, Ecosystem::Npm, &record.name, FETCHED_AT).expect("lookup");
    assert!(!found.is_empty());
    assert_eq!(found[0], record.finding);
}

#[test]
fn corpus_status_is_coherent_and_missing_ecosystems_never_report_fresh() {
    let dir = TempDir::new().expect("directory");
    let mut store = AdvisoryStore::open(dir.path()).expect("open");
    let absent = store.status(FETCHED_AT).expect("empty snapshot");
    assert!(absent.counts_by_ecosystem.len() >= 2);
    assert_eq!(absent.record_count, 0);
    assert_eq!(absent.provenance.freshness, AdvisoryFreshness::Absent);
    assert_eq!(absent.provenance.bundle_revision_sha256, None);
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(2, false),
            &[],
        )
        .expect("npm");
    let partial = store.status(FETCHED_AT).expect("partial snapshot");
    assert_eq!(partial.record_count, 2);
    assert_eq!(partial.provenance.freshness, AdvisoryFreshness::Absent);
    store
        .replace_ecosystem(
            Ecosystem::CratesIo,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT + 1,
            corpus(3, false),
            &[],
        )
        .expect("cargo");
    let complete = store.status(FETCHED_AT + 1).expect("complete snapshot");
    assert!(complete.counts_by_ecosystem.len() >= 2);
    assert_eq!(complete.record_count, 5);
    assert_eq!(
        complete.counts_by_ecosystem.iter().map(|row| row.count).sum::<u64>(),
        complete.record_count
    );
    assert_eq!(complete.provenance.freshness, AdvisoryFreshness::Fresh);
    assert_eq!(complete.provenance.fetched_at_millis, Some(FETCHED_AT));
    assert_ne!(
        complete.provenance.bundle_revision_sha256,
        partial.provenance.bundle_revision_sha256
    );
    assert!(complete.occupied_bytes > 0 && complete.occupied_bytes <= complete.budget_bytes);
    let stale = store
        .status(FETCHED_AT + i64::from(ADVISORY_FRESHNESS_HORIZON_HOURS) * MILLIS_PER_HOUR + 1)
        .expect("stale snapshot");
    assert_eq!(stale.provenance.freshness, AdvisoryFreshness::Stale);
    drop(store);
    assert_eq!(
        AdvisoryStore::open(dir.path()).expect("reopen").status(FETCHED_AT + 1).expect("persisted"),
        complete
    );
}

#[test]
fn corpus_status_uses_only_enabled_ecosystems() {
    let dir = TempDir::new().expect("directory");
    let mut store = AdvisoryStore::open(dir.path()).expect("open");
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(2, false),
            &[],
        )
        .expect("npm");
    let status =
        store.status_for_ecosystems(FETCHED_AT, &[Ecosystem::Npm]).expect("enabled npm snapshot");
    assert_eq!(status.provenance.freshness, AdvisoryFreshness::Fresh);
    assert_eq!(status.record_count, 2);
    assert_eq!(status.counts_by_ecosystem.len(), 1);
    assert_eq!(status.counts_by_ecosystem[0].ecosystem, Ecosystem::Npm);
}

#[test]
fn corpus_status_accepts_no_enabled_ecosystems() {
    let dir = TempDir::new().expect("directory");
    let mut store = AdvisoryStore::open(dir.path()).expect("open");
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(2, false),
            &[],
        )
        .expect("npm");
    let status = store.status_for_ecosystems(FETCHED_AT, &[]).expect("disabled corpus");
    assert_eq!(status.provenance.freshness, AdvisoryFreshness::Absent);
    assert_eq!(status.provenance.bundle_revision_sha256, None);
    assert_eq!(status.provenance.fetched_at_millis, None);
    assert_eq!(status.record_count, 0);
    assert!(status.counts_by_ecosystem.is_empty());
}

#[test]
fn conditional_revalidation_requires_the_installed_revision_and_preserves_records() {
    let dir = TempDir::new().expect("directory");
    let mut store = AdvisoryStore::open(dir.path()).expect("open");
    let digest = revision(FIRST_DIGEST_BYTE);
    store
        .replace_ecosystem(Ecosystem::Npm, &digest, FETCHED_AT, corpus(2, false), &[])
        .expect("install");
    let before = store.status(FETCHED_AT).expect("before");
    assert!(before.record_count >= 2);
    store
        .revalidate_ecosystem(Ecosystem::Npm, &revision(SECOND_DIGEST_BYTE), FETCHED_AT + 1)
        .expect_err("different revision");
    store
        .revalidate_ecosystem(Ecosystem::Npm, &digest, FETCHED_AT - 1)
        .expect_err("backward timestamp");
    store
        .revalidate_ecosystem(Ecosystem::CratesIo, &digest, FETCHED_AT + 1)
        .expect_err("absent ecosystem");
    assert_eq!(store.status(FETCHED_AT).expect("unchanged"), before);
    let later = FETCHED_AT + i64::from(ADVISORY_FRESHNESS_HORIZON_HOURS) * MILLIS_PER_HOUR + 1;
    store.revalidate_ecosystem(Ecosystem::Npm, &digest, later).expect("revalidate");
    let after = store.status(later).expect("after");
    assert_eq!(after.record_count, before.record_count);
    assert_eq!(after.provenance.bundle_revision_sha256, before.provenance.bundle_revision_sha256);
    assert_eq!(after.provenance.fetched_at_millis, Some(later));
    assert_eq!(
        store.provenance(Ecosystem::Npm, later).expect("fresh ecosystem").freshness,
        AdvisoryFreshness::Fresh
    );
    assert_eq!(
        lookup(&mut store, Ecosystem::Npm, &package(0, false).name, later)
            .expect("published lookup"),
        vec![package(0, false).finding]
    );
}

#[test]
fn failed_replacement_keeps_the_complete_status_snapshot() {
    let dir = TempDir::new().expect("directory");
    let mut store = AdvisoryStore::open(dir.path()).expect("open");
    for ecosystem in shared_types::DEPENDENCY_ECOSYSTEMS {
        store
            .replace_ecosystem(
                ecosystem,
                &revision(FIRST_DIGEST_BYTE),
                FETCHED_AT,
                corpus(2, false),
                &[],
            )
            .expect("install");
    }
    let before = store.status(FETCHED_AT).expect("before");
    assert!(before.record_count >= 4);
    let mut broken = package(1, false);
    broken.finding.source_licence.clear();
    let error = store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT,
            [Ok(package(0, false)), Ok(broken)],
            &[],
        )
        .expect_err("rollback");
    assert!(matches!(
        error,
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::AdvisoryRecordInvalid { .. }
        }
    ));
    assert_eq!(store.status(FETCHED_AT).expect("after"), before);
    for ecosystem in shared_types::DEPENDENCY_ECOSYSTEMS {
        let findings = lookup(&mut store, ecosystem, &package(1, false).name, FETCHED_AT)
            .expect("preserved records");
        assert!(!findings.is_empty());
        assert_eq!(findings, vec![package(1, false).finding]);
    }
}

#[test]
fn status_snapshot_never_mixes_a_concurrent_replacement_revision_and_count() {
    const SNAPSHOT_READS: usize = 32;
    const REPLACEMENTS: usize = 16;
    let dir = TempDir::new().expect("directory");
    let mut reader = AdvisoryStore::open(dir.path()).expect("reader");
    reader
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[],
        )
        .expect("initial");
    let mut observed = 0;
    std::thread::scope(|scope| {
        let writer = scope.spawn(|| {
            let mut writer = AdvisoryStore::open(dir.path()).expect("writer");
            for index in 0..REPLACEMENTS {
                let (digest, count) =
                    if index % 2 == 0 { (SECOND_DIGEST_BYTE, 2) } else { (FIRST_DIGEST_BYTE, 1) };
                writer
                    .replace_ecosystem(
                        Ecosystem::Npm,
                        &revision(digest),
                        FETCHED_AT,
                        corpus(count, false),
                        &[],
                    )
                    .expect("replace");
            }
        });
        for _ in 0..SNAPSHOT_READS {
            let snapshot = reader.status(FETCHED_AT).expect("snapshot");
            let digest = snapshot.provenance.bundle_revision_sha256.expect("installed revision");
            let expected = if digest == revision(FIRST_DIGEST_BYTE) {
                1
            } else {
                assert_eq!(digest, revision(SECOND_DIGEST_BYTE));
                2
            };
            assert_eq!(snapshot.record_count, expected);
            assert!(snapshot.counts_by_ecosystem.len() >= 2);
            assert_eq!(
                snapshot.counts_by_ecosystem.iter().map(|row| row.count).sum::<u64>(),
                expected
            );
            observed += 1;
        }
        writer.join().expect("writer completed");
    });
    assert!(observed >= 16);
}

#[test]
fn combined_corpus_revision_is_stable_across_revalidation() {
    const REVALIDATION_DELAY_MILLIS: i64 = MILLIS_PER_HOUR;
    const RECORDS_PER_ECOSYSTEM: usize = 2;
    const MIN_COMPLETE_RECORDS: u64 = 4;
    let dir = TempDir::new().expect("directory");
    let mut store = AdvisoryStore::open(dir.path()).expect("open");
    for ecosystem in shared_types::DEPENDENCY_ECOSYSTEMS {
        store
            .replace_ecosystem(
                ecosystem,
                &revision(FIRST_DIGEST_BYTE),
                FETCHED_AT,
                corpus(RECORDS_PER_ECOSYSTEM, false),
                &[],
            )
            .expect("install");
    }
    let before = store.status(FETCHED_AT).expect("before");
    assert!(before.record_count >= MIN_COMPLETE_RECORDS);
    let later = FETCHED_AT + REVALIDATION_DELAY_MILLIS;
    for ecosystem in shared_types::DEPENDENCY_ECOSYSTEMS {
        store
            .revalidate_ecosystem(ecosystem, &revision(FIRST_DIGEST_BYTE), later)
            .expect("revalidate");
    }
    let after = store.status(later).expect("after");
    assert_eq!(after.provenance.bundle_revision_sha256, before.provenance.bundle_revision_sha256);
    assert_eq!(after.provenance.fetched_at_millis, Some(later));
    assert_eq!(after.record_count, before.record_count);
    assert_eq!(after.counts_by_ecosystem, before.counts_by_ecosystem);
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(SECOND_DIGEST_BYTE),
            later,
            corpus(RECORDS_PER_ECOSYSTEM, false),
            &[],
        )
        .expect("changed bundle");
    assert_ne!(
        store.status(later).expect("changed").provenance.bundle_revision_sha256,
        before.provenance.bundle_revision_sha256
    );
}

#[test]
fn replacement_commits_while_another_handle_is_open() {
    const INITIAL_RECORDS: usize = 2;
    const REPLACEMENT_RECORDS: usize = 3;
    let dir = TempDir::new().expect("directory");
    let mut store = AdvisoryStore::open(dir.path()).expect("open");
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(INITIAL_RECORDS, false),
            &[],
        )
        .expect("install");
    let before = store.status(FETCHED_AT).expect("before");
    assert!(before.record_count >= 2);
    let mut writer = AdvisoryStore::open(dir.path()).expect("writer opens beside the first handle");
    writer
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT,
            corpus(REPLACEMENT_RECORDS, false),
            &[],
        )
        .expect("writer commits");
    let after = store.status(FETCHED_AT).expect("after");
    assert_eq!(after.record_count, REPLACEMENT_RECORDS as u64);
    assert_eq!(after.provenance.bundle_revision_sha256, Some(revision(SECOND_DIGEST_BYTE)));
}

#[test]
fn rejected_markers_publish_with_records_and_replace_atomically() {
    let dir = TempDir::new().expect("tempdir");
    let mut corpus_store = AdvisoryStore::open(dir.path()).expect("corpus");
    let marker = shared_types::RejectedAdvisoryPackage {
        ecosystem: Ecosystem::Npm,
        name: "only-rejected".into(),
        identifier: "OSV-rejected".into(),
        reason_code: shared_types::AdvisoryRejectionCode::AdvisoryRecordInvalid,
    };
    corpus_store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[marker],
        )
        .expect("publish markers");
    corpus_store.update_pointer(FETCHED_AT).expect("pointer");
    let found = corpus_store
        .rejected_identifiers(Ecosystem::Npm, "only-rejected", FETCHED_AT)
        .expect("markers");
    assert_eq!(found, vec!["OSV-rejected".to_owned()]);
    assert!(
        corpus_store
            .rejected_identifiers(Ecosystem::Npm, "unrelated", FETCHED_AT)
            .expect("unrelated")
            .is_empty()
    );
    corpus_store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT + 1,
            corpus(1, false),
            &[],
        )
        .expect("replace");
    corpus_store.update_pointer(FETCHED_AT + 1).expect("pointer");
    assert!(
        corpus_store
            .rejected_identifiers(Ecosystem::Npm, "only-rejected", FETCHED_AT + 1)
            .expect("cleared markers")
            .is_empty()
    );
}

#[test]
fn rejected_markers_and_advisories_match_normalized_registry_names() {
    const CASES: [(Ecosystem, &str, &str, &str); 2] = [
        (Ecosystem::Npm, "Case-Package", "case-package", "case_package"),
        (Ecosystem::CratesIo, "Case_Package", "case-package", "casepackage"),
    ];
    assert!(!CASES.is_empty());
    for (ecosystem, stored_name, equivalent_name, unrelated_name) in CASES {
        let dir = TempDir::new().expect("tempdir");
        let mut corpus_store = AdvisoryStore::open(dir.path()).expect("corpus");
        let mut advisory = package(0, false);
        advisory.name = stored_name.into();
        corpus_store
            .replace_ecosystem(
                ecosystem,
                &revision(FIRST_DIGEST_BYTE),
                FETCHED_AT,
                [Ok(advisory)],
                &[shared_types::RejectedAdvisoryPackage {
                    ecosystem,
                    name: stored_name.into(),
                    identifier: "OSV-rejected".into(),
                    reason_code: shared_types::AdvisoryRejectionCode::AdvisoryRecordInvalid,
                }],
            )
            .expect("install corpus");
        corpus_store.update_pointer(FETCHED_AT).expect("pointer");
        let findings =
            corpus_store.lookup(ecosystem, equivalent_name, FETCHED_AT).expect("advisory lookup");
        assert_eq!(findings.len(), 1);
        let markers = corpus_store
            .rejected_identifiers(ecosystem, equivalent_name, FETCHED_AT)
            .expect("marker lookup");
        assert_eq!(markers, vec!["OSV-rejected".to_owned()]);
        assert!(
            corpus_store
                .rejected_identifiers(ecosystem, unrelated_name, FETCHED_AT)
                .expect("unrelated marker lookup")
                .is_empty()
        );
    }
}

#[test]
fn equivalent_raw_marker_names_publish_one_identifier() {
    const IDENTIFIER: &str = "OSV-equivalent";
    const NAMES: [&str; 2] = ["foo_bar", "foo-bar"];
    assert!(!NAMES.is_empty());
    let dir = TempDir::new().expect("tempdir");
    let mut corpus_store = AdvisoryStore::open(dir.path()).expect("corpus");
    let markers: Vec<_> = NAMES
        .into_iter()
        .map(|name| shared_types::RejectedAdvisoryPackage {
            ecosystem: Ecosystem::CratesIo,
            name: name.into(),
            identifier: IDENTIFIER.into(),
            reason_code: shared_types::AdvisoryRejectionCode::AdvisoryRecordInvalid,
        })
        .collect();
    corpus_store
        .replace_ecosystem(
            Ecosystem::CratesIo,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &markers,
        )
        .expect("publish markers");
    corpus_store.update_pointer(FETCHED_AT).expect("pointer");
    let found = corpus_store
        .rejected_identifiers(Ecosystem::CratesIo, NAMES[0], FETCHED_AT)
        .expect("markers");
    assert_eq!(found, vec![IDENTIFIER.to_owned()]);
}

#[test]
fn equivalent_raw_names_merge_ranges_into_one_advisory_finding() {
    const FIRST_NAME: &str = "foo_bar";
    const SECOND_NAME: &str = "foo-bar";
    const SECOND_INTRODUCED: &str = "2.0.0";
    const SECOND_FIXED: &str = "3.0.0";
    let dir = TempDir::new().expect("tempdir");
    let mut store = AdvisoryStore::open(dir.path()).expect("corpus");
    let mut first = package(0, false);
    first.name = FIRST_NAME.into();
    let mut second = first.clone();
    second.name = SECOND_NAME.into();
    second.finding.affected_ranges[0].introduced = SECOND_INTRODUCED.into();
    second.finding.affected_ranges[0].fixed = Some(SECOND_FIXED.into());
    second.finding.fixed_versions = vec![SECOND_FIXED.into()];
    let mut expected = first.finding.clone();
    expected.affected_ranges.extend(second.finding.affected_ranges.clone());
    expected.fixed_versions.push(SECOND_FIXED.into());
    store
        .replace_ecosystem(
            Ecosystem::CratesIo,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            [Ok(first), Ok(second)],
            &[],
        )
        .expect("install equivalent names");
    let findings = lookup(&mut store, Ecosystem::CratesIo, SECOND_NAME, FETCHED_AT)
        .expect("lookup merged advisory");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0], expected);
}

#[test]
fn rejected_marker_bound_refuses_publication_without_replacing_corpus() {
    let dir = TempDir::new().expect("tempdir");
    let mut corpus_store = AdvisoryStore::open(dir.path()).expect("corpus");
    corpus_store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[],
        )
        .expect("first corpus");
    let marker = shared_types::RejectedAdvisoryPackage {
        ecosystem: Ecosystem::Npm,
        name: "only-rejected".into(),
        identifier: "OSV-rejected".into(),
        reason_code: shared_types::AdvisoryRejectionCode::AdvisoryRecordInvalid,
    };
    let markers = vec![marker; store::advisory::MAX_CORPUS_REJECTED_PACKAGES + 1];
    assert!(markers.len() > store::advisory::MAX_CORPUS_REJECTED_PACKAGES);
    assert!(
        corpus_store
            .replace_ecosystem(
                Ecosystem::Npm,
                &revision(SECOND_DIGEST_BYTE),
                FETCHED_AT + 1,
                corpus(1, false),
                &markers,
            )
            .is_err()
    );
    assert_eq!(
        corpus_store
            .provenance(Ecosystem::Npm, FETCHED_AT)
            .expect("provenance")
            .bundle_revision_sha256,
        Some(revision(FIRST_DIGEST_BYTE)),
    );
}
