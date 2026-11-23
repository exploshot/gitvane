use serde_json::json;
use shared_errors::{DependencyInsightsRejection, Error};
use shared_types::{
    ADVISORY_BUNDLE_DIGEST_HEX_LENGTH, ADVISORY_FRESHNESS_HORIZON_HOURS, AdvisoryBundleProvenance,
    AdvisoryCorpusStatus, AdvisoryCorpusSyncOutcome, AdvisoryFinding, AdvisoryFreshness,
    AdvisoryIdentifier, AdvisoryProvenance, AdvisorySeverity, AdvisorySeverityScale,
    AdvisorySourceKind, AdvisoryVersionRange, AppSettings, ConstraintKind, CorpusSyncFailure,
    CorpusSyncFailureReason, DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
    DEFAULT_ADVISORY_SYNC_CADENCE_HOURS, DEPENDENCY_CLEAR_STATUS_COPY, DEPENDENCY_ECOSYSTEM_COUNT,
    DEPENDENCY_ECOSYSTEMS, DEPENDENCY_INSIGHT_STATUS_COUNT, DEPENDENCY_INSIGHT_STATUSES,
    DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DeclaredConstraint, DependencyAnalysisScope,
    DependencyComparison, DependencyIdentity, DependencyInsight, DependencyInsightReport,
    DependencyInsightSettings, DependencyInsightStatus, Ecosystem, EcosystemAdvisoryCount,
    EcosystemCorpusStatus, MAX_ADVISORY_ALIASES, MAX_ADVISORY_ARCHIVE_ENTRY_BYTES,
    MAX_ADVISORY_BUNDLE_BYTES, MAX_ADVISORY_CORPUS_BYTES, MAX_ADVISORY_FINDINGS,
    MAX_ADVISORY_LINKS, MAX_ADVISORY_SUMMARY_BYTES, MAX_ADVISORY_SYNC_CADENCE_HOURS,
    MAX_DEPENDENCY_INSIGHTS, MAX_DEPENDENCY_NAME_BYTES, MAX_DEPENDENCY_PATH_BYTES,
    MAX_DEPENDENCY_VERSION_BYTES, MIN_ADVISORY_CORPUS_BYTES, MIN_ADVISORY_SYNC_CADENCE_HOURS,
    OSV_BULK_EXPORT_SOURCE_NAME, PACKAGE_SOURCE_COUNT, PACKAGE_SOURCES, PackageSource,
    ReleaseAvailability, ReleaseState, ResolutionState, ResolvedVersion, SourceSpan,
    SurfaceDensity, SyncAdvisoryCorpusRequest, TransmittablePackageName,
};

