use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_errors::{Error, ProgrammeRejection};
use shared_types::programme::{
    Programme, ProgrammeApproval, ProgrammeBuildWindow, ProgrammeCiStatus, ProgrammeDecision,
    ProgrammeDependency, ProgrammeDependencyKind, ProgrammeGroup, ProgrammePr, ProgrammePrSource,
    ProgrammePrStatus, ProgrammeQuestion, ProgrammeQuestionOption, ProgrammeQuestionSource,
    ProgrammeQuestionState, ProgrammeReadMark, ProgrammeRepositoryState, ProgrammeSize,
    ProgrammeSnapshot, ProgrammeStep, ProgrammeVerifyCheck, ProgrammeVerifyLocation,
    ProgrammeVerifyOutcome, ProviderPrIdentity,
};
use shared_types::repository_unavailable::RepositoryUnavailableReason;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use store::{
    MIGRATIONS, delete_programme, list_programmes, load_programme, open_app_sql_store,
    pr_content_hash, question_content_hash, save_programme, save_programme_at_revision, sql_schema,
    with_programme_revision_guard,
};

use crate::sql_support::{open_in, scratch, user_table_names};

const PROGRAMME_ID: &str = "programme-1";
const FIRST_PR_ID: &str = "pr-1";
const SECOND_PR_ID: &str = "pr-2";
const VERSION: &str = "00000000000125";
const QUESTION_VERSION: &str = "00000000000126";
const TABLES: [&str; 9] = [
    "programme",
    "programme_group",
    "programme_pr",
    "programme_dependency",
    "programme_question",
    "programme_decision",
    "programme_approval",
    "programme_read_mark",
    "programme_build_window",
];
const HASH_LENGTH: usize = 64;

fn hash(character: char) -> String {
    character.to_string().repeat(HASH_LENGTH)
}

fn missing_repository() -> ProgrammeRepositoryState {
    ProgrammeRepositoryState::Unavailable { reason: RepositoryUnavailableReason::Missing }
}

