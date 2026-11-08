use std::sync::Arc;
use std::time::Duration;

use diesel::{Connection, RunQueryDsl, SqliteConnection};
use shared_errors::Error;
use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::dashboard::{DashboardSnapshot, RowPhase, UnavailableReason};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
const OPENED_ROWS: usize = 1;
const REFUSE_RECENT_WRITES: &str = "CREATE TRIGGER refuse_recent_writes BEFORE INSERT ON recent_repository BEGIN SELECT RAISE(ABORT, 'recent writes refused'); END";
const ALLOW_RECENT_WRITES: &str = "DROP TRIGGER refuse_recent_writes";
const FUTURE_OPENED_AT_MILLIS: i64 = 4_102_444_800_000;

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
async fn opened_repository_becomes_a_ready_row() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let session = session_over(root.path());

    let canonical = session.open_repository(repository.clone()).await.expect("open");
    let snapshot = settled(&session).await;

    assert_eq!(snapshot.rows.len(), OPENED_ROWS);
    assert_eq!(snapshot.rows[0].entry.path, canonical.to_str().expect("utf8"));
    assert_eq!(snapshot.rows[0].state.phase(), RowPhase::Ready);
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

#[tokio::test(flavor = "multi_thread")]
async fn opening_beyond_the_recent_limit_keeps_the_newest_entries() {
    let root = tempfile::tempdir().expect("root");
    let session = session_over(root.path());
    let mut last = None;
    for index in 0..=store::RECENT_REPOSITORY_LIMIT {
        let repository = root.path().join(format!("repository-{index}"));
        git2::Repository::init(&repository).expect("repository");
        last = Some(session.open_repository(repository).await.expect("open"));
    }
    let snapshot = settled(&session).await;

    assert_eq!(snapshot.rows.len(), store::RECENT_REPOSITORY_LIMIT);
    assert_eq!(snapshot.rows[0].entry.path, last.expect("opened").to_str().expect("utf8"));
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

fn recent_writes(root: &std::path::Path, statement: &str) {
    let mut connection =
        SqliteConnection::establish(store::sql_database_path(root).to_str().expect("utf8"))
            .expect("connection");
    diesel::sql_query(statement).execute(&mut connection).expect("trigger");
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
async fn removing_an_unlisted_recent_is_a_validation_error() {
    let root = tempfile::tempdir().expect("root");
    let session = session_over(root.path());
    let error = session.remove_recent("/work/never-opened").await.expect_err("unlisted");
    assert!(matches!(error, Error::Validation { .. }), "{error:?}");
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

    recent_writes(root.path(), REFUSE_RECENT_WRITES);
    let refused = session.open_repository(repository.clone()).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(gui_grant_paths(&store).is_empty());

    recent_writes(root.path(), ALLOW_RECENT_WRITES);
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

    recent_writes(root.path(), REFUSE_RECENT_WRITES);
    assert!(session.open_repository(repository).await.is_err());
    assert_eq!(gui_grant_paths(&store), granted);
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_recents_write_after_a_move_restores_the_prior_grant() {
    let root = tempfile::tempdir().expect("root");
    let original = root.path().join("repository");
    let moved = root.path().join("repository-moved");
    git2::Repository::init(&original).expect("repository");
    let (store, session) = session_with_store(root.path());
    session.open_repository(original.clone()).await.expect("first open");
    let before = gui_grants(&store);
    assert_eq!(before.len(), OPENED_ROWS);

    std::fs::rename(&original, &moved).expect("move repository");
    recent_writes(root.path(), REFUSE_RECENT_WRITES);
    assert!(session.open_repository(moved).await.is_err());

    assert_eq!(gui_grants(&store), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn failed_recents_write_after_a_rekey_restores_the_prior_identity() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    let replacement = root.path().join("replacement");
    git2::Repository::init(&repository).expect("repository");
    let (store, session) = session_with_store(root.path());
    session.open_repository(repository.clone()).await.expect("first open");
    let before = gui_grants(&store);
    assert_eq!(before.len(), OPENED_ROWS);

    git2::Repository::init(&replacement).expect("replacement");
    std::fs::remove_dir_all(&repository).expect("remove repository");
    std::fs::rename(&replacement, &repository).expect("replace repository");
    let live = shared_types::RepositoryIdentity::from_directory(&repository).expect("identity");
    assert_ne!(live.as_str(), before[0].identity);
    recent_writes(root.path(), REFUSE_RECENT_WRITES);
    assert!(session.open_repository(repository).await.is_err());

    assert_eq!(gui_grants(&store), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn restored_recent_leads_an_entry_dated_in_the_future() {
    let root = tempfile::tempdir().expect("root");
    let (store, session) = session_with_store(root.path());
    let mut opened = Vec::new();
    for name in ["a-kept", "b-restored"] {
        let repository = root.path().join(name);
        git2::Repository::init(&repository).expect("repository");
        let canonical = session.open_repository(repository).await.expect("open");
        opened.push(canonical.to_str().expect("utf8").to_owned());
    }
    assert!(opened[0] < opened[1]);
    let removed = session.remove_recent(&opened[1]).await.expect("remove");
    let mut kept =
        workspace_runtime::recent_repositories::list(&store, RecentRepositoryProfile::Development)
            .await
            .expect("recents");
    assert_eq!(kept.len(), OPENED_ROWS);
    kept[0].opened_at = FUTURE_OPENED_AT_MILLIS;
    workspace_runtime::recent_repositories::replace(
        &store,
        RecentRepositoryProfile::Development,
        kept,
    )
    .await
    .expect("date kept entry in the future");

    session.restore_recent(removed).await.expect("restore");
    let restored = settled_rows(&session, opened.len()).await;
    let paths: Vec<&str> = restored.rows.iter().map(|row| row.path()).collect();
    assert_eq!(paths, vec![opened[1].as_str(), opened[0].as_str()]);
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

#[tokio::test(flavor = "multi_thread")]
async fn blocked_grant_restoration_does_not_delay_the_dashboard() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let opened = session_over(root.path());
    opened.open_repository(repository).await.expect("open");
    drop(opened);

    let (release, gate) = std::sync::mpsc::channel::<()>();
    let gate = std::sync::Mutex::new(gate);
    let restored = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = Arc::clone(&restored);
    let session = Arc::new(
        DashboardSession::open_with_restorer(
            Arc::new(store::open_app_sql_store(root.path()).expect("store")),
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
            Arc::new(|| Ok(workspace_runtime::recent_repositories::RemoteSessions::process_without_sessions())),
            Arc::new(move |store, scope, identity, canonical| {
                gate.lock().expect("gate").recv().expect("release");
                counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                workspace_runtime::operational_repository::restore_repository_grant_with_store(
                    store, scope, identity, canonical,
                )
            }),
        )
        .expect("session"),
    );

    let background = Arc::clone(&session);
    let restoring = tokio::spawn(async move { background.restore_grants().await });
    let snapshot = settled(&session).await;

    assert_eq!(snapshot.rows.len(), OPENED_ROWS);
    assert_eq!(restored.load(std::sync::atomic::Ordering::SeqCst), 0);
    assert!(!restoring.is_finished());

    release.send(()).expect("release");
    restoring.await.expect("join").expect("restore");
    assert_eq!(restored.load(std::sync::atomic::Ordering::SeqCst), OPENED_ROWS);
    let after = settled(&session).await;
    assert_eq!(after.rows[0].state.phase(), RowPhase::Ready);
}
