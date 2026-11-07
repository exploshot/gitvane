use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_errors::{Error, ErrorClass, MultiplanRejection};
use shared_types::multiplan::{
    Multiplan, MultiplanApproval, MultiplanApprovedDecision, MultiplanBuildWindow,
    MultiplanCiStatus, MultiplanDecision, MultiplanDependency, MultiplanDependencyKind,
    MultiplanGroup, MultiplanPr, MultiplanPrSource, MultiplanPrStatus, MultiplanQuestion,
    MultiplanQuestionOption, MultiplanQuestionSource, MultiplanQuestionState, MultiplanReadMark,
    MultiplanRepository, MultiplanRepositoryState, MultiplanSize, MultiplanSnapshot, MultiplanStep,
    MultiplanVerifyCheck, MultiplanVerifyLocation, MultiplanVerifyOutcome, ProviderPrIdentity,
};
use shared_types::repository_unavailable::RepositoryUnavailableReason;
use store::{
    MIGRATIONS, SqlStore, delete_multiplan, list_multiplans, load_multiplan, open_app_sql_store,
    pr_content_hash, question_content_hash, refresh_multiplan_content_hashes,
    save_multiplan_at_revision, sql_schema, with_multiplan_revision_guard,
};

use crate::sql_support::{
    applied_migration_versions, legacy_count, legacy_execute, legacy_sql, open_in, repository,
    revert_after, scratch, user_table_names,
};

const MULTIPLAN_ID: &str = "multiplan-1";
const FIRST_PR_ID: &str = "pr-1";
const SECOND_PR_ID: &str = "pr-2";
const VERSION: &str = "00000000000125";
const QUESTION_VERSION: &str = "00000000000126";
const READ_MARK_VERSION: &str = "00000000000127";
const CONTRACT_VERSION: &str = "00000000000128";
const TABLES: [&str; 9] = [
    "multiplan",
    "multiplan_group",
    "multiplan_pr",
    "multiplan_dependency",
    "multiplan_question",
    "multiplan_decision",
    "multiplan_approval",
    "multiplan_read_mark",
    "multiplan_build_window",
];
const HASH_LENGTH: usize = 64;
const OVERSIZED_ID_BYTES: usize = 257;
const OVERSIZED_TEXT_BYTES: usize = 65_537;
const OVERSIZED_COMMON_DIRECTORY_BYTES: usize = 4_097;
const GUARD_WRITER_HOLD: Duration = Duration::from_millis(600);
const GUARD_HOLD_SETTLE: Duration = Duration::from_millis(150);
const GUARD_REPLY_WAIT: Duration = Duration::from_secs(2);
const GUARD_REPLY_POLL: Duration = Duration::from_millis(5);
const DISPATCH_BOUND: Duration = Duration::from_secs(30);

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

fn fixture() -> MultiplanSnapshot {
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
        content_hash: hash('b'),
        steps: vec![MultiplanStep {
            id: "step-1".to_owned(),
            label: "Implement".to_owned(),
            done: false,
            evidence: None,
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

fn round_trip() -> (MultiplanSnapshot, MultiplanSnapshot) {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let expected = fixture();
    save_multiplan_at_revision(&store, expected.clone(), None).expect("save multiplan");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load multiplan").expect("multiplan");
    (expected, loaded)
}

#[test]
fn multiplan_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.multiplan, expected.multiplan);
}

#[test]
fn multiplan_list_round_trip() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let snapshot = fixture();
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save");
    let listed = list_multiplans(&store).expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0], snapshot.multiplan);
}

#[test]
fn multiplan_group_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.groups.len(), 1);
    assert_eq!(loaded.groups, expected.groups);
}

#[test]
fn multiplan_pr_round_trip_with_missing_repository_state() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.prs.len(), 2);
    assert_eq!(loaded.prs, expected.prs);
    assert!(loaded.prs.iter().all(|pr| pr.repository_state == not_opened_locally()));
}

const PROVIDER_ACCOUNT_ID: &str = "provider-account";
const PROVIDER_REPOSITORY_ID: &str = "provider-repository";
const LOCAL_REPOSITORY_ID: &str = "local-repository";
const PROVIDER_FULL_PATH: &str = "acme-org/widgets";

fn insert_local_repository(connection: &mut diesel::sqlite::SqliteConnection, git_directory: &str) {
    diesel::insert_into(sql_schema::repository::table)
        .values((
            sql_schema::repository::id.eq(LOCAL_REPOSITORY_ID),
            sql_schema::repository::canonical_git_dir.eq(git_directory),
            sql_schema::repository::display_name.eq("Fixture"),
            sql_schema::repository::last_opened_at.eq(1_i64),
            sql_schema::repository::pinned_rank.eq(None::<i32>),
        ))
        .execute(connection)
        .expect("repository row");
}

fn insert_provider_repository(connection: &mut diesel::sqlite::SqliteConnection) {
    connection
        .batch_execute(
            "INSERT INTO provider_account \
             (id, provider_kind, deployment, host, origin, remote_account_id, credential_reference, login) \
             VALUES ('provider-account', 'github', 'cloud', 'github.com', 'https://api.github.com:443', 'account', \
             'keychain://provider-account', 'octocat')",
        )
        .expect("provider account");
    diesel::insert_into(sql_schema::provider_repository::table)
        .values((
            sql_schema::provider_repository::id.eq(PROVIDER_REPOSITORY_ID),
            sql_schema::provider_repository::provider_account_id.eq(PROVIDER_ACCOUNT_ID),
            sql_schema::provider_repository::remote_repository_id.eq("remote-repo-1"),
            sql_schema::provider_repository::display_name.eq("widgets"),
            sql_schema::provider_repository::full_path.eq(PROVIDER_FULL_PATH),
            sql_schema::provider_repository::superseded.eq(false),
        ))
        .execute(connection)
        .expect("provider repository row");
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
fn multiplan_pr_carries_owner_name_and_checkout_path_of_a_local_repository() {
    let directory = scratch();
    let checkout = directory.path().join("acme").join("widgets");
    let git_directory = checkout.join(".git");
    std::fs::create_dir_all(&git_directory).expect("git directory");
    let mut connection = open_in(directory.path());
    insert_local_repository(&mut connection, git_directory.to_str().expect("git directory path"));
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, saved_with_repository(LOCAL_REPOSITORY_ID), None)
        .expect("save");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    let expected_prs = 2;
    assert_eq!(loaded.prs.len(), expected_prs);
    for pr in &loaded.prs {
        assert_eq!(pr.repository.owner, "acme");
        assert_eq!(pr.repository.name, "widgets");
        assert_eq!(pr.repository.local_path.as_deref(), checkout.to_str());
    }
}

#[test]
fn multiplan_pr_of_a_provider_repository_carries_owner_and_name_without_a_path() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    insert_provider_repository(&mut connection);
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, saved_with_repository(PROVIDER_REPOSITORY_ID), None)
        .expect("save");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    let expected_prs = 2;
    assert_eq!(loaded.prs.len(), expected_prs);
    for pr in &loaded.prs {
        assert_eq!(pr.repository.owner, "acme-org");
        assert_eq!(pr.repository.name, "widgets");
        assert_eq!(pr.repository.local_path, None);
        assert_eq!(pr.repository_state, not_opened_locally());
    }
}

