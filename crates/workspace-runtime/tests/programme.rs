use shared_errors::{Error, ProgrammeRejection};
use shared_types::programme::{
    Programme, ProgrammeApproval, ProgrammeApprovedDecision, ProgrammeBucket, ProgrammeBuildWindow,
    ProgrammeCiStatus, ProgrammeDecision, ProgrammeDependency, ProgrammeDependencyKind,
    ProgrammeGroup, ProgrammePr, ProgrammePrSource, ProgrammePrStatus, ProgrammeQuestion,
    ProgrammeQuestionOption, ProgrammeQuestionSource, ProgrammeQuestionState,
    ProgrammeRepositoryState, ProgrammeSize, ProgrammeSnapshot, ProviderPrIdentity,
};
use workspace_runtime::programme::analyse_programme;

fn pr(id: &str, status: ProgrammePrStatus) -> ProgrammePr {
    ProgrammePr {
        id: id.to_owned(),
        programme_id: "programme".to_owned(),
        key: id.to_owned(),
        source: ProgrammePrSource::Provider {
            identity: ProviderPrIdentity {
                provider_account_id: "provider".to_owned(),
                repository_remote_id: "remote".to_owned(),
                remote_pull_request_id: id.to_owned(),
            },
        },
        repository_id: "repository".to_owned(),
        repository_state: ProgrammeRepositoryState::Available,
        group_id: "group".to_owned(),
        title: id.to_owned(),
        stack_id: None,
        stack_position: None,
        status,
        ci: ProgrammeCiStatus::Green,
        content_hash: "hash".to_owned(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: ProgrammeSize::M,
        estimated_minutes: Some(30),
        updated_at_ms: 0,
    }
}

fn snapshot(prs: Vec<ProgrammePr>) -> ProgrammeSnapshot {
    ProgrammeSnapshot {
        programme: Programme {
            id: "programme".to_owned(),
            title: "Programme".to_owned(),
            revision: 1,
            content_hash: "hash".to_owned(),
            repository_ids: vec!["repository".to_owned(), "repository-two".to_owned()],
            agent_questions_enabled: false,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        groups: vec![ProgrammeGroup {
            id: "group".to_owned(),
            programme_id: "programme".to_owned(),
            label: "Group".to_owned(),
            order: 0,
        }],
        prs,
        dependencies: Vec::new(),
        questions: Vec::new(),
        decisions: Vec::new(),
        approvals: Vec::new(),
        read_marks: Vec::new(),
        build_window: Some(ProgrammeBuildWindow {
            programme_id: "programme".to_owned(),
            zone: "Europe/Berlin".to_owned(),
            local_start: "23:00".to_owned(),
            local_end: None,
            days: vec![0],
            enabled: true,
        }),
    }
}

fn edge(from: &str, to: &str, kind: ProgrammeDependencyKind) -> ProgrammeDependency {
    ProgrammeDependency {
        id: format!("{from}-{to}-{kind:?}"),
        programme_id: "programme".to_owned(),
        from_pr_id: from.to_owned(),
        to_pr_id: to.to_owned(),
        kind,
        evidence: None,
    }
}

fn approve(snapshot: &mut ProgrammeSnapshot, id: &str) {
    store::refresh_programme_content_hashes(snapshot).expect("canonical hashes");
    let approved_content_hash =
        snapshot.prs.iter().find(|pr| pr.id == id).expect("PR").content_hash.clone();
    snapshot.approvals.push(ProgrammeApproval {
        pr_id: id.to_owned(),
        approved_content_hash,
        approved_by: "reviewer".to_owned(),
        approved_at_ms: 0,
        decisions: Vec::new(),
    });
}

fn bucket_ids(snapshot: &ProgrammeSnapshot, kind: ProgrammeBucket) -> Vec<String> {
    let analysis = analyse_programme(snapshot, None).expect("analysis");
    analysis.board.into_iter().find(|group| group.bucket == kind).expect("bucket").pr_ids
}

#[test]
fn groups_every_status_and_unanswered_required_question() {
    let mut data = snapshot(vec![
        pr("running", ProgrammePrStatus::InProgress),
        pr("answer", ProgrammePrStatus::WaitsYou),
        pr("fix", ProgrammePrStatus::NeedsFix),
        pr("ready", ProgrammePrStatus::ReadyMerge),
        pr("approve", ProgrammePrStatus::NotStarted),
        pr("merged", ProgrammePrStatus::Merged),
        pr("question", ProgrammePrStatus::NotStarted),
        pr("blocked", ProgrammePrStatus::NotStarted),
    ]);
    data.dependencies.push(edge("merged", "blocked", ProgrammeDependencyKind::Production));
    data.dependencies.push(edge("approve", "blocked", ProgrammeDependencyKind::Production));
    data.questions.push(ProgrammeQuestion {
        id: "question-id".to_owned(),
        programme_id: "programme".to_owned(),
        pr_id: Some("question".to_owned()),
        prompt: "Scope?".to_owned(),
        options: vec![ProgrammeQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "question-hash".to_owned(),
        source: ProgrammeQuestionSource::Rule,
        rule_id: Some("scope".to_owned()),
        state: ProgrammeQuestionState::Open,
    });
    approve(&mut data, "ready");
    let analysis = analyse_programme(&data, None).expect("analysis");
    assert_eq!(analysis.board.len(), 5);
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsAnswer), vec!["answer", "question"]);
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsApproval), vec!["approve"]);
    assert_eq!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild), vec!["ready"]);
    assert_eq!(bucket_ids(&data, ProgrammeBucket::Waiting), vec!["fix", "blocked"]);
    assert_eq!(bucket_ids(&data, ProgrammeBucket::InProgress), vec!["running"]);
    let total: usize = analysis.board.iter().map(|group| group.pr_ids.len()).sum();
    assert_eq!(total, 7);
    assert!(analysis.board.iter().all(|group| !group.pr_ids.contains(&"merged".to_owned())));
    assert_eq!(analysis.graph.nodes.len(), 8);
}

