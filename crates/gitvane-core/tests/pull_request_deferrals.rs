use gitvane_core::pull_request_deferrals::{
    MAX_DEFER_MINUTES, defer_pull_request, deferral_until, is_deferred, last_defer_minutes,
    list_deferrals, undefer_pull_request,
};
use store::open_app_sql_store;

const STORE_DIRECTORY: &str = "app";
const PULL_REQUEST: &str = "github-main-4162";
const NOW_MS: i64 = 1_700_000_000_000;
const ONE_HOUR_MINUTES: u64 = 60;
const ONE_HOUR_MS: i64 = 3_600_000;

#[test]
fn deferral_hides_until_the_chosen_instant_then_reappears() {
    let deferral = deferral_until(PULL_REQUEST, NOW_MS, ONE_HOUR_MINUTES).unwrap();
    assert_eq!(deferral.until_ms, NOW_MS + ONE_HOUR_MS);
    assert!(is_deferred(&deferral, NOW_MS));
    assert!(is_deferred(&deferral, NOW_MS + ONE_HOUR_MS - 1));
    assert!(!is_deferred(&deferral, NOW_MS + ONE_HOUR_MS));
    assert!(!is_deferred(&deferral, NOW_MS + ONE_HOUR_MS + 1));
}

#[test]
fn out_of_range_durations_are_refused() {
    assert!(deferral_until(PULL_REQUEST, NOW_MS, 0).is_err());
    assert!(deferral_until(PULL_REQUEST, NOW_MS, MAX_DEFER_MINUTES + 1).is_err());
}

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
