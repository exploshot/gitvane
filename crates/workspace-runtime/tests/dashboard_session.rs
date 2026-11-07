use std::sync::Arc;
use std::time::Duration;

use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::dashboard::{DashboardSnapshot, RowPhase, UnavailableReason};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};

const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
const OPENED_ROWS: usize = 1;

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