#[test]
fn current_decision_clears_question_but_stale_decision_does_not() {
    let mut data = snapshot(vec![pr("question", ProgrammePrStatus::NotStarted)]);
    data.questions.push(ProgrammeQuestion {
        id: "question-id".to_owned(),
        programme_id: "programme".to_owned(),
        pr_id: Some("question".to_owned()),
        prompt: "Scope?".to_owned(),
        options: vec![ProgrammeQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "new-hash".to_owned(),
        source: ProgrammeQuestionSource::Manual,
        rule_id: None,
        state: ProgrammeQuestionState::Answered,
    });
    data.decisions.push(ProgrammeDecision {
        question_id: "question-id".to_owned(),
        option_id: "yes".to_owned(),
        note: None,
        answered_by: "reviewer".to_owned(),
        answered_at_ms: 0,
        question_content_hash: "old-hash".to_owned(),
    });
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsAnswer), vec!["question"]);
    store::refresh_programme_content_hashes(&mut data).expect("canonical hashes");
    data.decisions[0].question_content_hash = data.questions[0].content_hash.clone();
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsApproval), vec!["question"]);
}

#[test]
fn blocking_cycle_reports_only_involved_edges() {
    let mut data = snapshot(vec![
        pr("a", ProgrammePrStatus::NotStarted),
        pr("b", ProgrammePrStatus::NotStarted),
        pr("c", ProgrammePrStatus::NotStarted),
    ]);
    data.dependencies = vec![
        edge("a", "b", ProgrammeDependencyKind::Production),
        edge("b", "a", ProgrammeDependencyKind::Production),
        edge("b", "c", ProgrammeDependencyKind::Production),
        edge("c", "a", ProgrammeDependencyKind::Relates),
    ];
    let analysis = analyse_programme(&data, None).expect("analysis");
    let cycle = analysis.graph.blocking_cycle.expect("typed cycle");
    assert_eq!(cycle.edge_ids.len(), 2);
    assert_eq!(cycle.edge_ids, ["a-b-Production", "b-a-Production"]);
    assert!(analysis.graph.critical_path.is_none());
    assert_eq!(analysis.graph.blocking_edges.len(), 3);
    assert_eq!(analysis.graph.relates_edges.len(), 1);
}

