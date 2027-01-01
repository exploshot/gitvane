use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, ADVISORY_FRESHNESS_HORIZON_HOURS, AdvisoryFinding,
    AdvisoryFreshness, AdvisoryIdentifier, AdvisorySeverity, AdvisoryVersionRange, Ecosystem,
    MAX_ADVISORY_LINKS, MAX_ADVISORY_SUMMARY_BYTES,
};
use store::advisory::{AdvisoryPackage, AdvisoryStore, MILLIS_PER_HOUR};
use tempfile::TempDir;

const FETCHED_AT: i64 = 1_000_000;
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
            notice: None,
        },
    }
}

fn corpus(count: usize, large: bool) -> impl Iterator<Item = Result<AdvisoryPackage>> {
    (0..count).map(move |index| Ok(package(index, large)))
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

fn lookup(
    store: &mut AdvisoryStore,
    ecosystem: Ecosystem,
    name: &str,
    now: i64,
) -> Result<Vec<AdvisoryFinding>> {
    store.update_pointer(now)?;
    store.reader(now)?.lookup(ecosystem, name)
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
    let before = store
        .reader(FETCHED_AT)
        .expect("reader")
        .lookup(Ecosystem::Npm, &package(0, false).name)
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
            .reader(FETCHED_AT + 1)
            .expect("reader")
            .lookup(Ecosystem::Npm, &package(0, false).name)
            .expect_err("stale pointer"),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::AdvisoryRecordInvalid { .. }
        }
    ));
    let after = lookup(&mut store, Ecosystem::Npm, &package(1, false).name, FETCHED_AT + 1)
        .expect("new lookup");
    assert!(!after.is_empty());
    assert_eq!(after[0], package(1, false).finding);
    store
        .replace_ecosystem(
            Ecosystem::CratesIo,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT + 2,
            corpus(1, false),
            &[],
        )
        .expect("simulate timestamp disagreement");
    store
        .reader(FETCHED_AT + 2)
        .expect("reader")
        .lookup(Ecosystem::Npm, &package(1, false).name)
        .expect_err("timestamp mismatch");
}

#[test]
fn a_corpus_in_a_moved_data_folder_still_answers() {
    let dir = TempDir::new().expect("tempdir");
    let before = dir.path().join("before");
    let after = dir.path().join("after");
    std::fs::create_dir(&before).expect("data folder");
    let mut store = AdvisoryStore::open(&before).expect("corpus");
    store
        .replace_ecosystem(
            Ecosystem::Npm,
            &revision(FIRST_DIGEST_BYTE),
            FETCHED_AT,
            corpus(1, false),
            &[],
        )
        .expect("corpus content");
    store.update_pointer(FETCHED_AT).expect("publish");
    drop(store);
    std::fs::rename(&before, &after).expect("move the data folder");
    let store = AdvisoryStore::open(&after).expect("moved corpus");
    let found = store
        .reader(FETCHED_AT)
        .expect("reader")
        .lookup(Ecosystem::Npm, &package(0, false).name)
        .expect("lookup after the move");
    assert_eq!(found, vec![package(0, false).finding]);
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
    store
        .replace_ecosystem(
            Ecosystem::NuGet,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT + 1,
            corpus(1, false),
            &[],
        )
        .expect("nuget");
    store
        .replace_ecosystem(
            Ecosystem::PyPi,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT + 1,
            corpus(1, false),
            &[],
        )
        .expect("pypi");
    store
        .replace_ecosystem(
            Ecosystem::Go,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT + 1,
            corpus(1, false),
            &[],
        )
        .expect("go");
    store
        .replace_ecosystem(
            Ecosystem::Maven,
            &revision(SECOND_DIGEST_BYTE),
            FETCHED_AT + 1,
            corpus(1, false),
            &[],
        )
        .expect("maven");
    let complete = store.status(FETCHED_AT + 1).expect("complete snapshot");
    assert!(complete.counts_by_ecosystem.len() >= 2);
    assert_eq!(complete.record_count, 9);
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
        let mut reader = corpus_store.reader(FETCHED_AT).expect("reader");
        let findings = reader.lookup(ecosystem, equivalent_name).expect("advisory lookup");
        assert_eq!(findings.len(), 1);
        let markers =
            reader.rejected_identifiers(ecosystem, equivalent_name).expect("marker lookup");
        assert_eq!(markers, vec!["OSV-rejected".to_owned()]);
        assert!(
            reader
                .rejected_identifiers(ecosystem, unrelated_name)
                .expect("unrelated marker lookup")
                .is_empty()
        );
    }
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