fn fixture() -> ProgrammeSnapshot {
    let first = ProgrammePr {
        id: FIRST_PR_ID.to_owned(),
        programme_id: PROGRAMME_ID.to_owned(),
        key: "NGG-1".to_owned(),
        source: ProgrammePrSource::Provider {
            identity: ProviderPrIdentity {
                provider_account_id: "account-1".to_owned(),
                repository_remote_id: "remote-repo-1".to_owned(),
                remote_pull_request_id: "remote-pr-1".to_owned(),
            },
        },
        repository_id: "missing-repository".to_owned(),
        repository_state: missing_repository(),
        group_id: "group-1".to_owned(),
        title: "First change".to_owned(),
        stack_id: Some("stack-1".to_owned()),
        stack_position: Some(0),
        status: ProgrammePrStatus::WaitsYou,
        ci: ProgrammeCiStatus::Running,
        content_hash: hash('b'),
        steps: vec![ProgrammeStep {
            id: "step-1".to_owned(),
            label: "Implement".to_owned(),
            done: false,
            evidence: None,
        }],
        verify_checks: vec![ProgrammeVerifyCheck {
            id: "check-1".to_owned(),
            label: "Run tests".to_owned(),
            where_to_run: ProgrammeVerifyLocation::PrCi,
            outcome: ProgrammeVerifyOutcome::Planned,
            evidence: None,
            observed_at_ms: None,
        }],
        size: ProgrammeSize::M,
        estimated_minutes: Some(30),
        updated_at_ms: 2,
    };
    let mut second = first.clone();
    second.id = SECOND_PR_ID.to_owned();
    second.key = "local-branch".to_owned();
    second.source = ProgrammePrSource::Local { branch_ref: "refs/heads/local-branch".to_owned() };
    second.content_hash = hash('d');
    second.status = ProgrammePrStatus::NotStarted;
    second.steps.clear();
    second.verify_checks.clear();
    let mut snapshot = ProgrammeSnapshot {
        programme: Programme {
            id: PROGRAMME_ID.to_owned(),
            title: "Release programme".to_owned(),
            revision: 3,
            content_hash: hash('a'),
            repository_ids: vec!["missing-repository".to_owned()],
            agent_questions_enabled: false,
            created_at_ms: 1,
            updated_at_ms: 2,
        },
        groups: vec![ProgrammeGroup {
            id: "group-1".to_owned(),
            programme_id: PROGRAMME_ID.to_owned(),
            label: "Foundation".to_owned(),
            order: 0,
        }],
        prs: vec![first, second],
        dependencies: vec![ProgrammeDependency {
            programme_id: PROGRAMME_ID.to_owned(),
            from_pr_id: FIRST_PR_ID.to_owned(),
            to_pr_id: SECOND_PR_ID.to_owned(),
            kind: ProgrammeDependencyKind::Stack,
            evidence: Some("reviewed".to_owned()),
        }],
        questions: vec![
            ProgrammeQuestion {
                id: "programme-question".to_owned(),
                programme_id: PROGRAMME_ID.to_owned(),
                pr_id: None,
                prompt: "Release now?".to_owned(),
                options: vec![ProgrammeQuestionOption {
                    id: "later".to_owned(),
                    label: "Later".to_owned(),
                }],
                recommended_option_id: None,
                recommendation_note: None,
                required: false,
                content_hash: hash('e'),
                source: ProgrammeQuestionSource::Manual,
                rule_id: None,
                state: ProgrammeQuestionState::Open,
            },
            ProgrammeQuestion {
                id: "question-1".to_owned(),
                programme_id: PROGRAMME_ID.to_owned(),
                pr_id: Some(FIRST_PR_ID.to_owned()),
                prompt: "Ship this?".to_owned(),
                options: vec![ProgrammeQuestionOption {
                    id: "yes".to_owned(),
                    label: "Yes".to_owned(),
                }],
                recommended_option_id: Some("yes".to_owned()),
                recommendation_note: Some("Ready".to_owned()),
                required: true,
                content_hash: hash('c'),
                source: ProgrammeQuestionSource::Manual,
                rule_id: None,
                state: ProgrammeQuestionState::Answered,
            },
        ],
        decisions: vec![ProgrammeDecision {
            question_id: "question-1".to_owned(),
            option_id: "yes".to_owned(),
            note: Some("Approved".to_owned()),
            answered_by: "reviewer".to_owned(),
            answered_at_ms: 3,
            question_content_hash: hash('c'),
        }],
        approvals: vec![ProgrammeApproval {
            pr_id: FIRST_PR_ID.to_owned(),
            approved_content_hash: hash('b'),
            approved_by: "reviewer".to_owned(),
            approved_at_ms: 4,
            decision_ids: vec!["question-1".to_owned()],
        }],
        read_marks: vec![ProgrammeReadMark {
            pr_id: FIRST_PR_ID.to_owned(),
            read_content_hash: hash('b'),
            read_by: "reviewer".to_owned(),
            read_at_ms: 5,
        }],
        build_window: Some(ProgrammeBuildWindow {
            programme_id: PROGRAMME_ID.to_owned(),
            zone: "Europe/Berlin".to_owned(),
            local_start: "23:00".to_owned(),
            local_end: None,
            days: vec![1, 2, 3],
            enabled: true,
        }),
    };
    for question in &mut snapshot.questions {
        question.content_hash = question_content_hash(question).expect("question hash");
    }
    snapshot.decisions[0].question_content_hash = snapshot.questions[1].content_hash.clone();
    for id in [FIRST_PR_ID, SECOND_PR_ID] {
        let content_hash = pr_content_hash(&snapshot, id).expect("material hash");
        let pr = snapshot.prs.iter_mut().find(|pr| pr.id == id).expect("fixture PR");
        pr.content_hash = content_hash.clone();
        for approval in snapshot.approvals.iter_mut().filter(|entry| entry.pr_id == id) {
            approval.approved_content_hash = content_hash.clone();
        }
        for mark in snapshot.read_marks.iter_mut().filter(|entry| entry.pr_id == id) {
            mark.read_content_hash = content_hash.clone();
        }
    }
    snapshot
}

fn round_trip() -> (ProgrammeSnapshot, ProgrammeSnapshot) {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let expected = fixture();
    save_programme(&store, expected.clone()).expect("save programme");
    let loaded = load_programme(&store, PROGRAMME_ID).expect("load programme").expect("programme");
    (expected, loaded)
}

#[test]
fn programme_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.programme, expected.programme);
}

#[test]
fn programme_list_round_trip() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let snapshot = fixture();
    save_programme(&store, snapshot.clone()).expect("save");
    let listed = list_programmes(&store).expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0], snapshot.programme);
}

#[test]
fn programme_group_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.groups.len(), 1);
    assert_eq!(loaded.groups, expected.groups);
}