#[test]
fn multiplan_pr_of_a_linked_repository_prefers_the_provider_owner_and_keeps_the_path() {
    let directory = scratch();
    let checkout = directory.path().join("checkouts").join("renamed-directory");
    let git_directory = checkout.join(".git");
    std::fs::create_dir_all(&git_directory).expect("git directory");
    let mut connection = open_in(directory.path());
    insert_provider_repository(&mut connection);
    insert_local_repository(&mut connection, git_directory.to_str().expect("git directory path"));
    diesel::insert_into(sql_schema::repository_provider_link::table)
        .values((
            sql_schema::repository_provider_link::id.eq("link-1"),
            sql_schema::repository_provider_link::local_repository_id.eq(LOCAL_REPOSITORY_ID),
            sql_schema::repository_provider_link::provider_repository_id.eq(PROVIDER_REPOSITORY_ID),
            sql_schema::repository_provider_link::updated_at.eq(1_i64),
        ))
        .execute(&mut connection)
        .expect("link row");
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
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
    let mut connection = open_in(directory.path());
    insert_local_repository(&mut connection, git_directory);
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, saved_with_repository(LOCAL_REPOSITORY_ID), None)
        .expect("save");
    load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan")
}

#[test]
fn from_git_directory_resolves_top_level_checkouts_and_refuses_nameless_paths() {
    let resolvable = [("/work/.git", "work", "/work"), ("repo/.git", "repo", "repo")];
    let nameless = ["/.git", ".git"];
    let mut resolved = 0;
    for (git_directory, name, path) in resolvable {
        let repository = MultiplanRepository::from_git_directory(git_directory).expect("resolves");
        assert_eq!(repository.owner, "");
        assert_eq!(repository.name, name);
        assert_eq!(repository.local_path.as_deref(), Some(path));
        resolved += 1;
    }
    let mut refused = 0;
    for git_directory in nameless {
        assert!(matches!(
            MultiplanRepository::from_git_directory(git_directory),
            Err(Error::Validation { .. })
        ));
        refused += 1;
    }
    assert_eq!(resolved, resolvable.len());
    assert_eq!(refused, nameless.len());
}

#[test]
fn multiplan_load_survives_top_level_and_nameless_git_directories() {
    let expected_prs = 2;
    let top_level = load_with_git_directory("/work/.git");
    let relative = load_with_git_directory("repo/.git");
    let nameless = load_with_git_directory("/.git");
    let loaded = [&top_level, &relative, &nameless];
    let population: usize = loaded.iter().map(|snapshot| snapshot.prs.len()).sum();
    assert_eq!(population, expected_prs * loaded.len());
    for pr in &top_level.prs {
        assert_eq!(pr.repository.name, "work");
        assert_eq!(pr.repository.local_path.as_deref(), Some("/work"));
        assert!(matches!(pr.repository_state, MultiplanRepositoryState::Unavailable { .. }));
    }
    for pr in &relative.prs {
        assert_eq!(pr.repository.name, "repo");
        assert_eq!(pr.repository.local_path.as_deref(), Some("repo"));
        assert_eq!(pr.repository_state, invalid_repository());
    }
    for pr in &nameless.prs {
        assert_eq!(pr.repository.name, LOCAL_REPOSITORY_ID);
        assert_eq!(pr.repository.local_path.as_deref(), Some("/"));
        assert_eq!(pr.repository_state, invalid_repository());
    }
}

#[test]
fn multiplan_dependency_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.dependencies.len(), 1);
    assert_eq!(loaded.dependencies, expected.dependencies);
}

#[test]
fn multiplan_question_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.questions.len(), 2);
    assert_eq!(loaded.questions, expected.questions);
}

#[test]
fn multiplan_decision_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.decisions.len(), 1);
    assert_eq!(loaded.decisions, expected.decisions);
}

#[test]
fn multiplan_approval_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.approvals.len(), 1);
    assert_eq!(loaded.approvals, expected.approvals);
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
fn stale_approval_retains_withdrawn_question_decision_ids() {
    stale_approval_survives_question_transition(MultiplanQuestionState::Withdrawn);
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
fn stale_approval_rejects_foreign_and_missing_question_references() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let original = fixture();
    save_multiplan_at_revision(&store, original.clone(), None).expect("save approved multiplan");
    let mut changed = original.clone();
    changed.questions[1].state = MultiplanQuestionState::Open;
    changed.decisions.clear();
    changed.multiplan.revision += 1;
    let mut foreign = changed.questions[1].clone();
    foreign.id = "foreign-question".to_owned();
    foreign.pr_id = Some(SECOND_PR_ID.to_owned());
    changed.questions.push(foreign);
    refresh_multiplan_content_hashes(&mut changed).expect("changed question hashes");
    assert_ne!(changed.approvals[0].approved_content_hash, changed.prs[0].content_hash);
    let mut rejected = 0;
    for question_id in ["foreign-question", "multiplan-question", "missing-question"] {
        let mut invalid = changed.clone();
        invalid.approvals[0].decisions[0].question_id = question_id.to_owned();
        assert!(matches!(
            save_multiplan_at_revision(&store, invalid, original.multiplan.revision),
            Err(Error::Validation { .. })
        ));
        rejected += 1;
    }
    assert_eq!(rejected, 3);
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded, original);
}

#[test]
fn multiplan_read_mark_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.read_marks.len(), 1);
    assert_eq!(loaded.read_marks, expected.read_marks);
}

#[test]
fn multiplan_build_window_round_trip() {
    let (expected, loaded) = round_trip();
    assert!(loaded.build_window.is_some());
    assert_eq!(loaded.build_window, expected.build_window);
}

#[test]
fn multiplan_migration_up_and_down_restores_the_table_set() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, fixture(), None).expect("save before down migration");
    drop(store);
    let mut connection = open_in(directory.path());
    let rows: i64 = sql_schema::multiplan::table.count().get_result(&mut connection).expect("rows");
    assert_eq!(rows, 1);
    let after_up = user_table_names(&mut connection);
    assert!(after_up.len() > TABLES.len());
    let multiplan_tables_before: Vec<&String> =
        after_up.iter().filter(|name| TABLES.contains(&name.as_str())).collect();
    assert!(!multiplan_tables_before.is_empty());
    assert_eq!(multiplan_tables_before.len(), TABLES.len());
    crate::sql_support::revert_after(&mut connection, CONTRACT_VERSION);
    let contract_reverted = connection.revert_last_migration(MIGRATIONS).expect("revert contract");
    assert_eq!(contract_reverted.to_string(), CONTRACT_VERSION);
    let read_reverted = connection.revert_last_migration(MIGRATIONS).expect("revert read marks");
    assert_eq!(read_reverted.to_string(), READ_MARK_VERSION);
    let question_reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert question migration");
    assert_eq!(question_reverted.to_string(), QUESTION_VERSION);
    let reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert multiplan migration");
    assert_eq!(reverted.to_string(), VERSION);
    let after_down = user_table_names(&mut connection);
    assert_eq!(after_down.len() + TABLES.len(), after_up.len());
    let legacy_tables: Vec<String> = TABLES.iter().map(|table| legacy_sql(table)).collect();
    let offenders: Vec<&String> =
        legacy_tables.iter().filter(|table| after_down.iter().any(|name| name == *table)).collect();
    assert!(!after_down.is_empty());
    assert!(offenders.is_empty(), "multiplan tables survived down migration: {offenders:?}");
    let reapplied = connection.run_next_migration(MIGRATIONS).expect("reapply multiplan migration");
    assert_eq!(reapplied.to_string(), VERSION);
    let question_reapplied =
        connection.run_next_migration(MIGRATIONS).expect("reapply question migration");
    assert_eq!(question_reapplied.to_string(), QUESTION_VERSION);
    let read_reapplied = connection.run_next_migration(MIGRATIONS).expect("reapply read marks");
    assert_eq!(read_reapplied.to_string(), READ_MARK_VERSION);
    let contract_reapplied = connection.run_next_migration(MIGRATIONS).expect("reapply contract");
    assert_eq!(contract_reapplied.to_string(), CONTRACT_VERSION);
    let restored = user_table_names(&mut connection);
    assert_eq!(restored.len(), after_up.len());
    let present =
        legacy_tables.iter().filter(|table| restored.iter().any(|name| name == *table)).count();
    assert_eq!(present, TABLES.len());
}