#[test]
fn reason_counts_unique_descendants_and_eligible_children() {
    let mut data = snapshot(vec![
        pr("a", ProgrammePrStatus::NotStarted),
        pr("b", ProgrammePrStatus::NotStarted),
        pr("c", ProgrammePrStatus::NotStarted),
        pr("d", ProgrammePrStatus::NotStarted),
        pr("e", ProgrammePrStatus::NotStarted),
    ]);
    data.prs[0].size = ProgrammeSize::L;
    data.prs[0].estimated_minutes = Some(75);
    data.dependencies = vec![
        edge("a", "b", ProgrammeDependencyKind::Production),
        edge("a", "c", ProgrammeDependencyKind::Production),
        edge("a", "d", ProgrammeDependencyKind::Production),
        edge("a", "e", ProgrammeDependencyKind::Production),
        edge("b", "e", ProgrammeDependencyKind::Production),
        edge("a", "b", ProgrammeDependencyKind::Production),
    ];
    data.dependencies[5].evidence = Some("declared".to_owned());
    for id in ["b", "c", "d", "e"] {
        approve(&mut data, id);
    }
    let analysis = analyse_programme(&data, Some("a")).expect("analysis");
    assert_eq!(analysis.next.len(), 5);
    let root = &analysis.next[0];
    assert_eq!(root.pr_id, "a");
    assert_eq!(root.reason.unblocked_count, 4);
    assert_eq!(root.reason.unblocked_keys, ["b", "c", "d"]);
    assert_eq!(root.reason.eligible_descendant_count, 3);
    assert_eq!(root.reason.size, ProgrammeSize::L);
    assert_eq!(root.reason.estimated_minutes, Some(75));
    assert_eq!(root.reason.context_switch_cost, 0);
    assert_eq!(analysis.graph.blocking_edges.len(), 5);
    assert_eq!(analysis.graph.blocking_edges[0].evidence.as_deref(), Some("declared"));
}

#[test]
fn ranking_ties_are_deterministic_and_unknown_minutes_last() {
    let mut data = snapshot(vec![
        pr("z", ProgrammePrStatus::NotStarted),
        pr("a", ProgrammePrStatus::NotStarted),
        pr("c", ProgrammePrStatus::NotStarted),
        pr("b", ProgrammePrStatus::NotStarted),
        pr("d", ProgrammePrStatus::NotStarted),
        pr("e", ProgrammePrStatus::NotStarted),
    ]);
    data.prs[0].estimated_minutes = None;
    data.prs[1].estimated_minutes = Some(10);
    data.prs[2].estimated_minutes = Some(20);
    data.prs[3].estimated_minutes = Some(20);
    data.prs[4].estimated_minutes = Some(20);
    data.prs[5].estimated_minutes = Some(20);
    let first = analyse_programme(&data, None).expect("first");
    data.prs.reverse();
    let second = analyse_programme(&data, None).expect("second");
    let first_ids: Vec<_> = first.next.iter().map(|item| item.pr_id.as_str()).collect();
    let second_ids: Vec<_> = second.next.iter().map(|item| item.pr_id.as_str()).collect();
    assert_eq!(first_ids.len(), 5);
    assert_eq!(first_ids, ["a", "b", "c", "d", "e"]);
    assert_eq!(first_ids, second_ids);
}

#[test]
fn bucket_priority_precedes_descendants_and_minutes() {
    let mut data = snapshot(vec![
        pr("answer", ProgrammePrStatus::WaitsYou),
        pr("approval", ProgrammePrStatus::NotStarted),
        pr("ready", ProgrammePrStatus::ReadyMerge),
        pr("waiting", ProgrammePrStatus::NeedsFix),
        pr("child", ProgrammePrStatus::Merged),
    ]);
    data.prs[0].estimated_minutes = None;
    data.prs[1].estimated_minutes = Some(100);
    data.prs[2].estimated_minutes = Some(1);
    data.dependencies.push(edge("waiting", "child", ProgrammeDependencyKind::Production));
    approve(&mut data, "ready");
    let analysis = analyse_programme(&data, None).expect("analysis");
    let ids: Vec<_> = analysis.next.iter().map(|item| item.pr_id.as_str()).collect();
    assert_eq!(ids.len(), 4);
    assert_eq!(ids, ["answer", "approval", "ready", "waiting"]);
}

