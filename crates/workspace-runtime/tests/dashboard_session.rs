use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use std::sync::Arc;
use std::time::Duration;
use workspace_runtime::dashboard::{DashboardSnapshot, RowPhase, UnavailableReason};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};
use workspace_runtime::mutations::MutationOperation;

const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
const OPENED_ROWS: usize = 1;
const TRACKED_FILE: &str = "tracked.txt";
const MAX_PERSISTED_OPENED_AT_MS: i64 = 8_640_000_000_000_000;

async fn settled(session: &DashboardSession) -> DashboardSnapshot {
    let mut receiver = session.service().subscribe();
    session.service().activate().await;
    let wait = receiver.wait_for(|snapshot| {
        !snapshot.rows.is_empty()
            && !snapshot.refreshing
            && snapshot.rows.iter().all(|row| row.state.phase() != RowPhase::Loading)
    });
    let settled = tokio::time::timeout(SETTLE_TIMEOUT, wait)
        .await
        .expect("dashboard settles")
        .expect("snapshot channel open");
    settled.clone()
}

fn session_over(root: &std::path::Path) -> DashboardSession {
    DashboardSession::open(
        Arc::new(store::open_app_sql_store(root).expect("store")),
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
    )
    .expect("session")
}

#[tokio::test(flavor = "multi_thread")]
async fn vanished_repository_is_a_typed_unavailable_row_after_restart() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let opened = session_over(root.path());
    opened.open_repository(repository.clone()).await.expect("open");
    drop(opened);
    std::fs::remove_dir_all(&repository).expect("remove repository");

    let restarted = session_over(root.path());
    let snapshot = settled(&restarted).await;

    assert_eq!(snapshot.rows.len(), OPENED_ROWS);
    assert_eq!(snapshot.rows[0].state.unavailable_reason(), Some(&UnavailableReason::Missing));
}

async fn settled_rows(session: &DashboardSession, rows: usize) -> DashboardSnapshot {
    let mut receiver = session.service().subscribe();
    session.service().activate().await;
    let wait = receiver.wait_for(|snapshot| {
        snapshot.rows.len() == rows
            && !snapshot.refreshing
            && snapshot.rows.iter().all(|row| row.state.phase() != RowPhase::Loading)
    });
    let settled = tokio::time::timeout(SETTLE_TIMEOUT, wait)
        .await
        .expect("dashboard settles")
        .expect("snapshot channel open");
    settled.clone()
}

fn gui_grants(store: &store::SqlStore) -> Vec<store::AuthorizedRepositoryGrant> {
    store::load_authorized_repositories(store, store::DurableGrantee::Gui).expect("grants").grants
}

fn session_with_store(root: &std::path::Path) -> (Arc<store::SqlStore>, DashboardSession) {
    let store = Arc::new(store::open_app_sql_store(root).expect("store"));
    let session = DashboardSession::open(
        Arc::clone(&store),
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
    )
    .expect("session");
    (store, session)
}

