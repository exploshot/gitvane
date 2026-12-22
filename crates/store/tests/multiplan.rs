#[path = "support/record_seed.rs"]
mod record_seed;
use record_seed::SeedStore;

use crate::sql_flows::{definition, execution};
use crate::sql_support::{provider_account, scratch};
use shared_errors::{Error, ErrorClass, MultiplanRejection};
use shared_types::flow::{FlowExecutionState, MultiplanFlowApproval};
use shared_types::multiplan::{
    Multiplan, MultiplanApproval, MultiplanApprovedDecision, MultiplanBuildWindow,
    MultiplanCiStatus, MultiplanDecision, MultiplanDependency, MultiplanDependencyKind,
    MultiplanGroup, MultiplanPr, MultiplanPrSource, MultiplanPrStatus, MultiplanQuestion,
    MultiplanQuestionOption, MultiplanQuestionSource, MultiplanQuestionState, MultiplanReadMark,
    MultiplanRepository, MultiplanRepositoryState, MultiplanSize, MultiplanSnapshot, MultiplanStep,
    MultiplanVerifyCheck, MultiplanVerifyLocation, MultiplanVerifyOutcome, ProviderPrIdentity,
};
use shared_types::repository_unavailable::RepositoryUnavailableReason;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use store::{
    LocalDirectoryPath, ProviderRepositoryRecord, RecordId, RepositoryRecord, SqlStore,
    delete_multiplan, list_multiplans, load_multiplan, open_app_sql_store,
    refresh_multiplan_content_hashes, save_multiplan_at_revision, with_multiplan_merge_guard,
};

const MULTIPLAN_ID: &str = "multiplan-1";
const FIRST_PR_ID: &str = "pr-1";
const SECOND_PR_ID: &str = "pr-2";
const HASH_LENGTH: usize = 64;

fn hash(character: char) -> String {
    character.to_string().repeat(HASH_LENGTH)
}

fn invalid_repository() -> MultiplanRepositoryState {
    MultiplanRepositoryState::Unavailable { reason: RepositoryUnavailableReason::InvalidRepository }
}

fn not_opened_locally() -> MultiplanRepositoryState {
    MultiplanRepositoryState::NotOpenedLocally
}

fn missing_repository() -> MultiplanRepositoryState {
    MultiplanRepositoryState::Unavailable { reason: RepositoryUnavailableReason::Missing }
}

