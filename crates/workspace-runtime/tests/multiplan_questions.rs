use diesel::prelude::*;
use shared_errors::{Error, MultiplanRejection};
use shared_types::multiplan::{
    Multiplan, MultiplanAgentQuestionsRequest, MultiplanAnswerRequest, MultiplanApprovalState,
    MultiplanAskRequest, MultiplanCiStatus, MultiplanGroup, MultiplanPr, MultiplanPrSource,
    MultiplanPrStatus, MultiplanQuestionState, MultiplanQuestionTransitionRequest,
    MultiplanRepository, MultiplanRepositoryState, MultiplanSize, MultiplanSnapshot,
    MultiplanSuggestionResolution, MultiplanSuggestionResolutionRequest,
};
use shared_types::repository_unavailable::RepositoryUnavailableReason;
use store::{
    SqlStore, load_multiplan, open_app_sql_store, open_migrated, pr_content_hash,
    refresh_multiplan_content_hashes, save_multiplan_at_revision, sql_database_path, sql_schema,
};
use workspace_runtime::multiplan::{approval_state, approve, queued_builds};
use workspace_runtime::multiplan_questions::{
    MultiplanQuestionRule, MultiplanRuleObservation, answer_question, ask_question, list_questions,
    propose_agent_question, question_counts, reopen_question, resolve_pr_key, resolve_suggestion,
    set_agent_questions_enabled, sync_rule_question,
};

const MULTIPLAN_ID: &str = "multiplan-questions";
const PR_ID: &str = "pr-a";
const OTHER_PR_ID: &str = "pr-b";
const HASH_LENGTH: usize = 64;

fn hash(character: char) -> String {
    character.to_string().repeat(HASH_LENGTH)
}

fn fixture(agent_questions_enabled: bool) -> MultiplanSnapshot {
    let pr = MultiplanPr {
        id: PR_ID.to_owned(),
        multiplan_id: MULTIPLAN_ID.to_owned(),
        key: "GV-1".to_owned(),
        source: MultiplanPrSource::Local { branch_ref: "refs/heads/a".to_owned() },
        repository_id: "missing-repository".to_owned(),
        repository: MultiplanRepository::unresolved("missing-repository"),
        repository_state: MultiplanRepositoryState::Unavailable {
            reason: RepositoryUnavailableReason::Missing,
        },
        group_id: "group-a".to_owned(),
        title: "First PR".to_owned(),
        stack_id: None,
        stack_position: None,
        status: MultiplanPrStatus::WaitsYou,
        ci: MultiplanCiStatus::Unknown,
        content_hash: hash('a'),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::S,
        estimated_minutes: None,
        updated_at_ms: 2,
    };
    let mut other = pr.clone();
    other.id = OTHER_PR_ID.to_owned();
    other.key = "GV-2".to_owned();
    other.source = MultiplanPrSource::Local { branch_ref: "refs/heads/b".to_owned() };
    other.status = MultiplanPrStatus::NotStarted;
    let mut snapshot = MultiplanSnapshot {
        multiplan: Multiplan {
            id: MULTIPLAN_ID.to_owned(),
            title: "Release".to_owned(),
            revision: 1,
            content_hash: hash('b'),
            repository_ids: vec!["missing-repository".to_owned()],
            agent_questions_enabled,
            created_at_ms: 1,
            updated_at_ms: 2,
        },
        groups: vec![MultiplanGroup {
            id: "group-a".to_owned(),
            multiplan_id: MULTIPLAN_ID.to_owned(),
            label: "Group".to_owned(),
            order: 0,
        }],
        prs: vec![pr, other],
        dependencies: Vec::new(),
        questions: Vec::new(),
        decisions: Vec::new(),
        approvals: Vec::new(),
        read_marks: Vec::new(),
        build_window: None,
    };
    refresh_multiplan_content_hashes(&mut snapshot).expect("fixture hashes");
    snapshot
}

fn open_store(agent_questions_enabled: bool) -> (tempfile::TempDir, SqlStore) {
    let directory = tempfile::tempdir().expect("temporary directory");
    let store = open_app_sql_store(directory.path()).expect("open store");
    save_multiplan_at_revision(&store, fixture(agent_questions_enabled), None)
        .expect("save fixture");
    (directory, store)
}