#[test]
fn multiplan_contract_migration_preserves_approval_bindings() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let expected = fixture();
    save_multiplan_at_revision(&store, expected.clone(), None).expect("save");
    drop(store);
    let mut connection = open_in(directory.path());
    crate::sql_support::revert_after(&mut connection, CONTRACT_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert contract");
    assert_eq!(reverted.to_string(), CONTRACT_VERSION);
    let reapplied = connection.run_next_migration(MIGRATIONS).expect("reapply contract");
    assert_eq!(reapplied.to_string(), CONTRACT_VERSION);
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("reopen");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.approvals.len(), 1);
    assert_eq!(loaded.approvals, expected.approvals);
}

#[test]
fn multiplan_contract_migrates_existing_phase4_rows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, READ_MARK_VERSION);
    let applied = applied_migration_versions(&mut connection);
    assert!(!applied.is_empty());
    assert_eq!(applied.last().expect("phase4 migration").to_string(), READ_MARK_VERSION);
    connection
        .batch_execute(&legacy_sql(
            r#"
            INSERT INTO multiplan (id, title, revision, content_hash, repository_ids_json, created_at_ms, updated_at_ms)
            VALUES ('multiplan-1', 'Release', 1, 'multiplan-hash', '["missing-repository"]', 1, 2);
            INSERT INTO multiplan_group (id, multiplan_id, label, sort_order)
            VALUES ('group-1', 'multiplan-1', 'Foundation', 0);
            INSERT INTO multiplan_pr (id, multiplan_id, key, local_branch_ref, repository_id, group_id, title, status, ci, content_hash, steps_json, verify_checks_json, size, updated_at_ms)
            VALUES ('pr-1', 'multiplan-1', 'local-one', 'refs/heads/local-one', 'missing-repository', 'group-1', 'First', 'waits-you', 'unknown', 'first-hash', '[]', '[]', 'S', 2);
            INSERT INTO multiplan_pr (id, multiplan_id, key, local_branch_ref, repository_id, group_id, title, status, ci, content_hash, steps_json, verify_checks_json, size, updated_at_ms)
            VALUES ('pr-2', 'multiplan-1', 'local-two', 'refs/heads/local-two', 'missing-repository', 'group-1', 'Second', 'not-started', 'unknown', 'second-hash', '[]', '[]', 'S', 2);
            INSERT INTO multiplan_dependency (multiplan_id, from_pr_id, to_pr_id, kind, evidence)
            VALUES ('multiplan-1', 'pr-1', 'pr-2', 'production', 'existing edge');
            INSERT INTO multiplan_question (id, multiplan_id, pr_id, prompt, options_json, recommended_option_id, required, content_hash, state)
            VALUES ('question-1', 'multiplan-1', 'pr-1', 'Ship?', '[{"id":"yes","label":"Yes"}]', 'yes', 1, 'question-hash', 'answered');
            INSERT INTO multiplan_decision (question_id, option_id, answered_by, answered_at_ms, question_content_hash)
            VALUES ('question-1', 'yes', 'reviewer', 3, 'question-hash');
            INSERT INTO multiplan_approval (pr_id, approved_content_hash, approved_by, approved_at_ms, decision_ids_json)
            VALUES ('pr-1', 'first-hash', 'reviewer', 4, '["question-1"]');
            INSERT INTO multiplan_read_mark (pr_id, read_content_hash, read_by, read_at_ms)
            VALUES ('pr-1', 'first-hash', 'alice', 4), ('pr-1', 'first-hash', 'bob', 5);
            "#,
        ))
        .expect("phase4 rows");
    assert_eq!(legacy_count(&mut connection, "multiplan_question"), 1);
    assert_eq!(legacy_count(&mut connection, "multiplan_dependency"), 1);
    assert_eq!(legacy_count(&mut connection, "multiplan_approval"), 1);
    let migrated = connection.run_pending_migrations(MIGRATIONS).expect("pending migrations");
    assert!(!migrated.is_empty());
    assert!(migrated.iter().any(|version| version.to_string() == CONTRACT_VERSION));
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("upgraded store");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert!(!loaded.questions.is_empty());
    assert_eq!(loaded.questions.len(), 1);
    assert_eq!(loaded.questions[0].state, MultiplanQuestionState::Answered);
    assert_eq!(loaded.questions[0].source, MultiplanQuestionSource::Manual);
    assert!(!loaded.dependencies.is_empty());
    assert_eq!(loaded.dependencies.len(), 1);
    assert!(loaded.dependencies[0].id.starts_with("edge:"));
    assert_eq!(loaded.dependencies[0].evidence.as_deref(), Some("existing edge"));
    assert!(!loaded.approvals.is_empty());
    assert_eq!(loaded.approvals.len(), 1);
    assert_eq!(loaded.approvals[0].decisions.len(), 1);
    assert_eq!(loaded.approvals[0].decisions[0].question_id, "question-1");
    assert_eq!(loaded.approvals[0].decisions[0].option_id, "yes");
    assert_eq!(loaded.approvals[0].decisions[0].question_content_hash, "question-hash");
    assert_eq!(loaded.read_marks.len(), 2);
    assert_eq!(loaded.read_marks[0].read_by, "alice");
    assert_eq!(loaded.read_marks[1].read_by, "bob");
}

#[test]
fn multiplan_contract_migration_invalidates_missing_approval_decisions() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, fixture(), None).expect("save");
    drop(store);
    let mut connection = open_in(directory.path());
    crate::sql_support::revert_after(&mut connection, CONTRACT_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert contract");
    assert_eq!(reverted.to_string(), CONTRACT_VERSION);
    let deleted = legacy_execute(&mut connection, "DELETE FROM multiplan_decision");
    assert_eq!(deleted, 1);
    let migrated = connection.run_next_migration(MIGRATIONS).expect("migrate stale approval");
    assert_eq!(migrated.to_string(), CONTRACT_VERSION);
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("reopen migrated store");
    let mut loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.approvals.len(), 1);
    assert_eq!(loaded.approvals[0].approved_by, "reviewer");
    assert_eq!(loaded.approvals[0].approved_at_ms, 4);
    assert_eq!(
        loaded.approvals[0].approved_content_hash,
        format!("invalidated:{}", fixture().approvals[0].approved_content_hash)
    );
    assert_eq!(loaded.approvals[0].decisions.len(), 0);
    if loaded.decisions.is_empty() {
        loaded
            .questions
            .iter_mut()
            .find(|question| question.id == "question-1")
            .expect("bound question")
            .state = MultiplanQuestionState::Open;
    }
    let previous_revision = loaded.multiplan.revision;
    loaded.multiplan.revision += 1;
    refresh_multiplan_content_hashes(&mut loaded).expect("canonical hashes");
    save_multiplan_at_revision(&store, loaded.clone(), previous_revision)
        .expect("save invalidated approval");
    let reloaded = load_multiplan(&store, MULTIPLAN_ID).expect("reload").expect("multiplan");
    assert_eq!(reloaded, loaded);
    assert_ne!(reloaded.approvals[0].approved_content_hash, reloaded.prs[0].content_hash);
}

