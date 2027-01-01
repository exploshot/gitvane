use gitvane_core::dependency_local::diff_summary;
use shared_errors::Error;
use shared_types::{DependencyInsightSettings, DependencyUnavailable};
use std::path::Path;
use workspace_runtime::reads::{ReadOperation, ReadResult};

#[test]
fn list_policy_caps_only_requested_transitive_nodes_and_marks_truncation() {
    use gitvane_core::dependency_local::{LIST_ROW_LIMIT, list_nodes, truncate_listing};
    use shared_types::{
        DependencyIdentity, DependencyNode, DependencyRelation, Ecosystem, PackageSource,
    };

    let node = DependencyNode {
        identity: DependencyIdentity {
            ecosystem: Ecosystem::Npm,
            name: "dependency".to_owned(),
            alias_of: None,
            source: PackageSource::Registry,
            version: None,
            manifest_path: "package.json".to_owned(),
            workspace_root: String::new(),
        },
        resolved_version: "1.0.0".to_owned(),
        requires: Vec::new(),
        used_by: 0,
        used_in: Vec::new(),
        relation: DependencyRelation::Transitive { depth: 1 },
        manifest: "package.json".to_owned(),
        lockfile: None,
        span: None,
        license: None,
    };
    let mut population = vec![node; LIST_ROW_LIMIT + 1];
    let mut direct = population[0].clone();
    direct.relation = DependencyRelation::Direct;
    population.push(direct);
    assert_eq!(population.len(), LIST_ROW_LIMIT + 2);
    assert!(list_nodes(population.clone(), false).is_empty());
    let mut nodes = list_nodes(population, true);
    assert_eq!(nodes.len(), LIST_ROW_LIMIT + 1);
    let mut rows = Vec::new();
    assert!(truncate_listing(&mut rows, &mut nodes));
    assert_eq!(nodes.len(), LIST_ROW_LIMIT);
    assert!(!truncate_listing(&mut rows, &mut nodes));
}

#[tokio::test]
async fn missing_head_revision_is_an_unavailable_summary_not_an_error() {
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    let manifest = "Cargo.toml".to_owned();
    let read = |_operation: ReadOperation| async {
        Err::<ReadResult, _>(Error::RevisionNotFound { revision: HEAD.to_owned() })
    };
    let summary = diff_summary(
        &read,
        Path::new("."),
        HEAD,
        std::slice::from_ref(&manifest),
        Path::new("."),
        &DependencyInsightSettings::default(),
    )
    .await
    .expect("typed unavailable state");
    assert_eq!(summary.unavailable, Some(DependencyUnavailable::Revision));
    assert!(summary.insights.is_empty());
    assert_eq!(summary.files.len(), 1);
}

#[tokio::test]
async fn unreadable_rule_files_leave_online_licences_unchecked_not_fitting() {
    use gitvane_core::dependency_local::{
        DependencyReleaseRow, FetchedReleases, ReleaseFetch, ReleaseStatus, judge_release_licenses,
    };
    use shared_types::{DependencyIdentity, Ecosystem, LicenseConcern, PackageSource};

    let identity = DependencyIdentity {
        ecosystem: Ecosystem::Npm,
        name: "dependency".to_owned(),
        alias_of: None,
        source: PackageSource::Registry,
        version: None,
        manifest_path: "package.json".to_owned(),
        workspace_root: String::new(),
    };
    let row = DependencyReleaseRow {
        identity,
        resolved_version: "1.0.0".to_owned(),
        latest: "1.0.0".to_owned(),
        wanted: None,
        update: None,
        status: ReleaseStatus::PolicyEvaluationFailed,
        latest_release_day: None,
        release_days: Default::default(),
        license: Some("MIT".to_owned()),
    };
    let mut fetch = ReleaseFetch::Fetched(Box::new(FetchedReleases {
        rows: vec![row],
        failed: Default::default(),
        first_failure: None,
        no_stable_release: 0,
        unchecked: 0,
        uncached: Vec::new(),
        policy_failure: None,
        license_concerns: Vec::new(),
        today: 0,
        fetched_at_millis: 0,
    }));
    let read = |_operation: ReadOperation| async {
        Err::<ReadResult, _>(Error::RevisionNotFound { revision: "head".to_owned() })
    };
    judge_release_licenses(&read, "head", &mut fetch).await;
    let ReleaseFetch::Fetched(fetched) = fetch else {
        panic!("releases were fetched");
    };
    let concerns: Vec<_> = fetched.license_concerns.iter().map(|known| &known.concern).collect();
    assert_eq!(concerns, [&LicenseConcern::RulesUnread]);
    assert!(fetched.policy_failure.is_some());
}