fn open_available_store() -> (tempfile::TempDir, SqlStore) {
    let (directory, store) = open_store(false);
    let repository =
        git2::Repository::init(directory.path().join("repository")).expect("initialize repository");
    let git_directory = repository.path().canonicalize().expect("Git directory");
    let mut connection = open_migrated(&sql_database_path(directory.path())).expect("database");
    let inserted = diesel::insert_into(sql_schema::repository::table)
        .values((
            sql_schema::repository::id.eq("missing-repository"),
            sql_schema::repository::canonical_git_dir
                .eq(git_directory.to_str().expect("git directory path")),
            sql_schema::repository::display_name.eq("Fixture"),
            sql_schema::repository::last_opened_at.eq(1_i64),
            sql_schema::repository::pinned_rank.eq(None::<i32>),
        ))
        .execute(&mut connection)
        .expect("repository row");
    assert_eq!(inserted, 1);
    (directory, store)
}

fn ask_request(pr_id: Option<&str>, revision: i64) -> MultiplanAskRequest {
    MultiplanAskRequest {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: pr_id.map(str::to_owned),
        prompt: "Which path?".to_owned(),
        options: vec!["Ship".to_owned(), "Wait".to_owned()],
        recommended_option_index: Some(0),
        recommendation_note: Some("Ready".to_owned()),
        required: true,
        expected_revision: revision,
    }
}

fn open_count(
    counts: &[shared_types::multiplan::MultiplanQuestionCount],
    pr_id: Option<&str>,
) -> u32 {
    counts.iter().find(|count| count.pr_id.as_deref() == pr_id).expect("question count").open_count
}

#[test]
fn ask_answer_reopen_recomputes_counts_with_missing_repository() {
    let (_directory, store) = open_store(false);
    let asked = ask_question(&store, ask_request(Some(PR_ID), 1), 10).expect("ask PR question");
    assert_eq!(asked.question.state, MultiplanQuestionState::Open);
    assert_eq!(open_count(&asked.counts, None), 1);
    assert_eq!(open_count(&asked.counts, Some(PR_ID)), 1);
    let multiplan_asked = ask_question(&store, ask_request(None, asked.revision), 11)
        .expect("ask multiplan question");
    assert_eq!(open_count(&multiplan_asked.counts, None), 2);
    assert_eq!(open_count(&multiplan_asked.counts, Some(PR_ID)), 1);
    assert_eq!(open_count(&multiplan_asked.counts, Some(OTHER_PR_ID)), 0);
    let answered = answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: Some(PR_ID.to_owned()),
            question_id: asked.question.id.clone(),
            option_id: asked.question.options[0].id.clone(),
            note: Some("Chosen after review".to_owned()),
            expected_revision: multiplan_asked.revision,
            expected_question_hash: asked.question.content_hash.clone(),
        },
        "reviewer",
        12,
    )
    .expect("answer");
    assert_eq!(answered.question.state, MultiplanQuestionState::Answered);
    assert_eq!(
        answered.decision.as_ref().expect("decision").note.as_deref(),
        Some("Chosen after review")
    );
    assert_eq!(open_count(&answered.counts, None), 1);
    assert_eq!(open_count(&answered.counts, Some(PR_ID)), 0);
    assert_eq!(answered.repository_state, Some(MultiplanRepositoryState::NotOpenedLocally));
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.prs.len(), 2);
    assert_eq!(loaded.prs[0].status, MultiplanPrStatus::NotStarted);
    let reopened = reopen_question(
        &store,
        MultiplanQuestionTransitionRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: Some(PR_ID.to_owned()),
            question_id: asked.question.id,
            expected_revision: answered.revision,
            expected_question_hash: answered.question.content_hash,
        },
        13,
    )
    .expect("reopen");
    assert_eq!(reopened.question.state, MultiplanQuestionState::Open);
    assert!(reopened.decision.is_none());
    assert_eq!(open_count(&reopened.counts, None), 2);
    assert_eq!(open_count(&reopened.counts, Some(PR_ID)), 1);
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.prs.len(), 2);
    assert_eq!(loaded.prs[0].status, MultiplanPrStatus::WaitsYou);
    assert_eq!(loaded.questions.len(), 2);
    assert!(loaded.decisions.is_empty());
}

