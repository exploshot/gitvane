use std::path::Path;
use std::process::Command;
use std::sync::mpsc;
use std::time::Duration;

use workspace_runtime::repository_watch::{RepositoryWatchService, MAX_SUBSCRIPTIONS};

fn git(path: &Path, args: &[&str]) {
    let result = Command::new("git").arg("-C").arg(path).args(args).output().unwrap();
    assert!(result.status.success(), "{}", String::from_utf8_lossy(&result.stderr));
}

#[test]
fn native_watcher_emits_scoped_events_and_stops_after_unsubscribe() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::new(move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("main", "main").unwrap();
    let request = service.begin_subscription("main").unwrap().unwrap();
    let subscription = service.subscribe(request, directory.path().to_str().unwrap(), 7).unwrap();
    assert!(subscription.watched_directories >= 2);
    for index in 0..20 {
        std::fs::write(directory.path().join("changed.txt"), format!("change {index}")).unwrap();
    }
    let event = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(event.subscription, subscription.subscription);
    assert_eq!(event.generation, 7);
    assert_eq!(event.repo_path, directory.path().to_str().unwrap());
    assert!(event.sequence > 0);
    assert!(event.error.is_none());
    service.unsubscribe("main", subscription.subscription).unwrap();
    while receiver.try_recv().is_ok() {}
    std::fs::write(directory.path().join("changed.txt"), "after unsubscribe").unwrap();
    assert!(receiver.recv_timeout(Duration::from_millis(400)).is_err());
    service.shutdown().unwrap();
    assert!(service.begin_subscription("main").is_err());
}

#[test]
fn watch_plan_skips_ignored_output_but_retains_tracked_ignored_directories() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    std::fs::write(directory.path().join(".gitignore"), "target/\nnode_modules/\n").unwrap();
    for child in ["src/components", "target/build/deep", "node_modules/package", "target/tracked"] {
        std::fs::create_dir_all(directory.path().join(child)).unwrap();
    }
    std::fs::write(directory.path().join("target/tracked/source.rs"), "tracked\n").unwrap();
    git(directory.path(), &["add", "-f", "target/tracked/source.rs"]);
    let paths = git_engine::repository_watch_paths(directory.path().to_str().unwrap()).unwrap();
    assert!(paths.len() >= 4);
    assert!(paths.contains(&directory.path().join("src/components")));
    assert!(paths.contains(&directory.path().join("target/tracked")));
    assert!(!paths.contains(&directory.path().join("target/build")));
    assert!(!paths.contains(&directory.path().join("node_modules")));
}

#[test]
fn repeated_document_reload_reclaims_native_watchers_without_frontend_unmount() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let service = RepositoryWatchService::new(|_| Ok(()));
    for generation in 0..32 {
        service.reset_owner("main", "main").unwrap();
        let request = service.begin_subscription("main").unwrap().unwrap();
        service.subscribe(request, directory.path().to_str().unwrap(), generation).unwrap();
    }
    let released = service.release_window("main").unwrap();
    assert_eq!(released, 1);
    assert_eq!(service.owner_count().unwrap(), 0);
    assert!(service.begin_subscription("main").unwrap().is_none());
}

#[test]
fn superseded_async_subscription_cannot_replace_the_new_active_watcher() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::new(move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("main", "main").unwrap();
    let first = service.begin_subscription("main").unwrap().unwrap();
    let previous = service.subscribe(first, directory.path().to_str().unwrap(), 1).unwrap();
    let stale = service.begin_subscription("main").unwrap().unwrap();
    let latest = service.begin_subscription("main").unwrap().unwrap();
    let active = service.subscribe(latest, directory.path().to_str().unwrap(), 3).unwrap();
    assert!(service.subscribe(stale, directory.path().to_str().unwrap(), 2).is_err());
    service.unsubscribe("main", previous.subscription).unwrap();
    while receiver.try_recv().is_ok() {}
    std::fs::write(directory.path().join("active.txt"), "latest watcher").unwrap();
    let event = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(event.subscription, active.subscription);
    assert_eq!(event.generation, 3);
    service.shutdown().unwrap();
}

