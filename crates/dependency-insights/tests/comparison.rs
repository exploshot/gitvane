use dependency_insights::compare::compare_dependencies_with;

use dependency_insights::matcher::{match_insight, match_pair};
use dependency_insights::npm::{NpmLockfile, RegistryContext, RegistryProvenance, parse_manifest};
use shared_types::dependency_insights::*;
use store::advisory::{AdvisoryPackage, AdvisoryStore};

fn compare_dependencies(
    base: &[DependencyInsight],
    head: &[DependencyInsight],
) -> shared_errors::Result<DependencyComparison> {
    compare_dependencies_with(base, head, None)
}

const NOW: i64 = 1_000_000;
const BASE_VERSION: &str = "1.0.0";
const HEAD_VERSION: &str = "2.0.0";
const PACKAGE: &str = "example";
const FIXED_ID: &str = "GHSA-fixed";
const INTRODUCED_ID: &str = "GHSA-introduced";
const UNCHANGED_ID: &str = "GHSA-unchanged";

fn provenance() -> AdvisoryProvenance {
    AdvisoryProvenance {
        source: AdvisorySourceKind::OsvBulkExport,
        bundle_revision_sha256: Some("a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)),
        fetched_at_millis: Some(NOW),
        freshness: AdvisoryFreshness::Fresh,
    }
}

fn dependency(name: &str, version: &str) -> DependencyInsight {
    let manifest = format!(
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n[dependencies]\n{name} = \"={version}\"\n"
    );
    let lock = format!(
        "version = 3\n[[package]]\nname = \"demo\"\nversion = \"0.1.0\"\ndependencies = [\"{name}\"]\n[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\n"
    );
    let mut rows = dependency_insights::revision::analyze(
        &std::collections::BTreeMap::from([
            ("Cargo.toml".to_owned(), manifest.as_bytes().to_vec()),
            ("Cargo.lock".to_owned(), lock.as_bytes().to_vec()),
        ]),
        &[Ecosystem::CratesIo],
    )
    .and_then(dependency_insights::revision::reject_notices)
    .expect("parse cargo fixture");
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), 1);
    let row = rows.remove(0);
    assert_eq!(row.resolution_state, ResolutionState::Resolved);
    assert_eq!(row.resolved.as_ref().expect("resolved fixture").version, version);
    row
}

fn finding(id: &str, introduced: &str, fixed: Option<&str>) -> AdvisoryFinding {
    AdvisoryFinding {
        identifier: AdvisoryIdentifier::canonical(id, []),
        affected_versions: Vec::new(),
        affected_ranges: vec![AdvisoryVersionRange {
            kind: AdvisoryRangeKind::Semver,
            last_affected: None,
            limit: None,
            introduced: introduced.into(),
            fixed: fixed.map(str::to_owned),
        }],
        fixed_versions: fixed.into_iter().map(str::to_owned).collect(),
        severity: AdvisorySeverity::Unavailable,
        summary: "Fixture advisory".into(),
        links: Vec::new(),
        source_licence: "CC0-1.0".into(),
        withdrawn: false,
        notice: None,
    }
}

fn assert_rejected(input: &DependencyInsight, record: AdvisoryFinding, id: &str) {
    let result = match_insight(input, &[record], &provenance()).expect("row state");
    assert_eq!(result.status, DependencyInsightStatus::Failed);
    assert_eq!(
        result.failure_reason,
        Some(DependencyInsightFailureReason::RejectedAdvisoryRecords {
            identifiers: vec![id.to_owned()]
        })
    );
}

fn matched(version: &str, records: &[AdvisoryFinding]) -> DependencyInsight {
    match_insight(&dependency(PACKAGE, version), records, &provenance()).expect("match")
}