#[test]
fn approved_answer_can_reopen_and_reapprove_after_a_new_answer() {
    let (_directory, store) = open_available_store();
    let asked = ask_question(&store, ask_request(Some(PR_ID), 1), 10).expect("ask");
    let answered = answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: Some(PR_ID.to_owned()),
            question_id: asked.question.id.clone(),
            option_id: asked.question.options[0].id.clone(),
            note: None,
            expected_revision: asked.revision,
            expected_question_hash: asked.question.content_hash,
        },
        "reviewer",
        11,
    )
    .expect("answer");
    let approved = approve(
        &store,
        MULTIPLAN_ID,
        "GV-1",
        answered.revision,
        answered.pr_content_hash.as_deref().expect("answered PR hash"),
    )
    .expect("approve answered PR");
    let before = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(before.decisions.len(), 1);
    let queued = queued_builds(&before).expect("approved queue");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].pr_id, PR_ID);
    let reopened = reopen_question(
        &store,
        MultiplanQuestionTransitionRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: Some(PR_ID.to_owned()),
            question_id: asked.question.id,
            expected_revision: approved.multiplan_revision,
            expected_question_hash: answered.question.content_hash,
        },
        12,
    )
    .expect("reopen approved answer");
    let changed = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(changed.multiplan.revision, reopened.revision);
    assert_eq!(changed.questions.len(), 1);
    assert_eq!(changed.questions[0], reopened.question);
    assert_eq!(changed.questions[0].state, MultiplanQuestionState::Open);
    assert_eq!(changed.decisions.len(), 0);
    assert_eq!(changed.approvals.len(), 1);
    assert_eq!(changed.approvals[0], approved.approval);
    assert_eq!(approval_state(&changed, PR_ID).expect("state"), MultiplanApprovalState::Changed);
    assert_eq!(queued_builds(&changed).expect("reopened queue").len(), 0);
    assert!(matches!(
        approve(
            &store,
            MULTIPLAN_ID,
            "GV-1",
            reopened.revision,
            reopened.pr_content_hash.as_deref().expect("reopened PR hash"),
        ),
        Err(Error::Multiplan { reason: MultiplanRejection::QuestionsOpen })
    ));
    let answered_again = answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: Some(PR_ID.to_owned()),
            question_id: reopened.question.id,
            option_id: reopened.question.options[1].id.clone(),
            note: None,
            expected_revision: reopened.revision,
            expected_question_hash: reopened.question.content_hash,
        },
        "reviewer",
        13,
    )
    .expect("answer reopened question");
    let changed_answer = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(changed_answer.decisions.len(), 1);
    assert_eq!(
        approval_state(&changed_answer, PR_ID).expect("state"),
        MultiplanApprovalState::Changed
    );
    assert_eq!(queued_builds(&changed_answer).expect("changed answer queue").len(), 0);
    let reapproved = approve(
        &store,
        MULTIPLAN_ID,
        "GV-1",
        answered_again.revision,
        answered_again.pr_content_hash.as_deref().expect("new answer PR hash"),
    )
    .expect("reapprove changed answer");
    assert_ne!(reapproved.approval.approved_content_hash, approved.approval.approved_content_hash);
    let ready = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(approval_state(&ready, PR_ID).expect("state"), MultiplanApprovalState::Approved);
    let queued = queued_builds(&ready).expect("reapproved queue");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].pr_id, PR_ID);
}

