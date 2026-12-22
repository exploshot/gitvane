use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::recent_repositories::RecentRepositoryProfile;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, PROVIDER_PROFILES, RecordKey, WriteSet};
use workspace_runtime::dashboard::{DashboardSnapshot, RowPhase, UnavailableReason};
use workspace_runtime::dashboard_session::{
    DashboardSession, GrantRestorer, UnsupportedRemoteReopener,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::operational_repository::restore_repository_grant_with_store;

const SETTLE_TIMEOUT: Duration = Duration::from_secs(30);
const OPENED_ROWS: usize = 1;
const HUNG_RESTORE_TIMEOUT: Duration = Duration::from_millis(50);
const RESTORE_REPOSITORIES: usize = 2;
const FAILING_REPOSITORY: &str = "repository-0";
const TRACKED_FILE: &str = "tracked.txt";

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
async fn an_unreadable_provider_account_does_not_hide_the_readable_one() {
    let root = tempfile::tempdir().expect("root");
    let readable = "github|https://api.github.com:443|1";
    let unreadable = "gitlab|https://gitlab.com:443|2";
    let profile = ProviderProfile {
        account: ProviderAccount {
            connection_id: readable.to_owned(),
            kind: ProviderKind::GitHub,
            deployment: ProviderDeployment::Cloud,
            account_id: "1".to_owned(),
            login: "account".to_owned(),
            api_origin: "https://api.github.com:443".to_owned(),
            web_origin: "https://github.com:443".to_owned(),
            server_version: None,
        },
        token_kind: ProviderTokenKind::PersonalAccess,
        proxy: None,
        trusted_root_pem: None,
        oauth: None,
    };
    let store = store::open_app_sql_store(root.path()).expect("store");
    store::put_provider_profile(&store, &profile).expect("readable account");
    drop(store);
    let engine = Engine::open(&store::durable_engine_path(root.path()), DEFAULT_COMMIT_LIMITS)
        .expect("engine");
    let mut writes = WriteSet::new();
    let stored =
        store::StoredProviderProfile { connection_id: unreadable.to_owned(), encoded: Vec::new() };
    writes.put(&PROVIDER_PROFILES, &RecordKey::new().text(unreadable), &stored).expect("write");
    engine.submit(writes).expect("submit").wait().expect("commit");
    engine.close().expect("close");

    let loaded = session_over(root.path()).provider_accounts().await.expect("accounts");

    let connected: Vec<_> = loaded.accounts.iter().map(|found| &found.connection_id).collect();
    let failed: Vec<_> = loaded.unavailable.iter().map(|found| &found.connection_id).collect();
    assert_eq!(connected, [readable]);
    assert_eq!(failed, [unreadable]);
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

    store.refuse_recent_repository_writes_for_test(true);
    let refused = session.open_repository(repository.clone()).await;
    assert!(refused.is_err(), "{refused:?}");
    assert!(gui_grant_paths(&store).is_empty());

    store.refuse_recent_repository_writes_for_test(false);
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

    store.refuse_recent_repository_writes_for_test(true);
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

async fn open_for_restoration(root: &std::path::Path, count: usize) -> usize {
    let opener = session_over(root);
    for index in 0..count {
        let repository = root.join(format!("repository-{index}"));
        git2::Repository::init(&repository).expect("repository");
        opener.open_repository(repository).await.expect("open");
    }
    drop(opener);
    let store = store::open_app_sql_store(root).expect("store");
    let granted = gui_grants(&store).len();
    assert_eq!(granted, count);
    granted
}

fn restoring_session(
    root: &std::path::Path,
    restorer: GrantRestorer,
    timeout: Duration,
) -> Arc<DashboardSession> {
    Arc::new(
        DashboardSession::open_with_restorer(
            Arc::new(store::open_app_sql_store(root).expect("store")),
            RecentRepositoryProfile::Development,
            Arc::new(UnsupportedRemoteReopener),
            Arc::new(|| {
                Ok((
                    workspace_runtime::recent_repositories::RemoteSessions::process_without_sessions(),
                    Default::default(),
                ))
            }),
            restorer,
            timeout,
        )
        .expect("session"),
    )
}

fn state_of<'a>(
    snapshot: &'a DashboardSnapshot,
    repository: &str,
) -> &'a workspace_runtime::dashboard::RowState {
    let matching: Vec<_> =
        snapshot.rows.iter().filter(|row| row.path().ends_with(repository)).collect();
    assert_eq!(matching.len(), 1);
    &matching[0].state
}

#[tokio::test(flavor = "multi_thread")]
async fn hung_restoration_times_out_without_blocking_the_other_entries_and_settles_when_it_ends() {
    let root = tempfile::tempdir().expect("root");
    let granted = open_for_restoration(root.path(), RESTORE_REPOSITORIES).await;
    let (release, gate) = mpsc::channel::<()>();
    let gate = Mutex::new(gate);
    let session = restoring_session(
        root.path(),
        Arc::new(move |store, scope, identity, canonical| {
            if canonical.ends_with(FAILING_REPOSITORY) {
                gate.lock().expect("gate").recv().expect("release");
            }
            restore_repository_grant_with_store(store, scope, identity, canonical)
        }),
        HUNG_RESTORE_TIMEOUT,
    );

    session.restore_grants().await;
    let snapshot = settled_rows(&session, granted).await;
    release.send(()).expect("release");

    assert!(matches!(
        state_of(&snapshot, FAILING_REPOSITORY).unavailable_reason(),
        Some(UnavailableReason::RestoreTimedOut)
    ));
    assert_eq!(
        snapshot.rows.iter().filter(|row| row.state.phase() == RowPhase::Ready).count(),
        granted - 1
    );

    let mut receiver = session.service().subscribe();
    let recovered = receiver.wait_for(|snapshot| {
        snapshot.rows.len() == granted
            && snapshot.rows.iter().all(|row| row.state.phase() == RowPhase::Ready)
    });
    tokio::time::timeout(SETTLE_TIMEOUT, recovered)
        .await
        .expect("a late restoration settles its row")
        .expect("snapshot channel open");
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
