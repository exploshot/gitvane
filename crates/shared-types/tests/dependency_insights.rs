use serde_json::json;
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, ADVISORY_FRESHNESS_HORIZON_HOURS, AdvisoryBundleProvenance,
    AdvisoryFinding, AdvisoryFreshness, AdvisoryIdentifier, AdvisoryProvenance, AdvisorySeverity,
    AdvisorySeverityScale, AdvisorySourceKind, AdvisoryVersionRange, AppSettings, ConstraintKind,
    DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES, DEFAULT_ADVISORY_SYNC_CADENCE_HOURS,
    DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DeclaredConstraint, DependencyAnalysisScope,
    DependencyIdentity, DependencyInsight, DependencyInsightReport, DependencyInsightSettings,
    DependencyInsightStatus, Ecosystem, MAX_ADVISORY_ALIASES, MAX_ADVISORY_ARCHIVE_ENTRY_BYTES,
    MAX_ADVISORY_BUNDLE_BYTES, MAX_ADVISORY_CORPUS_BYTES, MAX_ADVISORY_FINDINGS,
    MAX_ADVISORY_LINKS, MAX_ADVISORY_SUMMARY_BYTES, MAX_ADVISORY_SYNC_CADENCE_HOURS,
    MAX_DEPENDENCY_INSIGHTS, MAX_DEPENDENCY_NAME_BYTES, MAX_DEPENDENCY_PATH_BYTES,
    MAX_DEPENDENCY_VERSION_BYTES, MIN_ADVISORY_CORPUS_BYTES, MIN_ADVISORY_SYNC_CADENCE_HOURS,
    OSV_BULK_EXPORT_SOURCE_NAME, PackageSource, ReleaseAvailability, ReleaseState, ResolutionState,
    ResolvedVersion, SourceSpan, SurfaceDensity, TransmittablePackageName,
};

const PACKAGE_SOURCES: [PackageSource; 5] = [
    PackageSource::Registry,
    PackageSource::Git,
    PackageSource::Path,
    PackageSource::PrivateRegistry,
    PackageSource::Unsupported,
];

const DEPENDENCY_INSIGHTS_SOURCE: &str = include_str!("../src/dependency_insights.rs");
const MILLIS_PER_HOUR: i64 = 3_600 * 1_000;
const FETCHED_AT_MILLIS: i64 = 1_700_000_000_000;
const _: () = assert!(MIN_ADVISORY_CORPUS_BYTES < DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES);
const _: () = assert!(DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES < MAX_ADVISORY_CORPUS_BYTES);
const _: () = assert!(MAX_ADVISORY_BUNDLE_BYTES <= MAX_ADVISORY_CORPUS_BYTES);
const _: () = assert!(MAX_ADVISORY_ARCHIVE_ENTRY_BYTES < MAX_ADVISORY_BUNDLE_BYTES);
const _: () = assert!(MIN_ADVISORY_SYNC_CADENCE_HOURS < DEFAULT_ADVISORY_SYNC_CADENCE_HOURS);
const _: () = assert!(DEFAULT_ADVISORY_SYNC_CADENCE_HOURS < MAX_ADVISORY_SYNC_CADENCE_HOURS);
const _: () = assert!(MAX_DEPENDENCY_VERSION_BYTES < MAX_DEPENDENCY_NAME_BYTES);
const _: () = assert!(MAX_DEPENDENCY_NAME_BYTES < MAX_DEPENDENCY_PATH_BYTES);
const _: () = assert!(MAX_ADVISORY_LINKS < MAX_ADVISORY_ALIASES);
const _: () = assert!(MAX_ADVISORY_ALIASES < MAX_ADVISORY_FINDINGS);
const _: () = assert!(MAX_ADVISORY_SUMMARY_BYTES <= MAX_DEPENDENCY_PATH_BYTES);