#[test]
fn approved_rule_answer_can_withdraw_and_reapprove_without_the_decision() {
    let (_directory, store) = open_available_store();
    let asked = sync_rule_question(
        &store,
        MultiplanRuleObservation {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: PR_ID.to_owned(),
            rule: MultiplanQuestionRule::MissingReviewer,
            evidence_id: "provider-pr-1".to_owned(),
            active: true,
            expected_revision: 1,
        },
        10,
    )
    .expect("rule")
    .expect("new rule");
    let answered = answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: Some(PR_ID.to_owned()),
            question_id: asked.question.id,
            option_id: asked.question.options[0].id.clone(),
            note: None,
            expected_revision: asked.revision,
            expected_question_hash: asked.question.content_hash,
        },
        "reviewer",
        11,
    )
    .expect("answer rule question");
    let approved = approve(
        &store,
        MULTIPLAN_ID,
        "GV-1",
        answered.revision,
        answered.pr_content_hash.as_deref().expect("answered PR hash"),
    )
    .expect("approve answered rule");
    let before = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(before.decisions.len(), 1);
    let queued = queued_builds(&before).expect("approved queue");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].pr_id, PR_ID);
    let withdrawn = sync_rule_question(
        &store,
        MultiplanRuleObservation {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: PR_ID.to_owned(),
            rule: MultiplanQuestionRule::MissingReviewer,
            evidence_id: "provider-pr-1".to_owned(),
            active: false,
            expected_revision: approved.multiplan_revision,
        },
        12,
    )
    .expect("clear evidence after approval")
    .expect("withdraw approved rule");
    let changed = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(changed.multiplan.revision, withdrawn.revision);
    assert_eq!(changed.questions.len(), 1);
    assert_eq!(changed.questions[0], withdrawn.question);
    assert_eq!(changed.questions[0].state, MultiplanQuestionState::Withdrawn);
    assert_eq!(changed.decisions.len(), 0);
    assert_eq!(changed.approvals.len(), 1);
    assert_eq!(changed.approvals[0], approved.approval);
    assert_eq!(approval_state(&changed, PR_ID).expect("state"), MultiplanApprovalState::Changed);
    assert_eq!(queued_builds(&changed).expect("withdrawn queue").len(), 0);
    let reapproved = approve(
        &store,
        MULTIPLAN_ID,
        "GV-1",
        withdrawn.revision,
        withdrawn.pr_content_hash.as_deref().expect("withdrawn PR hash"),
    )
    .expect("reapprove without withdrawn question");
    assert_eq!(approved.approval.decisions.len(), 1);
    assert_eq!(reapproved.approval.decisions.len(), 0);
    let ready = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(approval_state(&ready, PR_ID).expect("state"), MultiplanApprovalState::Approved);
    let queued = queued_builds(&ready).expect("reapproved queue");
    assert_eq!(queued.len(), 1);
    assert_eq!(queued[0].pr_id, PR_ID);
}

#[test]
fn optional_question_does_not_move_pr_into_needs_answer() {
    let (_directory, store) = open_store(false);
    let mut optional_request = ask_request(Some(OTHER_PR_ID), 1);
    optional_request.required = false;
    let optional = ask_question(&store, optional_request, 10).expect("ask optional question");
    assert_eq!(open_count(&optional.counts, Some(OTHER_PR_ID)), 1);
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.prs.len(), 2);
    assert_eq!(loaded.prs[1].status, MultiplanPrStatus::NotStarted);
    let required = ask_question(&store, ask_request(Some(OTHER_PR_ID), optional.revision), 11)
        .expect("ask required question");
    assert_eq!(open_count(&required.counts, Some(OTHER_PR_ID)), 2);
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.prs.len(), 2);
    assert_eq!(loaded.prs[1].status, MultiplanPrStatus::WaitsYou);
    let answered = answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: Some(OTHER_PR_ID.to_owned()),
            question_id: required.question.id,
            option_id: required.question.options[0].id.clone(),
            note: None,
            expected_revision: required.revision,
            expected_question_hash: required.question.content_hash,
        },
        "reviewer",
        12,
    )
    .expect("answer required question");
    assert_eq!(open_count(&answered.counts, Some(OTHER_PR_ID)), 1);
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.prs.len(), 2);
    assert_eq!(loaded.prs[1].status, MultiplanPrStatus::NotStarted);
}

