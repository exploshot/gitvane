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
async fn spaces_hint_resolves_to_no_repository_targets() {
    let directory = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    assert_eq!(resolve_hint(&store, WatchHint::Spaces).await.unwrap(), Some(Vec::new()));
    assert_eq!(resolve_hint(&store, WatchHint::RefreshEverything).await.unwrap(), None);
}