pub(crate) fn fixture() -> MultiplanSnapshot {
    let first = MultiplanPr {
        id: FIRST_PR_ID.to_owned(),
        multiplan_id: MULTIPLAN_ID.to_owned(),
        key: "NGG-1".to_owned(),
        source: MultiplanPrSource::Provider {
            identity: ProviderPrIdentity {
                provider_account_id: "account-1".to_owned(),
                repository_remote_id: "remote-repo-1".to_owned(),
                remote_pull_request_id: "remote-pr-1".to_owned(),
            },
        },
        repository_id: "missing-repository".to_owned(),
        repository: MultiplanRepository::unresolved("missing-repository"),
        repository_state: not_opened_locally(),
        group_id: "group-1".to_owned(),
        title: "First change".to_owned(),
        stack_id: Some("stack-1".to_owned()),
        stack_position: Some(0),
        status: MultiplanPrStatus::WaitsYou,
        ci: MultiplanCiStatus::Running,
        live_state: None,
        content_hash: hash('b'),
        steps: vec![MultiplanStep {
            id: "step-1".to_owned(),
            label: "Implement".to_owned(),
            done: false,
            evidence: None,
            selector: None,
        }],
        verify_checks: vec![MultiplanVerifyCheck {
            id: "check-1".to_owned(),
            label: "Run tests".to_owned(),
            where_to_run: MultiplanVerifyLocation::PrCi,
            outcome: MultiplanVerifyOutcome::Planned,
            evidence: None,
            observed_at_ms: None,
        }],
        size: MultiplanSize::M,
        estimated_minutes: Some(30),
        updated_at_ms: 2,
    };
    let mut second = first.clone();
    second.id = SECOND_PR_ID.to_owned();
    second.key = "local-branch".to_owned();
    second.source = MultiplanPrSource::Local { branch_ref: "refs/heads/local-branch".to_owned() };
    second.content_hash = hash('d');
    second.status = MultiplanPrStatus::NotStarted;
    second.stack_position = Some(1);
    second.steps.clear();
    second.verify_checks.clear();
    let mut snapshot = MultiplanSnapshot {
        multiplan: Multiplan {
            id: MULTIPLAN_ID.to_owned(),
            title: "Release multiplan".to_owned(),
            revision: 3,
            content_hash: hash('a'),
            repository_ids: vec!["missing-repository".to_owned()],
            agent_questions_enabled: false,
            goal: None,
            created_at_ms: 1,
            updated_at_ms: 2,
        },
        groups: vec![MultiplanGroup {
            id: "group-1".to_owned(),
            multiplan_id: MULTIPLAN_ID.to_owned(),
            label: "Foundation".to_owned(),
            order: 0,
        }],
        prs: vec![first, second],
        dependencies: vec![MultiplanDependency {
            id: "edge-1".to_owned(),
            multiplan_id: MULTIPLAN_ID.to_owned(),
            from_pr_id: FIRST_PR_ID.to_owned(),
            to_pr_id: SECOND_PR_ID.to_owned(),
            kind: MultiplanDependencyKind::Stack,
            evidence: Some("reviewed".to_owned()),
        }],
        questions: vec![
            MultiplanQuestion {
                id: "multiplan-question".to_owned(),
                multiplan_id: MULTIPLAN_ID.to_owned(),
                pr_id: None,
                prompt: "Release now?".to_owned(),
                options: vec![MultiplanQuestionOption {
                    id: "later".to_owned(),
                    label: "Later".to_owned(),
                }],
                recommended_option_id: None,
                recommendation_note: None,
                required: false,
                content_hash: hash('e'),
                source: MultiplanQuestionSource::Manual,
                rule_id: None,
                state: MultiplanQuestionState::Open,
            },
            MultiplanQuestion {
                id: "question-1".to_owned(),
                multiplan_id: MULTIPLAN_ID.to_owned(),
                pr_id: Some(FIRST_PR_ID.to_owned()),
                prompt: "Ship this?".to_owned(),
                options: vec![MultiplanQuestionOption {
                    id: "yes".to_owned(),
                    label: "Yes".to_owned(),
                }],
                recommended_option_id: Some("yes".to_owned()),
                recommendation_note: Some("Ready".to_owned()),
                required: true,
                content_hash: hash('c'),
                source: MultiplanQuestionSource::Rule,
                rule_id: Some("scope".to_owned()),
                state: MultiplanQuestionState::Answered,
            },
        ],
        decisions: vec![MultiplanDecision {
            question_id: "question-1".to_owned(),
            option_id: "yes".to_owned(),
            note: Some("Approved".to_owned()),
            answered_by: "reviewer".to_owned(),
            answered_at_ms: 3,
            question_content_hash: hash('c'),
        }],
        approvals: vec![MultiplanApproval {
            pr_id: FIRST_PR_ID.to_owned(),
            approved_content_hash: hash('b'),
            approved_by: "reviewer".to_owned(),
            approved_at_ms: 4,
            decisions: vec![MultiplanApprovedDecision {
                question_id: "question-1".to_owned(),
                option_id: "yes".to_owned(),
                note: Some("Approved".to_owned()),
                question_content_hash: hash('c'),
            }],
        }],
        read_marks: vec![MultiplanReadMark {
            pr_id: FIRST_PR_ID.to_owned(),
            read_content_hash: hash('b'),
            read_by: "reviewer".to_owned(),
            read_at_ms: 5,
        }],
        build_window: Some(MultiplanBuildWindow {
            multiplan_id: MULTIPLAN_ID.to_owned(),
            zone: "Europe/Berlin".to_owned(),
            local_start: "23:00".to_owned(),
            local_end: None,
            days: vec![1, 2, 3],
            enabled: true,
        }),
    };
    refresh_multiplan_content_hashes(&mut snapshot).expect("fixture hashes");
    snapshot.decisions[0].question_content_hash = snapshot.questions[1].content_hash.clone();
    refresh_multiplan_content_hashes(&mut snapshot).expect("fixture decision hash");
    snapshot.approvals[0].approved_content_hash = snapshot.prs[0].content_hash.clone();
    snapshot.approvals[0].decisions[0].question_content_hash =
        snapshot.questions[1].content_hash.clone();
    snapshot.read_marks[0].read_content_hash = snapshot.prs[0].content_hash.clone();
    snapshot
}

const PROVIDER_REPOSITORY_ID: &str = "22222222222222222222222222222222";
const LOCAL_REPOSITORY_ID: &str = "11111111111111111111111111111111";
const PROVIDER_FULL_PATH: &str = "acme-org/widgets";

fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread().build().expect("runtime").block_on(future)
}

