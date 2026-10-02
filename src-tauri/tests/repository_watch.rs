use ngg::repository_watch::{RepositoryWatchService, WatchProfile};

#[test]
fn shell_retains_runtime_watch_service_api() {
    let service: workspace_runtime::repository_watch::RepositoryWatchService =
        RepositoryWatchService::with_profile(WatchProfile::Local, |_| Ok(()));
    service.reset_owner("main", "tab-adapter").unwrap();
    assert_eq!(service.owner_count().unwrap(), 1);
    service.release_window("main").unwrap();
    assert_eq!(service.owner_count().unwrap(), 0);
}