#[test]
fn close_and_reload_invalidate_pending_requests_without_resurrecting_owners() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let service = RepositoryWatchService::new(|_| Ok(()));
    service.reset_owner("main", "main").unwrap();
    let before_close = service.begin_subscription("main").unwrap().unwrap();
    service.release_window("main").unwrap();
    assert!(service.subscribe(before_close, directory.path().to_str().unwrap(), 1).is_err());
    assert!(service.begin_subscription("main").unwrap().is_none());
    service.reset_owner("main", "main").unwrap();
    let before_reload = service.begin_subscription("main").unwrap().unwrap();
    service.reset_owner("main", "main").unwrap();
    assert!(service.subscribe(before_reload, directory.path().to_str().unwrap(), 2).is_err());
    let current = service.begin_subscription("main").unwrap().unwrap();
    service.subscribe(current, directory.path().to_str().unwrap(), 3).unwrap();
    service.shutdown().unwrap();
    assert!(service.reset_owner("main", "main").is_err());
}

#[test]
fn one_window_cannot_unsubscribe_another_windows_watcher() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::new(move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("main", "main").unwrap();
    service.reset_owner("other", "other").unwrap();
    let request = service.begin_subscription("other").unwrap().unwrap();
    let active = service.subscribe(request, directory.path().to_str().unwrap(), 4).unwrap();
    service.unsubscribe("main", active.subscription).unwrap();
    let released = service.release_window("main").unwrap();
    assert_eq!(released, 1, "releasing one window must not release the other window's owner");
    assert_eq!(service.owner_count().unwrap(), 1);
    while receiver.try_recv().is_ok() {}
    std::fs::write(directory.path().join("other.txt"), "other watcher").unwrap();
    let event = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(event.subscription, active.subscription);
    service.shutdown().unwrap();
}

// NGG-240 unit C1: two topbar tabs share one Tauri window ("main"), so the
// owner key must be the tab id, not the window label, or a second tab evicts
// the first tab's watcher.

#[test]
fn distinct_tab_ids_in_one_window_hold_independent_subscriptions() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let service = RepositoryWatchService::new(|_| Ok(()));
    service.reset_owner("main", "tab-a").unwrap();
    let request_a = service.begin_subscription("tab-a").unwrap().unwrap();
    let tab_a = service.subscribe(request_a, directory.path().to_str().unwrap(), 1).unwrap();
    service.reset_owner("main", "tab-b").unwrap();
    let request_b = service.begin_subscription("tab-b").unwrap().unwrap();
    let tab_b = service.subscribe(request_b, directory.path().to_str().unwrap(), 2).unwrap();
    assert_ne!(tab_a.subscription, tab_b.subscription);
    let expected_active_subscriptions = 2;
    assert_eq!(service.active_subscription_count().unwrap(), expected_active_subscriptions);
    service.shutdown().unwrap();
}

#[test]
fn subscribing_tab_b_does_not_evict_or_alter_tab_a() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let service = RepositoryWatchService::new(|_| Ok(()));
    service.reset_owner("main", "tab-a").unwrap();
    let request_a = service.begin_subscription("tab-a").unwrap().unwrap();
    let tab_a = service.subscribe(request_a, directory.path().to_str().unwrap(), 1).unwrap();
    service.reset_owner("main", "tab-b").unwrap();
    let request_b = service.begin_subscription("tab-b").unwrap().unwrap();
    service.subscribe(request_b, directory.path().to_str().unwrap(), 2).unwrap();
    let expected_active_subscriptions = 2;
    assert_eq!(service.active_subscription_count().unwrap(), expected_active_subscriptions);
    assert!(service.unsubscribe("tab-a", tab_a.subscription).is_ok());
    let remaining_after_removing_tab_a = 1;
    assert_eq!(service.active_subscription_count().unwrap(), remaining_after_removing_tab_a);
    service.shutdown().unwrap();
}

