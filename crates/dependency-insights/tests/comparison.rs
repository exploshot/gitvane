use dependency_insights::cargo::{CargoAnalysisInput, CargoLockfile, analyze_cargo};
use dependency_insights::compare::{OrderedFindingKeys, compare_dependencies_with};
use std::cmp::Ordering;
use std::sync::atomic::{AtomicUsize, Ordering as AtomicOrdering};

static KEY_COMPARISONS: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone)]
struct CountedKey(usize);

impl PartialEq for CountedKey {
    fn eq(&self, other: &Self) -> bool {
        KEY_COMPARISONS.fetch_add(1, AtomicOrdering::Relaxed);
        self.0 == other.0
    }
}

impl Eq for CountedKey {}

impl Ord for CountedKey {
    fn cmp(&self, other: &Self) -> Ordering {
        KEY_COMPARISONS.fetch_add(1, AtomicOrdering::Relaxed);
        self.0.cmp(&other.0)
    }
}

impl PartialOrd for CountedKey {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[test]
fn finding_key_lookup_bounds_duplicate_comparisons() {
    const UNIQUE_KEYS: usize = 256;
    const COMPARISON_LIMIT: usize = 20_000;
    let mut keys = OrderedFindingKeys::default();
    KEY_COMPARISONS.store(0, AtomicOrdering::Relaxed);
    for value in 0..UNIQUE_KEYS {
        let key = CountedKey(value);
        assert!(!keys.contains(&key));
        keys.insert(key);
    }
    for value in 0..UNIQUE_KEYS {
        assert!(keys.contains(&CountedKey(value)));
    }
    assert!(KEY_COMPARISONS.load(AtomicOrdering::Relaxed) < COMPARISON_LIMIT);
}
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
    let mut rows = analyze_cargo(CargoAnalysisInput {
        manifest_path: "Cargo.toml",
        manifest_text: &manifest,
        workspace_root: "",
        workspace_manifest: None,
        lockfile: Some(CargoLockfile { path: "Cargo.lock", text: &lock }),
    })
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
fn added_and_removed_dependencies_are_classified_explicitly() {
    let base =
        match_insight(&dependency("removed", BASE_VERSION), &[], &provenance()).expect("base");
    let head = match_insight(&dependency("added", BASE_VERSION), &[], &provenance()).expect("head");
    let result = compare_dependencies(&[base], &[head]).expect("compare");
    assert!(result.added.len() + result.removed.len() >= 2);
    assert_eq!(result.added[0].name, "added");
    assert_eq!(result.removed[0].name, "removed");
    assert!(result.fixed.is_empty());
    assert!(result.introduced.is_empty());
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
fn unrelated_incomparable_dependency_does_not_suppress_fixed_advisory() {
    let records = [finding(FIXED_ID, "0", Some(HEAD_VERSION))];
    let fixed_base = matched(BASE_VERSION, &records);
    let fixed_head = matched(HEAD_VERSION, &records);
    let mut unrelated = match_insight(&dependency("unrelated", BASE_VERSION), &[], &provenance())
        .expect("unrelated dependency");
    unrelated.resolution_state = ResolutionState::Unresolved;
    let base = [fixed_base, unrelated.clone()];
    let head = [fixed_head, unrelated];

    let result = compare_dependencies(&base, &head).expect("compare");

    assert!(!result.incomparable.is_empty());
    assert_eq!(result.fixed.len(), 1);
    assert_eq!(result.fixed[0].primary, FIXED_ID);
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
fn withdrawn_advisory_is_excluded_from_findings() {
    let mut withdrawn = finding(FIXED_ID, "0", None);
    assert!(!matched(BASE_VERSION, std::slice::from_ref(&withdrawn)).findings.is_empty());
    withdrawn.withdrawn = true;
    let result = matched(BASE_VERSION, &[withdrawn]);
    assert_eq!(result.status, DependencyInsightStatus::Clear);
    assert!(result.findings.is_empty());
}

#[test]
fn advisory_without_severity_or_fix_renders_unknown_fields() {
    let result = matched(BASE_VERSION, &[finding(UNCHANGED_ID, "0", None)]);
    assert!(!result.findings.is_empty());
    assert_eq!(result.status, DependencyInsightStatus::Vulnerable);
    assert_eq!(result.findings[0].severity, AdvisorySeverity::Unavailable);
    assert!(result.findings[0].fixed_versions.is_empty());
    assert_eq!(result.findings[0].affected_ranges[0].fixed, None);
    assert_eq!(result.releases.state, ReleaseState::Unknown);
}

#[test]
fn both_sides_report_the_same_bundle_revision() {
    let dir = tempfile::tempdir().expect("directory");
    let mut corpus = AdvisoryStore::open(dir.path()).expect("corpus");
    let digest = provenance().bundle_revision_sha256.expect("digest");
    corpus
        .replace_ecosystem(
            Ecosystem::CratesIo,
            &digest,
            NOW,
            [Ok(AdvisoryPackage {
                name: PACKAGE.into(),
                finding: finding(FIXED_ID, "0", Some(HEAD_VERSION)),
            })],
            &[],
        )
        .expect("install");
    corpus.update_pointer(NOW).expect("publish");
    let (base, head) = match_pair(
        &mut corpus,
        &[dependency(PACKAGE, BASE_VERSION)],
        &[dependency(PACKAGE, HEAD_VERSION)],
        NOW,
    )
    .expect("match pair");
    assert!(base.len() + head.len() >= 2);
    assert_eq!(base[0].provenance, head[0].provenance);
    assert_eq!(base[0].provenance.bundle_revision_sha256.as_deref(), Some(digest.as_str()));
    let result = compare_dependencies(&base, &head).expect("compare pinned");
    assert!(!result.fixed.is_empty());
    assert_eq!(result.fixed[0].primary, FIXED_ID);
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
    for source in PACKAGE_SOURCES {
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
fn matching_rejects_oversized_evidence_and_inverted_ranges() {
    let input = dependency(PACKAGE, BASE_VERSION);
    assert_eq!(
        match_insight(&input, &[], &provenance()).expect("baseline").status,
        DependencyInsightStatus::Clear
    );
    let records = vec![finding(FIXED_ID, "0", None); MAX_ADVISORY_FINDINGS + 1];
    match_insight(&input, &records, &provenance()).expect_err("finding count cap");
    let inverted = finding(FIXED_ID, HEAD_VERSION, Some(BASE_VERSION));
    assert_rejected(&input, inverted, FIXED_ID);
    let mut oversized = finding(FIXED_ID, "0", None);
    oversized.identifier.aliases = vec!["CVE-fixture".into(); MAX_ADVISORY_ALIASES + 1];
    match_insight(&input, &[oversized], &provenance()).expect_err("alias count cap");
    let mut bad_provenance = provenance();
    bad_provenance.bundle_revision_sha256 = None;
    match_insight(&input, &[], &bad_provenance)
        .expect_err("freshness alone cannot establish coverage");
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
fn limit_ranges_exclude_the_endpoint_without_claiming_a_fix() {
    let mut advisory = finding(UNCHANGED_ID, BASE_VERSION, None);
    advisory.affected_ranges[0].limit = Some(HEAD_VERSION.into());
    let before = matched(BASE_VERSION, std::slice::from_ref(&advisory));
    assert!(!before.findings.is_empty());
    assert!(before.findings[0].fixed_versions.is_empty());
    assert_eq!(
        matched(HEAD_VERSION, std::slice::from_ref(&advisory)).status,
        DependencyInsightStatus::Clear
    );
    advisory.affected_ranges[0].limit = Some("*".into());
    assert_eq!(matched(HEAD_VERSION, &[advisory]).status, DependencyInsightStatus::Vulnerable);
}

#[test]
fn limits_at_or_before_introduced_leave_the_interval_empty() {
    let input = dependency(PACKAGE, BASE_VERSION);
    let mut advisory = finding(UNCHANGED_ID, HEAD_VERSION, None);
    for limit in [BASE_VERSION, HEAD_VERSION] {
        advisory.affected_ranges[0].limit = Some(limit.into());
        let result = match_insight(&input, std::slice::from_ref(&advisory), &provenance())
            .expect("empty interval");
        assert_eq!(result.status, DependencyInsightStatus::Clear);
        assert!(result.findings.is_empty());
    }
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
fn range_endpoints_preserve_prerelease_order_and_ignore_build_metadata() {
    let mut advisory = finding(UNCHANGED_ID, "1.0.0-alpha", None);
    advisory.affected_ranges[0].kind = AdvisoryRangeKind::Ecosystem;
    advisory.affected_ranges[0].last_affected = Some("1.0.0+publisher".into());
    let result = matched("1.0.0+installed", std::slice::from_ref(&advisory));
    assert!(!result.findings.is_empty());
    assert_eq!(result.status, DependencyInsightStatus::Vulnerable);
    assert_eq!(
        matched("1.0.0-beta", std::slice::from_ref(&advisory)).status,
        DependencyInsightStatus::Vulnerable
    );
    advisory.affected_ranges[0].limit = Some("1.0.0".into());
    assert_eq!(matched("1.0.0+installed", &[advisory]).status, DependencyInsightStatus::Clear);
}

#[test]
fn ecosystem_two_part_endpoints_match_all_boundaries() {
    let mut advisory = finding(UNCHANGED_ID, "0.61", Some("0.63"));
    advisory.affected_ranges[0].kind = AdvisoryRangeKind::Ecosystem;
    advisory.fixed_versions = vec!["0.63.0".into()];
    assert_eq!(
        matched("0.60.0", std::slice::from_ref(&advisory)).status,
        DependencyInsightStatus::Clear
    );
    assert_eq!(
        matched("0.62.0", std::slice::from_ref(&advisory)).status,
        DependencyInsightStatus::Vulnerable
    );
    assert_eq!(
        matched("0.63.0", std::slice::from_ref(&advisory)).status,
        DependencyInsightStatus::Clear
    );
    advisory.affected_ranges[0].fixed = None;
    advisory.affected_ranges[0].last_affected = Some("0.62".into());
    advisory.fixed_versions.clear();
    assert_eq!(
        matched("0.62.0", std::slice::from_ref(&advisory)).status,
        DependencyInsightStatus::Vulnerable
    );
    advisory.affected_ranges[0].limit = Some("0.62".into());
    assert_eq!(
        matched("0.62.0", std::slice::from_ref(&advisory)).status,
        DependencyInsightStatus::Clear
    );
    advisory.affected_ranges.clear();
    advisory.affected_versions = vec!["0.20".into()];
    assert_eq!(
        matched("0.20.0", std::slice::from_ref(&advisory)).status,
        DependencyInsightStatus::Vulnerable
    );
    assert_eq!(matched("0.20.1", &[advisory]).status, DependencyInsightStatus::Clear);
}

#[test]
fn invalid_last_affected_and_oversized_exact_versions_are_refused() {
    let mut advisory = finding(UNCHANGED_ID, HEAD_VERSION, None);
    advisory.affected_ranges[0].last_affected = Some(BASE_VERSION.into());
    assert_rejected(&dependency(PACKAGE, BASE_VERSION), advisory.clone(), UNCHANGED_ID);
    advisory.affected_ranges[0].last_affected = Some(HEAD_VERSION.into());
    assert!(!matched(HEAD_VERSION, std::slice::from_ref(&advisory)).findings.is_empty());
    advisory.affected_versions = vec![BASE_VERSION.into(); MAX_ADVISORY_AFFECTED_VERSIONS + 1];
    match_insight(&dependency(PACKAGE, BASE_VERSION), &[advisory], &provenance())
        .expect_err("exact version population bound");
}

#[test]
fn exact_selector_distinguishes_manifest_workspace_source_alias_and_version() {
    use dependency_insights::selection::select;
    let selected = dependency(PACKAGE, BASE_VERSION);
    let mut rows = vec![selected.clone(), dependency(PACKAGE, HEAD_VERSION)];
    let mut other = selected.clone();
    other.identity.manifest_path = "member/Cargo.toml".to_owned();
    rows.push(other);
    let mut other = selected.clone();
    other.identity.workspace_root = "workspace".to_owned();
    rows.push(other);
    let mut other = selected.clone();
    other.identity.source = PackageSource::PrivateRegistry;
    rows.push(other);
    let mut other = selected.clone();
    other.identity.alias_of = Some("renamed".to_owned());
    rows.push(other);
    assert!(rows.len() >= 6);
    for row in &rows {
        let selector = DependencyInsightSelector {
            identity: row.identity.clone(),
            version: row.resolved.as_ref().map(|resolved| resolved.version.clone()),
        };
        assert_eq!(select(rows.clone(), &selector).expect("exact selected row"), *row);
    }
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
fn mixed_ecosystem_bundles_remain_distinct_on_both_comparison_sides() {
    let records = [finding(FIXED_ID, "0", Some(HEAD_VERSION))];
    let cargo_base = matched(BASE_VERSION, &records);
    let cargo_head = matched(HEAD_VERSION, &records);
    let mut npm_base = cargo_base.clone();
    npm_base.identity.ecosystem = Ecosystem::Npm;
    npm_base.provenance.bundle_revision_sha256 =
        Some("b".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH));
    let mut npm_head = cargo_head.clone();
    npm_head.identity = npm_base.identity.clone();
    npm_head.provenance = npm_base.provenance.clone();
    let base = vec![cargo_base, npm_base];
    let head = vec![cargo_head, npm_head];
    let result = compare_dependencies(&base, &head).expect("mixed ecosystem comparison");
    assert!(result.base_provenance.len() >= 2);
    assert!(result.head_provenance.len() >= 2);
    assert_eq!(result.base_provenance, result.head_provenance);
    for row in base.iter().chain(&head) {
        assert!(result.base_provenance.contains(&AdvisoryBundleProvenance {
            ecosystem: row.identity.ecosystem,
            provenance: row.provenance.clone(),
        }));
    }
    assert!(result.incomparable.is_empty());
    assert_eq!(result.fixed[0].primary, FIXED_ID);
}

#[test]
fn comparison_preserves_mismatched_and_unavailable_side_evidence_without_a_false_fix() {
    let base = matched(BASE_VERSION, &[finding(FIXED_ID, "0", Some(HEAD_VERSION))]);
    let mut head = matched(HEAD_VERSION, &[]);
    head.provenance.bundle_revision_sha256 = Some("b".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH));
    let mut checked = 0;
    for freshness in [
        AdvisoryFreshness::Fresh,
        AdvisoryFreshness::Stale,
        AdvisoryFreshness::Absent,
        AdvisoryFreshness::Invalid,
    ] {
        head.provenance.freshness = freshness;
        let result = compare_dependencies(std::slice::from_ref(&base), std::slice::from_ref(&head))
            .expect("different evidence");
        assert!(!result.base_provenance.is_empty());
        assert!(!result.head_provenance.is_empty());
        assert_eq!(result.base_provenance[0].provenance, base.provenance);
        assert_eq!(result.head_provenance[0].provenance, head.provenance);
        assert!(!result.incomparable.is_empty());
        assert!(result.fixed.is_empty());
        checked += 1;
    }
    assert!(checked >= 4);
}

#[test]
fn bundle_provenance_is_deduplicated_bounded_and_empty_sides_remain_empty() {
    use dependency_insights::matcher::bundle_provenance;
    let row = matched(BASE_VERSION, &[]);
    let mut other = row.clone();
    other.provenance.fetched_at_millis = Some(NOW + 1);
    let rows = vec![row.clone(), other.clone(), row.clone()];
    let bundles = bundle_provenance(&rows).expect("collect");
    assert!(bundles.len() >= 2);
    assert_eq!(bundles.len(), 2);
    assert_eq!(bundles[0].provenance, row.provenance);
    assert_eq!(bundles[1].provenance, other.provenance);
    bundle_provenance(&vec![row.clone(); MAX_DEPENDENCY_INSIGHTS + 1]).expect_err("population cap");
    let mut oversized = row.clone();
    oversized.provenance.bundle_revision_sha256 =
        Some("a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH + 1));
    bundle_provenance(&[oversized]).expect_err("digest size cap");
    let result = compare_dependencies(&[], &[row]).expect("added only");
    assert!(!result.added.is_empty());
    assert!(result.base_provenance.is_empty());
    assert_eq!(result.head_provenance.len(), 1);
}

#[test]
fn exact_advisory_versions_match_semver_precedence_and_npm_prefixes() {
    const MIN_MATCHED_EXACT_CASES: usize = 3;
    let mut matched_cases = 0;
    for (ecosystem, exact) in [
        (Ecosystem::CratesIo, "1.0.0+build.5"),
        (Ecosystem::Npm, "1.0.0+build.5"),
        (Ecosystem::Npm, "v1.0.0"),
    ] {
        let mut row = dependency(PACKAGE, BASE_VERSION);
        row.identity.ecosystem = ecosystem;
        let mut record = finding(FIXED_ID, "0", None);
        record.affected_ranges.clear();
        record.affected_versions = vec![exact.to_owned()];
        let result = match_insight(&row, &[record], &provenance()).expect("exact version");
        assert_eq!(result.status, DependencyInsightStatus::Vulnerable);
        matched_cases += result.findings.len();
    }
    assert!(matched_cases >= MIN_MATCHED_EXACT_CASES);
}

#[test]
fn invalid_exact_advisory_version_is_refused_instead_of_clear() {
    let mut record = finding(FIXED_ID, "0", None);
    record.affected_ranges.clear();
    record.affected_versions = vec!["not-a-version".to_owned()];
    assert_rejected(&dependency(PACKAGE, BASE_VERSION), record, FIXED_ID);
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
        &mut corpus,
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
fn rejected_package_marker_fails_unresolved_registry_dependency() {
    let dir = tempfile::tempdir().expect("directory");
    let mut corpus = AdvisoryStore::open(dir.path()).expect("corpus");
    let digest = provenance().bundle_revision_sha256.expect("digest");
    let rejected_name = "only-rejected";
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
    let mut rejected = dependency(rejected_name, BASE_VERSION);
    rejected.resolved = None;
    rejected.resolution_state = ResolutionState::Unresolved;
    let mut unrelated = dependency("unrelated", BASE_VERSION);
    unrelated.resolved = None;
    unrelated.resolution_state = ResolutionState::Unresolved;
    let (base, head) =
        match_pair(&mut corpus, &[rejected], &[unrelated], NOW).expect("match unresolved pair");
    assert_eq!(base.len(), 1);
    assert_eq!(head.len(), 1);
    assert_eq!(base[0].status, DependencyInsightStatus::Failed);
    assert_eq!(
        base[0].failure_reason,
        Some(shared_types::DependencyInsightFailureReason::RejectedAdvisoryRecords {
            identifiers: vec![rejected_id.into()],
        }),
    );
    assert_eq!(head[0].status, DependencyInsightStatus::Unknown);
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
fn ngg_4159_aliased_records_with_different_licences_match_one_row() {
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