#[test]
fn multiplan_contract_migration_invalidates_a_decision_changed_after_approval() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, fixture(), None).expect("save");
    drop(store);
    let mut connection = open_in(directory.path());
    crate::sql_support::revert_after(&mut connection, CONTRACT_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert contract");
    assert_eq!(reverted.to_string(), CONTRACT_VERSION);
    let changed =
        legacy_execute(&mut connection, "UPDATE multiplan_decision SET answered_at_ms = 5");
    assert_eq!(changed, 1);
    let migrated = connection.run_next_migration(MIGRATIONS).expect("migrate stale approval");
    assert_eq!(migrated.to_string(), CONTRACT_VERSION);
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("reopen migrated store");
    let mut loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.approvals.len(), 1);
    assert_eq!(loaded.approvals[0].approved_by, "reviewer");
    assert_eq!(loaded.approvals[0].approved_at_ms, 4);
    assert_eq!(
        loaded.approvals[0].approved_content_hash,
        format!("invalidated:{}", fixture().approvals[0].approved_content_hash)
    );
    assert_eq!(loaded.approvals[0].decisions.len(), 0);
    if loaded.decisions.is_empty() {
        loaded
            .questions
            .iter_mut()
            .find(|question| question.id == "question-1")
            .expect("bound question")
            .state = MultiplanQuestionState::Open;
    }
    let previous_revision = loaded.multiplan.revision;
    loaded.multiplan.revision += 1;
    refresh_multiplan_content_hashes(&mut loaded).expect("canonical hashes");
    save_multiplan_at_revision(&store, loaded.clone(), previous_revision)
        .expect("save invalidated approval");
    let reloaded = load_multiplan(&store, MULTIPLAN_ID).expect("reload").expect("multiplan");
    assert_eq!(reloaded, loaded);
    assert_ne!(reloaded.approvals[0].approved_content_hash, reloaded.prs[0].content_hash);
}

#[test]
fn duplicate_dependency_edges_collapse_by_identity_and_kind() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    snapshot.dependencies.push(snapshot.dependencies[0].clone());
    save_multiplan_at_revision(&store, snapshot, None).expect("save duplicate edges");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.dependencies.len(), 1);
}

#[test]
fn stale_multiplan_revision_cannot_replace_a_newer_snapshot() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let original = fixture();
    let original_revision = original.multiplan.revision;
    save_multiplan_at_revision(&store, original.clone(), None).expect("create");
    let duplicate =
        save_multiplan_at_revision(&store, original.clone(), None).expect_err("duplicate create");
    assert!(matches!(
        duplicate,
        Error::MultiplanRevisionStale {
            multiplan_id,
            expected_revision: None,
            actual_revision: Some(actual),
        } if multiplan_id == MULTIPLAN_ID && actual == original_revision
    ));
    assert_eq!(load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan"), original);
    let mut newer = original.clone();
    newer.multiplan.revision += 1;
    newer.multiplan.title = "Newer multiplan".to_owned();
    newer.approvals[0].approved_by = "newer reviewer".to_owned();
    refresh_multiplan_content_hashes(&mut newer).expect("newer hash");
    save_multiplan_at_revision(&store, newer.clone(), Some(original_revision)).expect("update");
    let duplicate = save_multiplan_at_revision(&store, original.clone(), None)
        .expect_err("stale snapshot cannot recreate a newer multiplan");
    assert!(matches!(
        duplicate,
        Error::MultiplanRevisionStale {
            multiplan_id,
            expected_revision: None,
            actual_revision: Some(actual),
        } if multiplan_id == MULTIPLAN_ID && actual == newer.multiplan.revision
    ));
    assert_eq!(load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan"), newer);
    let mut stale = original;
    stale.multiplan.revision += 1;
    stale.multiplan.title = "Stale multiplan".to_owned();
    refresh_multiplan_content_hashes(&mut stale).expect("stale hash");
    let error = save_multiplan_at_revision(&store, stale, Some(original_revision))
        .expect_err("stale write");
    assert_eq!(error.code(), "multiplan_revision_stale");
    assert_eq!(error.class(), ErrorClass::Conflict);
    assert!(matches!(
        error,
        Error::MultiplanRevisionStale {
            multiplan_id,
            expected_revision: Some(expected),
            actual_revision: Some(actual),
        } if multiplan_id == MULTIPLAN_ID
            && expected == original_revision
            && actual == newer.multiplan.revision
    ));
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded, newer);
}

#[test]
fn multiplan_rejects_a_build_window_without_scheduled_days() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut invalid = fixture();
    invalid.build_window.as_mut().expect("window").days.clear();
    refresh_multiplan_content_hashes(&mut invalid).expect("empty schedule hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, invalid, None),
        Err(Error::Validation { .. })
    ));
    assert!(load_multiplan(&store, MULTIPLAN_ID).expect("load").is_none());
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
fn cross_repository_stack_is_refused_but_other_dependency_kinds_are_saved() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    snapshot.multiplan.repository_ids.push("other-repository".to_owned());
    snapshot.prs[1].repository_id = "other-repository".to_owned();
    snapshot.dependencies[0].kind = MultiplanDependencyKind::Production;
    refresh_multiplan_content_hashes(&mut snapshot).expect("production hash");
    save_multiplan_at_revision(&store, snapshot.clone(), None)
        .expect("cross-repository production dependency");
    let expected_revision = snapshot.multiplan.revision;
    snapshot.dependencies[0].kind = MultiplanDependencyKind::Relates;
    snapshot.multiplan.revision += 1;
    refresh_multiplan_content_hashes(&mut snapshot).expect("relation hash");
    save_multiplan_at_revision(&store, snapshot.clone(), expected_revision)
        .expect("cross-repository related dependency");
    let mut invalid = snapshot.clone();
    invalid.dependencies[0].kind = MultiplanDependencyKind::Stack;
    invalid.multiplan.revision += 1;
    refresh_multiplan_content_hashes(&mut invalid).expect("stack hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, invalid, snapshot.multiplan.revision),
        Err(shared_errors::Error::Multiplan {
            reason: shared_errors::MultiplanRejection::CrossRepositoryStack,
        })
    ));
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.dependencies.len(), 1);
    assert_eq!(loaded, snapshot);
}

#[test]
fn multiplan_repository_becomes_unavailable_when_its_git_directory_disappears() {
    let directory = scratch();
    let git_directory = directory.path().join("repository.git");
    std::fs::create_dir(&git_directory).expect("git directory");
    std::fs::write(git_directory.join("HEAD"), "ref: refs/heads/main\n").expect("head");
    std::fs::write(git_directory.join("config"), "[core]\n\tbare = true\n").expect("config");
    std::fs::create_dir(git_directory.join("objects")).expect("objects");
    std::fs::create_dir(git_directory.join("refs")).expect("refs");
    let mut connection = open_in(directory.path());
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
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, fixture(), None).expect("save");
    let present = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(present.prs.len(), 2);
    assert!(
        present.prs.iter().all(|pr| pr.repository_state == MultiplanRepositoryState::Available)
    );
    std::fs::remove_dir_all(&git_directory).expect("remove git directory");
    let missing = load_multiplan(&store, MULTIPLAN_ID).expect("reload").expect("multiplan");
    assert_eq!(missing.prs.len(), 2);
    assert!(missing.prs.iter().all(|pr| pr.repository_state == missing_repository()));
}

