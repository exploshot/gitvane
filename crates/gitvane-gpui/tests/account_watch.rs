use std::time::{Duration, Instant};

use gitvane_gpui::model::account_watch::{RefreshWindows, WATCH_REFRESH_WINDOW};
use gitvane_gpui::runtime::account_watch::{WatchRepository, resolve_watch_hint};
use shared_types::gitvane_account::RepositoryHint;
use shared_types::provider::ProviderKind;
use store::{
    CredentialReference, ProviderAccountRecord, ProviderHost, RecordId, StoredDeployment,
    StoredProviderKind,
};
use workspace_runtime::gitvane_account::WatchHint;

fn target() -> WatchRepository {
    WatchRepository {
        id: "repository".into(),
        account_id: "account".into(),
        remote_id: "123".into(),
    }
}

#[test]
fn five_hints_in_one_window_give_two_syncs() {
    let now = Instant::now();
    let mut windows = RefreshWindows::default();
    let mut syncs = usize::from(windows.hint(target(), now));
    for seconds in 1..5 {
        syncs += usize::from(windows.hint(target(), now + Duration::from_secs(seconds)));
    }
    assert_eq!(syncs, 1);
    assert_eq!(windows.next_deadline(), Some(now + WATCH_REFRESH_WINDOW));
    assert_eq!(windows.due(now + WATCH_REFRESH_WINDOW - Duration::from_nanos(1)).len(), 0);
    syncs += windows.due(now + WATCH_REFRESH_WINDOW).len();
    assert_eq!(syncs, 2);
    assert_eq!(windows.next_deadline(), None);
    assert_eq!(windows.due(now + WATCH_REFRESH_WINDOW * 2).len(), 0);
}

#[test]
fn another_repository_does_not_sync_the_open_one() {
    let repository = target();
    assert!(repository.matches_open("account", "123"));
    assert!(!repository.matches_open("account", "456"));
    assert!(!repository.matches_open("another-instance", "123"));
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
    let known = resolve_watch_hint(&store, hint("123"), None).await.unwrap();
    assert_eq!(known.len(), 1);
    assert!(resolve_watch_hint(&store, hint("456"), None).await.unwrap().is_empty());
}

#[tokio::test]
async fn refresh_everything_uses_the_same_window() {
    let directory = tempfile::tempdir().unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    let account = account(&store, "one.example").await;
    store
        .cache_provider_repository(account.clone(), "123".into(), "team/repo".into())
        .await
        .unwrap();
    let open = Some((account.as_str().to_owned(), "123".into()));
    let everything = resolve_watch_hint(&store, WatchHint::RefreshEverything, open).await.unwrap();
    let targeted = resolve_watch_hint(&store, hint("123"), None).await.unwrap();
    assert_eq!(everything.len(), 1);
    assert_eq!(everything, targeted);
    let now = Instant::now();
    let mut windows = RefreshWindows::default();
    assert!(windows.hint(targeted[0].clone(), now));
    assert!(!windows.hint(everything[0].clone(), now + Duration::from_secs(1)));
    assert_eq!(windows.due(now + WATCH_REFRESH_WINDOW), targeted);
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
    let mut matches = resolve_watch_hint(&store, hint("123"), None).await.unwrap();
    matches.sort_by(|a, b| a.id.cmp(&b.id));
    let mut expected = vec![a.id.as_str().to_owned(), b.id.as_str().to_owned()];
    expected.sort();
    assert_eq!(matches.len(), 2);
    assert_eq!(
        matches.iter().map(|repository| repository.id.clone()).collect::<Vec<_>>(),
        expected
    );
    let mut windows = RefreshWindows::default();
    let now = Instant::now();
    let refreshed =
        matches.into_iter().filter(|repository| windows.hint(repository.clone(), now)).count();
    assert_eq!(refreshed, 2);
}

#[test]
fn busy_sync_retains_one_pending_refresh_for_the_next_window() {
    let now = Instant::now();
    let mut windows = RefreshWindows::default();
    assert!(windows.hint(target(), now));
    windows.defer(target(), now);
    assert_eq!(windows.due(now + WATCH_REFRESH_WINDOW), vec![target()]);
    windows.defer(target(), now + WATCH_REFRESH_WINDOW);
    assert_eq!(windows.due(now + WATCH_REFRESH_WINDOW * 2), vec![target()]);
    assert_eq!(windows.next_deadline(), None);
}