fn local_repository_record(git_directory: &str) -> RepositoryRecord {
    RepositoryRecord {
        id: RecordId::parse(LOCAL_REPOSITORY_ID).expect("local repository id"),
        canonical_git_dir: LocalDirectoryPath::parse(git_directory).expect("git directory"),
        display_name: "Fixture".to_owned(),
        last_opened_at: 1,
        pinned_rank: None,
    }
}

fn provider_repository_record() -> ProviderRepositoryRecord {
    ProviderRepositoryRecord {
        id: RecordId::parse(PROVIDER_REPOSITORY_ID).expect("provider repository id"),
        provider_account_id: provider_account().id,
        remote_repository_id: "remote-repo-1".to_owned(),
        display_name: "widgets".to_owned(),
        full_path: PROVIDER_FULL_PATH.to_owned(),
    }
}

fn insert_local_repository(store: &SqlStore, git_directory: &str) {
    run(store.seed_repository(local_repository_record(git_directory))).expect("repository row");
}

fn insert_provider_repository(store: &SqlStore) {
    run(store.upsert_provider_account(provider_account())).expect("provider account");
    run(store.seed_provider_repository(provider_repository_record()))
        .expect("provider repository row");
}

fn link_repositories(store: &SqlStore, git_directory: &str) {
    run(store.persist_repository_provider_link(
        local_repository_record(git_directory),
        provider_repository_record(),
        1,
    ))
    .expect("link row");
}

fn saved_with_repository(repository_id: &str) -> MultiplanSnapshot {
    let mut snapshot = fixture();
    snapshot.multiplan.repository_ids = vec![repository_id.to_owned()];
    for pr in &mut snapshot.prs {
        pr.repository_id = repository_id.to_owned();
    }
    refresh_multiplan_content_hashes(&mut snapshot).expect("fixture hashes");
    snapshot.decisions[0].question_content_hash = snapshot.questions[1].content_hash.clone();
    refresh_multiplan_content_hashes(&mut snapshot).expect("fixture decision hash");
    snapshot.approvals[0].approved_content_hash = snapshot.prs[0].content_hash.clone();
    snapshot.approvals[0].decisions[0].question_content_hash =
        snapshot.questions[1].content_hash.clone();
    snapshot.read_marks[0].read_content_hash = snapshot.prs[0].content_hash.clone();
    snapshot
}

#[test]
fn multiplan_pr_of_a_linked_repository_prefers_the_provider_owner_and_keeps_the_path() {
    let directory = scratch();
    let checkout = directory.path().join("checkouts").join("renamed-directory");
    let git_directory = checkout.join(".git");
    std::fs::create_dir_all(&git_directory).expect("git directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let git_directory_path = git_directory.to_str().expect("git directory path");
    insert_provider_repository(&store);
    insert_local_repository(&store, git_directory_path);
    link_repositories(&store, git_directory_path);
    save_multiplan_at_revision(&store, saved_with_repository(LOCAL_REPOSITORY_ID), None)
        .expect("save");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    let expected_prs = 2;
    assert_eq!(loaded.prs.len(), expected_prs);
    for pr in &loaded.prs {
        assert_eq!(pr.repository.owner, "acme-org");
        assert_eq!(pr.repository.name, "widgets");
        assert_eq!(pr.repository.local_path.as_deref(), checkout.to_str());
    }
}

fn load_with_git_directory(git_directory: &str) -> MultiplanSnapshot {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    insert_local_repository(&store, git_directory);
    save_multiplan_at_revision(&store, saved_with_repository(LOCAL_REPOSITORY_ID), None)
        .expect("save");
    load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan")
}

#[test]
fn multiplan_load_survives_top_level_and_nameless_git_directories() {
    let expected_prs = 2;
    let top_level = load_with_git_directory("/work/.git");
    let nameless = load_with_git_directory("/.git");
    let loaded = [&top_level, &nameless];
    let population: usize = loaded.iter().map(|snapshot| snapshot.prs.len()).sum();
    assert_eq!(population, expected_prs * loaded.len());
    for pr in &top_level.prs {
        assert_eq!(pr.repository.name, "work");
        assert_eq!(pr.repository.local_path.as_deref(), Some("/work"));
        assert!(matches!(pr.repository_state, MultiplanRepositoryState::Unavailable { .. }));
    }
    for pr in &nameless.prs {
        assert_eq!(pr.repository.name, LOCAL_REPOSITORY_ID);
        assert_eq!(pr.repository.local_path.as_deref(), Some("/"));
        assert_eq!(pr.repository_state, invalid_repository());
    }
}

fn stale_approval_survives_question_transition(state: MultiplanQuestionState) {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let original = fixture();
    assert_eq!(original.approvals.len(), 1);
    assert_eq!(original.decisions.len(), 1);
    let original_approval = original.approvals[0].clone();
    let expected_revision = original.multiplan.revision;
    save_multiplan_at_revision(&store, original.clone(), None).expect("save approved multiplan");
    let mut changed = original;
    changed.questions[1].state = state;
    changed.decisions.clear();
    changed.multiplan.revision += 1;
    refresh_multiplan_content_hashes(&mut changed).expect("changed question hashes");
    assert_ne!(changed.prs[0].content_hash, original_approval.approved_content_hash);
    save_multiplan_at_revision(&store, changed.clone(), expected_revision)
        .expect("save stale approval");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded, changed);
    assert_eq!(loaded.approvals.len(), 1);
    assert_eq!(loaded.approvals[0], original_approval);
    assert_eq!(loaded.decisions.len(), 0);
    assert_eq!(loaded.questions[1].state, state);
}