#[test]
fn context_cost_precedes_group_order() {
    let mut data = snapshot(vec![
        pr("current", ProgrammePrStatus::Merged),
        pr("same-group", ProgrammePrStatus::NotStarted),
        pr("same-repository", ProgrammePrStatus::NotStarted),
    ]);
    data.groups[0].order = 1;
    data.groups.push(ProgrammeGroup {
        id: "earlier".to_owned(),
        programme_id: "programme".to_owned(),
        label: "Earlier".to_owned(),
        order: 0,
    });
    data.prs[1].repository_id = "repository-two".to_owned();
    data.prs[2].group_id = "earlier".to_owned();
    let analysis = analyse_programme(&data, Some("current")).expect("analysis");
    assert_eq!(analysis.next.len(), 2);
    assert_eq!(analysis.next[0].pr_id, "same-group");
    assert_eq!(analysis.next[0].reason.context_switch_cost, 1);
    assert_eq!(analysis.next[1].pr_id, "same-repository");
    assert_eq!(analysis.next[1].reason.context_switch_cost, 2);
    assert_eq!(analysis.graph.lanes.len(), 2);
    assert_eq!(analysis.graph.lanes[0].id, "earlier");
    let without_context = analyse_programme(&data, None).expect("without context");
    assert_eq!(without_context.next.len(), 2);
    assert_eq!(without_context.next[0].pr_id, "same-repository");
}

#[test]
fn eligible_descendants_break_equal_transitive_counts() {
    let mut data = snapshot(vec![
        pr("a", ProgrammePrStatus::NotStarted),
        pr("b", ProgrammePrStatus::NotStarted),
        pr("a-child", ProgrammePrStatus::NotStarted),
        pr("b-child", ProgrammePrStatus::NotStarted),
    ]);
    data.dependencies = vec![
        edge("a", "a-child", ProgrammeDependencyKind::Production),
        edge("b", "b-child", ProgrammeDependencyKind::Production),
    ];
    approve(&mut data, "b-child");
    let analysis = analyse_programme(&data, None).expect("analysis");
    assert_eq!(analysis.next.len(), 4);
    assert_eq!(analysis.next[0].pr_id, "b");
    assert_eq!(analysis.next[0].reason.unblocked_count, 1);
    assert_eq!(analysis.next[0].reason.eligible_descendant_count, 1);
    assert_eq!(analysis.next[1].pr_id, "a");
    assert_eq!(analysis.next[1].reason.eligible_descendant_count, 0);
}

#[test]
fn final_tie_uses_provider_identity_instead_of_display_key() {
    let mut data = snapshot(vec![
        pr("display-z", ProgrammePrStatus::NotStarted),
        pr("display-a", ProgrammePrStatus::NotStarted),
    ]);
    if let ProgrammePrSource::Provider { identity } = &mut data.prs[0].source {
        identity.remote_pull_request_id = "remote-a".to_owned();
    }
    if let ProgrammePrSource::Provider { identity } = &mut data.prs[1].source {
        identity.remote_pull_request_id = "remote-z".to_owned();
    }
    let analysis = analyse_programme(&data, None).expect("analysis");
    assert_eq!(analysis.next.len(), 2);
    assert_eq!(analysis.next[0].pr_id, "display-z");
    assert_eq!(analysis.next[1].pr_id, "display-a");
}

#[test]
fn cross_repository_stack_is_typed_refusal() {
    let mut data = snapshot(vec![
        pr("a", ProgrammePrStatus::NotStarted),
        pr("b", ProgrammePrStatus::NotStarted),
    ]);
    data.prs[0].stack_id = Some("stack".to_owned());
    data.prs[0].stack_position = Some(0);
    data.prs[1].stack_id = Some("stack".to_owned());
    data.prs[1].stack_position = Some(1);
    data.prs[1].repository_id = "repository-two".to_owned();
    data.dependencies.push(edge("a", "b", ProgrammeDependencyKind::Stack));
    assert!(matches!(
        analyse_programme(&data, None),
        Err(Error::Programme { reason: ProgrammeRejection::CrossRepositoryStack { .. } })
    ));
    data.dependencies[0].kind = ProgrammeDependencyKind::Production;
    assert!(analyse_programme(&data, None).is_ok());
    data.dependencies[0].kind = ProgrammeDependencyKind::Relates;
    assert!(analyse_programme(&data, None).is_ok());
}