#[test]
fn multiplan_repository_requires_the_saved_path_to_remain_a_git_directory() {
    let directory = scratch();
    let git_directory = directory.path().join("repository.git");
    std::fs::create_dir(&git_directory).expect("git directory");
    std::fs::write(git_directory.join("HEAD"), "ref: refs/heads/main\n").expect("head");
    std::fs::write(git_directory.join("config"), "[core]\n\tbare = true\n").expect("config");
    std::fs::create_dir(git_directory.join("objects")).expect("objects");
    std::fs::create_dir(git_directory.join("refs")).expect("refs");
    let mut connection = open_in(directory.path());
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
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, fixture(), None).expect("save");
    let present = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(present.prs.len(), 2);
    assert!(
        present.prs.iter().all(|pr| pr.repository_state == MultiplanRepositoryState::Available)
    );
    std::fs::remove_dir_all(&git_directory).expect("remove git directory");
    std::fs::create_dir(&git_directory).expect("replace with ordinary directory");
    let replaced = load_multiplan(&store, MULTIPLAN_ID).expect("reload").expect("multiplan");
    assert_eq!(replaced.prs.len(), 2);
    assert!(replaced.prs.iter().all(|pr| {
        pr.repository_state
            == MultiplanRepositoryState::Unavailable {
                reason: RepositoryUnavailableReason::InvalidRepository,
            }
    }));
    std::fs::remove_dir(&git_directory).expect("remove ordinary directory");

    let missing = load_multiplan(&store, MULTIPLAN_ID).expect("reload").expect("multiplan");
    assert_eq!(missing.prs.len(), 2);
    assert!(missing.prs.iter().all(|pr| pr.repository_state == missing_repository()));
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
    let mut connection = open_in(directory.path());
    let inserted = diesel::insert_into(sql_schema::repository::table)
        .values((
            sql_schema::repository::id.eq("missing-repository"),
            sql_schema::repository::canonical_git_dir.eq(rendered),
            sql_schema::repository::display_name.eq("missing"),
            sql_schema::repository::last_opened_at.eq(1_i64),
        ))
        .execute(&mut connection)
        .expect("repository row");
    assert_eq!(inserted, 1);
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, fixture(), None).expect("save");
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
fn multiplan_read_marks_preserve_separate_users() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    let mut second = snapshot.read_marks[0].clone();
    second.read_by = "reviewer-2".to_owned();
    second.read_content_hash = hash('f');
    snapshot.read_marks.push(second);
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save marks");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.read_marks.len(), 2);
    assert_eq!(loaded.read_marks, snapshot.read_marks);
}

#[test]
fn fresh_migrations_preserve_read_mark_and_allow_two_users() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("fresh migrated store");
    save_multiplan_at_revision(&store, fixture(), None).expect("save first mark");
    drop(store);
    let mut connection = open_in(directory.path());
    let applied = crate::sql_support::applied_migration_versions(&mut connection);
    assert_eq!(applied.len(), crate::sql_support::EMBEDDED_MIGRATION_COUNT);
    assert!(applied.iter().any(|version| version == CONTRACT_VERSION));
    crate::sql_support::revert_after(&mut connection, CONTRACT_VERSION);
    let contract = connection.revert_last_migration(MIGRATIONS).expect("revert contract");
    assert_eq!(contract.to_string(), CONTRACT_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert key migration");
    assert_eq!(reverted.to_string(), READ_MARK_VERSION);
    let restored = connection.run_next_migration(MIGRATIONS).expect("rebuild key");
    assert_eq!(restored.to_string(), READ_MARK_VERSION);
    let preserved = legacy_count(&mut connection, "multiplan_read_mark");
    assert_eq!(preserved, 1);
    connection.run_next_migration(MIGRATIONS).expect("restore contract");
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("reopened store");
    let mut updated = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    let expected_revision = updated.multiplan.revision;
    let mut second = updated.read_marks[0].clone();
    second.read_by = "reviewer-2".to_owned();
    updated.read_marks.push(second);
    updated.multiplan.revision += 1;
    save_multiplan_at_revision(&store, updated.clone(), expected_revision)
        .expect("save both users");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("reload").expect("multiplan");
    assert_eq!(loaded.read_marks.len(), 2);
    assert_eq!(loaded.read_marks, updated.read_marks);
}

#[test]
fn read_mark_down_migration_rejects_multiple_users_without_data_loss() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    let mut second = snapshot.read_marks[0].clone();
    second.read_by = "reviewer-2".to_owned();
    snapshot.read_marks.push(second);
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save both users");
    drop(store);
    let mut connection = open_in(directory.path());
    crate::sql_support::revert_after(&mut connection, CONTRACT_VERSION);
    let contract = connection.revert_last_migration(MIGRATIONS).expect("revert contract");
    assert_eq!(contract.to_string(), CONTRACT_VERSION);
    let before = legacy_count(&mut connection, "multiplan_read_mark");
    assert_eq!(before, 2);
    assert!(connection.revert_last_migration(MIGRATIONS).is_err());
    let applied = crate::sql_support::applied_migration_versions(&mut connection);
    assert_eq!(applied.last().map(String::as_str), Some(READ_MARK_VERSION));
    let after = legacy_count(&mut connection, "multiplan_read_mark");
    assert_eq!(after, before);
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("reopened store");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.read_marks.len(), 2);
    assert_eq!(loaded.read_marks, snapshot.read_marks);
}

#[test]
fn multiline_decision_notes_and_evidence_round_trip() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    snapshot.decisions[0].note = Some("first line\nsecond line\r\nthird line".to_owned());
    snapshot.dependencies[0].evidence = Some("reviewed\nconfirmed".to_owned());
    refresh_multiplan_content_hashes(&mut snapshot).expect("multiline hashes");
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save multiline fields");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.decisions[0].note, snapshot.decisions[0].note);
    assert_eq!(loaded.dependencies[0].evidence, snapshot.dependencies[0].evidence);
    let mut invalid = snapshot;
    let expected_revision = invalid.multiplan.revision;
    invalid.multiplan.revision += 1;
    invalid.decisions[0].note = Some("blocked\tfield".to_owned());
    refresh_multiplan_content_hashes(&mut invalid).expect("invalid hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, invalid, expected_revision),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn build_window_rejects_unknown_zone_and_malformed_local_clocks() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let cases = [
        ("Mars/Olympus", "23:00", None),
        ("Europe/Berlin", "24:00", None),
        ("Europe/Berlin", "3:00", None),
        ("Europe/Berlin", "23:60", None),
        ("Europe/Berlin", "23:00:00", None),
        ("Europe/Berlin", "23:00", Some("25:00")),
    ];
    let mut cases_checked = 0;
    for (zone, start, end) in cases {
        let mut snapshot = fixture();
        let window = snapshot.build_window.as_mut().expect("window");
        window.zone = zone.to_owned();
        window.local_start = start.to_owned();
        window.local_end = end.map(str::to_owned);
        refresh_multiplan_content_hashes(&mut snapshot).expect("invalid window hash");
        assert!(matches!(
            save_multiplan_at_revision(&store, snapshot, None),
            Err(Error::Validation { .. })
        ));
        cases_checked += 1;
    }
    assert!(cases_checked > 0);
    assert!(load_multiplan(&store, MULTIPLAN_ID).expect("load").is_none());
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
fn save_rejects_oversized_optional_text_and_stack_id() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let oversized = "x".repeat(OVERSIZED_TEXT_BYTES);
    let reject = |mutate: fn(&mut MultiplanSnapshot, String)| {
        let mut snapshot = fixture();
        mutate(&mut snapshot, oversized.clone());
        refresh_multiplan_content_hashes(&mut snapshot).expect("oversized question hash");
        snapshot.decisions[0].question_content_hash = snapshot.questions[1].content_hash.clone();
        refresh_multiplan_content_hashes(&mut snapshot).expect("oversized content hashes");
        assert!(matches!(
            save_multiplan_at_revision(&store, snapshot, None),
            Err(Error::Validation { .. })
        ));
    };
    reject(|snapshot, value| snapshot.prs[0].steps[0].evidence = Some(value));
    reject(|snapshot, value| snapshot.prs[0].verify_checks[0].evidence = Some(value));
    reject(|snapshot, value| snapshot.dependencies[0].evidence = Some(value));
    reject(|snapshot, value| snapshot.questions[1].recommendation_note = Some(value));
    reject(|snapshot, value| snapshot.decisions[0].note = Some(value));
    let mut snapshot = fixture();
    snapshot.prs[0].stack_id = Some("x".repeat(OVERSIZED_ID_BYTES));
    snapshot.prs[1].stack_id = snapshot.prs[0].stack_id.clone();
    refresh_multiplan_content_hashes(&mut snapshot).expect("oversized stack hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot, None),
        Err(Error::Validation { .. })
    ));
    assert!(load_multiplan(&store, MULTIPLAN_ID).expect("load").is_none());
}