#[test]
fn stale_approval_retains_reopened_question_decision_ids() {
    stale_approval_survives_question_transition(MultiplanQuestionState::Open);
}

#[test]
fn current_approval_rejects_a_removed_decision() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let original = fixture();
    assert_eq!(original.decisions.len(), 1);
    save_multiplan_at_revision(&store, original.clone(), None).expect("save approved multiplan");
    let mut invalid = original.clone();
    invalid.questions[1].state = MultiplanQuestionState::Open;
    invalid.decisions.clear();
    invalid.multiplan.revision += 1;
    refresh_multiplan_content_hashes(&mut invalid).expect("changed question hashes");
    invalid.approvals[0].approved_content_hash = invalid.prs[0].content_hash.clone();
    assert!(matches!(
        save_multiplan_at_revision(&store, invalid, original.multiplan.revision),
        Err(Error::Validation { .. })
    ));
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded, original);
}

#[test]
fn save_rejects_foreign_dependency_without_changing_the_existing_multiplan() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let expected = fixture();
    save_multiplan_at_revision(&store, expected.clone(), None).expect("first save");
    let mut invalid = expected.clone();
    invalid.dependencies[0].to_pr_id = "other-multiplan-pr".to_owned();
    invalid.multiplan.revision += 1;
    refresh_multiplan_content_hashes(&mut invalid).expect("foreign dependency hash");
    let failure = save_multiplan_at_revision(&store, invalid, Some(expected.multiplan.revision))
        .expect_err("foreign dependency must be rejected");
    assert_eq!(failure.code(), "multiplan_invalid_dependency");
    assert_eq!(failure.class(), ErrorClass::InvalidInput);
    assert!(matches!(failure, Error::Multiplan { reason: MultiplanRejection::InvalidDependency }));
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded, expected);
}

#[test]
fn delete_multiplan_cascades_to_its_children() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, fixture(), None).expect("save");
    assert!(delete_multiplan(&store, MULTIPLAN_ID).expect("delete"));
    assert!(load_multiplan(&store, MULTIPLAN_ID).expect("load").is_none());
}

#[test]
fn save_refuses_cross_repository_stack_without_changing_saved_data() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let expected = fixture();
    save_multiplan_at_revision(&store, expected.clone(), None).expect("save");
    let mut invalid = expected.clone();
    invalid.multiplan.repository_ids.push("other-repository".to_owned());
    invalid.prs[1].repository_id = "other-repository".to_owned();
    invalid.multiplan.revision += 1;
    refresh_multiplan_content_hashes(&mut invalid).expect("cross repository hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, invalid, Some(expected.multiplan.revision)),
        Err(Error::Multiplan { reason: MultiplanRejection::CrossRepositoryStack })
    ));
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded, expected);
}

