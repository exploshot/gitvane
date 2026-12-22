use std::time::Duration;

use gitvane_gpui::model::account_watch::{
    RefreshDispatch, WATCH_REFRESH_WINDOW, dispatch as refresh, next_deadline,
};
use gitvane_gpui::runtime::account_watch::resolve_hint;
use shared_types::gitvane_account::RepositoryHint;
use shared_types::provider::ProviderKind;
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, RecordId, StoredDeployment,
    StoredProviderKind,
};
use workspace_runtime::gitvane_account::WatchHint;

fn sync<K: Clone + Eq + std::hash::Hash>(
    dispatch: &mut RefreshDispatch<K>,
    targets: Option<&[K]>,
    open: &K,
    busy: bool,
    now: Duration,
) -> bool {
    refresh(dispatch, targets, &[(open.clone(), busy)], now) == vec![0]
}

#[test]
fn five_hints_in_one_window_give_two_syncs() {
    let mut dispatch = RefreshDispatch::default();
    let mut syncs = usize::from(sync(&mut dispatch, Some(&[1]), &1, false, Duration::ZERO));
    for seconds in 1..5 {
        syncs +=
            usize::from(sync(&mut dispatch, Some(&[1]), &1, false, Duration::from_secs(seconds)));
    }
    assert_eq!(syncs, 1);
    assert_eq!(next_deadline(&dispatch), Some(WATCH_REFRESH_WINDOW));
    assert!(!sync(
        &mut dispatch,
        Some(&[]),
        &1,
        false,
        WATCH_REFRESH_WINDOW - Duration::from_nanos(1)
    ));
    syncs += usize::from(sync(&mut dispatch, Some(&[]), &1, false, WATCH_REFRESH_WINDOW));
    assert_eq!(syncs, 2);
    assert_eq!(next_deadline(&dispatch), None);
}

#[test]
fn another_repository_does_not_sync_the_open_one() {
    let mut dispatch = RefreshDispatch::default();
    assert!(!sync(&mut dispatch, Some(&[2]), &1, false, Duration::ZERO));
    assert_eq!(
        refresh(&mut dispatch, Some(&[2]), &[(1, false), (2, false)], Duration::ZERO),
        vec![1]
    );
    assert_eq!(next_deadline(&dispatch), None);
}

#[test]
fn refresh_everything_uses_the_same_window_for_each_open_repository() {
    let mut dispatch = RefreshDispatch::default();
    let open = [(1, false), (2, false)];
    assert_eq!(refresh(&mut dispatch, Some(&[1]), &open, Duration::ZERO), vec![0]);
    assert_eq!(refresh(&mut dispatch, None, &open, Duration::from_secs(1)), vec![1]);
    assert_eq!(refresh(&mut dispatch, Some(&[]), &open, WATCH_REFRESH_WINDOW), vec![0]);
    assert_eq!(next_deadline(&dispatch), None);
}

#[test]
fn busy_sync_retains_one_pending_refresh_for_the_next_window() {
    let mut dispatch = RefreshDispatch::default();
    assert!(!sync(&mut dispatch, None, &1, true, Duration::ZERO));
    assert_eq!(next_deadline(&dispatch), Some(WATCH_REFRESH_WINDOW));
    assert!(!sync(&mut dispatch, Some(&[]), &1, true, WATCH_REFRESH_WINDOW));
    assert_eq!(next_deadline(&dispatch), Some(WATCH_REFRESH_WINDOW * 2));
    assert!(sync(&mut dispatch, Some(&[]), &1, false, WATCH_REFRESH_WINDOW * 2));
    assert_eq!(next_deadline(&dispatch), None);
    assert!(!sync(&mut dispatch, Some(&[]), &1, false, WATCH_REFRESH_WINDOW * 3));
}

#[test]
fn duplicate_views_and_closed_repositories_do_not_create_phantom_work() {
    let mut dispatch = RefreshDispatch::default();
    let open = [(1, false), (1, false)];
    assert_eq!(refresh(&mut dispatch, None, &open, Duration::ZERO), vec![0]);
    assert_eq!(next_deadline(&dispatch), None);
    assert!(refresh(&mut dispatch, None, &open, Duration::from_secs(1)).is_empty());
    assert_eq!(next_deadline(&dispatch), Some(WATCH_REFRESH_WINDOW));
    assert!(refresh(&mut dispatch, Some(&[]), &[], WATCH_REFRESH_WINDOW).is_empty());
    assert_eq!(next_deadline(&dispatch), None);
}