#[test]
fn multiplan_contract_migration_preserves_recoverable_bindings_and_invalidation_on_reapply() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    let mut question = snapshot.questions[1].clone();
    question.id = "question-2".to_owned();
    snapshot.questions.push(question);
    let mut decision = snapshot.decisions[0].clone();
    decision.question_id = "question-2".to_owned();
    snapshot.decisions.push(decision);
    let mut binding = snapshot.approvals[0].decisions[0].clone();
    binding.question_id = "question-2".to_owned();
    snapshot.approvals[0].decisions.push(binding.clone());
    refresh_multiplan_content_hashes(&mut snapshot).expect("hashes");
    snapshot.approvals[0].approved_content_hash = snapshot.prs[0].content_hash.clone();
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save");
    drop(store);
    let mut connection = open_in(directory.path());
    crate::sql_support::revert_after(&mut connection, CONTRACT_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert contract");
    assert_eq!(reverted.to_string(), CONTRACT_VERSION);
    let changed = legacy_execute(
        &mut connection,
        "UPDATE multiplan_decision SET answered_at_ms = 5 WHERE question_id = 'question-1'",
    );
    assert_eq!(changed, 1);
    connection.run_next_migration(MIGRATIONS).expect("migrate stale approval");
    connection.revert_last_migration(MIGRATIONS).expect("revert invalidated approval");
    connection.run_next_migration(MIGRATIONS).expect("reapply invalidated approval");
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("reopen");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.approvals.len(), 1);
    assert_eq!(loaded.approvals[0].decisions, vec![binding]);
    assert_eq!(
        loaded.approvals[0].approved_content_hash,
        format!("invalidated:{}", snapshot.approvals[0].approved_content_hash)
    );
    assert_eq!(loaded.approvals[0].approved_by, snapshot.approvals[0].approved_by);
    assert_eq!(loaded.approvals[0].approved_at_ms, snapshot.approvals[0].approved_at_ms);
}

#[test]
fn invalidated_approval_hash_requires_exact_canonical_suffix() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut checked = 0;
    for suffix in [
        String::new(),
        "not-a-hash".to_owned(),
        "A".repeat(HASH_LENGTH),
        format!("invalidated:{}", hash('a')),
        "a".repeat(HASH_LENGTH + 1),
    ] {
        let mut snapshot = fixture();
        snapshot.approvals[0].approved_content_hash = format!("invalidated:{suffix}");
        assert!(matches!(
            save_multiplan_at_revision(&store, snapshot, None),
            Err(Error::Validation { .. })
        ));
        checked += 1;
    }
    assert_eq!(checked, 5);
    assert!(load_multiplan(&store, MULTIPLAN_ID).expect("load").is_none());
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
fn multiplan_dependencies_reject_invalid_edges() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    snapshot.prs[1].stack_id = Some("other-stack".to_owned());
    refresh_multiplan_content_hashes(&mut snapshot).expect("changed stack hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot, None),
        Err(Error::Multiplan { reason: MultiplanRejection::InvalidDependency })
    ));
    let mut snapshot = fixture();
    snapshot.prs[1].stack_id = None;
    refresh_multiplan_content_hashes(&mut snapshot).expect("missing stack hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot, None),
        Err(Error::Multiplan { reason: MultiplanRejection::InvalidDependency })
    ));
    let mut position_cases_checked = 0;
    for (from_position, to_position) in
        [(None, Some(1)), (Some(0), None), (Some(1), Some(1)), (Some(2), Some(1))]
    {
        let mut snapshot = fixture();
        snapshot.prs[0].stack_position = from_position;
        snapshot.prs[1].stack_position = to_position;
        refresh_multiplan_content_hashes(&mut snapshot).expect("stack position hash");
        assert!(matches!(
            save_multiplan_at_revision(&store, snapshot, None),
            Err(Error::Multiplan { reason: MultiplanRejection::InvalidDependency })
        ));
        position_cases_checked += 1;
    }
    assert!(position_cases_checked > 0);
    let mut snapshot = fixture();
    snapshot.dependencies[0].from_pr_id = SECOND_PR_ID.to_owned();
    snapshot.dependencies[0].to_pr_id = FIRST_PR_ID.to_owned();
    refresh_multiplan_content_hashes(&mut snapshot).expect("reverse stack hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot, None),
        Err(Error::Multiplan { reason: MultiplanRejection::InvalidDependency })
    ));
    let mut snapshot = fixture();
    snapshot.dependencies[0].to_pr_id = FIRST_PR_ID.to_owned();
    refresh_multiplan_content_hashes(&mut snapshot).expect("self edge hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot, None),
        Err(Error::Multiplan { reason: MultiplanRejection::InvalidDependency })
    ));
    let mut snapshot = fixture();
    snapshot.dependencies[0].to_pr_id = "missing-pr".to_owned();
    refresh_multiplan_content_hashes(&mut snapshot).expect("unknown endpoint hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot, None),
        Err(Error::Multiplan { reason: MultiplanRejection::InvalidDependency })
    ));
    let mut snapshot = fixture();
    snapshot.multiplan.repository_ids.push("other-repository".to_owned());
    snapshot.prs[1].repository_id = "other-repository".to_owned();
    refresh_multiplan_content_hashes(&mut snapshot).expect("cross repository hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot, None),
        Err(Error::Multiplan { reason: shared_errors::MultiplanRejection::CrossRepositoryStack })
    ));
    assert!(load_multiplan(&store, MULTIPLAN_ID).expect("load").is_none());
}

#[test]
fn nonblocking_relation_does_not_create_a_cycle() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    snapshot.dependencies.push(MultiplanDependency {
        id: "edge-2".to_owned(),
        multiplan_id: MULTIPLAN_ID.to_owned(),
        from_pr_id: SECOND_PR_ID.to_owned(),
        to_pr_id: FIRST_PR_ID.to_owned(),
        kind: MultiplanDependencyKind::Relates,
        evidence: None,
    });
    refresh_multiplan_content_hashes(&mut snapshot).expect("relation hash");
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.dependencies.len(), 2);
    assert_eq!(loaded.dependencies, snapshot.dependencies);
}

