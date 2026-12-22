use gitvane_gpui::model::{
    MultiplanGraphView, MultiplanLens, MultiplanTab, PlanField, PlanOpen, QuestionAction,
};
use shared_types::multiplan::{
    Multiplan, MultiplanAnalysis, MultiplanBoardGroup, MultiplanBucket, MultiplanCiStatus,
    MultiplanCriticalPath, MultiplanDependency, MultiplanDependencyKind, MultiplanEdit,
    MultiplanGraphSnapshot, MultiplanGroup, MultiplanPr, MultiplanPrSource, MultiplanPrStatus,
    MultiplanQuestion, MultiplanQuestionOption, MultiplanQuestionSource, MultiplanQuestionState,
    MultiplanRankReason, MultiplanRankedPr, MultiplanRepository, MultiplanRepositoryState,
    MultiplanSize, MultiplanSnapshot,
};
use workspace_runtime::multiplan_actions::QuestionCommand;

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

fn ranked(id: &str, bucket: MultiplanBucket) -> MultiplanRankedPr {
    MultiplanRankedPr {
        pr_id: id.to_owned(),
        key: id.to_owned(),
        bucket,
        reason: MultiplanRankReason {
            unblocked_keys: Vec::new(),
            unblocked_count: 0,
            eligible_descendant_count: 0,
            size: MultiplanSize::S,
            estimated_minutes: None,
            context_switch_cost: 0,
        },
    }
}