async fn account(store: &store::SqlStore, host: &str) -> RecordId {
    let id = RecordId::generate().unwrap();
    store
        .upsert_provider_account(ProviderAccountRecord {
            id: id.clone(),
            provider_kind: StoredProviderKind::GitLab,
            deployment: StoredDeployment::SelfHosted,
            host: ProviderHost::parse(host).unwrap(),
            origin: format!("https://{host}:443"),
            remote_account_id: "user".into(),
            credential_reference: CredentialReference::parse(&format!("keychain:{host}/user"))
                .unwrap(),
            login: Some("user".into()),
        })
        .await
        .unwrap();
    id
}

fn hint(remote_id: &str) -> WatchHint {
    WatchHint::Repository(RepositoryHint {
        kind: ProviderKind::GitLab,
        remote_id: remote_id.into(),
    })
}

#[tokio::test]
async fn unknown_repository_is_ignored() {
    let directory = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let account = account(&store, "one.example").await;
    store.cache_provider_repository(account, "123".into(), "team/repo".into()).await.unwrap();
    let known = resolve_hint(&store, hint("123")).await.unwrap();
    assert_eq!(known.unwrap().len(), 1);
    assert!(resolve_hint(&store, hint("456")).await.unwrap().unwrap().is_empty());
}

#[tokio::test]
async fn two_instances_with_the_same_remote_id_both_refresh() {
    let directory = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let first = account(&store, "one.example").await;
    let second = account(&store, "two.example").await;
    let a = store.cache_provider_repository(first, "123".into(), "team/repo".into()).await.unwrap();
    let b =
        store.cache_provider_repository(second, "123".into(), "team/repo".into()).await.unwrap();
    let mut matches = resolve_hint(&store, hint("123")).await.unwrap().unwrap();
    matches.sort();
    let mut expected = vec![a.id, b.id];
    expected.sort();
    assert_eq!(matches.len(), 2);
    assert_eq!(matches.clone(), expected);
    let mut dispatch = RefreshDispatch::default();
    for repository in &matches {
        assert!(sync(&mut dispatch, Some(&matches), repository, false, Duration::ZERO));
    }
}

#[tokio::test]
async fn refresh_everything_is_unfiltered_even_without_an_open_repository() {
    let directory = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    account(&store, "one.example").await;
    assert_eq!(store.list_provider_accounts().await.unwrap().len(), 1);
    assert_eq!(resolve_hint(&store, WatchHint::RefreshEverything).await.unwrap(), None);
}

#[tokio::test]
async fn refresh_everything_marks_closed_repository_lists_stale_without_fencing_active_syncs() {
    let directory = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let account = account(&store, "one.example").await;
    let mut scopes = Vec::new();
    for remote in ["123", "456", "789"] {
        let repository = store
            .cache_provider_repository(account.clone(), remote.into(), remote.into())
            .await
            .unwrap();
        let scope = store::PullRequestSyncScope {
            provider_account_id: account.clone(),
            provider_repository_id: repository.id,
        };
        let state = store.begin_pull_request_refresh(scope.clone(), 1000).await.unwrap();
        if remote != "789" {
            store
                .ingest_pull_request_page(store::PullRequestPage {
                    scope: scope.clone(),
                    generation: state.generation,
                    expected_revision: state.revision,
                    items: Vec::new(),
                    next_cursor: None,
                    observed_at: 1000,
                })
                .await
                .unwrap();
        }
        scopes.push(scope);
    }
    assert_eq!(scopes.len(), 3);
    for scope in &scopes[..2] {
        let state = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
        assert_eq!(state.last_complete_at, Some(1000));
    }
    let active = store.find_pull_request_sync_state(scopes[2].clone()).await.unwrap().unwrap();
    store.invalidate_pull_request_lists().await.unwrap();
    drop(store);
    let store = store::open_app_sql_store(directory.path()).unwrap();
    for scope in &scopes[..2] {
        let state = store.find_pull_request_sync_state(scope.clone()).await.unwrap().unwrap();
        assert_eq!(state.last_complete_at, Some(0));
        assert!(matches!(
            gitvane_core::pull_requests::derive_freshness(Some(&state), 1000).unwrap(),
            shared_types::pull_request_ipc::PrCacheFreshness::Stale { .. }
        ));
    }
    assert_eq!(store.find_pull_request_sync_state(scopes[2].clone()).await.unwrap(), Some(active));
}
