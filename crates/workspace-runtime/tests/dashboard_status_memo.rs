use std::sync::Arc;
use std::time::Duration;

use shared_types::recent_repositories::RecentRepositoryProfile;
use workspace_runtime::dashboard::RowPhase;
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};
use workspace_runtime::dashboard_source::dashboard_status_reads_for_test;

const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
const REFRESHES: usize = 3;

#[tokio::test(flavor = "multi_thread")]
async fn repeated_dashboard_refreshes_read_each_repository_status_once() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let session = DashboardSession::open(
        Arc::new(store::open_app_sql_store(root.path()).expect("store")),
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
    )
    .expect("session");
    session.open_repository(repository).await.expect("open");
    let mut receiver = session.service().subscribe();
    session.service().activate().await;
    for _ in 0..REFRESHES {
        session.service().refresh().await;
        let settled = receiver.wait_for(|snapshot| {
            !snapshot.rows.is_empty()
                && !snapshot.refreshing
                && snapshot.rows.iter().all(|row| row.state.phase() == RowPhase::Ready)
        });
        tokio::time::timeout(SETTLE_TIMEOUT, settled)
            .await
            .expect("dashboard settles")
            .expect("snapshot channel open");
    }

    assert_eq!(dashboard_status_reads_for_test(), 1);
}
