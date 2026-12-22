use gitvane_gpui::model::{MultiplanLens, MultiplanScene};
use shared_types::multiplan::{
    Multiplan, MultiplanAnalysis, MultiplanBoardGroup, MultiplanBucket, MultiplanCiStatus,
    MultiplanCriticalPath, MultiplanDependency, MultiplanDependencyKind, MultiplanGraphSnapshot,
    MultiplanGroup, MultiplanPr, MultiplanPrSource, MultiplanPrStatus, MultiplanRepository,
    MultiplanRepositoryState, MultiplanSize, MultiplanSnapshot,
};

const API: &str = "acme/api";
const WEB: &str = "acme/web";
const PLAN_ID: &str = "plan";

fn pr(id: &str, repository: &str, status: MultiplanPrStatus, ci: MultiplanCiStatus) -> MultiplanPr {
    let (owner, name) = repository.split_once('/').unwrap();
    MultiplanPr {
        id: id.to_owned(),
        multiplan_id: PLAN_ID.to_owned(),
        key: id.to_owned(),
        source: MultiplanPrSource::Local { branch_ref: id.to_owned() },
        repository_id: repository.to_owned(),
        repository: MultiplanRepository {
            owner: owner.to_owned(),
            name: name.to_owned(),
            local_path: None,
        },
        repository_state: MultiplanRepositoryState::Available,
        group_id: "group".to_owned(),
        title: id.to_owned(),
        stack_id: None,
        stack_position: None,
        status,
        ci,
        live_state: None,
        content_hash: id.to_owned(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::S,
        estimated_minutes: Some(10),
        updated_at_ms: 0,
    }
}

fn blocks(from: &str, to: &str) -> MultiplanDependency {
    MultiplanDependency {
        id: format!("{from}-{to}"),
        multiplan_id: PLAN_ID.to_owned(),
        from_pr_id: from.to_owned(),
        to_pr_id: to.to_owned(),
        kind: MultiplanDependencyKind::Production,
        evidence: None,
    }
}

fn analysis() -> MultiplanAnalysis {
    let nodes = vec![
        pr("a1", API, MultiplanPrStatus::Merged, MultiplanCiStatus::Green),
        pr("a2", API, MultiplanPrStatus::NotStarted, MultiplanCiStatus::Green),
        pr("a3", API, MultiplanPrStatus::NotStarted, MultiplanCiStatus::Green),
        pr("w1", WEB, MultiplanPrStatus::NotStarted, MultiplanCiStatus::Green),
        pr("w2", WEB, MultiplanPrStatus::NotStarted, MultiplanCiStatus::Red),
        pr("w3", WEB, MultiplanPrStatus::WaitsYou, MultiplanCiStatus::Green),
    ];
    MultiplanAnalysis {
        snapshot: MultiplanSnapshot {
            multiplan: Multiplan {
                id: PLAN_ID.to_owned(),
                title: PLAN_ID.to_owned(),
                goal: None,
                revision: 1,
                content_hash: String::new(),
                repository_ids: vec![API.to_owned(), WEB.to_owned()],
                agent_questions_enabled: false,
                created_at_ms: 0,
                updated_at_ms: 0,
            },
            groups: vec![MultiplanGroup {
                id: "group".to_owned(),
                multiplan_id: PLAN_ID.to_owned(),
                label: "Group".to_owned(),
                order: 0,
            }],
            prs: nodes.clone(),
            dependencies: Vec::new(),
            questions: Vec::new(),
            decisions: Vec::new(),
            approvals: Vec::new(),
            read_marks: Vec::new(),
            build_window: None,
        },
        board: vec![MultiplanBoardGroup {
            bucket: MultiplanBucket::NeedsAnswer,
            pr_ids: vec!["w3".to_owned()],
        }],
        next: Vec::new(),
        graph: MultiplanGraphSnapshot {
            nodes,
            lanes: Vec::new(),
            blocking_edges: vec![blocks("a1", "a2"), blocks("a2", "a3"), blocks("a1", "w1")],
            relates_edges: Vec::new(),
            critical_path: Some(MultiplanCriticalPath {
                pr_ids: vec!["a1".to_owned(), "a2".to_owned(), "a3".to_owned()],
                edge_ids: Vec::new(),
                minutes: 30,
                unknown_minute_pr_ids: Vec::new(),
            }),
            blocking_cycle: None,
        },
        unavailable_repositories: Vec::new(),
    }
}

fn ids(scene: &MultiplanScene) -> Vec<&str> {
    scene.cards.iter().map(|card| card.pr_id.as_str()).collect()
}

#[test]
fn lenses_admit_the_expected_pull_requests() {
    let analysis = analysis();
    let expected: [(MultiplanLens, &[&str]); 6] = [
        (MultiplanLens::All, &["a1", "w2", "w3", "a2", "w1", "a3"]),
        (MultiplanLens::NeedsMe, &["w3"]),
        (MultiplanLens::Blocked, &["a3"]),
        (MultiplanLens::FailingCi, &["w2"]),
        (MultiplanLens::CriticalPath, &["a1", "a2", "a3"]),
        (MultiplanLens::Repository(WEB.to_owned()), &["w2", "w3", "w1"]),
    ];
    for (lens, wanted) in expected {
        let scene = MultiplanScene::build(&analysis, &lens);
        assert_eq!(ids(&scene), wanted, "{lens:?}");
    }
}

#[test]
fn nearby_search_discards_hidden_selection_before_adding_visible_pull_requests() {
    use gitvane_gpui::model::MultiplanTab;
    use shared_types::multiplan::ProviderPrIdentity;

    let analysis = analysis();
    let mut tab = MultiplanTab::default();
    tab.set_list(vec![analysis.snapshot.multiplan.clone()]);
    tab.set_analysis(&analysis.clone().into()).unwrap();
    let mut hidden = pr("hidden", API, MultiplanPrStatus::NotStarted, MultiplanCiStatus::Green);
    let mut visible = pr("visible", WEB, MultiplanPrStatus::NotStarted, MultiplanCiStatus::Green);
    let identity = |repository: &str, number: &str| ProviderPrIdentity {
        provider_account_id: "account".to_owned(),
        repository_remote_id: repository.to_owned(),
        remote_pull_request_id: number.to_owned(),
    };
    hidden.source = MultiplanPrSource::Provider { identity: identity(API, "1") };
    let expected = identity(WEB, "2");
    visible.source = MultiplanPrSource::Provider { identity: expected.clone() };
    tab.set_nearby(vec![hidden.clone(), visible.clone()]);
    assert_eq!(tab.nearby().len(), 2);
    tab.toggle_nearby(hidden.id.clone());
    tab.toggle_nearby(visible.id.clone());
    assert_eq!(tab.nearby_selected_count(), 2);
    tab.set_nearby_query(" ".to_owned());
    assert_eq!(tab.nearby().len(), 2);
    assert_eq!(tab.nearby_selected_count(), 2);
    assert!(tab.nearby_checked(&hidden.id));
    assert!(tab.nearby_checked(&visible.id));
    tab.set_nearby_query("vis".to_owned());
    assert_eq!(tab.nearby().len(), 1);
    assert_eq!(tab.nearby_selected_count(), 1);
    assert!(tab.nearby_checked(&visible.id));
    assert!(!tab.nearby_checked(&hidden.id));
    tab.set_nearby_query(visible.title.clone());
    let filtered = tab.nearby();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].0.id, visible.id);
    assert_eq!(tab.nearby_selected_count(), 1);
    assert!(tab.nearby_checked(&visible.id));
    tab.set_nearby_query(format!("{} ", visible.title));
    assert_eq!(tab.nearby().len(), 1);
    assert_eq!(tab.nearby_selected_count(), 1);
    assert!(tab.nearby_checked(&visible.id));
    let (plan_id, identities, revision) = tab.add_selected_request().unwrap();
    assert_eq!(plan_id, analysis.snapshot.multiplan.id);
    assert_eq!(revision, analysis.snapshot.multiplan.revision);
    assert_eq!(identities, vec![expected]);
    tab.set_nearby_query(String::new());
    assert_eq!(tab.nearby().len(), 2);
    assert_eq!(tab.nearby_selected_count(), 1);
    assert!(tab.nearby_checked(&visible.id));
    assert!(!tab.nearby_checked(&hidden.id));
}