fn source_variant_count(name: &str) -> usize {
    let parsed = syn::parse_file(DEPENDENCY_INSIGHTS_SOURCE).expect("valid shared-types source");
    let declared = parsed
        .items
        .iter()
        .find_map(|item| match item {
            syn::Item::Enum(item) if item.ident == name => Some(item),
            _ => None,
        })
        .expect("requested enum exists");
    let count = declared.variants.len();
    assert!(count > 0, "empty enum: {name}");
    count
}

fn registry_identity() -> DependencyIdentity {
    DependencyIdentity {
        ecosystem: Ecosystem::Npm,
        name: "left-pad".to_owned(),
        alias_of: None,
        source: PackageSource::Registry,
        version: None,
        manifest_path: "packages/app/package.json".to_owned(),
        workspace_root: "packages/app".to_owned(),
    }
}

fn sample_insight() -> DependencyInsight {
    DependencyInsight {
        identity: registry_identity(),
        declared: DeclaredConstraint {
            raw: "^1.3.0".to_owned(),
            span: Some(SourceSpan { byte_start: 42, byte_end: 48, line: 7, column: 5 }),
            kind: ConstraintKind::Caret,
            section: None,
        },
        resolved: Some(ResolvedVersion {
            version: "1.3.4".to_owned(),
            span: None,
            lockfile_path: "pnpm-lock.yaml".to_owned(),
        }),
        resolution_state: ResolutionState::Resolved,
        unsupported_reason: None,
        failure_reason: None,
        findings: vec![AdvisoryFinding {
            identifier: AdvisoryIdentifier::canonical(
                "GHSA-aaaa-bbbb-cccc",
                ["CVE-2024-0001".to_owned()],
            ),
            affected_versions: Vec::new(),
            affected_ranges: vec![AdvisoryVersionRange {
                kind: shared_types::AdvisoryRangeKind::Semver,
                last_affected: None,
                limit: None,
                introduced: "1.0.0".to_owned(),
                fixed: Some("1.3.5".to_owned()),
            }],
            fixed_versions: vec!["1.3.5".to_owned()],
            severity: AdvisorySeverity::Known {
                scale: AdvisorySeverityScale::Cvss3,
                vector: "CVSS:3.1/AV:N/AC:L/PR:N/UI:N/S:U/C:H/I:N/A:N".to_owned(),
            },
            summary: "Prototype pollution".to_owned(),
            links: vec!["https://osv.dev/vulnerability/GHSA-aaaa-bbbb-cccc".to_owned()],
            source_licence: "CC-BY-4.0".to_owned(),
            withdrawn: false,
            notice: None,
        }],
        releases: ReleaseAvailability {
            latest_within_constraint: Some("1.3.5".to_owned()),
            latest_stable_overall: Some("2.0.1".to_owned()),
            major_upgrade: true,
            state: ReleaseState::Known,
            latest_release_day: None,
            release_days: Default::default(),
            license: None,
        },
        provenance: AdvisoryProvenance {
            source: AdvisorySourceKind::OsvBulkExport,
            bundle_revision_sha256: Some("a".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)),
            fetched_at_millis: Some(FETCHED_AT_MILLIS),
            freshness: AdvisoryFreshness::Fresh,
        },
        status: DependencyInsightStatus::Vulnerable,
    }
}

fn rejection(error: Error) -> DependencyInsightsRejection {
    match error {
        Error::DependencyInsights { reason } => reason,
        other => panic!("expected a dependency insights refusal, got {other}"),
    }
}