#[test]
fn unsubscribing_tab_a_leaves_tab_b_subscription_intact() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let service = RepositoryWatchService::new(|_| Ok(()));
    service.reset_owner("main", "tab-a").unwrap();
    let request_a = service.begin_subscription("tab-a").unwrap().unwrap();
    let tab_a = service.subscribe(request_a, directory.path().to_str().unwrap(), 1).unwrap();
    service.reset_owner("main", "tab-b").unwrap();
    let request_b = service.begin_subscription("tab-b").unwrap().unwrap();
    let tab_b = service.subscribe(request_b, directory.path().to_str().unwrap(), 2).unwrap();
    service.unsubscribe("tab-a", tab_a.subscription).unwrap();
    let remaining_after_removing_tab_a = 1;
    assert_eq!(service.active_subscription_count().unwrap(), remaining_after_removing_tab_a);
    assert!(service.unsubscribe("tab-b", tab_b.subscription).is_ok());
    let remaining_after_removing_tab_b = 0;
    assert_eq!(service.active_subscription_count().unwrap(), remaining_after_removing_tab_b);
    service.shutdown().unwrap();
}

#[test]
fn malformed_or_over_long_tab_id_is_refused() {
    let service = RepositoryWatchService::new(|_| Ok(()));
    let over_long_tab_id = "x".repeat(200);
    assert!(service.reset_owner("main", &over_long_tab_id).is_err());
    assert!(service.begin_subscription(&over_long_tab_id).is_err());
    let path_traversal_tab_id = "../../etc/passwd";
    assert!(service.reset_owner("main", path_traversal_tab_id).is_err());
    assert!(service.reset_owner(path_traversal_tab_id, "tab-legitimate-1").is_err());
    let embedded_separator_tab_id = "tab a";
    assert!(service.reset_owner("main", embedded_separator_tab_id).is_err());
    let empty_tab_id = "";
    assert!(service.reset_owner("main", empty_tab_id).is_err());
    assert!(service.reset_owner("main", "tab-legitimate-1").is_ok());
}

#[test]
fn tab_churn_beyond_the_owner_capacity_still_admits_a_new_subscription() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let service = RepositoryWatchService::new(|_| Ok(()));
    let churn = MAX_SUBSCRIPTIONS + 4;
    assert!(churn > MAX_SUBSCRIPTIONS, "the churn loop must exceed the owner capacity");
    for index in 0..churn {
        let tab = format!("tab-{index}");
        service.reset_owner("main", &tab).unwrap();
        let request = service.begin_subscription(&tab).unwrap().unwrap();
        let subscription =
            service.subscribe(request, directory.path().to_str().unwrap(), 1).unwrap();
        service.unsubscribe(&tab, subscription.subscription).unwrap();
        assert!(service.owner_count().unwrap() <= MAX_SUBSCRIPTIONS);
    }
    assert_eq!(service.owner_count().unwrap(), 0, "closing a tab must retire its owner entry");

    service.reset_owner("main", "tab-final").unwrap();
    let request = service.begin_subscription("tab-final").unwrap().unwrap();
    service.subscribe(request, directory.path().to_str().unwrap(), 2).unwrap();
    assert_eq!(service.active_subscription_count().unwrap(), 1);
    service.shutdown().unwrap();
}

#[test]
fn an_idle_owner_is_evicted_before_a_live_one_when_capacity_is_reached() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let service = RepositoryWatchService::new(|_| Ok(()));
    service.reset_owner("main", "tab-live").unwrap();
    let request = service.begin_subscription("tab-live").unwrap().unwrap();
    let live = service.subscribe(request, directory.path().to_str().unwrap(), 1).unwrap();

    let idle = MAX_SUBSCRIPTIONS + 4;
    assert!(idle > MAX_SUBSCRIPTIONS, "the idle loop must exceed the owner capacity");
    for index in 0..idle {
        service.reset_owner("main", &format!("tab-idle-{index}")).unwrap();
    }
    assert_eq!(service.owner_count().unwrap(), MAX_SUBSCRIPTIONS);
    assert_eq!(service.active_subscription_count().unwrap(), 1);
    service.unsubscribe("tab-live", live.subscription).unwrap();
    assert_eq!(service.active_subscription_count().unwrap(), 0);
    service.shutdown().unwrap();
}