#[test]
fn repository_row_with_missing_git_directory_is_unavailable() {
    let directory = scratch();
    let git_directory = directory.path().join("missing.git");
    let rendered = git_directory.to_str().expect("git directory path");
    let store = open_app_sql_store(directory.path()).expect("store");
    insert_local_repository(&store, rendered);
    save_multiplan_at_revision(&store, saved_with_repository(LOCAL_REPOSITORY_ID), None)
        .expect("save");
    drop(store);
    let store = open_app_sql_store(directory.path()).expect("reopen");
    let missing = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(missing.prs.len(), 2);
    assert!(missing.prs.iter().all(|pr| pr.repository_state == missing_repository()));
    std::fs::create_dir(&git_directory).expect("git directory");
    let empty = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(empty.prs.len(), 2);
    assert!(empty.prs.iter().all(|pr| {
        pr.repository_state
            == MultiplanRepositoryState::Unavailable {
                reason: RepositoryUnavailableReason::InvalidRepository,
            }
    }));
    std::fs::write(git_directory.join("HEAD"), "ref: refs/heads/main\n").expect("head");
    std::fs::write(git_directory.join("config"), "[core]\n\tbare = true\n").expect("config");
    std::fs::create_dir(git_directory.join("objects")).expect("objects");
    std::fs::create_dir(git_directory.join("refs")).expect("refs");
    let available = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(available.prs.len(), 2);
    assert!(
        available.prs.iter().all(|pr| pr.repository_state == MultiplanRepositoryState::Available)
    );
}

#[test]
fn multiplan_revision_compare_and_save_refuses_stale_writes() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let snapshot = fixture();
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save");
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot.clone(), snapshot.multiplan.revision),
        Err(Error::Validation { .. })
    ));
    assert_eq!(load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan"), snapshot);
    let mut updated = snapshot.clone();
    updated.multiplan.revision += 1;
    let mut stale_attempt = updated.clone();
    stale_attempt.multiplan.revision = snapshot.multiplan.revision;
    assert!(matches!(
        save_multiplan_at_revision(&store, stale_attempt, snapshot.multiplan.revision - 1),
        Err(Error::MultiplanRevisionStale { .. })
    ));
    let unchanged = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(unchanged.multiplan.revision, snapshot.multiplan.revision);
    assert_eq!(unchanged.prs.len(), 2);
    save_multiplan_at_revision(&store, updated.clone(), 3).expect("compare and save");
    let mut stale = snapshot;
    stale.multiplan.revision = 4;
    assert!(matches!(
        save_multiplan_at_revision(&store, stale, 3),
        Err(shared_errors::Error::MultiplanRevisionStale {
            expected_revision: Some(3),
            actual_revision: Some(4),
            ..
        })
    ));
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.multiplan.revision, 4);
    assert_eq!(loaded.multiplan.revision, updated.multiplan.revision);
}

#[test]
fn material_edits_require_new_hashes_and_invalidate_approval() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    let original_hash = snapshot.prs[0].content_hash.clone();
    snapshot.prs[0].title = "Changed title".to_owned();
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot.clone(), None),
        Err(Error::Validation { .. })
    ));
    refresh_multiplan_content_hashes(&mut snapshot).expect("new content hash");
    assert_ne!(snapshot.prs[0].content_hash, original_hash);
    assert_eq!(snapshot.approvals[0].approved_content_hash, original_hash);
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save changed plan");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_ne!(loaded.approvals[0].approved_content_hash, loaded.prs[0].content_hash);
    let material_hash = snapshot.prs[0].content_hash.clone();
    snapshot.prs[0].status = MultiplanPrStatus::InProgress;
    snapshot.prs[0].ci = MultiplanCiStatus::Red;
    snapshot.prs[0].steps[0].done = true;
    snapshot.prs[0].verify_checks[0].outcome = MultiplanVerifyOutcome::Passed;
    snapshot.prs[0].verify_checks[0].evidence = Some("Passed in CI".to_owned());
    refresh_multiplan_content_hashes(&mut snapshot).expect("runtime status hash");
    assert_eq!(snapshot.prs[0].content_hash, material_hash);

    let reject = |mutate: fn(&mut MultiplanSnapshot)| {
        let mut changed = fixture();
        mutate(&mut changed);
        assert!(matches!(
            save_multiplan_at_revision(&store, changed, None),
            Err(Error::Validation { .. })
        ));
    };
    reject(|changed| changed.prs[0].steps[0].label = "Changed step".to_owned());
    reject(|changed| changed.prs[0].verify_checks[0].label = "Changed check".to_owned());
    reject(|changed| changed.questions[1].prompt = "Changed question?".to_owned());
    reject(|changed| changed.decisions[0].note = Some("Changed answer".to_owned()));
    reject(|changed| changed.dependencies[0].evidence = Some("Changed edge".to_owned()));
}

