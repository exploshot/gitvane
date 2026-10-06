use diesel::prelude::*;
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, ADVISORY_FRESHNESS_HORIZON_HOURS, AdvisoryFinding,
    AdvisoryFreshness, AdvisoryIdentifier, AdvisorySeverity, AdvisoryVersionRange, Ecosystem,
    MAX_ADVISORY_LINKS, MAX_ADVISORY_SUMMARY_BYTES, MIN_ADVISORY_CORPUS_BYTES,
};
use store::advisory::{
    ADVISORY_DATABASE_FILE_NAME, AdvisoryPackage, AdvisoryStore, MILLIS_PER_HOUR,
};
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
    assert_eq!(
        store.occupied_bytes().expect("bytes"),
        std::fs::metadata(dir.path().join(ADVISORY_DATABASE_FILE_NAME)).expect("metadata").len()
    );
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
    use store::sql_schema::advisory_corpus_pointer as pointer;
    let dir = TempDir::new().expect("tempdir");
    let mut state =
        store::advisory::StateConnection::open(&dir.path().join("state.sqlite3")).expect("state");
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
    corpus_store.update_pointer(&mut state, FETCHED_AT).expect("pointer");
    let mut inspection = store::open_migrated(&dir.path().join("state.sqlite3")).expect("inspect");
    let (freshness, bytes, count): (String, i64, i64) = pointer::table
        .select((pointer::freshness, pointer::occupied_bytes, pointer::record_count))
        .first(&mut inspection)
        .expect("pointer row");
    assert_eq!(freshness, "absent");
    assert!(count > 0);
    assert_eq!(
        u64::try_from(bytes).expect("positive"),
        corpus_store.occupied_bytes().expect("bytes")
    );
    corpus_store
        .replace_ecosystem(
            Ecosystem::CratesIo,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[],
        )
        .expect("ingest cargo");
    corpus_store.update_pointer(&mut state, FETCHED_AT).expect("pointer");
    let (freshness, digest): (String, Option<String>) = pointer::table
        .select((pointer::freshness, pointer::bundle_revision_sha256))
        .first(&mut inspection)
        .expect("pointer row");
    assert_eq!(freshness, "fresh");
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
    let dir = TempDir::new().expect("lookup state");
    let mut state =
        store::advisory::StateConnection::open(&dir.path().join("state.sqlite3")).expect("state");
    store.update_pointer(&mut state, now)?;
    store.lookup(&mut state, ecosystem, name, now)
}

