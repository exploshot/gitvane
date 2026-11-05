use diesel::prelude::*;
use shared_errors::{Error, ProgrammeRejection};
use shared_types::programme::*;
use store::{
    SqlStore, load_programme, open_app_sql_store, refresh_programme_content_hashes,
    save_programme_at_revision,
};
use workspace_runtime::programme_actions::{
    approve, create, list, mark_read, next, window_get, window_set,
};

fn fixture(available: bool) -> (tempfile::TempDir, SqlStore, ProgrammeSnapshot) {
    let directory = tempfile::tempdir().expect("directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let created = create(&store, "Release".to_owned(), 1).expect("create");
    let mut snapshot = created.snapshot;
    let programme_id = snapshot.programme.id.clone();
    snapshot.programme.repository_ids.push("repository".to_owned());
    snapshot.groups.push(ProgrammeGroup {
        id: "group".to_owned(),
        programme_id: programme_id.clone(),
        label: "Group".to_owned(),
        order: 0,
    });
    snapshot.prs.push(ProgrammePr {
        id: "pr".to_owned(),
        programme_id,
        key: "GV-1".to_owned(),
        source: ProgrammePrSource::Local { branch_ref: "refs/heads/feature".to_owned() },
        repository_id: "repository".to_owned(),
        repository_state: ProgrammeRepositoryState::Available,
        group_id: "group".to_owned(),
        title: "Feature".to_owned(),
        stack_id: None,
        stack_position: None,
        status: ProgrammePrStatus::NotStarted,
        ci: ProgrammeCiStatus::Green,
        content_hash: String::new(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: ProgrammeSize::S,
        estimated_minutes: Some(5),
        updated_at_ms: 1,
    });
    snapshot.programme.revision += 1;
    refresh_programme_content_hashes(&mut snapshot).expect("hashes");
    save_programme_at_revision(&store, snapshot.clone(), 1).expect("save");
    if available {
        let git_dir = directory.path().join("repository.git");
        std::fs::create_dir(&git_dir).expect("git directory");
        std::fs::create_dir(git_dir.join("objects")).expect("objects");
        std::fs::create_dir(git_dir.join("refs")).expect("refs");
        std::fs::write(git_dir.join("HEAD"), "ref: refs/heads/main\n").expect("head");
        std::fs::write(git_dir.join("config"), "[core]\n\tbare = true\n").expect("config");
        let mut connection =
            store::open_migrated(&store::sql_database_path(directory.path())).expect("connection");
        diesel::insert_into(store::sql_schema::repository::table)
            .values((
                store::sql_schema::repository::id.eq("repository"),
                store::sql_schema::repository::canonical_git_dir
                    .eq(git_dir.to_str().expect("path")),
                store::sql_schema::repository::display_name.eq("Fixture"),
                store::sql_schema::repository::last_opened_at.eq(1_i64),
                store::sql_schema::repository::pinned_rank.eq(None::<i32>),
            ))
            .execute(&mut connection)
            .expect("repository");
    }
    (directory, store, snapshot)
}

#[tokio::test]
async fn programme_list_filters_repository_and_next_keeps_unavailable_rows() {
    let (_directory, store, snapshot) = fixture(false);
    let all = list(&store, None).await.expect("list");
    assert_eq!(all.len(), 1);
    assert_eq!(list(&store, Some("repository")).await.expect("scope").len(), all.len());
    assert!(list(&store, Some("other")).await.expect("other scope").is_empty());
    let ranked = next(&store, &snapshot.programme.id, None, 5).await.expect("next");
    assert_eq!(ranked.len(), snapshot.prs.len());
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].bucket, ProgrammeBucket::Waiting);
    assert!(next(&store, &snapshot.programme.id, None, 0).await.is_err());
    assert!(next(&store, &snapshot.programme.id, None, 6).await.is_err());
}

#[tokio::test]
async fn read_marks_require_exact_revision_and_hash_and_survive_missing_repository() {
    let (_directory, store, snapshot) = fixture(false);
    let id = &snapshot.programme.id;
    let hash = &snapshot.prs[0].content_hash;
    assert!(matches!(
        mark_read(&store, id, "pr", 1, hash, 3).await,
        Err(Error::ProgrammeRevisionStale { .. })
    ));
    assert!(matches!(
        mark_read(&store, id, "pr", 2, "stale", 3).await,
        Err(Error::ProgrammeRevisionStale { .. })
    ));
    let read = mark_read(&store, id, "pr", 2, hash, 3).await.expect("read missing repository");
    assert_eq!(read.snapshot.read_marks.len(), 1);
    assert_eq!(read.snapshot.read_marks[0].read_content_hash, *hash);
    assert_eq!(read.unavailable_repositories.len(), 1);
    assert_eq!(read.snapshot.programme.revision, 3);
    assert!(matches!(
        approve(&store, id, "pr", 3, hash, 4).await,
        Err(Error::Programme { reason: ProgrammeRejection::InvalidState })
    ));
    let loaded = load_programme(&store, id).expect("load").expect("snapshot");
    assert_eq!(loaded.read_marks.len(), 1);
    assert!(loaded.approvals.is_empty());
    assert_eq!(loaded.programme.revision, 3);
}