#[test]
fn remote_profile_coalesces_a_native_burst_and_releases_ownership() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("remote-session", "remote-grant").unwrap();
    let request = service.begin_subscription("remote-grant").unwrap().unwrap();
    let subscription = service.subscribe(request, directory.path().to_str().unwrap(), 11).unwrap();
    for index in 0..100 {
        std::fs::write(directory.path().join("burst.txt"), format!("{index}")).unwrap();
    }
    let first = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(first.subscription, subscription.subscription);
    assert_eq!(first.generation, 11);
    assert!(first.sequence > 0);
    let mut events = 1;
    while receiver.recv_timeout(Duration::from_millis(150)).is_ok() {
        events += 1;
    }
    assert!(events < 100, "native burst must coalesce rather than emit once per write");
    service.release_window("remote-session").unwrap();
    assert_eq!(service.active_subscription_count().unwrap(), 0);
    std::fs::write(directory.path().join("burst.txt"), "after close").unwrap();
    assert!(receiver.recv_timeout(Duration::from_millis(150)).is_err());
}

// NGG-242/NGG-268: deterministic coverage for the settle/max-window split in
// `next_wait_or_flush`, no real waiting or `Instant::elapsed` involved.

#[test]
fn next_wait_or_flush_lets_an_isolated_event_settle_quickly() {
    use workspace_runtime::repository_watch::next_wait_or_flush;
    let settle = Duration::from_millis(10);
    let max_window = Duration::from_millis(50);
    assert_eq!(
        next_wait_or_flush(Duration::ZERO, settle, max_window),
        Some(settle),
        "an isolated event must settle after `settle`, not the full coalescing window"
    );
}

#[test]
fn next_wait_or_flush_shrinks_the_wait_near_the_max_window_boundary() {
    use workspace_runtime::repository_watch::next_wait_or_flush;
    let settle = Duration::from_millis(10);
    let max_window = Duration::from_millis(50);
    let elapsed = Duration::from_millis(45);
    assert_eq!(next_wait_or_flush(elapsed, settle, max_window), Some(Duration::from_millis(5)));
}

#[test]
fn next_wait_or_flush_forces_a_flush_once_the_max_window_elapses() {
    use workspace_runtime::repository_watch::next_wait_or_flush;
    let settle = Duration::from_millis(10);
    let max_window = Duration::from_millis(50);
    assert_eq!(next_wait_or_flush(max_window, settle, max_window), None);
    let past = max_window + Duration::from_millis(1);
    assert_eq!(next_wait_or_flush(past, settle, max_window), None);
}

fn simulate_flushes(event_times_ms: &[u64], settle: Duration, max_window: Duration) -> Vec<u64> {
    use workspace_runtime::repository_watch::next_wait_or_flush;
    let mut flushes = Vec::new();
    let mut index = 0;
    while index < event_times_ms.len() {
        let first = event_times_ms[index];
        let mut position = first;
        index += 1;
        loop {
            let elapsed = Duration::from_millis(position - first);
            match next_wait_or_flush(elapsed, settle, max_window) {
                None => {
                    flushes.push(position);
                    break;
                }
                Some(wait) => {
                    let deadline = position + wait.as_millis() as u64;
                    if index < event_times_ms.len() && event_times_ms[index] <= deadline {
                        position = event_times_ms[index];
                        index += 1;
                    } else {
                        flushes.push(deadline);
                        break;
                    }
                }
            }
        }
    }
    flushes
}

#[test]
fn simulated_isolated_events_each_flush_after_settle_not_the_full_window() {
    let settle = Duration::from_millis(10);
    let max_window = Duration::from_millis(50);
    let events = [0u64, 200, 400];
    assert_eq!(simulate_flushes(&events, settle, max_window), vec![10, 210, 410]);
}

#[test]
fn simulated_dense_burst_coalesces_far_below_one_flush_per_event() {
    let settle = Duration::from_millis(10);
    let max_window = Duration::from_millis(50);
    let event_count: u64 = 100;
    let events: Vec<u64> = (0..event_count).map(|index| index * 2).collect();
    assert_eq!(events.len(), event_count as usize, "the burst fixture must hold every event");
    let flushes = simulate_flushes(&events, settle, max_window);
    assert!(!flushes.is_empty(), "a non-empty burst must still flush");
    assert!(
        flushes.len() < events.len() / 4,
        "a burst denser than `settle` must coalesce to well under one flush per event, \
         got {} flushes for {} events",
        flushes.len(),
        events.len()
    );
    let bound = (max_window + settle).as_millis() as u64;
    for pair in flushes.windows(2) {
        assert!(
            pair[1] - pair[0] <= bound,
            "consecutive flushes must stay within the max coalescing window plus settle"
        );
    }
}