#[test]
fn dependency_collapse_preserves_canonical_hash_across_save_and_reload() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    let mut duplicate = snapshot.dependencies[0].clone();
    duplicate.id = "edge-without-evidence".to_owned();
    duplicate.evidence = None;
    snapshot.dependencies.insert(0, duplicate);
    refresh_multiplan_content_hashes(&mut snapshot).expect("duplicate hash");
    let expected_hash = snapshot.prs[0].content_hash.clone();
    save_multiplan_at_revision(&store, snapshot, None).expect("save duplicate");
    let mut loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.dependencies.len(), 1);
    assert_eq!(loaded.dependencies[0].id, "edge-1");
    refresh_multiplan_content_hashes(&mut loaded).expect("reloaded canonical hash");
    assert_eq!(loaded.prs[0].content_hash, expected_hash);
    let expected_revision = loaded.multiplan.revision;
    loaded.multiplan.revision += 1;
    save_multiplan_at_revision(&store, loaded, expected_revision).expect("save canonical snapshot");
}

#[test]
fn blocking_dependency_cycle_is_rejected_before_persistence() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    snapshot.dependencies.push(MultiplanDependency {
        id: "edge-2".to_owned(),
        multiplan_id: MULTIPLAN_ID.to_owned(),
        from_pr_id: SECOND_PR_ID.to_owned(),
        to_pr_id: FIRST_PR_ID.to_owned(),
        kind: MultiplanDependencyKind::Production,
        evidence: None,
    });
    let failure = save_multiplan_at_revision(&store, snapshot, None)
        .expect_err("blocking cycle must be refused");
    assert_eq!(failure.code(), "multiplan_dependency_cycle");
    assert_eq!(failure.class(), ErrorClass::InvalidInput);
    assert!(matches!(failure, Error::Multiplan { reason: MultiplanRejection::DependencyCycle }));
    assert!(load_multiplan(&store, MULTIPLAN_ID).expect("load").is_none());
}

#[test]
fn guarded_merge_work_never_runs_at_a_stale_revision() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let snapshot = fixture();
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save");
    let ran = Arc::new(AtomicBool::new(false));
    let stale_ran = Arc::clone(&ran);
    let stale = with_multiplan_merge_guard(
        &store,
        MULTIPLAN_ID.to_owned(),
        snapshot.multiplan.revision - 1,
        String::new(),
        0,
        move || {
            stale_ran.store(true, Ordering::SeqCst);
            Ok(((), false))
        },
    );
    assert!(matches!(stale, Err(Error::Multiplan { reason: MultiplanRejection::StaleRevision })));
    assert!(!ran.load(Ordering::SeqCst));
}

const SECOND_MULTIPLAN_ID: &str = "multiplan-2";
const SHARED_ENTITY_IDS: [(&str, &str); 4] = [
    ("multiplan_group", "group-1"),
    ("multiplan_pr", FIRST_PR_ID),
    ("multiplan_question", "question-1"),
    ("multiplan_dependency", "edge-1"),
];
const RENAMED_ENTITY_IDS: [&str; 6] =
    ["group-1", FIRST_PR_ID, SECOND_PR_ID, "edge-1", "question-1", "multiplan-question"];
const RENAME_SUFFIX: &str = "-other";
const EXECUTION_ONE_ID: &str = "execution-1";
const EXECUTION_TWO_ID: &str = "execution-2";
const EXECUTION_CREATED_AT_MS: i64 = 1_000;

fn second_plan_sharing(shared_id: &str) -> MultiplanSnapshot {
    let mut json = serde_json::to_string(&fixture()).expect("fixture json");
    json = json.replace(&format!("\"{MULTIPLAN_ID}\""), &format!("\"{SECOND_MULTIPLAN_ID}\""));
    for id in RENAMED_ENTITY_IDS.iter().filter(|id| **id != shared_id) {
        json = json.replace(&format!("\"{id}\""), &format!("\"{id}{RENAME_SUFFIX}\""));
    }
    let mut snapshot: MultiplanSnapshot = serde_json::from_str(&json).expect("renamed plan");
    refresh_multiplan_content_hashes(&mut snapshot).expect("renamed hashes");
    snapshot.decisions[0].question_content_hash = snapshot.questions[1].content_hash.clone();
    refresh_multiplan_content_hashes(&mut snapshot).expect("renamed decision hash");
    snapshot.approvals[0].approved_content_hash = snapshot.prs[0].content_hash.clone();
    snapshot.approvals[0].decisions[0].question_content_hash =
        snapshot.questions[1].content_hash.clone();
    snapshot.read_marks[0].read_content_hash = snapshot.prs[0].content_hash.clone();
    snapshot
}

