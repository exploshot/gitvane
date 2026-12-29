use gitvane_core::dependency_local::{ScanRows, require_online, scan_rows};
use providers::release::{ReleaseFuture, ReleaseRequest, ReleaseTransport};
use shared_errors::Error;
use shared_types::{
    DependencyAnalysisScope, DependencyInsightSelector, DependencyInsightSettings, Ecosystem,
    ReleaseAvailability, ReleaseState, ResolvedVersion,
};
use std::collections::BTreeMap;
use std::sync::Mutex;

struct RecordingTransport(Mutex<Vec<String>>);

impl ReleaseTransport for RecordingTransport {
    fn withholds(&self, identity: &shared_types::DependencyIdentity) -> bool {
        identity.name == "hidden"
    }

    fn lookup(&self, request: ReleaseRequest) -> ReleaseFuture<'_> {
        self.0.lock().expect("lookup log").push(request.package().as_str().to_owned());
        Box::pin(async {
            Ok(ReleaseAvailability {
                latest_within_constraint: Some("1.2.0".to_owned()),
                latest_stable_overall: Some("1.2.0".to_owned()),
                major_upgrade: false,
                state: ReleaseState::Known,
                latest_release_day: None,
                release_days: Default::default(),
                license: None,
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
        .map(|(rows, _)| rows)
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
        network_mode: shared_types::DependencyNetworkMode::Online,
        ..DependencyInsightSettings::default()
    };
    (scope, rows, settings)
}

#[test]
fn online_scan_requires_the_persisted_online_network_mode() {
    let mut settings = DependencyInsightSettings::default();
    assert!(require_online(&settings).is_ok());

    settings.network_mode = shared_types::DependencyNetworkMode::Offline;
    assert!(require_online(&settings).is_err());
}

#[tokio::test]
async fn shared_scan_rechecks_network_permission_before_lookup() {
    let (scope, rows, settings) = scan_fixture();
    let both = rows.iter().map(|row| DependencyInsightSelector {
        identity: row.identity.clone(),
        version: Some("1.0.0".to_owned()),
    });
    let both: Vec<_> = both.collect();
    let transport = RecordingTransport(Mutex::new(Vec::new()));
    let revoked = DependencyInsightSettings {
        network_mode: shared_types::DependencyNetworkMode::Offline,
        ..settings.clone()
    };
    let allowed = scan_rows(
        ScanRows { scope: scope.clone(), head: rows.clone() },
        &both,
        &settings,
        &RecordingTransport(Mutex::new(Vec::new())),
        false,
        || async { Ok::<_, Error>(settings.clone()) },
        || Ok::<(), Error>(()),
    )
    .await;
    assert!(allowed.is_ok(), "a withheld package must not end the scan");
    let result = scan_rows(
        ScanRows { scope, head: rows },
        &both,
        &settings,
        &transport,
        false,
        || async { Ok::<_, Error>(revoked.clone()) },
        || Ok::<(), Error>(()),
    )
    .await;
    assert!(result.is_err());
    assert!(transport.0.lock().expect("lookup log").is_empty());
}