#[test]
fn crash_between_corpus_commit_and_pointer_publication_refuses_lookup() {
    let dir = TempDir::new().expect("tempdir");
    let mut state =
        store::advisory::StateConnection::open(&dir.path().join("state.sqlite3")).expect("state");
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
    store.update_pointer(&mut state, FETCHED_AT).expect("publish");
    let before = store
        .lookup(&mut state, Ecosystem::Npm, &package(0, false).name, FETCHED_AT)
        .expect("initial lookup");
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
            .lookup(&mut state, Ecosystem::Npm, &package(0, false).name, FETCHED_AT + 1)
            .expect_err("stale pointer"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::AdvisoryRecordInvalid { .. }
        }
    ));
    store.update_pointer(&mut state, FETCHED_AT + 1).expect("recover publication");
    let after = store
        .lookup(&mut state, Ecosystem::Npm, &package(1, false).name, FETCHED_AT + 1)
        .expect("new lookup");
    assert!(!after.is_empty());
    assert_eq!(after[0], package(1, false).finding);
    use store::sql_schema::advisory_corpus_pointer as pointer;
    let mut inspection = store::open_migrated(&dir.path().join("state.sqlite3")).expect("inspect");
    diesel::update(pointer::table)
        .set(pointer::fetched_at.eq(FETCHED_AT + 2))
        .execute(&mut inspection)
        .expect("simulate timestamp disagreement");
    store
        .lookup(&mut state, Ecosystem::Npm, &package(1, false).name, FETCHED_AT + 2)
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
fn osv_range_migration_preserves_existing_corpus_and_round_trips_new_evidence() {
    use diesel::connection::SimpleConnection;
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join(ADVISORY_DATABASE_FILE_NAME);
    let mut connection =
        SqliteConnection::establish(path.to_str().expect("path")).expect("old database");
    connection
        .batch_execute(include_str!("../migrations_advisory/00000000000001_corpus/up.sql"))
        .expect("old schema");
    connection.batch_execute("CREATE TABLE __diesel_schema_migrations (version VARCHAR(50) PRIMARY KEY NOT NULL, run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP); INSERT INTO __diesel_schema_migrations (version) VALUES ('00000000000001');").expect("old history");
    diesel::sql_query("INSERT INTO sync_provenance VALUES ('npm', ?, ?)")
        .bind::<diesel::sql_types::Text, _>(revision(FIRST_DIGEST_BYTE))
        .bind::<diesel::sql_types::BigInt, _>(FETCHED_AT)
        .execute(&mut connection)
        .expect("old provenance");
    connection.batch_execute(r#"INSERT INTO advisories VALUES ('npm', 'OSV-old', 'old advisory', '{"kind":"unavailable"}', '[]', 'CC0-1.0', 0); INSERT INTO affected_packages VALUES ('npm', 'OSV-old', 'old-package', '["2.0.0"]'); INSERT INTO affected_ranges VALUES ('npm', 'OSV-old', 'old-package', 0, '0', '2.0.0');"#).expect("old records");
    drop(connection);
    let mut store = AdvisoryStore::open(dir.path()).expect("migrate");
    let old = lookup(&mut store, Ecosystem::Npm, "old-package", FETCHED_AT).expect("old lookup");
    assert!(!old.is_empty());
    assert_eq!(old[0].identifier.primary, "OSV-old");
    assert!(!old[0].affected_ranges.is_empty());
    assert_eq!(old[0].affected_ranges[0].kind, shared_types::AdvisoryRangeKind::Semver);
    assert_eq!(old[0].affected_ranges[0].fixed.as_deref(), Some("2.0.0"));
    assert!(old[0].affected_versions.is_empty());
    let mut next = package(0, false);
    next.finding.affected_versions = vec!["9.0.0".into()];
    next.finding.affected_ranges[0] = AdvisoryVersionRange {
        kind: shared_types::AdvisoryRangeKind::Ecosystem,
        introduced: "1.0.0".into(),
        fixed: None,
        last_affected: Some("2.0.0".into()),
        limit: Some("3.0.0".into()),
    };
    next.finding.fixed_versions.clear();
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT,
            [Ok(next.clone())],
            &[],
        )
        .expect("new evidence");
    drop(store);
    let mut store = AdvisoryStore::open(dir.path()).expect("reopen migrated database");
    let found = lookup(&mut store, Ecosystem::Npm, &next.name, FETCHED_AT).expect("new lookup");
    assert!(!found.is_empty());
    assert_eq!(found[0], next.finding);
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
fn replacement_commits_while_another_connection_holds_a_read_snapshot() {
    use diesel::connection::SimpleConnection;
    const SNAPSHOT_QUERY: &str = "SELECT count(*) FROM advisories;";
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
    let path = dir.path().join(ADVISORY_DATABASE_FILE_NAME);
    let mut reader =
        diesel::SqliteConnection::establish(path.to_str().expect("path")).expect("reader");
    reader
        .transaction::<_, diesel::result::Error, _>(|reader| {
            reader.batch_execute(SNAPSHOT_QUERY)?;
            let mut writer = AdvisoryStore::open(dir.path()).expect("writer opens during snapshot");
            writer
                .replace_ecosystem(
                    Ecosystem::Npm,
                    &revision(SECOND_DIGEST_BYTE),
                    FETCHED_AT,
                    corpus(REPLACEMENT_RECORDS, false),
                    &[],
                )
                .expect("writer commits during snapshot");
            Ok(())
        })
        .expect("reader completes");
    let after = store.status(FETCHED_AT).expect("after");
    assert_eq!(after.record_count, REPLACEMENT_RECORDS as u64);
    assert_eq!(after.provenance.bundle_revision_sha256, Some(revision(SECOND_DIGEST_BYTE)));
}

#[test]
fn rejected_markers_publish_with_records_and_replace_atomically() {
    let dir = TempDir::new().expect("tempdir");
    let mut state =
        store::advisory::StateConnection::open(&dir.path().join("state.sqlite3")).expect("state");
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
    corpus_store.update_pointer(&mut state, FETCHED_AT).expect("pointer");
    let found = corpus_store
        .rejected_identifiers(&mut state, Ecosystem::Npm, "only-rejected", FETCHED_AT)
        .expect("markers");
    assert_eq!(found, vec!["OSV-rejected".to_owned()]);
    assert!(
        corpus_store
            .rejected_identifiers(&mut state, Ecosystem::Npm, "unrelated", FETCHED_AT)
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
    corpus_store.update_pointer(&mut state, FETCHED_AT + 1).expect("pointer");
    assert!(
        corpus_store
            .rejected_identifiers(&mut state, Ecosystem::Npm, "only-rejected", FETCHED_AT + 1)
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
        let mut state = store::advisory::StateConnection::open(&dir.path().join("state.sqlite3"))
            .expect("state");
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
        corpus_store.update_pointer(&mut state, FETCHED_AT).expect("pointer");
        let findings = corpus_store
            .lookup(&mut state, ecosystem, equivalent_name, FETCHED_AT)
            .expect("advisory lookup");
        assert_eq!(findings.len(), 1);
        let markers = corpus_store
            .rejected_identifiers(&mut state, ecosystem, equivalent_name, FETCHED_AT)
            .expect("marker lookup");
        assert_eq!(markers, vec!["OSV-rejected".to_owned()]);
        assert!(
            corpus_store
                .rejected_identifiers(&mut state, ecosystem, unrelated_name, FETCHED_AT)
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
    let mut state =
        store::advisory::StateConnection::open(&dir.path().join("state.sqlite3")).expect("state");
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
    corpus_store.update_pointer(&mut state, FETCHED_AT).expect("pointer");
    let found = corpus_store
        .rejected_identifiers(&mut state, Ecosystem::CratesIo, NAMES[0], FETCHED_AT)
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

#[test]
fn rejected_marker_migration_from_schema_two_round_trips() {
    use diesel::connection::SimpleConnection;
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join(ADVISORY_DATABASE_FILE_NAME);
    let mut connection =
        SqliteConnection::establish(path.to_str().expect("path")).expect("database");
    connection
        .batch_execute(include_str!("../migrations_advisory/00000000000001_corpus/up.sql"))
        .expect("schema one");
    connection
        .batch_execute(include_str!("../migrations_advisory/00000000000002_osv_ranges/up.sql"))
        .expect("schema two");
    connection
        .batch_execute("INSERT INTO sync_provenance (ecosystem, revision, fetched_at) VALUES ('npm', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1000000); INSERT INTO advisories (ecosystem, identifier, summary, severity_json, links_json, source_licence, withdrawn) VALUES ('npm', 'GHSA-existing', 'existing', '{\"kind\":\"unavailable\"}', '[]', 'CC0-1.0', 0); INSERT INTO affected_packages (ecosystem, identifier, name, fixed_versions_json, affected_versions_json) VALUES ('npm', 'GHSA-existing', 'Case-Package', '[]', '[\"1.0.0\"]'); INSERT INTO affected_ranges (ecosystem, identifier, name, ordinal, introduced, fixed, kind, last_affected, range_limit) VALUES ('npm', 'GHSA-existing', 'Case-Package', 0, '0', '2.0.0', '\"semver\"', NULL, NULL);")
        .expect("schema two rows");
    connection.batch_execute("CREATE TABLE __diesel_schema_migrations (version VARCHAR(50) PRIMARY KEY NOT NULL, run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP); INSERT INTO __diesel_schema_migrations (version) VALUES ('00000000000001'), ('00000000000002');").expect("history");
    drop(connection);
    let mut corpus_store = AdvisoryStore::open(dir.path()).expect("migrate schema two");
    let mut state =
        store::advisory::StateConnection::open(&dir.path().join("state.sqlite3")).expect("state");
    corpus_store.update_pointer(&mut state, FETCHED_AT).expect("pointer");
    let existing = corpus_store
        .lookup(&mut state, Ecosystem::Npm, "case-package", FETCHED_AT)
        .expect("migrated advisory");
    assert_eq!(existing.len(), 1);
    assert_eq!(existing[0].identifier.primary, "GHSA-existing");
    assert_eq!(existing[0].affected_ranges.len(), 1);
    corpus_store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[shared_types::RejectedAdvisoryPackage {
                ecosystem: Ecosystem::Npm,
                name: "only-rejected".into(),
                identifier: "OSV-rejected".into(),
                reason_code: shared_types::AdvisoryRejectionCode::AdvisoryRecordInvalid,
            }],
        )
        .expect("publish marker after migration");
    drop(corpus_store);
    let mut connection =
        SqliteConnection::establish(path.to_str().expect("path")).expect("database");
    connection
        .batch_execute(include_str!(
            "../migrations_advisory/00000000000004_normalized_package_names/down.sql"
        ))
        .expect("down normalized names");
    connection
        .batch_execute(include_str!(
            "../migrations_advisory/00000000000003_rejected_packages/down.sql"
        ))
        .expect("down");
    connection
        .batch_execute(include_str!(
            "../migrations_advisory/00000000000003_rejected_packages/up.sql"
        ))
        .expect("up");
    connection
        .batch_execute(include_str!(
            "../migrations_advisory/00000000000004_normalized_package_names/up.sql"
        ))
        .expect("up normalized names");
    let count: i64 = diesel::sql_query("SELECT count(*) AS value FROM rejected_packages")
        .get_result::<MarkerCount>(&mut connection)
        .expect("marker count")
        .value;
    assert_eq!(count, 0);
    for table in ["advisories", "affected_packages", "affected_ranges"] {
        let count: i64 = diesel::sql_query(format!("SELECT count(*) AS value FROM {table}"))
            .get_result::<MarkerCount>(&mut connection)
            .expect("cleared rows")
            .value;
        assert_eq!(count, 0);
    }
}

#[test]
fn normalized_name_migration_from_populated_schema_three_preserves_lookups() {
    use diesel::connection::SimpleConnection;
    const ADVISORY_IDENTIFIER: &str = "GHSA-schema-three";
    const MARKER_IDENTIFIER: &str = "OSV-schema-three";
    const NORMALIZED_NAME: &str = "mixed-name";
    const SCHEMA_THREE_ROWS: &str = r#"INSERT INTO sync_provenance (ecosystem, revision, fetched_at) VALUES ('cratesIo', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1000000);
INSERT INTO advisories (ecosystem, identifier, summary, severity_json, links_json, source_licence, withdrawn) VALUES ('cratesIo', 'GHSA-schema-three', 'schema three', '{"kind":"unavailable"}', '[]', 'CC0-1.0', 0);
INSERT INTO affected_packages (ecosystem, identifier, name, fixed_versions_json, affected_versions_json) VALUES ('cratesIo', 'GHSA-schema-three', 'MiXeD_Name', '["2.0.0"]', '[]');
INSERT INTO affected_packages (ecosystem, identifier, name, fixed_versions_json, affected_versions_json) VALUES ('cratesIo', 'GHSA-schema-three', 'mixed-name', '["3.0.0"]', '["1.0.0"]');
INSERT INTO affected_ranges (ecosystem, identifier, name, ordinal, introduced, fixed, kind, last_affected, range_limit) VALUES ('cratesIo', 'GHSA-schema-three', 'MiXeD_Name', 0, '0', '2.0.0', '"semver"', NULL, NULL);
INSERT INTO affected_ranges (ecosystem, identifier, name, ordinal, introduced, fixed, kind, last_affected, range_limit) VALUES ('cratesIo', 'GHSA-schema-three', 'mixed-name', 0, '2.0.0', '3.0.0', '"semver"', NULL, NULL);
INSERT INTO rejected_packages (ecosystem, name, identifier, reason_code) VALUES ('cratesIo', 'MIXED_NAME', 'OSV-schema-three', 'advisoryRecordInvalid');
INSERT INTO rejected_packages (ecosystem, name, identifier, reason_code) VALUES ('cratesIo', 'mixed-name', 'OSV-schema-three', 'advisoryRecordInvalid');"#;
    const SCHEMA_THREE_HISTORY: &str = "CREATE TABLE __diesel_schema_migrations (version VARCHAR(50) PRIMARY KEY NOT NULL, run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP); INSERT INTO __diesel_schema_migrations (version) VALUES ('00000000000001'), ('00000000000002'), ('00000000000003');";
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join(ADVISORY_DATABASE_FILE_NAME);
    let mut connection =
        SqliteConnection::establish(path.to_str().expect("path")).expect("database");
    connection
        .batch_execute(include_str!("../migrations_advisory/00000000000001_corpus/up.sql"))
        .expect("schema one");
    connection
        .batch_execute(include_str!("../migrations_advisory/00000000000002_osv_ranges/up.sql"))
        .expect("schema two");
    connection
        .batch_execute(include_str!(
            "../migrations_advisory/00000000000003_rejected_packages/up.sql"
        ))
        .expect("schema three");
    connection.batch_execute(SCHEMA_THREE_ROWS).expect("schema three rows");
    connection.batch_execute(SCHEMA_THREE_HISTORY).expect("schema three history");
    drop(connection);
    let mut corpus_store = AdvisoryStore::open(dir.path()).expect("migrate schema three");
    let mut state =
        store::advisory::StateConnection::open(&dir.path().join("state.sqlite3")).expect("state");
    corpus_store.update_pointer(&mut state, FETCHED_AT).expect("pointer");
    let findings = corpus_store
        .lookup(&mut state, Ecosystem::CratesIo, NORMALIZED_NAME, FETCHED_AT)
        .expect("migrated advisory lookup");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].identifier.primary, ADVISORY_IDENTIFIER);
    assert_eq!(findings[0].affected_ranges.len(), 2);
    assert_eq!(findings[0].fixed_versions, vec!["2.0.0", "3.0.0"]);
    assert_eq!(findings[0].affected_versions, vec!["1.0.0"]);
    let markers = corpus_store
        .rejected_identifiers(&mut state, Ecosystem::CratesIo, NORMALIZED_NAME, FETCHED_AT)
        .expect("migrated marker lookup");
    assert_eq!(markers, vec![MARKER_IDENTIFIER.to_owned()]);
}

fn schema_three_corpus() -> (TempDir, SqliteConnection) {
    use diesel::connection::SimpleConnection;
    const SCHEMA_THREE_HISTORY: &str = "CREATE TABLE __diesel_schema_migrations (version VARCHAR(50) PRIMARY KEY NOT NULL, run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP); INSERT INTO __diesel_schema_migrations (version) VALUES ('00000000000001'), ('00000000000002'), ('00000000000003');";
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join(ADVISORY_DATABASE_FILE_NAME);
    let mut connection =
        SqliteConnection::establish(path.to_str().expect("path")).expect("database");
    connection
        .batch_execute(include_str!("../migrations_advisory/00000000000001_corpus/up.sql"))
        .expect("schema one");
    connection
        .batch_execute(include_str!("../migrations_advisory/00000000000002_osv_ranges/up.sql"))
        .expect("schema two");
    connection
        .batch_execute(include_str!(
            "../migrations_advisory/00000000000003_rejected_packages/up.sql"
        ))
        .expect("schema three");
    connection.batch_execute(SCHEMA_THREE_HISTORY).expect("history");
    (dir, connection)
}

#[test]
fn normalized_name_migration_deduplicates_full_range_payload() {
    use diesel::connection::SimpleConnection;
    const ROWS: &str = r#"INSERT INTO sync_provenance (ecosystem, revision, fetched_at) VALUES ('cratesIo', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1000000);
INSERT INTO advisories (ecosystem, identifier, summary, severity_json, links_json, source_licence, withdrawn) VALUES ('cratesIo', 'GHSA-duplicate', 'duplicate', '{"kind":"unavailable"}', '[]', 'CC0-1.0', 0);
INSERT INTO affected_packages (ecosystem, identifier, name, fixed_versions_json, affected_versions_json) VALUES ('cratesIo', 'GHSA-duplicate', 'mixed_name', '[]', '[]'), ('cratesIo', 'GHSA-duplicate', 'mixed-name', '[]', '[]');
INSERT INTO affected_ranges (ecosystem, identifier, name, ordinal, introduced, fixed, kind, last_affected, range_limit) VALUES ('cratesIo', 'GHSA-duplicate', 'mixed_name', 0, '0', '1.0.0', '"semver"', NULL, NULL), ('cratesIo', 'GHSA-duplicate', 'mixed-name', 0, '0', '1.0.0', '"semver"', NULL, NULL), ('cratesIo', 'GHSA-duplicate', 'mixed-name', 1, '0', '2.0.0', '"semver"', NULL, NULL);"#;
    let (dir, mut connection) = schema_three_corpus();
    connection.batch_execute(ROWS).expect("schema three rows");
    drop(connection);
    let mut corpus_store = AdvisoryStore::open(dir.path()).expect("migrate schema three");
    let mut state =
        store::advisory::StateConnection::open(&dir.path().join("state.sqlite3")).expect("state");
    corpus_store.update_pointer(&mut state, FETCHED_AT).expect("pointer");
    let findings = corpus_store
        .lookup(&mut state, Ecosystem::CratesIo, "mixed-name", FETCHED_AT)
        .expect("deduplicated lookup");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].affected_ranges.len(), 2);
    assert_eq!(findings[0].affected_ranges[0].fixed.as_deref(), Some("1.0.0"));
    assert_eq!(findings[0].affected_ranges[1].fixed.as_deref(), Some("2.0.0"));
}