#[test]
fn required_question_without_options_is_rejected() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    assert_eq!(snapshot.questions[0].state, MultiplanQuestionState::Open);
    assert!(snapshot.questions[0].recommended_option_id.is_none());
    assert_eq!(snapshot.decisions.len(), 1);
    assert_ne!(snapshot.decisions[0].question_id, snapshot.questions[0].id);
    snapshot.questions[0].required = true;
    snapshot.questions[0].options.clear();
    refresh_multiplan_content_hashes(&mut snapshot).expect("empty question hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot, None),
        Err(Error::Validation { .. })
    ));
    assert!(load_multiplan(&store, MULTIPLAN_ID).expect("load").is_none());
}

#[test]
fn approval_rejects_a_decision_for_another_pr() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    let mut question = snapshot.questions[1].clone();
    question.id = "question-2".to_owned();
    question.pr_id = Some(SECOND_PR_ID.to_owned());
    snapshot.questions.push(question);
    refresh_multiplan_content_hashes(&mut snapshot).expect("second question hash");
    let mut decision = snapshot.decisions[0].clone();
    decision.question_id = "question-2".to_owned();
    decision.question_content_hash = snapshot.questions[2].content_hash.clone();
    snapshot.decisions.push(decision);
    snapshot.approvals[0].decisions = vec![MultiplanApprovedDecision {
        question_id: "question-2".to_owned(),
        option_id: snapshot.decisions[1].option_id.clone(),
        note: snapshot.decisions[1].note.clone(),
        question_content_hash: snapshot.decisions[1].question_content_hash.clone(),
    }];
    refresh_multiplan_content_hashes(&mut snapshot).expect("second decision hash");
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot, None),
        Err(Error::Validation { .. })
    ));
    assert!(load_multiplan(&store, MULTIPLAN_ID).expect("load").is_none());
}

#[test]
fn approval_rejects_a_binding_without_its_question() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    snapshot.approvals[0].decisions[0].question_id = "missing-question".to_owned();
    assert!(matches!(
        save_multiplan_at_revision(&store, snapshot, None),
        Err(Error::Validation { .. })
    ));
    assert!(load_multiplan(&store, MULTIPLAN_ID).expect("load").is_none());
}

#[test]
fn approval_preserves_historical_binding_when_its_question_changes() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    let approval = snapshot.approvals[0].clone();
    snapshot.questions[1].prompt = "Ship the revised plan?".to_owned();
    snapshot.questions[1].options[0].id = "revised".to_owned();
    snapshot.questions[1].recommended_option_id = Some("revised".to_owned());
    snapshot.questions[1].state = MultiplanQuestionState::Open;
    snapshot.decisions.clear();
    refresh_multiplan_content_hashes(&mut snapshot).expect("revised question hash");
    assert_ne!(snapshot.prs[0].content_hash, approval.approved_content_hash);
    assert_ne!(snapshot.questions[1].content_hash, approval.decisions[0].question_content_hash);
    save_multiplan_at_revision(&store, snapshot, None).expect("save historical approval");
    drop(store);
    let store = open_app_sql_store(directory.path()).expect("reopen");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.approvals.len(), 1);
    assert_eq!(loaded.approvals[0], approval);
    assert_eq!(loaded.questions.len(), 2);
    assert_eq!(loaded.questions[1].state, MultiplanQuestionState::Open);
    assert!(loaded.decisions.is_empty());
}

#[test]
fn oversized_commondir_makes_repository_unavailable_without_blocking_multiplan() {
    let directory = scratch();
    let git_directory = directory.path().join("repository.git");
    std::fs::create_dir(&git_directory).expect("git directory");
    std::fs::write(git_directory.join("HEAD"), "ref: refs/heads/main\n").expect("head");
    std::fs::write(git_directory.join("config"), "[core]\n\tbare = true\n").expect("config");
    std::fs::create_dir(git_directory.join("objects")).expect("objects");
    std::fs::create_dir(git_directory.join("refs")).expect("refs");
    std::fs::write(git_directory.join("commondir"), "./\n").expect("common directory");
    let mut connection = open_in(directory.path());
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
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, fixture(), None).expect("save");
    let available = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(available.prs.len(), 2);
    assert!(
        available.prs.iter().all(|pr| pr.repository_state == MultiplanRepositoryState::Available)
    );
    let oversized_targets = [
        format!("{}.\n", " ".repeat(OVERSIZED_COMMON_DIRECTORY_BYTES)),
        format!("./{}\n", " ".repeat(OVERSIZED_COMMON_DIRECTORY_BYTES)),
    ];
    for target in oversized_targets {
        std::fs::write(git_directory.join("commondir"), target)
            .expect("oversized common directory");
        let unavailable = load_multiplan(&store, MULTIPLAN_ID).expect("reload").expect("multiplan");
        assert_eq!(unavailable.prs.len(), available.prs.len());
        assert!(unavailable.prs.iter().all(|pr| {
            pr.repository_state
                == MultiplanRepositoryState::Unavailable {
                    reason: RepositoryUnavailableReason::InvalidRepository,
                }
        }));
    }
}

#[test]
fn multi_kind_dependency_hash_survives_persistence_order() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    let mut production = snapshot.dependencies[0].clone();
    production.kind = MultiplanDependencyKind::Production;
    production.id = "production-edge".to_owned();
    snapshot.dependencies.insert(0, production);
    assert_eq!(snapshot.dependencies.len(), 2);
    for id in [FIRST_PR_ID, SECOND_PR_ID] {
        let hash = pr_content_hash(&snapshot, id).expect("canonical hash");
        let pr = snapshot.prs.iter_mut().find(|pr| pr.id == id).expect("PR");
        pr.content_hash = hash.clone();
        for approval in snapshot.approvals.iter_mut().filter(|approval| approval.pr_id == id) {
            approval.approved_content_hash = hash.clone();
        }
    }
    refresh_multiplan_content_hashes(&mut snapshot).expect("multiplan hash");
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save");
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded.dependencies.len(), 2);
    assert!(!snapshot.prs.is_empty());
    assert_eq!(loaded.prs.len(), snapshot.prs.len());
    for pr in &loaded.prs {
        let saved_pr = snapshot.prs.iter().find(|saved| saved.id == pr.id).expect("saved PR");
        assert_eq!(pr.content_hash, saved_pr.content_hash);
        assert_eq!(pr.content_hash, pr_content_hash(&loaded, &pr.id).expect("reloaded hash"));
    }
    assert_eq!(loaded.approvals, snapshot.approvals);
}