#[test]
fn answering_succeeds_after_a_registered_repository_directory_disappears() {
    let (directory, store) = open_store(false);
    let git_directory = directory.path().join("repository.git");
    std::fs::create_dir(&git_directory).expect("git directory");
    std::fs::write(git_directory.join("HEAD"), "ref: refs/heads/main\n").expect("head");
    std::fs::write(git_directory.join("config"), "[core]\n\tbare = true\n").expect("config");
    std::fs::create_dir(git_directory.join("objects")).expect("objects");
    std::fs::create_dir(git_directory.join("refs")).expect("refs");
    let mut connection = open_migrated(&sql_database_path(directory.path())).expect("database");
    diesel::insert_into(sql_schema::repository::table)
        .values((
            sql_schema::repository::id.eq("missing-repository"),
            sql_schema::repository::canonical_git_dir
                .eq(git_directory.to_str().expect("git directory path")),
            sql_schema::repository::display_name.eq("Fixture"),
            sql_schema::repository::last_opened_at.eq(1_i64),
            sql_schema::repository::pinned_rank.eq(None::<i32>),
        ))
        .execute(&mut connection)
        .expect("repository row");
    drop(connection);
    let present = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(present.prs.len(), 2);
    assert_eq!(present.prs[0].repository_state, MultiplanRepositoryState::Available);
    std::fs::remove_dir_all(&git_directory).expect("remove git directory");
    let asked = ask_question(&store, ask_request(Some(PR_ID), 1), 10).expect("ask");
    let answered = answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: Some(PR_ID.to_owned()),
            question_id: asked.question.id,
            option_id: asked.question.options[0].id.clone(),
            note: None,
            expected_revision: asked.revision,
            expected_question_hash: asked.question.content_hash,
        },
        "reviewer",
        11,
    )
    .expect("answer after disappearance");
    assert_eq!(
        answered.repository_state,
        Some(MultiplanRepositoryState::Unavailable {
            reason: RepositoryUnavailableReason::Missing,
        })
    );
}

#[test]
fn stale_revision_and_question_hash_refuse_without_writing() {
    let (_directory, store) = open_store(false);
    let asked = ask_question(&store, ask_request(Some(PR_ID), 1), 10).expect("ask");
    let request = MultiplanAnswerRequest {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: Some(PR_ID.to_owned()),
        question_id: asked.question.id.clone(),
        option_id: asked.question.options[0].id.clone(),
        note: None,
        expected_revision: 1,
        expected_question_hash: asked.question.content_hash.clone(),
    };
    assert!(matches!(
        answer_question(&store, request.clone(), "reviewer", 11),
        Err(Error::MultiplanRevisionStale { .. })
    ));
    let mut wrong_hash = request;
    wrong_hash.expected_revision = asked.revision;
    wrong_hash.expected_question_hash = hash('f');
    assert!(matches!(
        answer_question(&store, wrong_hash, "reviewer", 11),
        Err(Error::Multiplan { reason: MultiplanRejection::StaleQuestionHash })
    ));
    let listed = list_questions(&store, MULTIPLAN_ID, Some(PR_ID)).expect("list");
    assert_eq!(listed.questions.len(), 1);
    assert_eq!(listed.questions[0].state, MultiplanQuestionState::Open);
    assert_eq!(listed.revision, asked.revision);
}

#[test]
fn multiplan_question_can_be_answered_without_a_pr() {
    let (_directory, store) = open_store(false);
    let asked = ask_question(&store, ask_request(None, 1), 10).expect("ask multiplan question");
    let answered = answer_question(
        &store,
        MultiplanAnswerRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: None,
            question_id: asked.question.id,
            option_id: asked.question.options[1].id.clone(),
            note: None,
            expected_revision: asked.revision,
            expected_question_hash: asked.question.content_hash,
        },
        "reviewer",
        11,
    )
    .expect("answer multiplan question");
    assert_eq!(answered.question.state, MultiplanQuestionState::Answered);
    assert_eq!(answered.decision.expect("decision").option_id, "option-2");
    assert_eq!(open_count(&answered.counts, None), 0);
    assert!(answered.repository_state.is_none());
}

