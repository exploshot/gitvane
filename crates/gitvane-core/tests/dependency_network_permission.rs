use gitvane_core::dependency_local::{
    ScanRows, compare_pair, match_read_pair, require_online_with_host, scan_rows, select_insight,
};
use providers::release::{ReleaseFuture, ReleaseRequest, ReleaseTransport};
use shared_errors::Error;
use shared_types::{
    DEPENDENCY_INSIGHTS_SCHEMA_VERSION, DependencyAnalysisScope, DependencyInsightSelector,
    DependencyInsightSettings, Ecosystem, ReleaseAvailability, ReleaseState, ResolvedVersion,
};
use std::collections::BTreeMap;
use std::sync::Mutex;

struct RecordingTransport(Mutex<Vec<String>>);

impl ReleaseTransport for RecordingTransport {
    fn lookup(&self, request: ReleaseRequest) -> ReleaseFuture<'_> {
        self.0.lock().expect("lookup log").push(request.package().as_str().to_owned());
        Box::pin(async {
            Ok(ReleaseAvailability {
                latest_within_constraint: Some("1.2.0".to_owned()),
                latest_stable_overall: Some("1.2.0".to_owned()),
                major_upgrade: false,
                state: ReleaseState::Known,
            })
        })
    }
}

fn scan_fixture()
-> (DependencyAnalysisScope, Vec<shared_types::DependencyInsight>, DependencyInsightSettings) {
    let documents = BTreeMap::from([
        ("package.json".to_owned(), br#"{"dependencies":{"visible":"^1","hidden":"^1"}}"#.to_vec()),
        (".npmrc".to_owned(), b"registry=https://registry.npmjs.org/\n".to_vec()),
    ]);
    let mut rows = dependency_insights::revision::analyze(&documents, &[Ecosystem::Npm])
        .expect("dependency rows");
    assert_eq!(rows.len(), 2);
    for row in &mut rows {
        row.resolved = Some(ResolvedVersion {
            version: "1.0.0".to_owned(),
            span: None,
            lockfile_path: "package-lock.json".to_owned(),
        });
    }
    let scope = DependencyAnalysisScope {
        selection_id: "shared-scan".to_owned(),
        generation: 1,
        head_revision: "abc1234".to_owned(),
        base_revision: None,
        ecosystems: vec![Ecosystem::Npm],
    };
    let settings = DependencyInsightSettings {
        online_scan_enabled: true,
        offline_only: false,
        ..DependencyInsightSettings::default()
    };
    (scope, rows, settings)
}

#[test]
fn online_scan_requires_a_host_grant_or_persisted_network_setting() {
    let mut settings = DependencyInsightSettings {
        online_scan_enabled: true,
        ..DependencyInsightSettings::default()
    };
    assert!(require_online_with_host(&settings, false).is_err());
    assert!(require_online_with_host(&settings, true).is_ok());

    settings.offline_only = false;
    assert!(require_online_with_host(&settings, false).is_ok());

    settings.online_scan_enabled = false;
    assert!(require_online_with_host(&settings, true).is_err());
}

#[test]
fn shared_matcher_matches_preloaded_gui_and_cli_dependency_rows() {
    let directory = tempfile::tempdir().expect("dependency store directory");
    let sql = store::open_app_sql_store(directory.path()).expect("dependency store");
    let (_scope, rows, settings) = scan_fixture();
    assert_eq!(rows.len(), 2);
    let (base, head) =
        match_read_pair(directory.path(), &settings, &[], &rows).expect("shared matching");
    assert!(base.is_empty());
    assert_eq!(head.len(), rows.len());
    assert!(head.iter().all(|row| row.findings.is_empty()));
    let selector = DependencyInsightSelector {
        identity: head[0].identity.clone(),
        version: Some("1.0.0".to_owned()),
    };
    let selected = select_insight(head.clone(), &selector).expect("shared selection");
    assert_eq!(selected.identity, selector.identity);
    let comparison = compare_pair(&base, &head).expect("shared comparison");
    assert_eq!(comparison.added.len(), head.len());
    drop(sql);
}

#[tokio::test]
async fn shared_scan_updates_only_visible_rows_and_rejects_ambiguous_selection() {
    let (scope, rows, settings) = scan_fixture();
    let selected = rows.iter().find(|row| row.identity.name == "visible").expect("visible row");
    let selector = DependencyInsightSelector {
        identity: selected.identity.clone(),
        version: Some("1.0.0".to_owned()),
    };
    let transport = RecordingTransport(Mutex::new(Vec::new()));
    let report = scan_rows(
        ScanRows { scope: scope.clone(), head: rows.clone() },
        std::slice::from_ref(&selector),
        &settings,
        false,
        &transport,
        || async { Ok::<_, Error>(settings.clone()) },
        || Ok::<(), Error>(()),
    )
    .await
    .expect("selected scan");
    assert_eq!(report.schema_version, DEPENDENCY_INSIGHTS_SCHEMA_VERSION);
    assert_eq!(report.insights.len(), 2);
    assert_eq!(
        report
            .insights
            .iter()
            .find(|row| row.identity.name == "visible")
            .expect("visible result")
            .releases
            .state,
        ReleaseState::Known
    );
    assert_eq!(
        report
            .insights
            .iter()
            .find(|row| row.identity.name == "hidden")
            .expect("hidden result")
            .releases
            .state,
        ReleaseState::Unknown
    );
    assert_eq!(*transport.0.lock().expect("lookup log"), vec!["visible"]);

    let duplicate = scan_rows(
        ScanRows { scope: scope, head: rows },
        &[selector.clone(), selector],
        &settings,
        false,
        &transport,
        || async { Ok::<_, Error>(settings.clone()) },
        || Ok::<(), Error>(()),
    )
    .await;
    assert!(duplicate.is_err());
    assert_eq!(transport.0.lock().expect("lookup log").len(), 1);
}

#[tokio::test]
async fn shared_scan_rechecks_network_permission_before_lookup() {
    let (scope, rows, settings) = scan_fixture();
    let row = rows.first().expect("dependency row");
    let selector = DependencyInsightSelector {
        identity: row.identity.clone(),
        version: Some("1.0.0".to_owned()),
    };
    let transport = RecordingTransport(Mutex::new(Vec::new()));
    let revoked = DependencyInsightSettings { offline_only: true, ..settings.clone() };
    let result = scan_rows(
        ScanRows { scope: scope, head: rows },
        &[selector],
        &settings,
        false,
        &transport,
        || async { Ok::<_, Error>(revoked.clone()) },
        || Ok::<(), Error>(()),
    )
    .await;
    assert!(result.is_err());
    assert!(transport.0.lock().expect("lookup log").is_empty());
}