#[test]
fn an_entity_id_is_refused_across_multiplans_with_the_uniqueness_error() {
    let mut refused = 0;
    for (table, shared_id) in SHARED_ENTITY_IDS {
        let directory = scratch();
        let store = open_app_sql_store(directory.path()).expect("store");
        save_multiplan_at_revision(&store, fixture(), None).expect("first plan");
        let failure = save_multiplan_at_revision(&store, second_plan_sharing(shared_id), None)
            .expect_err("duplicate id must be refused");
        match failure {
            Error::Store { operation, table: refused_table, detail } => {
                assert_eq!(operation, "save_multiplan");
                assert_eq!(refused_table, table);
                assert!(detail.contains("row violates a uniqueness constraint"), "{detail}");
            }
            other => panic!("unexpected failure {other:?}"),
        }
        assert!(load_multiplan(&store, SECOND_MULTIPLAN_ID).expect("load").is_none());
        assert_eq!(list_multiplans(&store).expect("list").len(), 1);
        refused += 1;
    }
    assert_eq!(refused, SHARED_ENTITY_IDS.len());
}

async fn open_flow_store(directory: &std::path::Path) -> Arc<SqlStore> {
    let store = Arc::new(open_app_sql_store(directory).expect("store"));
    let flow = definition();
    store.create_flow(flow.clone()).await.expect("create flow");
    store.save_flow_version(flow.id, |_| Ok(())).await.expect("save flow version");
    store
}

async fn seed_plan(store: &Arc<SqlStore>) -> MultiplanSnapshot {
    let seeding = Arc::clone(store);
    let snapshot = fixture();
    let saved = snapshot.clone();
    tokio::task::spawn_blocking(move || save_multiplan_at_revision(&seeding, saved, None))
        .await
        .expect("seed joined")
        .expect("seed saved");
    snapshot
}

async fn stored_plan(store: &Arc<SqlStore>) -> MultiplanSnapshot {
    let reading = Arc::clone(store);
    tokio::task::spawn_blocking(move || load_multiplan(&reading, MULTIPLAN_ID))
        .await
        .expect("load joined")
        .expect("load")
        .expect("multiplan")
}

fn plan_execution(
    id: &str,
    created_at_ms: i64,
    approved_hash: &str,
) -> shared_types::flow::FlowExecution {
    let mut built =
        execution(&definition(), id.to_owned(), created_at_ms, FlowExecutionState::Running);
    built.package.multiplan_approval = Some(MultiplanFlowApproval {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: FIRST_PR_ID.to_owned(),
        approved_content_hash: approved_hash.to_owned(),
    });
    built
}