#[test]
fn critical_path_counts_minutes_and_flags_unknown_nodes() {
    let mut data = snapshot(vec![
        pr("a", ProgrammePrStatus::NotStarted),
        pr("b", ProgrammePrStatus::NotStarted),
        pr("c", ProgrammePrStatus::NotStarted),
    ]);
    data.prs[0].estimated_minutes = Some(40);
    data.prs[1].estimated_minutes = None;
    data.prs[2].estimated_minutes = Some(20);
    data.dependencies = vec![
        edge("a", "b", ProgrammeDependencyKind::Production),
        edge("b", "c", ProgrammeDependencyKind::Production),
        edge("a", "c", ProgrammeDependencyKind::Relates),
    ];
    let analysis = analyse_programme(&data, None).expect("analysis");
    let path = analysis.graph.critical_path.expect("path");
    assert_eq!(path.pr_ids.len(), 3);
    assert_eq!(path.pr_ids, ["a", "b", "c"]);
    assert_eq!(path.edge_ids.len(), 2);
    assert_eq!(path.edge_ids, ["a-b-Production", "b-c-Production"]);
    assert_eq!(path.minutes, 60);
    assert_eq!(path.unknown_minute_pr_ids, ["b"]);
}

#[test]
fn missing_repository_remains_typed_and_preserves_prs() {
    let mut data = snapshot(vec![pr("a", ProgrammePrStatus::NotStarted)]);
    data.prs[0].repository_state = ProgrammeRepositoryState::Unavailable {
        reason: shared_types::repository_unavailable::RepositoryUnavailableReason::Missing,
    };
    let analysis = analyse_programme(&data, None).expect("analysis");
    assert_eq!(analysis.graph.nodes.len(), 1);
    assert_eq!(analysis.unavailable_repositories.len(), 1);
    assert_eq!(analysis.board.len(), 5);
    assert_eq!(bucket_ids(&data, ProgrammeBucket::Waiting), vec!["a"]);
    assert!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild).is_empty());
    assert_eq!(analysis.unavailable_repositories[0].repository_id, "repository");
    assert_eq!(
        analysis.unavailable_repositories[0].reason,
        shared_types::repository_unavailable::RepositoryUnavailableReason::Missing
    );
}

#[test]
fn suggested_and_withdrawn_questions_do_not_block() {
    let mut data = snapshot(vec![pr("a", ProgrammePrStatus::NotStarted)]);
    approve(&mut data, "a");
    data.questions.push(ProgrammeQuestion {
        id: "suggestion".to_owned(),
        programme_id: "programme".to_owned(),
        pr_id: Some("a".to_owned()),
        prompt: "Suggestion?".to_owned(),
        options: vec![ProgrammeQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "suggestion-hash".to_owned(),
        source: ProgrammeQuestionSource::Agent,
        rule_id: None,
        state: ProgrammeQuestionState::Suggested,
    });
    data.questions.push(ProgrammeQuestion {
        id: "withdrawn".to_owned(),
        programme_id: "programme".to_owned(),
        pr_id: Some("a".to_owned()),
        prompt: "Old rule?".to_owned(),
        options: vec![ProgrammeQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "withdrawn-hash".to_owned(),
        source: ProgrammeQuestionSource::Rule,
        rule_id: Some("old-rule".to_owned()),
        state: ProgrammeQuestionState::Withdrawn,
    });
    assert_eq!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild), vec!["a"]);
    data.questions[0].state = ProgrammeQuestionState::Open;
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsAnswer), vec!["a"]);
}

#[test]
fn programme_questions_do_not_change_per_pr_buckets_or_approvals() {
    let mut data = snapshot(vec![
        pr("first", ProgrammePrStatus::NotStarted),
        pr("second", ProgrammePrStatus::NotStarted),
    ]);
    approve(&mut data, "first");
    approve(&mut data, "second");
    data.questions.push(ProgrammeQuestion {
        id: "programme-question".to_owned(),
        programme_id: "programme".to_owned(),
        pr_id: None,
        prompt: "Release?".to_owned(),
        options: vec![ProgrammeQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "programme-question-hash".to_owned(),
        source: ProgrammeQuestionSource::Manual,
        rule_id: None,
        state: ProgrammeQuestionState::Open,
    });
    assert_eq!(data.prs.len(), 2);
    assert_eq!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild), vec!["first", "second"]);
    data.questions[0].state = ProgrammeQuestionState::Answered;
    data.decisions.push(ProgrammeDecision {
        question_id: "programme-question".to_owned(),
        option_id: "yes".to_owned(),
        note: None,
        answered_by: "reviewer".to_owned(),
        answered_at_ms: 0,
        question_content_hash: "programme-question-hash".to_owned(),
    });
    assert_eq!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild), vec!["first", "second"]);
    data.questions.push(ProgrammeQuestion {
        id: "second-question".to_owned(),
        programme_id: "programme".to_owned(),
        pr_id: Some("second".to_owned()),
        prompt: "Scope?".to_owned(),
        options: vec![ProgrammeQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() }],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "second-question-hash".to_owned(),
        source: ProgrammeQuestionSource::Manual,
        rule_id: None,
        state: ProgrammeQuestionState::Open,
    });
    assert_eq!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild), vec!["first"]);
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsAnswer), vec!["second"]);
}

