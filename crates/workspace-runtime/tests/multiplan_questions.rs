use shared_errors::{Error, MultiplanRejection};
use shared_types::multiplan::{
    Multiplan, MultiplanAnswerRequest, MultiplanAskRequest, MultiplanCiStatus, MultiplanGroup,
    MultiplanPr, MultiplanPrSource, MultiplanPrStatus, MultiplanQuestionState,
    MultiplanQuestionTransitionRequest, MultiplanRepository, MultiplanRepositoryState,
    MultiplanSize, MultiplanSnapshot, MultiplanSuggestionResolution,
    MultiplanSuggestionResolutionRequest,
};
use shared_types::repository_unavailable::RepositoryUnavailableReason;
use store::{
    SqlStore, load_multiplan, open_app_sql_store, pr_content_hash,
    refresh_multiplan_content_hashes, save_multiplan_at_revision,
};
use workspace_runtime::multiplan_questions::{
    answer_question, ask_question, list_questions, propose_agent_question, reopen_question,
    resolve_suggestion,
};

const MULTIPLAN_ID: &str = "multiplan-questions";
const PR_ID: &str = "pr-a";
const OTHER_PR_ID: &str = "pr-b";
const HASH_LENGTH: usize = 64;
const REPOSITORY_ID: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";

fn hash(character: char) -> String {
    character.to_string().repeat(HASH_LENGTH)
}

fn fixture(agent_questions_enabled: bool) -> MultiplanSnapshot {
    let pr = MultiplanPr {
        id: PR_ID.to_owned(),
        multiplan_id: MULTIPLAN_ID.to_owned(),
        key: "GV-1".to_owned(),
        source: MultiplanPrSource::Local { branch_ref: "refs/heads/a".to_owned() },
        repository_id: REPOSITORY_ID.to_owned(),
        repository: MultiplanRepository::unresolved(REPOSITORY_ID),
        repository_state: MultiplanRepositoryState::Unavailable {
            reason: RepositoryUnavailableReason::Missing,
        },
        group_id: "group-a".to_owned(),
        title: "First PR".to_owned(),
        stack_id: None,
        stack_position: None,
        status: MultiplanPrStatus::WaitsYou,
        ci: MultiplanCiStatus::Unknown,
        live_state: None,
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
            repository_ids: vec![REPOSITORY_ID.to_owned()],
            agent_questions_enabled,
            goal: None,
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