#[test]
fn agent_suggestions_are_opt_in_and_accept_or_dismiss_recomputes_counts() {
    let (_disabled_directory, disabled) = open_store(false);
    assert!(matches!(
        propose_agent_question(&disabled, ask_request(Some(PR_ID), 1), 10),
        Err(Error::Multiplan { reason: MultiplanRejection::AgentSuggestionsDisabled })
    ));
    let (_directory, store) = open_store(true);
    let before = load_multiplan(&store, MULTIPLAN_ID).expect("load before").expect("multiplan");
    let expected_hash = before
        .prs
        .iter()
        .find(|pr| pr.id == PR_ID)
        .expect("PR before suggestion")
        .content_hash
        .clone();
    let first =
        propose_agent_question(&store, ask_request(Some(PR_ID), 1), 10).expect("first suggestion");
    assert_eq!(first.question.state, MultiplanQuestionState::Suggested);
    let snapshot = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(snapshot.prs.len(), before.prs.len());
    let persisted_pr = snapshot.prs.iter().find(|pr| pr.id == PR_ID).expect("persisted PR");
    assert_eq!(persisted_pr.content_hash, expected_hash);
    assert_eq!(pr_content_hash(&snapshot, PR_ID).expect("canonical PR hash"), expected_hash);
    assert_eq!(first.pr_content_hash.as_deref(), Some(expected_hash.as_str()));
    assert_eq!(open_count(&first.counts, None), 0);
    let second = propose_agent_question(&store, ask_request(Some(PR_ID), first.revision), 11)
        .expect("second suggestion");
    assert_eq!(second.pr_content_hash.as_deref(), Some(expected_hash.as_str()));
    assert_eq!(open_count(&second.counts, None), 0);
    let accepted = resolve_suggestion(
        &store,
        MultiplanSuggestionResolutionRequest {
            transition: MultiplanQuestionTransitionRequest {
                multiplan_id: MULTIPLAN_ID.to_owned(),
                pr_id: Some(PR_ID.to_owned()),
                question_id: first.question.id,
                expected_revision: second.revision,
                expected_question_hash: first.question.content_hash,
            },
            resolution: MultiplanSuggestionResolution::Accept,
        },
        12,
    )
    .expect("accept");
    assert_eq!(accepted.question.state, MultiplanQuestionState::Open);
    assert_ne!(accepted.pr_content_hash.as_deref(), Some(expected_hash.as_str()));
    assert_eq!(open_count(&accepted.counts, None), 1);
    let dismissed = resolve_suggestion(
        &store,
        MultiplanSuggestionResolutionRequest {
            transition: MultiplanQuestionTransitionRequest {
                multiplan_id: MULTIPLAN_ID.to_owned(),
                pr_id: Some(PR_ID.to_owned()),
                question_id: second.question.id,
                expected_revision: accepted.revision,
                expected_question_hash: second.question.content_hash,
            },
            resolution: MultiplanSuggestionResolution::Dismiss,
        },
        13,
    )
    .expect("dismiss");
    assert_eq!(dismissed.question.state, MultiplanQuestionState::Withdrawn);
    assert_eq!(dismissed.pr_content_hash, accepted.pr_content_hash);
    assert_eq!(open_count(&dismissed.counts, None), 1);
    assert_eq!(open_count(&dismissed.counts, Some(PR_ID)), 1);
}

#[test]
fn disabling_agent_questions_withdraws_pending_suggestions() {
    let (_directory, store) = open_store(false);
    let enabled = set_agent_questions_enabled(
        &store,
        MultiplanAgentQuestionsRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            enabled: true,
            expected_revision: 1,
        },
        10,
    )
    .expect("enable suggestions");
    let suggested = propose_agent_question(&store, ask_request(Some(PR_ID), enabled.revision), 11)
        .expect("suggest");
    let disabled = set_agent_questions_enabled(
        &store,
        MultiplanAgentQuestionsRequest {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            enabled: false,
            expected_revision: suggested.revision,
        },
        12,
    )
    .expect("disable suggestions");
    assert_eq!(disabled.questions.len(), 1);
    assert_eq!(disabled.questions[0].state, MultiplanQuestionState::Withdrawn);
    assert_eq!(open_count(&disabled.counts, None), 0);
}

#[test]
fn rule_question_is_stable_and_withdraws_when_evidence_clears() {
    let (_directory, store) = open_store(false);
    let first = sync_rule_question(
        &store,
        MultiplanRuleObservation {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: PR_ID.to_owned(),
            rule: MultiplanQuestionRule::MissingReviewer,
            evidence_id: "provider-pr-1".to_owned(),
            active: true,
            expected_revision: 1,
        },
        10,
    )
    .expect("rule")
    .expect("new rule");
    assert_eq!(open_count(&first.counts, None), 1);
    assert!(
        sync_rule_question(
            &store,
            MultiplanRuleObservation {
                multiplan_id: MULTIPLAN_ID.to_owned(),
                pr_id: PR_ID.to_owned(),
                rule: MultiplanQuestionRule::MissingReviewer,
                evidence_id: "provider-pr-1".to_owned(),
                active: true,
                expected_revision: first.revision,
            },
            11,
        )
        .expect("rerun")
        .is_none()
    );
    let withdrawn = sync_rule_question(
        &store,
        MultiplanRuleObservation {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            pr_id: PR_ID.to_owned(),
            rule: MultiplanQuestionRule::MissingReviewer,
            evidence_id: "provider-pr-1".to_owned(),
            active: false,
            expected_revision: first.revision,
        },
        12,
    )
    .expect("clear evidence")
    .expect("withdraw");
    assert_eq!(withdrawn.question.id, first.question.id);
    assert_eq!(withdrawn.question.state, MultiplanQuestionState::Withdrawn);
    assert_eq!(open_count(&withdrawn.counts, None), 0);
    let snapshot = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(snapshot.questions.len(), 1);
    assert_eq!(question_counts(&snapshot).len(), snapshot.prs.len() + 1);
}