#[test]
fn normalized_name_migration_invalidates_over_limit_ecosystem_for_refetch() {
    use diesel::connection::SimpleConnection;
    const RANGES_PER_SPELLING: usize = 130;
    const SEEDED_COUNTS: [(&str, i64); 5] = [
        ("sync_provenance", 1),
        ("advisories", 1),
        ("affected_packages", 2),
        ("affected_ranges", (RANGES_PER_SPELLING * 2) as i64),
        ("rejected_packages", 1),
    ];
    const ROWS: &str = r#"INSERT INTO sync_provenance (ecosystem, revision, fetched_at) VALUES ('cratesIo', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1000000);
INSERT INTO advisories (ecosystem, identifier, summary, severity_json, links_json, source_licence, withdrawn) VALUES ('cratesIo', 'GHSA-over-limit', 'over limit', '{"kind":"unavailable"}', '[]', 'CC0-1.0', 0);
INSERT INTO affected_packages (ecosystem, identifier, name, fixed_versions_json, affected_versions_json) VALUES ('cratesIo', 'GHSA-over-limit', 'mixed_name', '[]', '[]'), ('cratesIo', 'GHSA-over-limit', 'mixed-name', '[]', '[]');
INSERT INTO rejected_packages (ecosystem, name, identifier, reason_code) VALUES ('cratesIo', 'mixed_name', 'GHSA-over-limit', 'advisoryRecordInvalid');"#;
    let (dir, mut connection) = schema_three_corpus();
    connection.batch_execute(ROWS).expect("schema three rows");
    for (name, offset) in [("mixed_name", 0), ("mixed-name", RANGES_PER_SPELLING)] {
        connection
            .batch_execute(&format!(
                "WITH RECURSIVE sequence(ordinal) AS (VALUES (0) UNION ALL SELECT ordinal + 1 FROM sequence WHERE ordinal + 1 < {RANGES_PER_SPELLING}) INSERT INTO affected_ranges (ecosystem, identifier, name, ordinal, introduced, fixed, kind, last_affected, range_limit) SELECT 'cratesIo', 'GHSA-over-limit', '{name}', ordinal, CAST(ordinal + {offset} AS TEXT), NULL, '\"semver\"', NULL, NULL FROM sequence;"
            ))
            .expect("range rows");
    }
    for (table, expected) in SEEDED_COUNTS {
        let count = diesel::sql_query(format!("SELECT count(*) AS value FROM {table}"))
            .get_result::<MarkerCount>(&mut connection)
            .expect("seeded ecosystem")
            .value;
        assert_eq!(count, expected, "{table}");
    }
    drop(connection);
    let mut corpus_store = AdvisoryStore::open(dir.path()).expect("migrate schema three");
    assert_eq!(
        corpus_store.provenance(Ecosystem::CratesIo, FETCHED_AT).expect("provenance").freshness,
        AdvisoryFreshness::Absent
    );
    let path = dir.path().join(ADVISORY_DATABASE_FILE_NAME);
    let mut connection =
        SqliteConnection::establish(path.to_str().expect("path")).expect("database");
    for (table, _) in SEEDED_COUNTS {
        let count = diesel::sql_query(format!("SELECT count(*) AS value FROM {table}"))
            .get_result::<MarkerCount>(&mut connection)
            .expect("cleared ecosystem")
            .value;
        assert_eq!(count, 0, "{table}");
    }
}

