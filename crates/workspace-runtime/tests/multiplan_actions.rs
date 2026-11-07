use diesel::prelude::*;
use shared_errors::Error;
use shared_types::multiplan::*;
use store::{
    SqlStore, load_multiplan, open_app_sql_store, refresh_multiplan_content_hashes,
    save_multiplan_at_revision,
};
use workspace_runtime::multiplan_actions::{create, list, mark_read, next, window_get, window_set};

fn fixture(available: bool) -> (tempfile::TempDir, SqlStore, MultiplanSnapshot) {
    let directory = tempfile::tempdir().expect("directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let created = create(&store, "Release".to_owned(), 1).expect("create");
    let mut snapshot = created.snapshot;
    let multiplan_id = snapshot.multiplan.id.clone();
    snapshot.multiplan.repository_ids.push("repository".to_owned());
    snapshot.groups.push(MultiplanGroup {
        id: "group".to_owned(),
        multiplan_id: multiplan_id.clone(),
        label: "Group".to_owned(),
        order: 0,
    });
    snapshot.prs.push(MultiplanPr {
        id: "pr".to_owned(),
        multiplan_id,
        key: "GV-1".to_owned(),
        source: MultiplanPrSource::Local { branch_ref: "refs/heads/feature".to_owned() },
        repository_id: "repository".to_owned(),
        repository: MultiplanRepository::unresolved("repository"),
        repository_state: MultiplanRepositoryState::Available,
        group_id: "group".to_owned(),
        title: "Feature".to_owned(),
        stack_id: None,
        stack_position: None,
        status: MultiplanPrStatus::NotStarted,
        ci: MultiplanCiStatus::Green,
        content_hash: String::new(),
        steps: Vec::new(),
        verify_checks: Vec::new(),
        size: MultiplanSize::S,
        estimated_minutes: Some(5),
        updated_at_ms: 1,
    });
    snapshot.multiplan.revision += 1;
    refresh_multiplan_content_hashes(&mut snapshot).expect("hashes");
    save_multiplan_at_revision(&store, snapshot.clone(), 1).expect("save");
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
async fn multiplan_list_filters_repository_and_next_keeps_unavailable_rows() {
    let (_directory, store, snapshot) = fixture(false);
    let all = list(&store, None).await.expect("list");
    assert_eq!(all.len(), 1);
    assert_eq!(list(&store, Some("repository")).await.expect("scope").len(), all.len());
    assert!(list(&store, Some("other")).await.expect("other scope").is_empty());
    let ranked = next(&store, &snapshot.multiplan.id, None, 5).await.expect("next");
    assert_eq!(ranked.len(), snapshot.prs.len());
    assert_eq!(ranked.len(), 1);
    assert_eq!(ranked[0].bucket, MultiplanBucket::Waiting);
    assert!(next(&store, &snapshot.multiplan.id, None, 0).await.is_err());
    assert!(next(&store, &snapshot.multiplan.id, None, 6).await.is_err());
}

#[tokio::test]
async fn read_marks_require_exact_revision_and_hash_and_survive_missing_repository() {
    let (_directory, store, snapshot) = fixture(false);
    let id = &snapshot.multiplan.id;
    let hash = &snapshot.prs[0].content_hash;
    assert!(matches!(
        mark_read(&store, id, "pr", 1, hash, 3).await,
        Err(Error::MultiplanRevisionStale { .. })
    ));
    assert!(matches!(
        mark_read(&store, id, "pr", 2, "stale", 3).await,
        Err(Error::MultiplanRevisionStale { .. })
    ));
    let read = mark_read(&store, id, "pr", 2, hash, 3).await.expect("read missing repository");
    assert_eq!(read.snapshot.read_marks.len(), 1);
    assert_eq!(read.snapshot.read_marks[0].read_content_hash, *hash);
    assert_eq!(read.unavailable_repositories.len(), 1);
    assert_eq!(read.snapshot.multiplan.revision, 3);
    let loaded = load_multiplan(&store, id).expect("load").expect("snapshot");
    assert_eq!(loaded.read_marks.len(), 1);
    assert!(loaded.approvals.is_empty());
    assert_eq!(loaded.multiplan.revision, 3);
}

#[tokio::test]
async fn window_validation_and_revision_are_shared_by_clients() {
    let (_directory, store, snapshot) = fixture(false);
    let id = &snapshot.multiplan.id;
    let window = MultiplanBuildWindow {
        multiplan_id: id.clone(),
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
        Err(Error::MultiplanRevisionStale { .. })
    ));
    let mut invalid = window;
    invalid.zone = "not-a-zone".to_owned();
    assert!(window_set(&store, id, invalid, 3, 4).await.is_err());
    assert_eq!(load_multiplan(&store, id).expect("load").expect("snapshot").multiplan.revision, 3);
}

#[tokio::test]
async fn empty_creation_is_persisted_and_invalid_title_cannot_be_saved() {
    let directory = tempfile::tempdir().expect("directory");
    let store = open_app_sql_store(directory.path()).expect("store");
    let created = create(&store, "Release".to_owned(), 1).expect("create");
    assert_eq!(list(&store, None).await.expect("list").len(), 1);
    assert!(created.snapshot.prs.is_empty());
    assert!(!created.snapshot.multiplan.agent_questions_enabled);
    assert!(create(&store, String::new(), 2).is_err());
    assert_eq!(list(&store, None).await.expect("list").len(), 1);
}