#[test]
fn stored_settings_without_dependency_insights_decode_to_the_default() {
    let stored = json!({
        "general": { "restoreSessionOnLaunch": true },
        "appearance": { "density": "compact" },
    });
    let decoded = serde_json::from_value::<AppSettings>(stored).expect("decode older app settings");
    assert!(decoded.general.restore_session_on_launch);
    assert_eq!(decoded.appearance.density, SurfaceDensity::Compact);
    assert_eq!(decoded.dependency_insights, DependencyInsightSettings::default());

    let encoded = serde_json::to_value(AppSettings::default()).expect("serialize app settings");
    assert_eq!(encoded["dependencyInsights"]["networkMode"], json!("offline"));
    let all = json!(["npm", "cratesIo", "nuget", "pypi", "go", "maven", "conan", "vcpkg", "other"]);
    assert_eq!(encoded["dependencyInsights"]["enabledEcosystems"], all);

    let saved = |record| {
        serde_json::from_value::<DependencyInsightSettings>(record)
            .expect("decode saved settings")
            .enabled_ecosystems
    };
    assert_eq!(
        saved(json!({ "enabledEcosystems": ["npm"] })),
        [
            Ecosystem::Npm,
            Ecosystem::NuGet,
            Ecosystem::PyPi,
            Ecosystem::Go,
            Ecosystem::Maven,
            Ecosystem::Conan,
            Ecosystem::Vcpkg,
            Ecosystem::Other
        ]
    );
    assert_eq!(
        saved(json!({ "enabledEcosystems": ["npm"], "knownEcosystems": all })),
        [Ecosystem::Npm]
    );
}

#[test]
fn only_a_public_registry_dependency_yields_a_transmittable_name() {
    let identity = registry_identity();
    let transmittable = TransmittablePackageName::try_from_identity(&identity)
        .expect("a public registry name is transmittable");
    assert_eq!(transmittable.as_str(), identity.name);
    assert_eq!(
        serde_json::to_value(&transmittable).expect("serialize transmittable name"),
        json!("left-pad")
    );

    let withheld: Vec<PackageSource> =
        PACKAGE_SOURCES.into_iter().filter(|source| !source.is_public_registry()).collect();
    assert_eq!(PACKAGE_SOURCES.len(), source_variant_count("PackageSource"));
    assert_eq!(withheld.len(), source_variant_count("PackageSource") - 1);
    for source in withheld {
        let private = DependencyIdentity { source, ..registry_identity() };
        let error = TransmittablePackageName::try_from_identity(&private)
            .expect_err("a private source name is never transmittable");
        assert_eq!(
            rejection(error),
            DependencyInsightsRejection::PrivateSourceNotTransmittable {
                package_source: source.name().to_owned(),
            }
        );
    }
}

#[test]
fn a_report_round_trips_in_camel_case_and_refuses_snake_case_keys() {
    let report = DependencyInsightReport {
        schema_version: DEPENDENCY_INSIGHTS_SCHEMA_VERSION,
        scope: DependencyAnalysisScope {
            selection_id: "test-selection".to_owned(),
            generation: 1,
            head_revision: "d".repeat(40),
            base_revision: None,
            ecosystems: vec![Ecosystem::Npm],
        },
        insights: vec![sample_insight()],
        provenance: vec![AdvisoryBundleProvenance {
            ecosystem: Ecosystem::Npm,
            provenance: sample_insight().provenance,
        }],
        truncated: false,
    };
    assert!(report.insights.len() <= MAX_DEPENDENCY_INSIGHTS);

    let encoded = serde_json::to_value(&report).expect("serialize report");
    assert_eq!(encoded["schemaVersion"], json!(DEPENDENCY_INSIGHTS_SCHEMA_VERSION));
    assert_eq!(encoded["scope"]["headRevision"], json!(report.scope.head_revision));
    let insight = &encoded["insights"][0];
    assert_eq!(insight["identity"]["manifestPath"], json!("packages/app/package.json"));
    assert_eq!(insight["resolutionState"], json!("resolved"));
    assert_eq!(insight["declared"]["span"]["byteStart"], json!(42));
    assert_eq!(insight["releases"]["latestStableOverall"], json!("2.0.1"));
    assert_eq!(insight["findings"][0]["severity"]["kind"], json!("known"));
    assert_eq!(insight["findings"][0]["sourceLicence"], json!("CC-BY-4.0"));
    assert_eq!(insight["provenance"]["source"], json!(OSV_BULK_EXPORT_SOURCE_NAME));
    assert_eq!(encoded["provenance"][0]["provenance"]["freshness"], json!("fresh"));

    let decoded =
        serde_json::from_value::<DependencyInsightReport>(encoded).expect("decode report");
    assert_eq!(decoded, report);

    let snake_case = [
        json!({
            "ecosystem": "npm",
            "name": "left-pad",
            "alias_of": null,
            "source": "registry",
            "manifestPath": "package.json",
            "workspaceRoot": ".",
        }),
        json!({
            "ecosystem": "npm",
            "name": "left-pad",
            "aliasOf": null,
            "source": "registry",
            "manifest_path": "package.json",
            "workspaceRoot": ".",
        }),
    ];
    assert_eq!(snake_case.len(), 2);
    for value in snake_case {
        assert!(
            serde_json::from_value::<DependencyIdentity>(value).is_err(),
            "a snake_case key must not decode into the camelCase contract"
        );
    }
    assert!(
        serde_json::from_value::<AdvisorySeverity>(
            json!({ "kind": "known", "scale": "cvss3", "vector": "x", "extra": 1 })
        )
        .is_err()
    );
}