#[test]
fn normalized_name_migration_down_clears_derived_corpus() {
    use diesel::connection::SimpleConnection;
    const SEEDED_TABLES: [&str; 5] = [
        "sync_provenance",
        "advisories",
        "affected_packages",
        "affected_ranges",
        "rejected_packages",
    ];
    const SEEDED_ROWS_PER_TABLE: i64 = 1;
    const ROWS: &str = r#"INSERT INTO sync_provenance (ecosystem, revision, fetched_at) VALUES ('npm', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa', 1000000);
INSERT INTO advisories (ecosystem, identifier, summary, severity_json, links_json, source_licence, withdrawn) VALUES ('npm', 'GHSA-down', 'down', '{"kind":"unavailable"}', '[]', 'CC0-1.0', 0);
INSERT INTO affected_packages (ecosystem, identifier, name, fixed_versions_json, affected_versions_json) VALUES ('npm', 'GHSA-down', 'PACKAGE', '[]', '[]');
INSERT INTO affected_ranges (ecosystem, identifier, name, ordinal, introduced, fixed, kind, last_affected, range_limit) VALUES ('npm', 'GHSA-down', 'PACKAGE', 0, '0', '1.0.0', '"semver"', NULL, NULL);
INSERT INTO rejected_packages (ecosystem, name, identifier, reason_code) VALUES ('npm', 'PACKAGE', 'OSV-down', 'advisoryRecordInvalid');"#;
    let (_dir, mut connection) = schema_three_corpus();
    connection.batch_execute(ROWS).expect("schema three rows");
    connection
        .batch_execute(include_str!(
            "../migrations_advisory/00000000000004_normalized_package_names/up.sql"
        ))
        .expect("up normalized names");
    for table in SEEDED_TABLES {
        let count = diesel::sql_query(format!("SELECT count(*) AS value FROM {table}"))
            .get_result::<MarkerCount>(&mut connection)
            .expect("seeded corpus")
            .value;
        assert_eq!(count, SEEDED_ROWS_PER_TABLE, "{table}");
    }
    connection
        .batch_execute(include_str!(
            "../migrations_advisory/00000000000004_normalized_package_names/down.sql"
        ))
        .expect("down normalized names");
    for table in SEEDED_TABLES {
        let count = diesel::sql_query(format!("SELECT count(*) AS value FROM {table}"))
            .get_result::<MarkerCount>(&mut connection)
            .expect("cleared corpus")
            .value;
        assert_eq!(count, 0, "{table}");
    }
    let normalized_columns = diesel::sql_query("SELECT count(*) AS value FROM pragma_table_info('affected_packages') WHERE name = 'normalized_name'")
        .get_result::<MarkerCount>(&mut connection)
        .expect("old schema")
        .value;
    assert_eq!(normalized_columns, 0);
}

#[derive(diesel::QueryableByName)]
struct MarkerCount {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    value: i64,
}