fn gui_grant_paths(store: &store::SqlStore) -> Vec<String> {
    store::load_authorized_repositories(store, store::DurableGrantee::Gui)
        .expect("grants")
        .grants
        .into_iter()
        .map(|grant| grant.canonical_path)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_recent_is_returned_and_restored_to_the_front() {
    let root = tempfile::tempdir().expect("root");
    let session = session_over(root.path());
    let mut opened = Vec::new();
    for index in 0..2 {
        let repository = root.path().join(format!("repository-{index}"));
        git2::Repository::init(&repository).expect("repository");
        let canonical = session.open_repository(repository).await.expect("open");
        opened.push(canonical.to_str().expect("utf8").to_owned());
    }
    assert_eq!(settled_rows(&session, opened.len()).await.rows.len(), opened.len());

    let removed = session.remove_recent(&opened[0]).await.expect("remove");
    assert_eq!(removed.path, opened[0]);
    let after_remove = settled_rows(&session, opened.len() - 1).await;
    let paths: Vec<&str> = after_remove.rows.iter().map(|row| row.path()).collect();
    assert_eq!(paths, vec![opened[1].as_str()]);

    session.restore_recent(removed).await.expect("restore");
    let after_restore = settled_rows(&session, opened.len()).await;
    let paths: Vec<&str> = after_restore.rows.iter().map(|row| row.path()).collect();
    assert_eq!(paths, vec![opened[0].as_str(), opened[1].as_str()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_recents_write_revokes_the_grant_it_created() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let session = DashboardSession::open(
        Arc::clone(&store),
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
    )
    .expect("session");
    assert!(gui_grant_paths(&store).is_empty());

    store
        .replace_recent_repositories(
            RecentRepositoryProfile::Development,
            vec![RecentRepositoryEntry {
                path: root.path().to_str().expect("UTF-8 boundary path").to_owned(),
                opened_at: MAX_PERSISTED_OPENED_AT_MS,
                availability: None,
                remote: None,
            }],
        )
        .await
        .expect("persist timestamp boundary");
    let refused = session.open_repository(repository.clone()).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(gui_grant_paths(&store).is_empty());

    store
        .replace_recent_repositories(RecentRepositoryProfile::Development, Vec::new())
        .await
        .expect("clear timestamp boundary");
    let canonical = session.open_repository(repository).await.expect("open after rollback");
    assert_eq!(gui_grant_paths(&store), vec![canonical.to_str().expect("utf8").to_owned()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_recents_write_keeps_a_grant_that_already_existed() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let store = Arc::new(store::open_app_sql_store(root.path()).expect("store"));
    let session = DashboardSession::open(
        Arc::clone(&store),
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
    )
    .expect("session");
    let canonical = session.open_repository(repository.clone()).await.expect("first open");
    let granted = vec![canonical.to_str().expect("utf8").to_owned()];
    assert_eq!(gui_grant_paths(&store), granted);

    store
        .replace_recent_repositories(
            RecentRepositoryProfile::Development,
            vec![RecentRepositoryEntry {
                path: root.path().to_str().expect("UTF-8 boundary path").to_owned(),
                opened_at: MAX_PERSISTED_OPENED_AT_MS,
                availability: None,
                remote: None,
            }],
        )
        .await
        .expect("persist timestamp boundary");
    assert!(session.open_repository(repository).await.is_err());
    assert_eq!(gui_grant_paths(&store), granted);
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_removals_both_take_effect() {
    let root = tempfile::tempdir().expect("root");
    let (store, session) = session_with_store(root.path());
    let mut opened = Vec::new();
    for index in 0..3 {
        let repository = root.path().join(format!("repository-{index}"));
        git2::Repository::init(&repository).expect("repository");
        let canonical = session.open_repository(repository).await.expect("open");
        opened.push(canonical.to_str().expect("utf8").to_owned());
    }

    let (first, second) =
        tokio::join!(session.remove_recent(&opened[0]), session.remove_recent(&opened[1]));
    first.expect("first removal");
    second.expect("second removal");

    let remaining: Vec<String> =
        workspace_runtime::recent_repositories::list(&store, RecentRepositoryProfile::Development)
            .await
            .expect("recents")
            .into_iter()
            .map(|entry| entry.path)
            .collect();
    assert_eq!(remaining, vec![opened[2].clone()]);
}

fn index_holds(repository: &std::path::Path, file: &str) -> bool {
    git2::Repository::open(repository)
        .expect("repository")
        .index()
        .expect("index")
        .get_path(std::path::Path::new(file), 0)
        .is_some()
}

#[tokio::test(flavor = "multi_thread")]
async fn mutate_refuses_a_repository_that_was_never_opened() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    std::fs::write(repository.join(TRACKED_FILE), "content").expect("file");
    let session = session_over(root.path());

    let refused = session
        .mutate(repository.clone(), MutationOperation::StageFile { path: TRACKED_FILE.to_owned() })
        .await;

    assert!(refused.is_err());
    assert!(!index_holds(&repository, TRACKED_FILE));
}