#[test]
fn programme_pr_round_trip_with_missing_repository_state() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.prs.len(), 2);
    assert_eq!(loaded.prs, expected.prs);
    assert!(loaded.prs.iter().all(|pr| pr.repository_state == missing_repository()));
}

#[test]
fn programme_dependency_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.dependencies.len(), 1);
    assert_eq!(loaded.dependencies, expected.dependencies);
}

#[test]
fn programme_question_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.questions.len(), 2);
    assert_eq!(loaded.questions, expected.questions);
}

#[test]
fn programme_decision_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.decisions.len(), 1);
    assert_eq!(loaded.decisions, expected.decisions);
}

#[test]
fn programme_approval_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.approvals.len(), 1);
    assert_eq!(loaded.approvals, expected.approvals);
}

#[test]
fn programme_read_mark_round_trip() {
    let (expected, loaded) = round_trip();
    assert_eq!(loaded.read_marks.len(), 1);
    assert_eq!(loaded.read_marks, expected.read_marks);
}

#[test]
fn programme_build_window_round_trip() {
    let (expected, loaded) = round_trip();
    assert!(loaded.build_window.is_some());
    assert_eq!(loaded.build_window, expected.build_window);
}

#[test]
fn programme_migration_up_and_down_restores_the_table_set() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    save_programme(&store, fixture()).expect("save before down migration");
    drop(store);
    let mut connection = open_in(directory.path());
    let rows: i64 = sql_schema::programme::table.count().get_result(&mut connection).expect("rows");
    assert_eq!(rows, 1);
    let after_up = user_table_names(&mut connection);
    assert!(after_up.len() > TABLES.len());
    let present = TABLES.iter().filter(|table| after_up.iter().any(|name| name == *table)).count();
    assert_eq!(present, TABLES.len());
    let question_reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert question migration");
    assert_eq!(question_reverted.to_string(), QUESTION_VERSION);
    let reverted =
        connection.revert_last_migration(MIGRATIONS).expect("revert programme migration");
    assert_eq!(reverted.to_string(), VERSION);
    let after_down = user_table_names(&mut connection);
    assert_eq!(after_down.len() + TABLES.len(), after_up.len());
    let offenders: Vec<&&str> =
        TABLES.iter().filter(|table| after_down.iter().any(|name| name == *table)).collect();
    assert!(!after_down.is_empty());
    assert!(offenders.is_empty(), "programme tables survived down migration: {offenders:?}");
    let reapplied = connection.run_next_migration(MIGRATIONS).expect("reapply programme migration");
    assert_eq!(reapplied.to_string(), VERSION);
    let question_reapplied =
        connection.run_next_migration(MIGRATIONS).expect("reapply question migration");
    assert_eq!(question_reapplied.to_string(), QUESTION_VERSION);
    let restored = user_table_names(&mut connection);
    assert_eq!(restored.len(), after_up.len());
    let present = TABLES.iter().filter(|table| restored.iter().any(|name| name == *table)).count();
    assert_eq!(present, TABLES.len());
}

#[test]
fn duplicate_dependency_edges_collapse_by_identity_and_kind() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    snapshot.dependencies.push(snapshot.dependencies[0].clone());
    let hash = pr_content_hash(&snapshot, FIRST_PR_ID).expect("material hash");
    snapshot.prs[0].content_hash = hash.clone();
    snapshot.approvals[0].approved_content_hash = hash.clone();
    snapshot.read_marks[0].read_content_hash = hash;
    let hash = pr_content_hash(&snapshot, SECOND_PR_ID).expect("material hash");
    snapshot.prs[1].content_hash = hash;
    save_programme(&store, snapshot).expect("save duplicate edges");
    let loaded = load_programme(&store, PROGRAMME_ID).expect("load").expect("programme");
    assert_eq!(loaded.dependencies.len(), 1);
}