#[test]
fn introduced_fixed_and_unchanged_advisories_are_classified() {
    let records = vec![
        finding(FIXED_ID, "0", Some(HEAD_VERSION)),
        finding(INTRODUCED_ID, HEAD_VERSION, None),
        finding(UNCHANGED_ID, "0", None),
    ];
    let base = matched(BASE_VERSION, &records);
    let head = matched(HEAD_VERSION, &records);
    assert!(base.findings.len() >= 2);
    assert!(head.findings.len() >= 2);
    let result = compare_dependencies(&[base], &[head]).expect("compare");
    assert_eq!(result.fixed[0].primary, FIXED_ID);
    assert_eq!(result.introduced[0].primary, INTRODUCED_ID);
    assert_eq!(result.unchanged[0].primary, UNCHANGED_ID);
    assert_eq!(result.fixed.len() + result.introduced.len() + result.unchanged.len(), 3);
    assert!(result.incomparable.is_empty());
}

#[test]
fn unresolved_side_yields_unable_to_compare_not_fixed() {
    let base = matched(BASE_VERSION, &[finding(FIXED_ID, "0", Some(HEAD_VERSION))]);
    assert!(!base.findings.is_empty());
    let mut head = dependency(PACKAGE, HEAD_VERSION);
    head.resolved = None;
    head.resolution_state = ResolutionState::LockfileMissing;
    let head = match_insight(&head, &[], &provenance()).expect("unresolved");
    let result = compare_dependencies(&[base], &[head]).expect("compare");
    assert!(!result.incomparable.is_empty());
    assert_eq!(result.incomparable[0].name, PACKAGE);
    assert!(result.fixed.is_empty());
}

#[test]
fn aliased_advisories_are_deduplicated_across_ghsa_cve_rustsec() {
    let mut ghsa = finding("GHSA-example", "0", None);
    ghsa.identifier.aliases.push("CVE-2026-1000".into());
    let mut rustsec = finding("RUSTSEC-2026-1000", "0", None);
    rustsec.identifier.aliases.push("CVE-2026-1000".into());
    let merged = matched(BASE_VERSION, &[rustsec.clone(), ghsa.clone()]);
    assert!(!merged.findings.is_empty());
    assert_eq!(merged.findings.len(), 1);
    assert_eq!(merged.findings[0].identifier.primary, "CVE-2026-1000");
    assert_eq!(merged.findings[0].identifier.aliases.len(), 2);
    let base = matched(BASE_VERSION, &[ghsa]);
    let head = matched(HEAD_VERSION, &[rustsec]);
    let result = compare_dependencies(&[base], &[head]).expect("aliases across sides");
    assert!(!result.unchanged.is_empty());
    assert_eq!(result.unchanged.len(), 1);
    assert!(result.fixed.is_empty());
    assert!(result.introduced.is_empty());
}

#[test]
fn aliased_advisories_keep_the_higher_rated_severity() {
    let rated = |vector: &str| AdvisorySeverity::Known {
        scale: AdvisorySeverityScale::Cvss3,
        vector: vector.to_owned(),
    };
    let high = rated("CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:H/A:H");
    let mut ghsa = finding("GHSA-example", "0", None);
    ghsa.identifier.aliases.push("CVE-2026-1000".into());
    let mut rustsec = finding("RUSTSEC-2026-1000", "0", None);
    rustsec.identifier.aliases.push("CVE-2026-1000".into());
    rustsec.severity = high.clone();
    let others =
        [AdvisorySeverity::Unavailable, rated("CVSS:3.1/AV:L/AC:H/PR:H/UI:R/S:U/C:L/I:N/A:N")];
    for other in others {
        ghsa.severity = other;
        let merged = matched(BASE_VERSION, &[rustsec.clone(), ghsa.clone()]);
        assert_eq!(merged.findings.len(), 1);
        assert_eq!(merged.findings[0].severity, high);
    }
}

#[test]
fn non_fresh_or_failed_evidence_never_becomes_clear() {
    let input = dependency(PACKAGE, BASE_VERSION);
    assert_eq!(matched(BASE_VERSION, &[]).status, DependencyInsightStatus::Clear);
    let mut checked = 0;
    for freshness in
        [AdvisoryFreshness::Absent, AdvisoryFreshness::Stale, AdvisoryFreshness::Invalid]
    {
        let mut evidence = provenance();
        evidence.freshness = freshness;
        assert_ne!(
            match_insight(&input, &[], &evidence).expect("uncertainty").status,
            DependencyInsightStatus::Clear
        );
        checked += 1;
    }
    for status in [
        DependencyInsightStatus::Failed,
        DependencyInsightStatus::Offline,
        DependencyInsightStatus::Stale,
        DependencyInsightStatus::Unsupported,
    ] {
        let mut input = input.clone();
        input.status = status;
        assert_eq!(
            match_insight(&input, &[], &provenance()).expect("preserved failure").status,
            status
        );
        checked += 1;
    }
    assert!(checked >= 7);
}

