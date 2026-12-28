use shared_errors::Error;
use shared_types::explain::StoredExplainAnswer;
use shared_types::provider::{
    ProviderAccount, ProviderDeployment, ProviderKind, ProviderProfile, ProviderTokenKind,
};
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, PROVIDER_PROFILES, RecordKey, WriteSet};
use workspace_runtime::dashboard::{DashboardSnapshot, RowPhase, UnavailableReason};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};
use workspace_runtime::explain_answers::ExplainAnswers;
use workspace_runtime::jobs::JobLane;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::recent_repositories::{LiveLocations, RemoteSessions};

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
    assert_eq!(removed.entry.path, opened[0]);
    let after_remove = settled_rows(&session, opened.len() - 1).await;
    let paths: Vec<&str> = after_remove.rows.iter().map(|row| row.path()).collect();
    assert_eq!(paths, vec![opened[1].as_str()]);

    session.restore_recent(removed.entry).await.expect("restore");
    let after_restore = settled_rows(&session, opened.len()).await;
    let paths: Vec<&str> = after_restore.rows.iter().map(|row| row.path()).collect();
    assert_eq!(paths, vec![opened[0].as_str(), opened[1].as_str()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_row_listed_only_for_its_tab_can_be_removed_and_pinned() {
    let root = tempfile::tempdir().expect("root");
    let session = session_over(root.path());
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let canonical = session.open_repository(repository).await.expect("open");
    let path = canonical.to_str().expect("utf8").to_owned();
    settled_rows(&session, 1).await;
    session.remove_recent(&path).await.expect("forget");
    session.service().set_open(vec![path.clone()]);
    session.service().refresh().await;
    settled_rows(&session, 1).await;

    session.remove_recent(&path).await.expect("remove the unrecorded row");
    let pinned = session.set_pinned(&path, true).await.expect("pin the unrecorded row");

    assert!(pinned.contains(&path));
    let listed = settled_rows(&session, 1).await;
    assert!(listed.unrecorded(&path).is_none());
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

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_repository_deletes_its_saved_explain_answers() {
    let root = tempfile::tempdir().expect("root");
    let engine = Arc::new(store::open_cache_engine(root.path()).expect("cache"));
    let session = DashboardSession::open_with_cache(
        Arc::new(store::open_app_sql_store(root.path()).expect("store")),
        RecentRepositoryProfile::Development,
        Arc::new(UnsupportedRemoteReopener),
        Arc::new(|| Ok((RemoteSessions::process_without_sessions(), LiveLocations::new()))),
        Arc::new(store::open_in_memory().expect("graph cache")),
        Some(Arc::clone(&engine)),
    )
    .expect("session")
    .with_explain_answers(ExplainAnswers::Open(Arc::clone(&engine)));
    let mut opened = Vec::new();
    for name in ["removed", "kept"] {
        let repository = root.path().join(name);
        git2::Repository::init(&repository).expect("repository");
        let path = repository.to_str().expect("UTF-8");
        let identity = git_engine::repository_identity(path).expect("identity");
        let key = store::ExplainAnswerKey {
            repository_id: identity.to_str().expect("UTF-8").to_owned(),
            service: "service".to_owned(),
            account: String::new(),
            scope: "commit:sha".to_owned(),
            model: "model".to_owned(),
            language: "en".to_owned(),
            prompt: "prompt".to_owned(),
        };
        let answer = StoredExplainAnswer {
            spans: Vec::new(),
            model: "model".to_owned(),
            language: "en".to_owned(),
            set_at_ms: 1,
            facts: Default::default(),
        };
        store::put_explain_answer(&engine, &key, &answer, 1).expect("save");
        let canonical = session.open_repository(repository).await.expect("open");
        opened.push((canonical.to_str().expect("UTF-8").to_owned(), key));
    }

    session.remove_recent(&opened[0].0).await.expect("remove");

    let saved = |key| store::get_explain_answer(&engine, key).expect("read").is_some();
    assert!(!saved(&opened[0].1));
    assert!(saved(&opened[1].1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repository_is_removed_even_when_its_saved_answers_cannot_be_deleted() {
    let root = tempfile::tempdir().expect("root");
    std::fs::write(store::cache_engine_path(root.path()), "not a cache").expect("broken cache");
    let session = session_over(root.path())
        .with_explain_answers(ExplainAnswers::File(root.path().to_path_buf()));
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    let canonical = session.open_repository(repository).await.expect("open");
    let path = canonical.to_str().expect("UTF-8").to_owned();
    settled_rows(&session, OPENED_ROWS).await;

    let removed = session.remove_recent(&path).await.expect("remove");

    assert_eq!(removed.entry.path, path);
    assert!(matches!(removed.answers_kept, Some(Error::ExplainAnswersKept { .. })));
    assert!(settled_rows(&session, 0).await.rows.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_named_read_says_whether_it_kept_the_list() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    git2::Repository::init(&repository).expect("repository");
    std::fs::write(repository.join(TRACKED_FILE), "content").expect("file");
    let session = Arc::new(session_over(root.path()));
    let canonical = session.open_repository(repository.clone()).await.expect("open");
    let lane = JobLane::Interactive;
    let mut previous = session.read_status(canonical.clone(), lane).await.expect("walk");
    std::fs::write(repository.join("added.txt"), "content").expect("file");
    for (name, kept) in [(TRACKED_FILE, true), ("added.txt", false)] {
        let paths = BTreeSet::from([PathBuf::from(name)]);
        let read = session.read_named_status(canonical.clone(), lane, previous, paths);
        let (status, merged) = read.await.expect("named read");
        assert_eq!(merged, kept, "{name}");
        previous = status;
    }
}