#[test]
fn multi_kind_dependency_hash_survives_persistence_order() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    let mut production = snapshot.dependencies[0].clone();
    production.kind = ProgrammeDependencyKind::Production;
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
    save_programme(&store, snapshot.clone()).expect("save");
    let loaded = load_programme(&store, PROGRAMME_ID).expect("load").expect("programme");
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
    save_programme(&store, fixture()).expect("save");
    let old_hash = hash('0');
    let mut connection = open_in(directory.path());
    let questions = diesel::update(sql_schema::programme_question::table.find("question-1"))
        .set(sql_schema::programme_question::content_hash.eq(&old_hash))
        .execute(&mut connection)
        .expect("legacy question");
    let decisions = diesel::update(sql_schema::programme_decision::table.find("question-1"))
        .set(sql_schema::programme_decision::question_content_hash.eq(&old_hash))
        .execute(&mut connection)
        .expect("legacy decision");
    let prs = diesel::update(sql_schema::programme_pr::table.find(FIRST_PR_ID))
        .set(sql_schema::programme_pr::content_hash.eq(&old_hash))
        .execute(&mut connection)
        .expect("legacy PR");
    let approvals = diesel::update(sql_schema::programme_approval::table.find(FIRST_PR_ID))
        .set(sql_schema::programme_approval::approved_content_hash.eq(&old_hash))
        .execute(&mut connection)
        .expect("legacy approval");
    assert_eq!((questions, decisions, prs, approvals), (1, 1, 1, 1));
    drop(connection);
    let loaded = load_programme(&store, PROGRAMME_ID).expect("migrate").expect("programme");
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
    let mut next = loaded;
    next.programme.revision += 1;
    save_programme_at_revision(&store, next, 3).expect("save migrated programme");
}

#[test]
fn save_rejects_foreign_dependency_without_changing_the_existing_programme() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let expected = fixture();
    save_programme(&store, expected.clone()).expect("first save");
    let mut invalid = expected.clone();
    invalid.dependencies[0].to_pr_id = "other-programme-pr".to_owned();
    assert!(save_programme(&store, invalid).is_err());
    let loaded = load_programme(&store, PROGRAMME_ID).expect("load").expect("programme");
    assert_eq!(loaded, expected);
}

#[test]
fn material_edit_with_old_hash_cannot_preserve_approval() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let expected = fixture();
    assert_eq!(expected.prs.len(), 2);
    save_programme(&store, expected.clone()).expect("first save");
    let mut attempted = 0;
    for edit in ["title", "step", "check", "question", "dependency", "decision", "source"] {
        attempted += 1;
        let mut changed = expected.clone();
        changed.programme.revision += 1;
        match edit {
            "title" => changed.prs[0].title.push_str(" revised"),
            "step" => changed.prs[0].steps[0].label.push_str(" revised"),
            "check" => changed.prs[0].verify_checks[0].label.push_str(" revised"),
            "question" => changed.questions[1].prompt.push_str(" revised"),
            "dependency" => changed.dependencies[0].evidence = Some("revised".to_owned()),
            "decision" => changed.decisions[0].note = Some("revised".to_owned()),
            "source" => {
                if let ProgrammePrSource::Provider { identity } = &mut changed.prs[0].source {
                    identity.remote_pull_request_id.push_str("-revised");
                } else {
                    panic!("fixture PR source changed");
                }
            }
            _ => unreachable!(),
        }
        assert!(save_programme_at_revision(&store, changed, expected.programme.revision).is_err());
    }
    assert!(attempted > 0);
    assert_eq!(attempted, 7);
    let loaded = load_programme(&store, PROGRAMME_ID).expect("load").expect("programme");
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
    assert!(save_programme(&store, snapshot).is_err());
}

#[test]
fn programme_revision_compare_and_swap_refuses_stale_write() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let initial = fixture();
    save_programme(&store, initial.clone()).expect("initial save");
    let mut next = initial.clone();
    next.programme.revision += 1;
    assert!(matches!(
        save_programme_at_revision(&store, next.clone(), initial.programme.revision - 1),
        Err(Error::Programme { reason: ProgrammeRejection::StaleRevision })
    ));
    let unchanged = load_programme(&store, PROGRAMME_ID).expect("load").expect("programme");
    assert_eq!(unchanged.programme.revision, initial.programme.revision);
    assert_eq!(unchanged.prs.len(), 2);
    save_programme_at_revision(&store, next.clone(), initial.programme.revision)
        .expect("current revision accepted");
    let saved = load_programme(&store, PROGRAMME_ID).expect("load").expect("programme");
    assert_eq!(saved.programme.revision, next.programme.revision);
}