#[test]
fn npm_osv_boundaries_include_prereleases_and_ignore_build_metadata() {
    let manifest = br#"{"dependencies":{"example":"^1.0.0-beta.1"}}"#;
    let lock = br#"{"lockfileVersion":3,"packages":{"":{"dependencies":{"example":"^1.0.0-beta.1"}},"node_modules/example":{"version":"1.0.0-beta.2+build","resolved":"https://registry.npmjs.org/example/-/example-1.0.0.tgz"}}}"#;
    let registry =
        RegistryContext { default: RegistryProvenance::PublicNpm, ..RegistryContext::default() };
    let rows = parse_manifest(
        "package.json",
        manifest,
        Some(NpmLockfile { path: "package-lock.json", bytes: lock }),
        &registry,
    )
    .expect("npm fixture");
    assert!(!rows.is_empty());
    let record = finding(UNCHANGED_ID, "1.0.0-beta.1", Some("1.0.0-beta.3"));
    let matched = match_insight(&rows[0], &[record], &provenance()).expect("OSV prerelease");
    assert!(!matched.findings.is_empty());
    assert_eq!(matched.status, DependencyInsightStatus::Vulnerable);
    assert_eq!(matched.releases.state, ReleaseState::Unknown);
    let fixed = finding(FIXED_ID, "0", Some("1.0.0-beta.2+other"));
    assert_eq!(
        match_insight(&rows[0], &[fixed], &provenance()).expect("fixed boundary").status,
        DependencyInsightStatus::Clear
    );
}

#[test]
fn pnpm_packages_without_a_declared_registry_still_get_advisories() {
    let manifest = br#"{"dependencies":{"example":"^1.0.0"}}"#;
    let lock = b"lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      example:\n        specifier: ^1.0.0\n        version: 1.0.0\n";
    let rows = parse_manifest(
        "package.json",
        manifest,
        Some(NpmLockfile { path: "pnpm-lock.yaml", bytes: lock }),
        &RegistryContext::default(),
    )
    .expect("pnpm fixture");
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].identity.source.is_public_registry());
    let record = finding(UNCHANGED_ID, "0", Some("1.0.1"));
    let matched = match_insight(&rows[0], &[record], &provenance()).expect("local match");
    assert_eq!(matched.status, DependencyInsightStatus::Vulnerable);
    assert_eq!(matched.findings.len(), 1);
}

#[test]
fn a_pnpm_bump_to_a_vulnerable_version_is_introduced() {
    let records = [finding(INTRODUCED_ID, HEAD_VERSION, None)];
    let side = |version: &str| {
        let manifest = format!(r#"{{"dependencies":{{"{PACKAGE}":"{version}"}}}}"#);
        let lock = format!(
            "lockfileVersion: '9.0'\nimporters:\n  .:\n    dependencies:\n      {PACKAGE}:\n        specifier: {version}\n        version: {version}\n"
        );
        let rows = parse_manifest(
            "package.json",
            manifest.as_bytes(),
            Some(NpmLockfile { path: "pnpm-lock.yaml", bytes: lock.as_bytes() }),
            &RegistryContext::default(),
        )
        .expect("pnpm fixture");
        assert_eq!(rows.len(), 1);
        match_insight(&rows[0], &records, &provenance()).expect("local match")
    };
    let result =
        compare_dependencies(&[side(BASE_VERSION)], &[side(HEAD_VERSION)]).expect("pnpm compare");
    assert_eq!(result.introduced.len(), 1);
    assert_eq!(result.introduced[0].primary, INTRODUCED_ID);
    assert!(result.incomparable.is_empty());
}

#[test]
fn mismatched_revisions_and_duplicate_versions_cannot_report_false_fix() {
    let records = [finding(FIXED_ID, "0", Some(HEAD_VERSION))];
    let base = matched(BASE_VERSION, &records);
    let patched = matched(HEAD_VERSION, &records);
    let vulnerable = matched(BASE_VERSION, &records);
    let result = compare_dependencies(std::slice::from_ref(&base), &[patched.clone(), vulnerable])
        .expect("multiple versions");
    assert!(!result.unchanged.is_empty());
    assert!(result.fixed.is_empty());
    let mut mismatched = patched;
    mismatched.provenance.bundle_revision_sha256 =
        Some("b".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH));
    let result = compare_dependencies(&[base], &[mismatched]).expect("revision mismatch");
    assert!(!result.incomparable.is_empty());
    assert!(result.fixed.is_empty());
}