#[test]
fn changed_selected_answer_or_note_invalidates_approval() {
    let mut data = snapshot(vec![pr("a", ProgrammePrStatus::NotStarted)]);
    data.questions.push(ProgrammeQuestion {
        id: "question".to_owned(),
        programme_id: "programme".to_owned(),
        pr_id: Some("a".to_owned()),
        prompt: "Which?".to_owned(),
        options: vec![
            ProgrammeQuestionOption { id: "yes".to_owned(), label: "Yes".to_owned() },
            ProgrammeQuestionOption { id: "no".to_owned(), label: "No".to_owned() },
        ],
        recommended_option_id: None,
        recommendation_note: None,
        required: true,
        content_hash: "question-hash".to_owned(),
        source: ProgrammeQuestionSource::Manual,
        rule_id: None,
        state: ProgrammeQuestionState::Answered,
    });
    data.decisions.push(ProgrammeDecision {
        question_id: "question".to_owned(),
        option_id: "yes".to_owned(),
        note: Some("first".to_owned()),
        answered_by: "reviewer".to_owned(),
        answered_at_ms: 0,
        question_content_hash: "question-hash".to_owned(),
    });
    store::refresh_programme_content_hashes(&mut data).expect("canonical question hash");
    data.decisions[0].question_content_hash = data.questions[0].content_hash.clone();
    store::refresh_programme_content_hashes(&mut data).expect("canonical PR hash");
    data.approvals.push(ProgrammeApproval {
        pr_id: "a".to_owned(),
        approved_content_hash: data.prs[0].content_hash.clone(),
        approved_by: "reviewer".to_owned(),
        approved_at_ms: 0,
        decisions: vec![ProgrammeApprovedDecision {
            question_id: "question".to_owned(),
            option_id: "yes".to_owned(),
            note: Some("first".to_owned()),
            question_content_hash: data.questions[0].content_hash.clone(),
        }],
    });
    assert_eq!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild), vec!["a"]);
    data.decisions[0].option_id = "no".to_owned();
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsApproval), vec!["a"]);
    data.decisions[0].option_id = "yes".to_owned();
    data.decisions[0].note = Some("changed".to_owned());
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsApproval), vec!["a"]);
    data.decisions[0].note = Some("first".to_owned());
    assert_eq!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild), vec!["a"]);
    data.questions[0].prompt = "Changed question with unchanged receipt hash?".to_owned();
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsAnswer), vec!["a"]);
}

#[test]
fn enabled_window_without_days_is_not_build_eligible() {
    let mut data = snapshot(vec![pr("a", ProgrammePrStatus::NotStarted)]);
    approve(&mut data, "a");
    data.build_window.as_mut().expect("window").days.clear();
    assert_eq!(bucket_ids(&data, ProgrammeBucket::Waiting), vec!["a"]);
    let analysis = analyse_programme(&data, None).expect("analysis");
    assert_eq!(analysis.next.len(), 1);
    assert_eq!(analysis.next[0].reason.eligible_descendant_count, 0);
}