#[test]
fn guarded_merge_work_never_runs_at_a_stale_revision() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let snapshot = fixture();
    save_programme(&store, snapshot.clone()).expect("save");
    let ran = Arc::new(AtomicBool::new(false));
    let stale_ran = Arc::clone(&ran);
    let stale = with_programme_revision_guard(
        &store,
        PROGRAMME_ID.to_owned(),
        snapshot.programme.revision - 1,
        move || {
            stale_ran.store(true, Ordering::SeqCst);
            Ok(())
        },
    );
    assert!(matches!(stale, Err(Error::Programme { reason: ProgrammeRejection::StaleRevision })));
    assert!(!ran.load(Ordering::SeqCst));
    let current_ran = Arc::clone(&ran);
    with_programme_revision_guard(
        &store,
        PROGRAMME_ID.to_owned(),
        snapshot.programme.revision,
        move || {
            current_ran.store(true, Ordering::SeqCst);
            Ok(())
        },
    )
    .expect("current revision");
    assert!(ran.load(Ordering::SeqCst));
}

#[test]
fn cross_repository_stack_is_refused_but_other_dependency_kinds_are_saved() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut snapshot = fixture();
    snapshot.programme.repository_ids.push("other-repository".to_owned());
    snapshot.prs[1].repository_id = "other-repository".to_owned();
    snapshot.dependencies[0].kind = ProgrammeDependencyKind::Production;
    refresh_pr_hashes(&mut snapshot);
    save_programme(&store, snapshot.clone()).expect("cross-repository production dependency");
    snapshot.dependencies[0].kind = ProgrammeDependencyKind::Relates;
    refresh_pr_hashes(&mut snapshot);
    save_programme(&store, snapshot.clone()).expect("cross-repository related dependency");
    let mut invalid = snapshot.clone();
    invalid.dependencies[0].kind = ProgrammeDependencyKind::Stack;
    refresh_pr_hashes(&mut invalid);
    assert!(matches!(
        save_programme(&store, invalid),
        Err(shared_errors::Error::Programme {
            reason: shared_errors::ProgrammeRejection::CrossRepositoryStack,
        })
    ));
    let loaded = load_programme(&store, PROGRAMME_ID).expect("load").expect("programme");
    assert_eq!(loaded.dependencies.len(), 1);
    assert_eq!(loaded, snapshot);
}

fn refresh_pr_hashes(snapshot: &mut ProgrammeSnapshot) {
    assert_eq!(snapshot.prs.len(), 2);
    for id in [FIRST_PR_ID, SECOND_PR_ID] {
        let content_hash = pr_content_hash(snapshot, id).expect("material hash");
        let pr = snapshot.prs.iter_mut().find(|pr| pr.id == id).expect("fixture PR");
        pr.content_hash = content_hash;
    }
}

#[test]
fn programme_repository_becomes_unavailable_when_its_git_directory_disappears() {
    let directory = scratch();
    let git_directory = directory.path().join("repository.git");
    std::fs::create_dir(&git_directory).expect("git directory");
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
    save_programme(&store, fixture()).expect("save");
    let present = load_programme(&store, PROGRAMME_ID).expect("load").expect("programme");
    assert_eq!(present.prs.len(), 2);
    assert!(
        present.prs.iter().all(|pr| pr.repository_state == ProgrammeRepositoryState::Available)
    );
    std::fs::remove_dir(&git_directory).expect("remove git directory");
    let missing = load_programme(&store, PROGRAMME_ID).expect("reload").expect("programme");
    assert_eq!(missing.prs.len(), 2);
    assert!(missing.prs.iter().all(|pr| pr.repository_state == missing_repository()));
}

#[test]
fn delete_programme_cascades_to_its_children() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    save_programme(&store, fixture()).expect("save");
    assert!(delete_programme(&store, PROGRAMME_ID).expect("delete"));
    assert!(load_programme(&store, PROGRAMME_ID).expect("load").is_none());
}

#[test]
fn programme_revision_compare_and_save_refuses_stale_writes() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let snapshot = fixture();
    save_programme(&store, snapshot.clone()).expect("save");
    let mut updated = snapshot.clone();
    updated.programme.revision = 4;
    save_programme_at_revision(&store, updated.clone(), 3).expect("compare and save");
    let mut stale = snapshot;
    stale.programme.revision = 5;
    assert!(matches!(
        save_programme_at_revision(&store, stale, 3),
        Err(shared_errors::Error::Programme {
            reason: shared_errors::ProgrammeRejection::StaleRevision,
        })
    ));
    let loaded = load_programme(&store, PROGRAMME_ID).expect("load").expect("programme");
    assert_eq!(loaded.programme.revision, 4);
}