#[test]
fn legacy_material_hashes_migrate_without_preserving_old_approval() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    save_multiplan_at_revision(&store, fixture(), None).expect("save");
    let old_hash = hash('0');
    let mut connection = open_in(directory.path());
    let questions = diesel::update(sql_schema::multiplan_question::table.find("question-1"))
        .set(sql_schema::multiplan_question::content_hash.eq(&old_hash))
        .execute(&mut connection)
        .expect("legacy question");
    let decisions = diesel::update(sql_schema::multiplan_decision::table.find("question-1"))
        .set(sql_schema::multiplan_decision::question_content_hash.eq(&old_hash))
        .execute(&mut connection)
        .expect("legacy decision");
    let prs = diesel::update(sql_schema::multiplan_pr::table.find(FIRST_PR_ID))
        .set(sql_schema::multiplan_pr::content_hash.eq(&old_hash))
        .execute(&mut connection)
        .expect("legacy PR");
    let approvals = diesel::update(sql_schema::multiplan_approval::table.find(FIRST_PR_ID))
        .set(sql_schema::multiplan_approval::approved_content_hash.eq(&old_hash))
        .execute(&mut connection)
        .expect("legacy approval");
    assert_eq!((questions, decisions, prs, approvals), (1, 1, 1, 1));
    let multiplans = diesel::update(sql_schema::multiplan::table.find(MULTIPLAN_ID))
        .set(sql_schema::multiplan::content_hash.eq(&old_hash))
        .execute(&mut connection)
        .expect("legacy multiplan");
    assert_eq!(multiplans, 1);
    drop(connection);
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("migrate").expect("multiplan");
    assert_eq!(loaded.questions.len(), 2);
    assert_eq!(loaded.prs.len(), 2);
    assert_eq!(loaded.decisions.len(), 1);
    assert_eq!(
        loaded.questions[1].content_hash,
        question_content_hash(&loaded.questions[1]).expect("question hash")
    );
    assert_eq!(loaded.decisions[0].question_content_hash, loaded.questions[1].content_hash);
    assert_eq!(loaded.prs[0].content_hash, pr_content_hash(&loaded, FIRST_PR_ID).expect("PR hash"));
    assert_eq!(loaded.approvals[0].approved_content_hash, old_hash);
    assert_ne!(loaded.approvals[0].approved_content_hash, loaded.prs[0].content_hash);
    let mut canonical = loaded.clone();
    refresh_multiplan_content_hashes(&mut canonical).expect("canonical multiplan hash");
    assert_eq!(loaded.multiplan.content_hash, canonical.multiplan.content_hash);
    assert_ne!(loaded.multiplan.content_hash, old_hash);
    assert_eq!(load_multiplan(&store, MULTIPLAN_ID).expect("reload").expect("multiplan"), loaded);
    let mut next = loaded;
    next.multiplan.revision += 1;
    save_multiplan_at_revision(&store, next, 3).expect("save migrated multiplan");
}

#[test]
fn material_edit_with_old_hash_cannot_preserve_approval() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let expected = fixture();
    assert_eq!(expected.prs.len(), 2);
    save_multiplan_at_revision(&store, expected.clone(), None).expect("first save");
    let mut attempted = 0;
    for edit in ["title", "step", "check", "question", "dependency", "decision", "source"] {
        attempted += 1;
        let mut changed = expected.clone();
        changed.multiplan.revision += 1;
        match edit {
            "title" => changed.prs[0].title.push_str(" revised"),
            "step" => changed.prs[0].steps[0].label.push_str(" revised"),
            "check" => changed.prs[0].verify_checks[0].label.push_str(" revised"),
            "question" => changed.questions[1].prompt.push_str(" revised"),
            "dependency" => changed.dependencies[0].evidence = Some("revised".to_owned()),
            "decision" => changed.decisions[0].note = Some("revised".to_owned()),
            "source" => {
                if let MultiplanPrSource::Provider { identity } = &mut changed.prs[0].source {
                    identity.remote_pull_request_id.push_str("-revised");
                } else {
                    panic!("fixture PR source changed");
                }
            }
            _ => unreachable!(),
        }
        assert!(save_multiplan_at_revision(&store, changed, expected.multiplan.revision).is_err());
    }
    assert!(attempted > 0);
    assert_eq!(attempted, 7);
    let loaded = load_multiplan(&store, MULTIPLAN_ID).expect("load").expect("multiplan");
    assert_eq!(loaded, expected);
}

#[test]
fn question_edit_requires_its_own_new_hash() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    assert_eq!(snapshot.questions.len(), 2);
    snapshot.questions[1].prompt.push_str(" revised");
    snapshot.prs[0].content_hash = pr_content_hash(&snapshot, FIRST_PR_ID).expect("new PR hash");
    assert!(save_multiplan_at_revision(&store, snapshot, None).is_err());
}

#[test]
fn guarded_merge_work_never_runs_at_a_stale_revision() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let snapshot = fixture();
    save_multiplan_at_revision(&store, snapshot.clone(), None).expect("save");
    let ran = Arc::new(AtomicBool::new(false));
    let stale_ran = Arc::clone(&ran);
    let stale = with_multiplan_revision_guard(
        &store,
        MULTIPLAN_ID.to_owned(),
        snapshot.multiplan.revision - 1,
        move || {
            stale_ran.store(true, Ordering::SeqCst);
            Ok(())
        },
    );
    assert!(matches!(stale, Err(Error::Multiplan { reason: MultiplanRejection::StaleRevision })));
    assert!(!ran.load(Ordering::SeqCst));
    let current_ran = Arc::clone(&ran);
    with_multiplan_revision_guard(
        &store,
        MULTIPLAN_ID.to_owned(),
        snapshot.multiplan.revision,
        move || {
            current_ran.store(true, Ordering::SeqCst);
            Ok(())
        },
    )
    .expect("current revision");
    assert!(ran.load(Ordering::SeqCst));
}

async fn wait_for_dispatched(store: &SqlStore, expected: u64) {
    tokio::time::timeout(DISPATCH_BOUND, async {
        while store.dispatched_round_trips() < expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("writes dispatched");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_multiplan_guard_runs_outside_the_group_of_an_earlier_interactive_write() {
    let directory = scratch();
    let store = Arc::new(open_app_sql_store(directory.path()).expect("store"));
    let snapshot = fixture();
    let revision = snapshot.multiplan.revision;
    let seeding = Arc::clone(&store);
    tokio::task::spawn_blocking(move || save_multiplan_at_revision(&seeding, snapshot, None))
        .await
        .expect("save joined")
        .expect("save");
    let holder = {
        let store = Arc::clone(&store);
        tokio::spawn(async move { store.hold_interactive_lane(GUARD_WRITER_HOLD).await })
    };
    tokio::time::sleep(GUARD_HOLD_SETTLE).await;
    let dispatched_before = store.dispatched_round_trips();

    let replied = Arc::new(AtomicBool::new(false));
    let earlier_write = {
        let store = Arc::clone(&store);
        let replied = Arc::clone(&replied);
        tokio::spawn(async move {
            store.upsert_repository(repository()).await?;
            replied.store(true, Ordering::SeqCst);
            Ok::<(), Error>(())
        })
    };
    wait_for_dispatched(&store, dispatched_before + 1).await;
    let guard = {
        let store = Arc::clone(&store);
        let replied = Arc::clone(&replied);
        tokio::task::spawn_blocking(move || {
            with_multiplan_revision_guard(&store, MULTIPLAN_ID.to_owned(), revision, move || {
                let deadline = Instant::now() + GUARD_REPLY_WAIT;
                while !replied.load(Ordering::SeqCst) && Instant::now() < deadline {
                    std::thread::sleep(GUARD_REPLY_POLL);
                }
                Ok(replied.load(Ordering::SeqCst))
            })
        })
    };
    wait_for_dispatched(&store, dispatched_before + 2).await;
    holder.await.expect("holder joined").expect("hold completed");

    let earlier_replied_inside_guard = guard.await.expect("guard joined").expect("guard completed");
    earlier_write.await.expect("write joined").expect("write committed");
    assert!(
        earlier_replied_inside_guard,
        "the earlier interactive write replied only after the guard released the writer"
    );
    let stored = store.list_repositories().await.expect("repositories listed");
    assert!(!stored.is_empty());
    assert!(stored.contains(&repository()));
}