#[test]
fn private_sources_and_invalid_ranges_never_become_clear() {
    let mut input = dependency(PACKAGE, BASE_VERSION);
    let mut checked = 0;
    for source in [
        PackageSource::Git,
        PackageSource::Path,
        PackageSource::PrivateRegistry,
        PackageSource::Unsupported,
    ] {
        if source == PackageSource::Registry {
            continue;
        }
        input.identity.source = source;
        assert_eq!(
            match_insight(&input, &[], &provenance()).expect("private").status,
            DependencyInsightStatus::Unsupported
        );
        checked += 1;
    }
    assert!(checked >= 4);
    input.identity.source = PackageSource::Registry;
    let invalid = finding(FIXED_ID, ">=1 || <2", None);
    assert_rejected(&input, invalid, FIXED_ID);
    let mut empty = finding(FIXED_ID, "0", None);
    empty.affected_ranges.clear();
    assert_rejected(&input, empty, FIXED_ID);
}

#[test]
fn last_affected_ranges_include_the_endpoint_without_claiming_a_fix() {
    let mut advisory = finding(UNCHANGED_ID, BASE_VERSION, None);
    advisory.affected_ranges[0].last_affected = Some(HEAD_VERSION.into());
    let at_end = matched(HEAD_VERSION, std::slice::from_ref(&advisory));
    assert!(!at_end.findings.is_empty());
    assert_eq!(at_end.status, DependencyInsightStatus::Vulnerable);
    assert!(at_end.findings[0].fixed_versions.is_empty());
    assert_eq!(matched("2.0.1", &[advisory]).status, DependencyInsightStatus::Clear);
}

#[test]
fn exact_affected_versions_are_a_union_with_ranges() {
    let mut advisory = finding(UNCHANGED_ID, "0", Some(BASE_VERSION));
    advisory.affected_versions.push(HEAD_VERSION.into());
    let exact = matched(HEAD_VERSION, std::slice::from_ref(&advisory));
    assert!(!exact.findings.is_empty());
    assert_eq!(
        matched(BASE_VERSION, std::slice::from_ref(&advisory)).status,
        DependencyInsightStatus::Clear
    );
    advisory.affected_ranges.clear();
    assert_eq!(
        matched(HEAD_VERSION, std::slice::from_ref(&advisory)).status,
        DependencyInsightStatus::Vulnerable
    );
    assert_eq!(matched(BASE_VERSION, &[advisory]).status, DependencyInsightStatus::Clear);
}

#[test]
fn exact_selector_refuses_missing_duplicate_and_unresolved_version_matches() {
    use dependency_insights::selection::select;
    let resolved = dependency(PACKAGE, BASE_VERSION);
    let mut unresolved = resolved.clone();
    unresolved.resolved = None;
    unresolved.resolution_state = ResolutionState::Unresolved;
    let rows = vec![resolved.clone(), unresolved.clone()];
    assert!(rows.len() >= 2);
    let mut selector =
        DependencyInsightSelector { identity: resolved.identity.clone(), version: None };
    assert_eq!(select(rows.clone(), &selector).expect("null selects unresolved"), unresolved);
    selector.version = Some(HEAD_VERSION.to_owned());
    select(rows, &selector).expect_err("no exact version must not fall back");
    selector.version = Some(BASE_VERSION.to_owned());
    select(vec![resolved.clone(), resolved], &selector).expect_err("duplicate exact rows refused");
}