fn analysis() -> MultiplanAnalysis {
    let nodes = vec![
        pr("a1", API, MultiplanPrStatus::Merged, MultiplanCiStatus::Green),
        pr("a2", API, MultiplanPrStatus::NotStarted, MultiplanCiStatus::Green),
        pr("a3", API, MultiplanPrStatus::NotStarted, MultiplanCiStatus::Green),
        pr("w1", WEB, MultiplanPrStatus::NotStarted, MultiplanCiStatus::Running),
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
        next: vec![
            ranked("w3", MultiplanBucket::NeedsAnswer),
            ranked("a3", MultiplanBucket::Waiting),
        ],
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

fn opened(analysis: &MultiplanAnalysis) -> MultiplanTab {
    let mut tab = MultiplanTab::default();
    tab.set_list(vec![analysis.snapshot.multiplan.clone()]);
    tab.set_analysis(&analysis.clone().into()).unwrap();
    tab
}

fn lit(tab: &MultiplanTab, graph: &MultiplanGraphView) -> Vec<String> {
    let slots = tab.lit(graph).unwrap();
    slots.iter().map(|slot| graph.nodes().nth(*slot).unwrap().id.clone()).collect()
}

#[test]
fn lenses_admit_the_expected_pull_requests() {
    let tab = opened(&analysis());
    let graph = &tab.analysis().unwrap().graph;
    let expected: [(MultiplanLens, &[&str]); 8] = [
        (MultiplanLens::All, &["a1", "w2", "w3", "a2", "w1", "a3"]),
        (MultiplanLens::Next, &["w3"]),
        (MultiplanLens::Running, &["w1"]),
        (MultiplanLens::Blocked, &["a3"]),
        (MultiplanLens::NeedsMe, &["w3"]),
        (MultiplanLens::Failing, &["w2"]),
        (MultiplanLens::CriticalPath, &["a1", "a2", "a3"]),
        (MultiplanLens::Repository(WEB.to_owned()), &["w2", "w3", "w1"]),
    ];
    for (lens, wanted) in expected {
        let nodes = graph.nodes().filter(|node| node.in_lens(&lens));
        let shown: Vec<&str> = nodes.map(|node| node.id.as_str()).collect();
        assert_eq!(shown, wanted, "{lens:?}");
    }
}

#[test]
fn a_refresh_keeps_the_focus_and_marks_what_moved() {
    let before = analysis();
    let mut tab = opened(&before);
    assert!(tab.lit(&tab.analysis().unwrap().graph).is_none());
    tab.focus_graph("a2").unwrap();
    assert_eq!(lit(&tab, &tab.analysis().unwrap().graph), ["a1", "a2", "a3"]);

    let mut after = before;
    after.snapshot.multiplan.revision += 1;
    for pr in after.snapshot.prs.iter_mut().chain(&mut after.graph.nodes) {
        if pr.id == "a2" {
            pr.status = MultiplanPrStatus::Merged;
        }
    }
    tab.set_analysis(&after.into()).unwrap();
    assert_eq!(tab.graph_focus(), Some("a2"));
    assert!(tab.is_changed("a3"), "a3 no longer waits on a2");
    assert!(!tab.is_changed("w2"));
    assert!(tab.clear_focus());
    assert!(tab.lit(&tab.analysis().unwrap().graph).is_none());
}

#[test]
fn nearby_search_discards_hidden_selection_before_adding_visible_pull_requests() {
    use shared_types::multiplan::ProviderPrIdentity;

    let analysis = analysis();
    let mut tab = opened(&analysis);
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

#[test]
fn a_card_offers_only_an_order_without_a_cycle_and_submits_what_was_typed() {
    let mut analysis = analysis();
    analysis.snapshot.dependencies = analysis.graph.blocking_edges.clone();
    let built = analysis.snapshot.prs.iter_mut().find(|pr| pr.id == "w1").unwrap();
    built.status = MultiplanPrStatus::InProgress;
    let mut tab = opened(&analysis);
    let card = tab.plan_card("a2").unwrap();
    assert_eq!(card.after, [("a1".to_owned(), "a1".to_owned())]);
    let offered: Vec<String> =
        tab.order_choices("a2").into_iter().map(|choice| choice.label).collect();
    assert_eq!(offered, ["w2 · w2", "w3 · w3"]);
    assert!(tab.is_building("w1") && tab.plan_card("w1").is_none());
    assert_eq!(card.group, Some(("group".to_owned(), "Group".to_owned())));

    tab.open_plan(PlanOpen::Field(PlanField::Estimate("a2".to_owned()))).unwrap();
    assert_eq!(tab.plan.text, "10");
    tab.plan.text = "soon".to_owned();
    assert!(tab.typed_request().is_err());
    tab.plan.text = " 45 ".to_owned();
    let opened_at = analysis.snapshot.multiplan.revision;
    analysis.snapshot.multiplan.revision += 1;
    tab.set_analysis(&analysis.clone().into()).unwrap();
    let edits = vec![MultiplanEdit::SetEstimate { pr: "a2".to_owned(), minutes: Some(45) }];
    let expected = |revision: i64| (PLAN_ID.to_owned(), edits.clone(), revision);
    assert_eq!(tab.typed_request().unwrap(), expected(opened_at + 1));

    let changed = analysis.snapshot.prs.iter_mut().find(|pr| pr.id == "a2").unwrap();
    changed.estimated_minutes = Some(20);
    analysis.snapshot.multiplan.revision += 1;
    tab.set_analysis(&analysis.clone().into()).unwrap();
    assert_eq!(tab.typed_request().unwrap(), expected(opened_at));
    assert_eq!(tab.plan.text, " 45 ");

    tab.accept_change();
    assert_eq!(tab.typed_request().unwrap(), expected(opened_at + 2));
    analysis.snapshot.prs.iter_mut().find(|pr| pr.id == "a2").unwrap().estimated_minutes = Some(30);
    analysis.snapshot.multiplan.revision += 1;
    tab.set_analysis(&analysis.into()).unwrap();
    assert_eq!(tab.typed_request().unwrap(), expected(opened_at + 2));
}

#[test]
fn enabling_agent_questions_lets_a_suggestion_through_to_an_accept() {
    let mut analysis = analysis();
    let mut tab = opened(&analysis);
    tab.select_approval_pr("w3").unwrap();

    let panel = tab.panel().unwrap();
    assert!(!panel.agent_questions_enabled);
    assert!(panel.can_toggle_agent_questions);
    assert!(panel.suggested.is_empty());

    let (plan_id, enabled, revision) = tab.toggle_agent_questions_request().unwrap();
    assert_eq!(plan_id, PLAN_ID);
    assert!(enabled);
    assert_eq!(revision, analysis.snapshot.multiplan.revision);

    analysis.snapshot.multiplan.agent_questions_enabled = enabled;
    analysis.snapshot.multiplan.revision += 1;
    analysis.snapshot.questions.push(MultiplanQuestion {
        id: "question-1".to_owned(),
        multiplan_id: PLAN_ID.to_owned(),
        pr_id: Some("w3".to_owned()),
        prompt: "Proceed with the flaky integration test?".to_owned(),
        options: vec![
            MultiplanQuestionOption { id: "opt-yes".to_owned(), label: "Yes".to_owned() },
            MultiplanQuestionOption { id: "opt-no".to_owned(), label: "No".to_owned() },
        ],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "question-1-hash".to_owned(),
        source: MultiplanQuestionSource::Agent,
        rule_id: None,
        state: MultiplanQuestionState::Suggested,
    });
    tab.set_analysis(&analysis.clone().into()).unwrap();

    let panel = tab.panel().unwrap();
    assert!(panel.agent_questions_enabled);
    assert_eq!(panel.suggested.len(), 1);
    let suggestion = &panel.suggested[0];
    assert!(suggestion.can_resolve);

    let (transition, command) =
        tab.question_request(&QuestionAction::Accept(suggestion.id.clone())).unwrap();
    assert_eq!(transition.multiplan_id, PLAN_ID);
    assert_eq!(transition.question_id, "question-1");
    assert_eq!(transition.expected_revision, analysis.snapshot.multiplan.revision);
    assert!(matches!(command, QuestionCommand::Accept));
}