#[test]
fn display_key_resolution_refuses_ambiguity() {
    let (_directory, store) = open_store(false);
    let mut snapshot = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(snapshot.prs.len(), 2);
    snapshot.prs[1].key = snapshot.prs[0].key.clone();
    let expected_revision = snapshot.multiplan.revision;
    snapshot.multiplan.revision += 1;
    save_multiplan_at_revision(&store, snapshot, expected_revision)
        .expect("duplicate display keys remain distinct identities");
    assert!(matches!(
        resolve_pr_key(&store, MULTIPLAN_ID, "GV-1"),
        Err(Error::Multiplan { reason: MultiplanRejection::AmbiguousPullRequestKey })
    ));
    assert!(matches!(
        resolve_pr_key(&store, MULTIPLAN_ID, "missing"),
        Err(Error::Multiplan { reason: MultiplanRejection::PullRequestNotFound })
    ));
}

#[test]
fn question_edits_preserve_merged_and_running_status_and_nonmaterial_ready_builds() {
    let (_directory, store) = open_store(true);
    let mut snapshot = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(snapshot.prs.len(), 2);
    snapshot.prs.iter_mut().find(|pr| pr.id == PR_ID).expect("built PR").status =
        MultiplanPrStatus::ReadyMerge;
    snapshot.prs.iter_mut().find(|pr| pr.id == OTHER_PR_ID).expect("merged PR").status =
        MultiplanPrStatus::Merged;
    let revision = snapshot.multiplan.revision;
    snapshot.multiplan.revision += 1;
    save_multiplan_at_revision(&store, snapshot, revision).expect("build statuses");
    let suggested = propose_agent_question(&store, ask_request(Some(PR_ID), revision + 1), 10)
        .expect("suggest question");
    let snapshot = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(snapshot.prs.len(), 2);
    let built = snapshot.prs.iter().find(|pr| pr.id == PR_ID).expect("built PR");
    assert_eq!(built.status, MultiplanPrStatus::ReadyMerge);
    let prior_hash = built.content_hash.clone();
    let dismissed = resolve_suggestion(
        &store,
        MultiplanSuggestionResolutionRequest {
            transition: MultiplanQuestionTransitionRequest {
                multiplan_id: MULTIPLAN_ID.to_owned(),
                pr_id: Some(PR_ID.to_owned()),
                question_id: suggested.question.id,
                expected_revision: suggested.revision,
                expected_question_hash: suggested.question.content_hash,
            },
            resolution: MultiplanSuggestionResolution::Dismiss,
        },
        11,
    )
    .expect("dismiss nonmaterial suggestion");
    let snapshot = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    let built = snapshot.prs.iter().find(|pr| pr.id == PR_ID).expect("built PR");
    assert_eq!(built.status, MultiplanPrStatus::ReadyMerge);
    assert_eq!(built.content_hash, prior_hash);
    let merged_question =
        ask_question(&store, ask_request(Some(OTHER_PR_ID), dismissed.revision), 12)
            .expect("question on merged anchor");
    let mut snapshot = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(
        snapshot.prs.iter().find(|pr| pr.id == OTHER_PR_ID).expect("merged PR").status,
        MultiplanPrStatus::Merged
    );
    snapshot.prs.iter_mut().find(|pr| pr.id == PR_ID).expect("running PR").status =
        MultiplanPrStatus::InProgress;
    snapshot.multiplan.revision += 1;
    save_multiplan_at_revision(&store, snapshot, merged_question.revision).expect("running build");
    ask_question(&store, ask_request(Some(PR_ID), merged_question.revision + 1), 13)
        .expect("question while running");
    let snapshot = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(
        snapshot.prs.iter().find(|pr| pr.id == PR_ID).expect("running PR").status,
        MultiplanPrStatus::InProgress
    );
}