#[test]
fn provenance_freshness_is_absent_without_a_fetch_and_stale_past_the_horizon() {
    let never_fetched = AdvisoryProvenance::default();
    assert_eq!(never_fetched.freshness, AdvisoryFreshness::Absent);
    assert_eq!(
        never_fetched.freshness_at(FETCHED_AT_MILLIS, ADVISORY_FRESHNESS_HORIZON_HOURS),
        AdvisoryFreshness::Absent
    );

    let fetched = AdvisoryProvenance {
        bundle_revision_sha256: Some("b".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)),
        fetched_at_millis: Some(FETCHED_AT_MILLIS),
        ..AdvisoryProvenance::default()
    };
    let horizon_millis = i64::from(ADVISORY_FRESHNESS_HORIZON_HOURS) * MILLIS_PER_HOUR;
    assert_eq!(
        fetched.freshness_at(FETCHED_AT_MILLIS + horizon_millis, ADVISORY_FRESHNESS_HORIZON_HOURS),
        AdvisoryFreshness::Fresh
    );
    assert_eq!(
        fetched
            .freshness_at(FETCHED_AT_MILLIS + horizon_millis + 1, ADVISORY_FRESHNESS_HORIZON_HOURS),
        AdvisoryFreshness::Stale
    );
}

#[test]
fn provenance_freshness_is_invalid_when_fetched_at_is_in_the_future() {
    assert_eq!(source_variant_count("AdvisoryFreshness"), 4);

    let fetched_in_the_future = AdvisoryProvenance {
        bundle_revision_sha256: Some("c".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)),
        fetched_at_millis: Some(FETCHED_AT_MILLIS + 1),
        ..AdvisoryProvenance::default()
    };
    assert_eq!(
        fetched_in_the_future.freshness_at(FETCHED_AT_MILLIS, ADVISORY_FRESHNESS_HORIZON_HOURS),
        AdvisoryFreshness::Invalid
    );

    let fetched_now = AdvisoryProvenance {
        fetched_at_millis: Some(FETCHED_AT_MILLIS),
        ..AdvisoryProvenance::default()
    };
    assert_eq!(
        fetched_now.freshness_at(FETCHED_AT_MILLIS, ADVISORY_FRESHNESS_HORIZON_HOURS),
        AdvisoryFreshness::Fresh
    );
}

#[test]
fn full_selector_rejects_unbounded_and_escaping_paths() {
    let mut selector = shared_types::DependencyInsightSelector {
        identity: registry_identity(),
        version: Some("1.0.0".to_owned()),
    };
    selector.validated().expect("valid selector");
    let encoded = serde_json::to_value(&selector).expect("encode selector");
    assert_eq!(
        serde_json::from_value::<shared_types::DependencyInsightSelector>(encoded)
            .expect("decode selector"),
        selector
    );
    selector.identity.manifest_path = "../package.json".to_owned();
    selector.validated().expect_err("traversal refused");
    selector.identity = registry_identity();
    selector.identity.workspace_root = "/outside".to_owned();
    selector.validated().expect_err("absolute root refused");
    selector.identity = registry_identity();
    selector.version = Some("v".repeat(MAX_DEPENDENCY_VERSION_BYTES + 1));
    selector.validated().expect_err("version cap");
}