#[tokio::test]
async fn approval_captures_current_decisions_and_rejects_unanswered_questions() {
    let (_directory, store, snapshot) = fixture(true);
    let id = &snapshot.programme.id;
    let asked = workspace_runtime::programme_questions::ask_question(
        &store,
        ProgrammeAskRequest {
            programme_id: id.clone(),
            pr_id: Some("pr".to_owned()),
            prompt: "Ship?".to_owned(),
            options: vec!["Yes".to_owned(), "No".to_owned()],
            recommended_option_index: None,
            recommendation_note: None,
            required: true,
            expected_revision: 2,
        },
        3,
    )
    .expect("ask");
    assert!(matches!(
        approve(
            &store,
            id,
            "pr",
            asked.revision,
            asked.pr_content_hash.as_deref().expect("hash"),
            4
        )
        .await,
        Err(Error::Programme { reason: ProgrammeRejection::InvalidState })
    ));
    let answered = workspace_runtime::programme_questions::answer_question(
        &store,
        ProgrammeAnswerRequest {
            programme_id: id.clone(),
            pr_id: Some("pr".to_owned()),
            question_id: asked.question.id,
            option_id: asked.question.options[0].id.clone(),
            note: Some("Reviewed".to_owned()),
            expected_revision: asked.revision,
            expected_question_hash: asked.question.content_hash,
        },
        "reviewer",
        4,
    )
    .expect("answer");
    let approved = approve(
        &store,
        id,
        "pr",
        answered.revision,
        answered.pr_content_hash.as_deref().expect("hash"),
        5,
    )
    .await
    .expect("approve");
    assert_eq!(approved.snapshot.approvals.len(), 1);
    assert_eq!(approved.snapshot.approvals[0].decisions.len(), 1);
    assert_eq!(approved.snapshot.approvals[0].decisions[0].note.as_deref(), Some("Reviewed"));
    assert!(matches!(
        approve(
            &store,
            id,
            "pr",
            answered.revision,
            answered.pr_content_hash.as_deref().expect("hash"),
            6
        )
        .await,
        Err(Error::ProgrammeRevisionStale { .. })
    ));
}

#[tokio::test]
async fn window_validation_and_revision_are_shared_by_clients() {
    let (_directory, store, snapshot) = fixture(false);
    let id = &snapshot.programme.id;
    let window = ProgrammeBuildWindow {
        programme_id: id.clone(),
        zone: "Europe/Berlin".to_owned(),
        local_start: "23:00".to_owned(),
        local_end: None,
        days: vec![0, 1, 2],
        enabled: true,
    };
    assert!(window_get(&store, id).expect("no window").is_none());
    let saved = window_set(&store, id, window.clone(), 2, 3).await.expect("window");
    assert_eq!(saved.snapshot.build_window.as_ref(), Some(&window));
    assert_eq!(window_get(&store, id).expect("read window"), Some(window.clone()));
    assert!(matches!(
        window_set(&store, id, window.clone(), 2, 4).await,
        Err(Error::ProgrammeRevisionStale { .. })
    ));
    let mut invalid = window;
    invalid.zone = "not-a-zone".to_owned();
    assert!(window_set(&store, id, invalid, 3, 4).await.is_err());
    assert_eq!(load_programme(&store, id).expect("load").expect("snapshot").programme.revision, 3);
}

#[tokio::test]
async fn empty_creation_is_persisted_and_invalid_title_cannot_be_saved() {
    let directory = tempfile::tempdir().expect("directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let created = create(&store, "Release".to_owned(), 1).expect("create");
    assert_eq!(list(&store, None).await.expect("list").len(), 1);
    assert!(created.snapshot.prs.is_empty());
    assert!(!created.snapshot.programme.agent_questions_enabled);
    assert!(create(&store, String::new(), 2).is_err());
    assert_eq!(list(&store, None).await.expect("list").len(), 1);
}