#[test]
fn rejected_package_marker_fails_only_its_dependency_with_osv_ids() {
    let dir = tempfile::tempdir().expect("directory");
    let mut corpus = AdvisoryStore::open(dir.path()).expect("corpus");
    let digest = provenance().bundle_revision_sha256.expect("digest");
    let rejected_name = "only-rejected";
    let clean_name = "unrelated";
    let rejected_id = "OSV-rejected";
    corpus
        .replace_ecosystem(
            Ecosystem::CratesIo,
            &digest,
            NOW,
            [Ok(AdvisoryPackage {
                name: PACKAGE.into(),
                finding: finding(FIXED_ID, "0", Some(HEAD_VERSION)),
            })],
            &[shared_types::RejectedAdvisoryPackage {
                ecosystem: Ecosystem::CratesIo,
                name: rejected_name.into(),
                identifier: rejected_id.into(),
                reason_code: shared_types::AdvisoryRejectionCode::AdvisoryRecordInvalid,
            }],
        )
        .expect("install");
    corpus.update_pointer(NOW).expect("publish");
    let (base, head) = match_pair(
        &corpus,
        &[dependency(rejected_name, BASE_VERSION)],
        &[dependency(clean_name, HEAD_VERSION)],
        NOW,
    )
    .expect("match pair");
    assert_eq!(base.len(), 1);
    assert_eq!(head.len(), 1);
    assert_eq!(base[0].status, DependencyInsightStatus::Failed);
    assert_eq!(
        base[0].failure_reason,
        Some(shared_types::DependencyInsightFailureReason::RejectedAdvisoryRecords {
            identifiers: vec![rejected_id.into()],
        }),
    );
    assert_eq!(head[0].status, DependencyInsightStatus::Clear);
    assert_eq!(head[0].failure_reason, None);
}

#[test]
fn rejected_range_shape_fails_only_its_record_and_keeps_the_valid_match() {
    let input = dependency(PACKAGE, BASE_VERSION);
    let valid = finding(FIXED_ID, "0", Some(HEAD_VERSION));
    let mut limited = finding(INTRODUCED_ID, "3.0.0", None);
    limited.affected_ranges[0].limit = Some(HEAD_VERSION.into());
    let mut broken = finding(UNCHANGED_ID, "0", None);
    broken.affected_ranges.clear();
    broken.affected_versions = vec!["1.2.3.4".into()];
    let result = match_insight(&input, &[valid, limited, broken], &provenance()).expect("row");
    assert_eq!(result.status, DependencyInsightStatus::Failed);
    assert_eq!(result.findings.len(), 1);
    assert_eq!(result.findings[0].identifier.primary, FIXED_ID);
    assert_eq!(
        result.failure_reason,
        Some(DependencyInsightFailureReason::RejectedAdvisoryRecords {
            identifiers: vec![UNCHANGED_ID.to_owned()]
        })
    );
}

#[test]
fn aliased_records_with_different_licences_match_one_row() {
    let mut ghsa = finding("GHSA-q7v9-x93c-xqv3", "1.3.0", Some("9.0.0"));
    ghsa.identifier.aliases = vec!["CVE-2026-115909".into(), "RUSTSEC-2026-0429".into()];
    ghsa.source_licence = "CC-BY-4.0 OR MIT".into();
    let mut rustsec = finding("RUSTSEC-2026-0429", "0.0.0-0", Some("9.0.0"));
    rustsec.identifier.aliases = vec!["CVE-2026-115909".into(), "GHSA-q7v9-x93c-xqv3".into()];
    let row = dependency("zip", "6.0.0");
    let matched = match_insight(&row, &[ghsa, rustsec], &provenance()).expect("zip row matches");
    assert_eq!(matched.status, DependencyInsightStatus::Vulnerable);
    assert!(!matched.findings.is_empty());
    assert_eq!(matched.findings.len(), 1);
    assert_eq!(matched.findings[0].source_licence, "(CC-BY-4.0 OR MIT) AND CC0-1.0");
    let report = dependency_insights::matcher::bundle_provenance(std::slice::from_ref(&matched))
        .expect("report provenance");
    assert!(!report.is_empty());
}
