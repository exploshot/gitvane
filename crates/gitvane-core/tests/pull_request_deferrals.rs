use gitvane_core::pull_request_deferrals::{
    defer_pull_request, last_defer_minutes, list_deferrals, undefer_pull_request,
};
use store::open_app_sql_store;

const STORE_DIRECTORY: &str = "app";
const PULL_REQUEST: &str = "github-main-4162";
const NOW_MS: i64 = 1_700_000_000_000;
const ONE_HOUR_MINUTES: u64 = 60;
const ONE_HOUR_MS: i64 = 3_600_000;

#[tokio::test]
async fn deferral_persists_remembers_duration_and_undoes() {
    let directory = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(&directory.path().join(STORE_DIRECTORY)).unwrap();
    assert_eq!(last_defer_minutes(&store).await.unwrap(), None);
    defer_pull_request(&store, PULL_REQUEST, NOW_MS, ONE_HOUR_MINUTES).await.unwrap();
    let listed = list_deferrals(&store).await.unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].until_ms, NOW_MS + ONE_HOUR_MS);
    assert_eq!(last_defer_minutes(&store).await.unwrap(), Some(ONE_HOUR_MINUTES));
    undefer_pull_request(&store, PULL_REQUEST).await.unwrap();
    assert!(list_deferrals(&store).await.unwrap().is_empty());
    assert_eq!(last_defer_minutes(&store).await.unwrap(), Some(ONE_HOUR_MINUTES));
}