fn first_pr_status(plan: &MultiplanSnapshot) -> MultiplanPrStatus {
    plan.prs.iter().find(|pr| pr.id == FIRST_PR_ID).expect("first PR").status
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn starting_a_multiplan_execution_moves_the_pr_to_in_progress_and_bumps_the_revision() {
    let directory = scratch();
    let store = open_flow_store(directory.path()).await;
    let seeded = seed_plan(&store).await;
    let approved = seeded.prs[0].content_hash.clone();
    assert_eq!(first_pr_status(&seeded), MultiplanPrStatus::WaitsYou);
    store
        .admit_multiplan_flow_execution(
            plan_execution(EXECUTION_ONE_ID, EXECUTION_CREATED_AT_MS, &approved),
            seeded.multiplan.revision,
            false,
            |_| Ok(()),
        )
        .await
        .expect("execution admitted");
    let after = stored_plan(&store).await;
    assert_eq!(first_pr_status(&after), MultiplanPrStatus::InProgress);
    assert_eq!(after.multiplan.revision, seeded.multiplan.revision + 1);
    let listed = store
        .list_multiplan_flow_executions(MULTIPLAN_ID.to_owned(), FIRST_PR_ID.to_owned())
        .await
        .expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, EXECUTION_ONE_ID);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_multiplan_execution_is_refused_for_a_stale_revision_wrong_hash_or_running_build() {
    let directory = scratch();
    let store = open_flow_store(directory.path()).await;
    let seeded = seed_plan(&store).await;
    let approved = seeded.prs[0].content_hash.clone();
    let stale = store
        .admit_multiplan_flow_execution(
            plan_execution(EXECUTION_ONE_ID, EXECUTION_CREATED_AT_MS, &approved),
            seeded.multiplan.revision - 1,
            false,
            |_| Ok(()),
        )
        .await
        .expect_err("stale revision");
    assert!(matches!(stale, Error::Multiplan { reason: MultiplanRejection::StaleRevision }));
    let wrong_hash = store
        .admit_multiplan_flow_execution(
            plan_execution(EXECUTION_ONE_ID, EXECUTION_CREATED_AT_MS, &hash('9')),
            seeded.multiplan.revision,
            false,
            |_| Ok(()),
        )
        .await
        .expect_err("hash mismatch");
    assert!(matches!(
        wrong_hash,
        Error::Multiplan { reason: MultiplanRejection::ApprovalRequired }
    ));
    assert_eq!(stored_plan(&store).await.multiplan.revision, seeded.multiplan.revision);
    store
        .admit_multiplan_flow_execution(
            plan_execution(EXECUTION_ONE_ID, EXECUTION_CREATED_AT_MS, &approved),
            seeded.multiplan.revision,
            false,
            |_| Ok(()),
        )
        .await
        .expect("first execution");
    let blocked = store
        .admit_multiplan_flow_execution(
            plan_execution(EXECUTION_TWO_ID, EXECUTION_CREATED_AT_MS, &approved),
            seeded.multiplan.revision + 1,
            false,
            |_| Ok(()),
        )
        .await
        .expect_err("running build blocks another");
    assert!(matches!(blocked, Error::Multiplan { reason: MultiplanRejection::BuildBlocked }));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reconciling_a_multiplan_execution_moves_the_pr_status_with_the_flow() {
    let directory = scratch();
    let store = open_flow_store(directory.path()).await;
    let seeded = seed_plan(&store).await;
    let approved = seeded.prs[0].content_hash.clone();
    let created = store
        .admit_multiplan_flow_execution(
            plan_execution(EXECUTION_ONE_ID, EXECUTION_CREATED_AT_MS, &approved),
            seeded.multiplan.revision,
            false,
            |_| Ok(()),
        )
        .await
        .expect("execution admitted");
    store
        .reconcile_multiplan_flow_status(created, MultiplanPrStatus::NotStarted)
        .await
        .expect("reconcile");
    let after = stored_plan(&store).await;
    assert_eq!(first_pr_status(&after), MultiplanPrStatus::NotStarted);
    assert_eq!(after.multiplan.revision, seeded.multiplan.revision + 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_the_latest_multiplan_execution_may_change_the_plan() {
    let directory = scratch();
    let store = open_flow_store(directory.path()).await;
    let seeded = seed_plan(&store).await;
    let approved = seeded.prs[0].content_hash.clone();
    let first = store
        .admit_multiplan_flow_execution(
            plan_execution(EXECUTION_ONE_ID, EXECUTION_CREATED_AT_MS, &approved),
            seeded.multiplan.revision,
            false,
            |_| Ok(()),
        )
        .await
        .expect("first execution");
    store
        .reconcile_multiplan_flow_status(first.clone(), MultiplanPrStatus::NotStarted)
        .await
        .expect("release the pull request");
    let released_revision = stored_plan(&store).await.multiplan.revision;
    let second = store
        .admit_multiplan_flow_execution(
            plan_execution(EXECUTION_TWO_ID, EXECUTION_CREATED_AT_MS, &approved),
            released_revision,
            false,
            |_| Ok(()),
        )
        .await
        .expect("second execution");
    let listed = store
        .list_multiplan_flow_executions(MULTIPLAN_ID.to_owned(), FIRST_PR_ID.to_owned())
        .await
        .expect("list");
    assert_eq!(listed[0].id, second.id);
    let revision_before = stored_plan(&store).await.multiplan.revision;
    let stale_update = store
        .update_multiplan_flow_execution(
            first.clone(),
            first.revision,
            MultiplanPrStatus::InProgress,
        )
        .await
        .expect_err("stale execution update");
    let stale_reconcile = store
        .reconcile_multiplan_flow_status(first.clone(), MultiplanPrStatus::NotStarted)
        .await
        .expect_err("stale execution reconcile");
    let stale_merge = store
        .set_multiplan_merged_from_artifact(first.id.clone(), first.updated_at_ms)
        .await
        .expect_err("stale execution merge");
    for failure in [stale_update, stale_reconcile, stale_merge] {
        assert!(matches!(
            failure,
            Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged }
        ));
    }
    assert_eq!(stored_plan(&store).await.multiplan.revision, revision_before);
    let mut changed = second.clone();
    changed.revision += 1;
    let stale_revision = store
        .reconcile_multiplan_flow_status(changed, MultiplanPrStatus::NotStarted)
        .await
        .expect_err("execution revision mismatch");
    assert!(matches!(
        stale_revision,
        Error::Flow { reason: shared_errors::FlowRejection::ExecutionChanged }
    ));
    assert_eq!(first_pr_status(&stored_plan(&store).await), MultiplanPrStatus::InProgress);
}