#[test]
fn transitive_descendants_precede_cheaper_competing_candidates() {
    let mut data = snapshot(vec![
        pr("a-cheap", ProgrammePrStatus::NotStarted),
        pr("z-root", ProgrammePrStatus::NotStarted),
        pr("middle", ProgrammePrStatus::NotStarted),
        pr("leaf", ProgrammePrStatus::NotStarted),
    ]);
    data.prs[0].estimated_minutes = Some(1);
    data.prs[1].estimated_minutes = Some(100);
    data.dependencies = vec![
        edge("z-root", "middle", ProgrammeDependencyKind::Production),
        edge("middle", "leaf", ProgrammeDependencyKind::Production),
        edge("a-cheap", "leaf", ProgrammeDependencyKind::Production),
    ];
    let analysis = analyse_programme(&data, None).expect("analysis");
    assert_eq!(analysis.next.len(), 4);
    assert_eq!(analysis.next[0].pr_id, "z-root");
    assert_eq!(analysis.next[0].reason.unblocked_count, 2);
    assert_eq!(analysis.next[1].pr_id, "a-cheap");
    assert_eq!(analysis.next[1].reason.unblocked_count, 1);
    assert_eq!(analysis.next[0].reason.eligible_descendant_count, 0);
    assert_eq!(analysis.next[1].reason.eligible_descendant_count, 0);
}

#[test]
fn critical_path_prefers_minutes_over_longer_competing_path() {
    let mut data = snapshot(vec![
        pr("a-light", ProgrammePrStatus::NotStarted),
        pr("b-light", ProgrammePrStatus::NotStarted),
        pr("z-heavy", ProgrammePrStatus::NotStarted),
        pr("sink", ProgrammePrStatus::NotStarted),
    ]);
    data.prs[0].estimated_minutes = Some(1);
    data.prs[1].estimated_minutes = Some(1);
    data.prs[2].estimated_minutes = Some(100);
    data.prs[3].estimated_minutes = Some(10);
    data.dependencies = vec![
        edge("a-light", "b-light", ProgrammeDependencyKind::Production),
        edge("b-light", "sink", ProgrammeDependencyKind::Production),
        edge("z-heavy", "sink", ProgrammeDependencyKind::Production),
    ];
    let analysis = analyse_programme(&data, None).expect("analysis");
    assert_eq!(analysis.graph.nodes.len(), 4);
    assert_eq!(analysis.graph.blocking_edges.len(), 3);
    let path = analysis.graph.critical_path.expect("weighted path");
    assert_eq!(path.pr_ids, ["z-heavy", "sink"]);
    assert_eq!(path.edge_ids, ["z-heavy-sink-Production"]);
    assert_eq!(path.minutes, 110);
}

#[test]
fn material_edit_with_unchanged_hash_invalidates_approval() {
    let mut data = snapshot(vec![pr("a", ProgrammePrStatus::NotStarted)]);
    approve(&mut data, "a");
    assert_eq!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild), ["a"]);
    let old_hash = data.prs[0].content_hash.clone();
    data.prs[0].title = "Changed material plan".to_owned();
    assert_eq!(data.prs[0].content_hash, old_hash);
    let analysis = analyse_programme(&data, None).expect("analysis");
    assert_eq!(analysis.snapshot.prs.len(), 1);
    assert_ne!(analysis.snapshot.prs[0].content_hash, old_hash);
    assert_eq!(analysis.snapshot.approvals[0].approved_content_hash, old_hash);
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsApproval), ["a"]);
}

#[test]
fn invalidated_approval_receipt_cannot_become_current() {
    let mut data = snapshot(vec![pr("a", ProgrammePrStatus::NotStarted)]);
    approve(&mut data, "a");
    assert_eq!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild), ["a"]);
    data.approvals[0].approved_content_hash = format!("invalidated:{}", data.prs[0].content_hash);
    assert_eq!(bucket_ids(&data, ProgrammeBucket::NeedsApproval), ["a"]);
}

#[test]
fn invalid_clock_or_zone_cannot_be_ready_to_build() {
    let mut data = snapshot(vec![pr("a", ProgrammePrStatus::NotStarted)]);
    approve(&mut data, "a");
    assert_eq!(bucket_ids(&data, ProgrammeBucket::ReadyToBuild), ["a"]);
    data.build_window.as_mut().expect("window").local_start = "99:99".to_owned();
    assert!(analyse_programme(&data, None).is_err());
    data.build_window.as_mut().expect("window").local_start = "23:00".to_owned();
    data.build_window.as_mut().expect("window").local_end = Some("24:00".to_owned());
    assert!(analyse_programme(&data, None).is_err());
    data.build_window.as_mut().expect("window").local_end = None;
    data.build_window.as_mut().expect("window").zone = "Europe/Not_A_Zone".to_owned();
    assert!(analyse_programme(&data, None).is_err());
}