const DEPENDENCY_INSIGHTS_SOURCE: &str = include_str!("../src/dependency_insights.rs");
const BYTES_PER_GIBIBYTE: u64 = 1024 * 1024 * 1024;
const MILLIS_PER_HOUR: i64 = 3_600 * 1_000;
const FETCHED_AT_MILLIS: i64 = 1_700_000_000_000;
const UNIX_EPOCH_MILLIS: i64 = 0;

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
        }],
        releases: ReleaseAvailability {
            latest_within_constraint: Some("1.3.5".to_owned()),
            latest_stable_overall: Some("2.0.1".to_owned()),
            major_upgrade: true,
            state: ReleaseState::Known,
            latest_release_day: None,
            release_days: Default::default(),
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
fn settings_default_to_offline_both_ecosystems_and_a_one_gibibyte_budget() {
    let settings = DependencyInsightSettings::default();
    assert!(!settings.online_scan_enabled);
    assert!(settings.offline_only);
    assert_eq!(settings.enabled_ecosystems, vec![Ecosystem::Npm, Ecosystem::CratesIo]);
    assert_eq!(settings.enabled_ecosystems.len(), source_variant_count("Ecosystem"));
    assert_eq!(settings.corpus_budget_bytes, BYTES_PER_GIBIBYTE);
    assert_eq!(DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES, BYTES_PER_GIBIBYTE);
    assert_eq!(settings.sync_cadence_hours, DEFAULT_ADVISORY_SYNC_CADENCE_HOURS);
    settings.validated().expect("the shipped default settings are valid");
}

#[test]
fn settings_travel_in_camel_case_and_reject_an_unrecognised_key() {
    let settings = DependencyInsightSettings::default();
    let encoded = serde_json::to_value(&settings).expect("serialize dependency insight settings");
    assert_eq!(
        encoded,
        json!({
            "offlineOnly": true,
            "enabledEcosystems": ["npm", "cratesIo"],
            "onlineScanEnabled": false,
            "syncCadenceHours": DEFAULT_ADVISORY_SYNC_CADENCE_HOURS,
            "corpusBudgetBytes": DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
        })
    );
    let decoded = serde_json::from_value::<DependencyInsightSettings>(encoded)
        .expect("decode dependency insight settings");
    assert_eq!(decoded, settings);

    let rejected = [
        json!({ "online_scan_enabled": true }),
        json!({ "enabled_ecosystems": ["npm"] }),
        json!({ "transmitPrivateNames": true }),
        json!({ "onlineScanEnabled": true, "advisoryFeedTier": "premium" }),
    ];
    assert_eq!(rejected.len(), 4);
    for value in rejected {
        let key = value
            .as_object()
            .expect("rejected fixtures are objects")
            .keys()
            .find(|key| !encoded_keys().contains(&key.as_str()))
            .expect("every rejected fixture carries an unknown key")
            .clone();
        let error = serde_json::from_value::<DependencyInsightSettings>(value)
            .expect_err("an unknown settings key is rejected");
        assert!(error.to_string().contains(&key), "{error}");
    }
}

fn encoded_keys() -> [&'static str; 5] {
    [
        "offlineOnly",
        "enabledEcosystems",
        "onlineScanEnabled",
        "syncCadenceHours",
        "corpusBudgetBytes",
    ]
}

#[test]
fn stored_settings_without_dependency_insights_decode_to_the_default() {
    let stored = json!({
        "general": { "restoreSessionOnLaunch": true },
        "appearance": { "density": "compact" },
    });
    let decoded =
        serde_json::from_value::<AppSettings>(stored).expect("decode pre-NGG-178 app settings");
    assert!(decoded.general.restore_session_on_launch);
    assert_eq!(decoded.appearance.density, SurfaceDensity::Compact);
    assert_eq!(decoded.dependency_insights, DependencyInsightSettings::default());

    let encoded = serde_json::to_value(AppSettings::default()).expect("serialize app settings");
    assert_eq!(encoded["dependencyInsights"]["onlineScanEnabled"], json!(false));
    assert_eq!(encoded["dependencyInsights"]["enabledEcosystems"], json!(["npm", "cratesIo"]));
}

#[test]
fn a_future_dependency_insights_field_fails_the_settings_read_with_its_name() {
    let mut dependency_insights = serde_json::to_value(DependencyInsightSettings::default())
        .expect("serialize dependency insight settings");
    dependency_insights
        .as_object_mut()
        .expect("dependency insight settings encode as an object")
        .insert("advisoryFeedTier".to_owned(), json!("premium"));
    let stored = json!({
        "general": { "restoreSessionOnLaunch": true },
        "dependencyInsights": dependency_insights,
    });
    let error = serde_json::from_value::<AppSettings>(stored)
        .expect_err("an unknown settings key is rejected");
    assert!(error.to_string().contains("advisoryFeedTier"), "{error}");
}

#[test]
fn canonical_advisory_identifiers_order_aliases_and_drop_the_primary() {
    let aliases = ["CVE-2024-0002".to_owned(), "GHSA-zzzz".to_owned(), "CVE-2024-0001".to_owned()];
    let shuffled = ["GHSA-zzzz".to_owned(), "CVE-2024-0001".to_owned(), "CVE-2024-0002".to_owned()];
    assert_ne!(aliases, shuffled, "the two orderings must differ for this test to mean anything");

    let primary = "GHSA-aaaa";
    let first = AdvisoryIdentifier::canonical(primary, aliases.clone());
    let second = AdvisoryIdentifier::canonical(primary, shuffled);
    assert_eq!(first, second);
    assert_eq!(first.aliases, vec!["CVE-2024-0001", "CVE-2024-0002", "GHSA-zzzz"]);
    assert!(first.aliases.len() <= MAX_ADVISORY_ALIASES);

    let repeated = AdvisoryIdentifier::canonical(primary, [primary.to_owned(), primary.to_owned()]);
    assert!(repeated.aliases.is_empty(), "the primary identifier is never also an alias");
    assert!(repeated.matches(primary));
    assert!(first.matches("CVE-2024-0002"));
    assert!(!first.matches("GHSA-never-seen"));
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
    assert_eq!(PACKAGE_SOURCES.len(), PACKAGE_SOURCE_COUNT);
    assert_eq!(PACKAGE_SOURCES.len(), source_variant_count("PackageSource"));
    assert_eq!(withheld.len(), PACKAGE_SOURCE_COUNT - 1);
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
fn an_analysis_scope_refuses_a_foreign_schema_version_and_uncanonical_ecosystems() {
    let scope = DependencyAnalysisScope {
        selection_id: "test-selection".to_owned(),
        generation: 1,
        head_revision: "b".repeat(40),
        base_revision: Some("c".repeat(40)),
        ecosystems: DEPENDENCY_ECOSYSTEMS.to_vec(),
    };
    scope.validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION).expect("the shipped scope is valid");
    assert_eq!(scope.ecosystems.len(), DEPENDENCY_ECOSYSTEM_COUNT);

    let foreign = DEPENDENCY_INSIGHTS_SCHEMA_VERSION + 1;
    assert_eq!(
        rejection(scope.validated(foreign).expect_err("a foreign schema version is refused")),
        DependencyInsightsRejection::UnsupportedSchemaVersion { version: foreign }
    );

    let repeated =
        DependencyAnalysisScope { ecosystems: vec![Ecosystem::CratesIo, Ecosystem::Npm], ..scope };
    assert_eq!(
        rejection(
            repeated
                .validated(DEPENDENCY_INSIGHTS_SCHEMA_VERSION)
                .expect_err("an unordered ecosystem list is refused")
        ),
        DependencyInsightsRejection::EnabledEcosystemsNotCanonical
    );
}

#[test]
fn a_disabled_ecosystem_and_an_out_of_range_budget_are_named_in_the_refusal() {
    let npm_only = DependencyInsightSettings {
        enabled_ecosystems: vec![Ecosystem::Npm],
        ..DependencyInsightSettings::default()
    };
    npm_only.ecosystem_enabled(Ecosystem::Npm).expect("npm is enabled");
    assert_eq!(
        rejection(
            npm_only
                .ecosystem_enabled(Ecosystem::CratesIo)
                .expect_err("a disabled ecosystem is refused")
        ),
        DependencyInsightsRejection::EcosystemDisabled {
            ecosystem: Ecosystem::CratesIo.name().to_owned(),
        }
    );

    let over_budget = DependencyInsightSettings {
        corpus_budget_bytes: MAX_ADVISORY_CORPUS_BYTES + 1,
        ..DependencyInsightSettings::default()
    };
    assert_eq!(
        rejection(over_budget.validated().expect_err("an oversized corpus budget is refused")),
        DependencyInsightsRejection::CorpusBudgetOutOfRange {
            bytes: MAX_ADVISORY_CORPUS_BYTES + 1,
            minimum: MIN_ADVISORY_CORPUS_BYTES,
            maximum: MAX_ADVISORY_CORPUS_BYTES,
        }
    );

    let too_often = DependencyInsightSettings {
        sync_cadence_hours: MAX_ADVISORY_SYNC_CADENCE_HOURS + 1,
        ..DependencyInsightSettings::default()
    };
    assert_eq!(
        rejection(too_often.validated().expect_err("an out-of-range cadence is refused")),
        DependencyInsightsRejection::SyncCadenceOutOfRange {
            hours: MAX_ADVISORY_SYNC_CADENCE_HOURS + 1,
            minimum: MIN_ADVISORY_SYNC_CADENCE_HOURS,
            maximum: MAX_ADVISORY_SYNC_CADENCE_HOURS,
        }
    );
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
fn provenance_freshness_is_invalid_when_fetched_at_is_negative() {
    let fetched_before_epoch =
        AdvisoryProvenance { fetched_at_millis: Some(-1), ..AdvisoryProvenance::default() };
    assert_eq!(
        fetched_before_epoch.freshness_at(UNIX_EPOCH_MILLIS, ADVISORY_FRESHNESS_HORIZON_HOURS),
        AdvisoryFreshness::Invalid
    );
}

#[test]
fn clear_is_the_only_green_status_and_every_status_carries_its_own_headline() {
    assert_eq!(DEPENDENCY_INSIGHT_STATUSES.len(), DEPENDENCY_INSIGHT_STATUS_COUNT);
    assert_eq!(
        DEPENDENCY_INSIGHT_STATUSES.len(),
        source_variant_count("DependencyInsightStatus"),
        "every status must appear in the enumerated table"
    );
    let green: Vec<DependencyInsightStatus> =
        DEPENDENCY_INSIGHT_STATUSES.into_iter().filter(|status| status.is_clear()).collect();
    assert_eq!(green, vec![DependencyInsightStatus::Clear]);
    assert_eq!(DependencyInsightStatus::Clear.headline(), DEPENDENCY_CLEAR_STATUS_COPY);

    let headlines: std::collections::BTreeSet<&str> =
        DEPENDENCY_INSIGHT_STATUSES.into_iter().map(|status| status.headline()).collect();
    assert_eq!(
        headlines.len(),
        DEPENDENCY_INSIGHT_STATUS_COUNT,
        "an unknown, offline, stale or failed status must never read as another state"
    );
}

#[test]
fn corpus_status_and_sync_request_carry_the_bundle_digest_and_per_ecosystem_counts() {
    let status = AdvisoryCorpusStatus {
        provenance: AdvisoryProvenance {
            bundle_revision_sha256: Some("c".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH)),
            fetched_at_millis: Some(FETCHED_AT_MILLIS),
            freshness: AdvisoryFreshness::Fresh,
            ..AdvisoryProvenance::default()
        },
        record_count: 12_345,
        occupied_bytes: MIN_ADVISORY_CORPUS_BYTES,
        budget_bytes: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
        counts_by_ecosystem: DEPENDENCY_ECOSYSTEMS
            .into_iter()
            .map(|ecosystem| EcosystemAdvisoryCount { ecosystem, count: 1 })
            .collect(),
    };
    assert_eq!(status.counts_by_ecosystem.len(), DEPENDENCY_ECOSYSTEM_COUNT);
    let encoded = serde_json::to_value(&status).expect("serialize corpus status");
    assert_eq!(
        encoded["provenance"]["bundleRevisionSha256"]
            .as_str()
            .expect("the bundle digest is surfaced")
            .len(),
        ADVISORY_BUNDLE_DIGEST_HEX_LENGTH
    );
    assert_eq!(encoded["countsByEcosystem"][1]["ecosystem"], json!("cratesIo"));
    assert_eq!(
        serde_json::from_value::<AdvisoryCorpusStatus>(encoded).expect("decode corpus status"),
        status
    );

    let outcome = AdvisoryCorpusSyncOutcome {
        status: status.clone(),
        ecosystems: DEPENDENCY_ECOSYSTEMS
            .into_iter()
            .map(|ecosystem| EcosystemCorpusStatus {
                ecosystem,
                status: AdvisoryCorpusStatus {
                    counts_by_ecosystem: vec![EcosystemAdvisoryCount { ecosystem, count: 1 }],
                    record_count: 1,
                    ..status.clone()
                },
            })
            .collect(),
        imported: vec![Ecosystem::CratesIo],
        failures: vec![CorpusSyncFailure {
            ecosystem: Ecosystem::Npm,
            reason: CorpusSyncFailureReason::Download,
            message: "unexpected HTTP status".into(),
        }],
    };
    let encoded = serde_json::to_value(&outcome).expect("serialize sync outcome");
    assert_eq!(encoded["imported"], json!(["cratesIo"]));
    assert_eq!(encoded["failures"][0]["reason"], json!("download"));
    assert_eq!(
        encoded["ecosystems"].as_array().expect("ecosystem statuses").len(),
        DEPENDENCY_ECOSYSTEM_COUNT
    );
    assert_eq!(
        serde_json::from_value::<AdvisoryCorpusSyncOutcome>(encoded).expect("decode sync outcome"),
        outcome
    );

    let request = SyncAdvisoryCorpusRequest {
        ecosystems: DEPENDENCY_ECOSYSTEMS.to_vec(),
        budget_bytes: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
        force: false,
    };
    let encoded = serde_json::to_value(&request).expect("serialize sync request");
    assert_eq!(encoded["budgetBytes"], json!(DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES));
    assert_eq!(
        serde_json::from_value::<SyncAdvisoryCorpusRequest>(encoded).expect("decode sync request"),
        request
    );
}

#[test]
fn an_empty_comparison_round_trips_and_the_ingest_limits_bound_one_another() {
    let comparison = DependencyComparison {
        base_provenance: Vec::new(),
        head_provenance: Vec::new(),
        introduced: vec![AdvisoryIdentifier::canonical("GHSA-aaaa", ["CVE-2024-0003".to_owned()])],
        fixed: Vec::new(),
        unchanged: Vec::new(),
        added: vec![registry_identity()],
        removed: Vec::new(),
        incomparable: vec![DependencyIdentity {
            source: PackageSource::Git,
            ..registry_identity()
        }],
        incomplete: None,
    };
    let encoded = serde_json::to_value(&comparison).expect("serialize comparison");
    assert_eq!(encoded["incomparable"][0]["source"], json!("git"));
    assert_eq!(
        serde_json::from_value::<DependencyComparison>(encoded).expect("decode comparison"),
        comparison
    );
}

#[test]
fn selection_identity_and_generation_are_required_bounded_and_round_trip() {
    let scope = DependencyAnalysisScope {
        selection_id: "view-123".to_owned(),
        generation: 7,
        head_revision: "a".repeat(40),
        base_revision: None,
        ecosystems: vec![Ecosystem::Npm],
    };
    let encoded = serde_json::to_value(&scope).expect("encode scope");
    assert_eq!(encoded["selectionId"], json!("view-123"));
    assert_eq!(encoded["generation"], json!(7));
    assert_eq!(
        serde_json::from_value::<DependencyAnalysisScope>(encoded.clone()).expect("decode"),
        scope
    );
    let mut missing = encoded;
    missing.as_object_mut().expect("object").remove("selectionId");
    assert!(serde_json::from_value::<DependencyAnalysisScope>(missing).is_err());
    let mut invalid = scope.clone();
    invalid.generation = 0;
    invalid.validate_selection().expect_err("zero refused");
    invalid = scope.clone();
    invalid.selection_id = "x".repeat(shared_types::MAX_DEPENDENCY_SELECTION_ID_BYTES + 1);
    invalid.validate_selection().expect_err("oversized identity refused");
    invalid = scope;
    invalid.selection_id = "view/path".to_owned();
    invalid.validate_selection().expect_err("invalid identity refused");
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

#[test]
fn comparison_provenance_round_trips_each_side_and_requires_both_fields() {
    let base = AdvisoryBundleProvenance {
        ecosystem: Ecosystem::Npm,
        provenance: sample_insight().provenance,
    };
    let mut head = base.clone();
    head.provenance.bundle_revision_sha256 = Some("b".repeat(ADVISORY_BUNDLE_DIGEST_HEX_LENGTH));
    head.provenance.freshness = AdvisoryFreshness::Stale;
    let comparison = DependencyComparison {
        base_provenance: vec![base],
        head_provenance: vec![head],
        introduced: Vec::new(),
        fixed: Vec::new(),
        unchanged: Vec::new(),
        added: Vec::new(),
        removed: Vec::new(),
        incomparable: vec![registry_identity()],
        incomplete: None,
    };
    let encoded = serde_json::to_value(&comparison).expect("encode");
    let decoded: DependencyComparison = serde_json::from_value(encoded.clone()).expect("decode");
    assert!(decoded.base_provenance.len() + decoded.head_provenance.len() >= 2);
    assert_eq!(decoded, comparison);
    assert_ne!(decoded.base_provenance, decoded.head_provenance);
    let mut missing = encoded.clone();
    missing.as_object_mut().expect("object").remove("baseProvenance");
    serde_json::from_value::<DependencyComparison>(missing).expect_err("base required");
    let mut missing = encoded;
    missing.as_object_mut().expect("object").remove("headProvenance");
    serde_json::from_value::<DependencyComparison>(missing).expect_err("head required");
}

#[test]
fn rejected_advisory_failure_reason_keeps_osv_identifiers_on_the_wire() {
    let mut insight = sample_insight();
    insight.status = DependencyInsightStatus::Failed;
    insight.failure_reason =
        Some(shared_types::DependencyInsightFailureReason::RejectedAdvisoryRecords {
            identifiers: vec!["OSV-rejected".to_owned()],
        });
    let value = serde_json::to_value(&insight).expect("encode");
    assert_eq!(value["failureReason"]["kind"], "rejectedAdvisoryRecords");
    assert_eq!(value["failureReason"]["identifiers"][0], "OSV-rejected");
    let decoded: DependencyInsight = serde_json::from_value(value).expect("decode");
    assert_eq!(decoded.failure_reason, insight.failure_reason);
}
