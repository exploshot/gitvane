use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use git_engine::{CredentialRequest, CredentialSource, GitCredential};
use shared_errors::{Error, Result as EngineResult};
use shared_types::{PullPolicy, PullRequest};
use workspace_runtime::repository_watch::{MAX_SUBSCRIPTIONS, RepositoryWatchService};

const WATCH_EVENT_DEADLINE: Duration = Duration::from_secs(10);
const TOPOLOGY_RESYNC_MESSAGE: &str = "Native watch topology changed; resynchronization required";

#[test]
fn deleted_watched_repository_emits_typed_unavailable_event() {
    let directory = tempfile::tempdir().unwrap();
    let repository = directory.path().join("watched");
    std::fs::create_dir(&repository).unwrap();
    git(&repository, &["init"]);
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::new(move |event| {
        sender.send(event).map_err(|error| Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("main", "main").unwrap();
    let request = service.begin_subscription("main", "main").unwrap().unwrap();
    let subscription = service.subscribe("main", request, repository.to_str().unwrap(), 1).unwrap();
    std::fs::remove_dir_all(&repository).unwrap();
    let deadline = Instant::now() + WATCH_EVENT_DEADLINE;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let event = receiver.recv_timeout(remaining).unwrap();
        assert_eq!(event.subscription, subscription.subscription);
        if event.unavailable_reason.is_some() {
            assert_eq!(
                event.unavailable_reason,
                Some(shared_types::RepositoryUnavailableReason::Missing)
            );
            assert!(event.error.is_some());
            break;
        }
    }
    service.shutdown().unwrap();
}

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
    let request = service.begin_subscription("main", "main").unwrap().unwrap();
    let subscription =
        service.subscribe("main", request, directory.path().to_str().unwrap(), 7).unwrap();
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
    service.unsubscribe("main", "main", subscription.subscription).unwrap();
    assert_eq!(service.active_subscription_count().unwrap(), 0);
    while let Ok(event) = receiver.try_recv() {
        assert_eq!(event.subscription, subscription.subscription);
    }
    service.reset_owner("main", "active").unwrap();
    let active_request = service.begin_subscription("main", "active").unwrap().unwrap();
    let active =
        service.subscribe("main", active_request, directory.path().to_str().unwrap(), 8).unwrap();
    std::fs::write(directory.path().join("changed.txt"), "after unsubscribe").unwrap();
    loop {
        let event = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_ne!(event.subscription, subscription.subscription);
        if event.subscription == active.subscription {
            break;
        }
    }
    service.shutdown().unwrap();
    assert!(service.begin_subscription("main", "main").is_err());
}

#[test]
fn failed_delivery_retires_subscription_and_owner_can_subscribe_again() {
    const DELIVERY_DEADLINE: Duration = Duration::from_secs(10);
    const RETIREMENT_POLL_INTERVAL: Duration = Duration::from_millis(10);

    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let (sender, receiver) = mpsc::channel();
    let fail_next = Arc::new(AtomicBool::new(true));
    let emit_failure = Arc::clone(&fail_next);
    let service = RepositoryWatchService::new(move |event| {
        sender
            .send(event.subscription)
            .map_err(|error| Error::Ipc { detail: error.to_string() })?;
        if emit_failure.swap(false, Ordering::AcqRel) {
            return Err(Error::Ipc { detail: "injected delivery failure".to_string() });
        }
        Ok(())
    });
    service.reset_owner("main", "main").unwrap();
    let request = service.begin_subscription("main", "main").unwrap().unwrap();
    let failed = service.subscribe("main", request, directory.path().to_str().unwrap(), 1).unwrap();
    std::fs::write(directory.path().join("changed.txt"), "first change").unwrap();
    assert_eq!(receiver.recv_timeout(DELIVERY_DEADLINE).unwrap(), failed.subscription);

    let deadline = Instant::now() + DELIVERY_DEADLINE;
    while service.active_subscription_count().unwrap() != 0 {
        assert!(Instant::now() < deadline, "failed subscription remained registered");
        std::thread::sleep(RETIREMENT_POLL_INTERVAL);
    }
    assert_eq!(service.owner_count().unwrap(), 1);

    let request = service.begin_subscription("main", "main").unwrap().unwrap();
    let recovered =
        service.subscribe("main", request, directory.path().to_str().unwrap(), 2).unwrap();
    assert_ne!(recovered.subscription, failed.subscription);
    std::fs::write(directory.path().join("changed.txt"), "second change").unwrap();
    assert_eq!(receiver.recv_timeout(DELIVERY_DEADLINE).unwrap(), recovered.subscription);
    service.shutdown().unwrap();
}

#[test]
fn poisoned_ref_change_lock_emits_terminal_error_and_retires_subscription() {
    const RETIREMENT_POLL_INTERVAL: Duration = Duration::from_millis(10);

    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(
        workspace_runtime::repository_watch::WatchProfile::Remote,
        move |event| sender.send(event).map_err(|error| Error::Ipc { detail: error.to_string() }),
    );
    service.reset_owner("main", "main").unwrap();
    let request = service.begin_subscription("main", "main").unwrap().unwrap();
    let failed = service.subscribe("main", request, directory.path().to_str().unwrap(), 1).unwrap();
    let ref_changes = service.ref_changes_for_test(failed.subscription).unwrap();
    let poisoning = std::thread::spawn(move || {
        let _guard = ref_changes.lock().unwrap();
        panic!("poison ref-change lock");
    });
    assert!(poisoning.join().is_err());

    let head_path = directory.path().join(".git/HEAD");
    let head = std::fs::read(&head_path).unwrap();
    std::fs::write(&head_path, &head).unwrap();
    let terminal_deadline = Instant::now() + WATCH_EVENT_DEADLINE;
    let terminal = loop {
        let remaining = terminal_deadline.checked_duration_since(Instant::now()).unwrap();
        let event = receiver.recv_timeout(remaining).unwrap();
        if event.error.is_some() {
            break event;
        }
    };
    assert_eq!(terminal.subscription, failed.subscription);
    assert!(terminal.error.as_deref().unwrap().contains("ref-change lock poisoned"));

    let deadline = Instant::now() + WATCH_EVENT_DEADLINE;
    while service.active_subscription_count().unwrap() != 0 {
        assert!(Instant::now() < deadline, "poisoned subscription remained registered");
        std::thread::sleep(RETIREMENT_POLL_INTERVAL);
    }
    assert_eq!(service.owner_count().unwrap(), 1);

    let request = service.begin_subscription("main", "main").unwrap().unwrap();
    let recovered =
        service.subscribe("main", request, directory.path().to_str().unwrap(), 2).unwrap();
    assert_ne!(recovered.subscription, failed.subscription);
    std::fs::write(&head_path, &head).unwrap();
    let event = receiver.recv_timeout(WATCH_EVENT_DEADLINE).unwrap();
    assert_eq!(event.subscription, recovered.subscription);
    assert!(event.error.is_none());
    service.shutdown().unwrap();
}

#[test]
fn failed_delivery_reports_the_worker_error() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "repository_watch::failed_delivery_retires_subscription_and_owner_can_subscribe_again",
            "--nocapture",
        ])
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("injected delivery failure"),
        "failed watch worker error was not reported: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn dropping_service_stops_active_worker_and_releases_callback() {
    const WORKER_EXIT_DEADLINE: Duration = Duration::from_secs(2);

    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let (sender, receiver) = mpsc::channel::<()>();
    let service = RepositoryWatchService::new(move |_| {
        let _ = &sender;
        Ok(())
    });
    service.reset_owner("main", "main").unwrap();
    let request = service.begin_subscription("main", "main").unwrap().unwrap();
    let subscription =
        service.subscribe("main", request, directory.path().to_str().unwrap(), 1).unwrap();
    assert!(subscription.watched_directories > 0);

    drop(service);

    assert!(matches!(
        receiver.recv_timeout(WORKER_EXIT_DEADLINE),
        Err(mpsc::RecvTimeoutError::Disconnected)
    ));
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
        let request = service.begin_subscription("main", "main").unwrap().unwrap();
        service.subscribe("main", request, directory.path().to_str().unwrap(), generation).unwrap();
    }
    let released = service.release_window("main").unwrap();
    assert_eq!(released, 1);
    assert_eq!(service.owner_count().unwrap(), 0);
    assert!(service.begin_subscription("main", "main").unwrap().is_none());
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
    let first = service.begin_subscription("main", "main").unwrap().unwrap();
    let previous = service.subscribe("main", first, directory.path().to_str().unwrap(), 1).unwrap();
    let stale = service.begin_subscription("main", "main").unwrap().unwrap();
    let latest = service.begin_subscription("main", "main").unwrap().unwrap();
    let active = service.subscribe("main", latest, directory.path().to_str().unwrap(), 3).unwrap();
    assert!(service.subscribe("main", stale, directory.path().to_str().unwrap(), 2).is_err());
    service.unsubscribe("main", "main", previous.subscription).unwrap();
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
    let before_close = service.begin_subscription("main", "main").unwrap().unwrap();
    service.release_window("main").unwrap();
    assert!(
        service.subscribe("main", before_close, directory.path().to_str().unwrap(), 1).is_err()
    );
    assert!(service.begin_subscription("main", "main").unwrap().is_none());
    service.reset_owner("main", "main").unwrap();
    let before_reload = service.begin_subscription("main", "main").unwrap().unwrap();
    service.reset_owner("main", "main").unwrap();
    assert!(
        service.subscribe("main", before_reload, directory.path().to_str().unwrap(), 2).is_err()
    );
    let current = service.begin_subscription("main", "main").unwrap().unwrap();
    service.subscribe("main", current, directory.path().to_str().unwrap(), 3).unwrap();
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
    let request = service.begin_subscription("other", "other").unwrap().unwrap();
    let active =
        service.subscribe("other", request, directory.path().to_str().unwrap(), 4).unwrap();
    service.unsubscribe("main", "main", active.subscription).unwrap();
    let released = service.release_window("main").unwrap();
    assert_eq!(released, 1, "releasing one window must not release the other window's owner");
    assert_eq!(service.owner_count().unwrap(), 1);
    while receiver.try_recv().is_ok() {}
    std::fs::write(directory.path().join("other.txt"), "other watcher").unwrap();
    let event = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(event.subscription, active.subscription);
    service.shutdown().unwrap();
}

#[test]
fn foreign_window_cannot_replace_or_unsubscribe_a_known_tab_watch() {
    const OWNER_WINDOW: &str = "owner-window";
    const FOREIGN_WINDOW: &str = "foreign-window";
    const TAB_ID: &str = "shared-tab";

    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let service = RepositoryWatchService::new(|_| Ok(()));
    service.reset_owner(OWNER_WINDOW, TAB_ID).unwrap();
    let request = service.begin_subscription(OWNER_WINDOW, TAB_ID).unwrap().unwrap();
    let active =
        service.subscribe(OWNER_WINDOW, request, directory.path().to_str().unwrap(), 1).unwrap();

    assert!(service.begin_subscription(FOREIGN_WINDOW, TAB_ID).is_err());
    let request = service.begin_subscription(OWNER_WINDOW, TAB_ID).unwrap().unwrap();
    assert!(
        service.subscribe(FOREIGN_WINDOW, request, directory.path().to_str().unwrap(), 2).is_err()
    );
    assert!(service.unsubscribe(FOREIGN_WINDOW, TAB_ID, active.subscription).is_err());
    assert!(service.reset_owner(FOREIGN_WINDOW, TAB_ID).is_err());
    assert_eq!(service.active_subscription_count().unwrap(), 1);
    assert_eq!(service.owner_count().unwrap(), 1);

    service.unsubscribe(OWNER_WINDOW, TAB_ID, active.subscription).unwrap();
    assert_eq!(service.active_subscription_count().unwrap(), 0);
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
    let request_a = service.begin_subscription("main", "tab-a").unwrap().unwrap();
    let tab_a =
        service.subscribe("main", request_a, directory.path().to_str().unwrap(), 1).unwrap();
    service.reset_owner("main", "tab-b").unwrap();
    let request_b = service.begin_subscription("main", "tab-b").unwrap().unwrap();
    let tab_b =
        service.subscribe("main", request_b, directory.path().to_str().unwrap(), 2).unwrap();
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
    let request_a = service.begin_subscription("main", "tab-a").unwrap().unwrap();
    let tab_a =
        service.subscribe("main", request_a, directory.path().to_str().unwrap(), 1).unwrap();
    service.reset_owner("main", "tab-b").unwrap();
    let request_b = service.begin_subscription("main", "tab-b").unwrap().unwrap();
    service.subscribe("main", request_b, directory.path().to_str().unwrap(), 2).unwrap();
    let expected_active_subscriptions = 2;
    assert_eq!(service.active_subscription_count().unwrap(), expected_active_subscriptions);
    assert!(service.unsubscribe("main", "tab-a", tab_a.subscription).is_ok());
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
    let request_a = service.begin_subscription("main", "tab-a").unwrap().unwrap();
    let tab_a =
        service.subscribe("main", request_a, directory.path().to_str().unwrap(), 1).unwrap();
    service.reset_owner("main", "tab-b").unwrap();
    let request_b = service.begin_subscription("main", "tab-b").unwrap().unwrap();
    let tab_b =
        service.subscribe("main", request_b, directory.path().to_str().unwrap(), 2).unwrap();
    service.unsubscribe("main", "tab-a", tab_a.subscription).unwrap();
    let remaining_after_removing_tab_a = 1;
    assert_eq!(service.active_subscription_count().unwrap(), remaining_after_removing_tab_a);
    assert!(service.unsubscribe("main", "tab-b", tab_b.subscription).is_ok());
    let remaining_after_removing_tab_b = 0;
    assert_eq!(service.active_subscription_count().unwrap(), remaining_after_removing_tab_b);
    service.shutdown().unwrap();
}

#[test]
fn malformed_or_over_long_tab_id_is_refused() {
    let service = RepositoryWatchService::new(|_| Ok(()));
    let over_long_tab_id = "x".repeat(200);
    assert!(service.reset_owner("main", &over_long_tab_id).is_err());
    assert!(service.begin_subscription("main", &over_long_tab_id).is_err());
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
        let request = service.begin_subscription("main", &tab).unwrap().unwrap();
        let subscription =
            service.subscribe("main", request, directory.path().to_str().unwrap(), 1).unwrap();
        service.unsubscribe("main", &tab, subscription.subscription).unwrap();
        assert!(service.owner_count().unwrap() <= MAX_SUBSCRIPTIONS);
    }
    assert_eq!(service.owner_count().unwrap(), 0, "closing a tab must retire its owner entry");

    service.reset_owner("main", "tab-final").unwrap();
    let request = service.begin_subscription("main", "tab-final").unwrap().unwrap();
    service.subscribe("main", request, directory.path().to_str().unwrap(), 2).unwrap();
    assert_eq!(service.active_subscription_count().unwrap(), 1);
    service.shutdown().unwrap();
}

#[test]
fn an_idle_owner_is_evicted_before_a_live_one_when_capacity_is_reached() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let service = RepositoryWatchService::new(|_| Ok(()));
    service.reset_owner("main", "tab-live").unwrap();
    let request = service.begin_subscription("main", "tab-live").unwrap().unwrap();
    let live = service.subscribe("main", request, directory.path().to_str().unwrap(), 1).unwrap();

    let idle = MAX_SUBSCRIPTIONS + 4;
    assert!(idle > MAX_SUBSCRIPTIONS, "the idle loop must exceed the owner capacity");
    for index in 0..idle {
        service.reset_owner("main", &format!("tab-idle-{index}")).unwrap();
    }
    assert_eq!(service.owner_count().unwrap(), MAX_SUBSCRIPTIONS);
    assert_eq!(service.active_subscription_count().unwrap(), 1);
    service.unsubscribe("main", "tab-live", live.subscription).unwrap();
    assert_eq!(service.active_subscription_count().unwrap(), 0);
    service.shutdown().unwrap();
}

#[test]
fn remote_profile_emits_native_ref_invalidation_and_releases_ownership() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("remote-session", "remote-grant").unwrap();
    let request = service.begin_subscription("remote-session", "remote-grant").unwrap().unwrap();
    let subscription = service
        .subscribe("remote-session", request, directory.path().to_str().unwrap(), 11)
        .unwrap();
    std::fs::write(directory.path().join(".git/refs/heads/burst-marker"), b"marker").unwrap();
    let event = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(event.subscription, subscription.subscription);
    assert_eq!(event.generation, 11);
    assert!(event.sequence > 0);
    assert_eq!(service.release_window("remote-session").unwrap(), 1);
    assert_eq!(service.active_subscription_count().unwrap(), 0);
    assert_eq!(service.owner_count().unwrap(), 0);
}

#[test]
fn remote_profile_delivers_unclassified_native_invalidation() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("remote-session", "remote-grant").unwrap();
    let request = service.begin_subscription("remote-session", "remote-grant").unwrap().unwrap();
    let subscription = service
        .subscribe("remote-session", request, directory.path().to_str().unwrap(), 11)
        .unwrap();
    std::fs::write(directory.path().join(".git/packed-refs"), b"# pack-refs with: peeled\n")
        .unwrap();
    let event = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(event.subscription, subscription.subscription);
    assert_eq!(event.generation, 11);
    assert!(event.sequence > 0);
    assert!(event.ref_changes.is_none());
    assert_eq!(service.release_window("remote-session").unwrap(), 1);
    assert_eq!(service.active_subscription_count().unwrap(), 0);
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
fn simulated_writes_spaced_past_remote_settle_each_flush() {
    const WRITE_COUNT: u64 = 100;
    const WRITE_SPACING_MS: u64 = 10;
    const REMOTE_SETTLE: Duration = Duration::from_millis(5);
    const REMOTE_MAX_WINDOW: Duration = Duration::from_millis(25);
    let writes: Vec<_> = (0..WRITE_COUNT).map(|index| index * WRITE_SPACING_MS).collect();
    assert_eq!(writes.len(), WRITE_COUNT as usize);
    let flushes = simulate_flushes(&writes, REMOTE_SETTLE, REMOTE_MAX_WINDOW);
    assert_eq!(flushes.len(), WRITE_COUNT as usize);
}

// NGG-302: first fast-forward publication creates ngg-rebase-recoveries/
// ngg-rebase-sequencers directly under the watched gitdir; the remote
// profile must treat that folder churn like objects/logs, not new topology.

fn recover_event(
    receiver: &mpsc::Receiver<workspace_runtime::repository_watch::RepositoryWatchEvent>,
) -> workspace_runtime::repository_watch::RepositoryWatchEvent {
    receiver.recv_timeout(WATCH_EVENT_DEADLINE).unwrap()
}

fn recover_topology_event(
    receiver: &mpsc::Receiver<workspace_runtime::repository_watch::RepositoryWatchEvent>,
) -> (workspace_runtime::repository_watch::RepositoryWatchEvent, usize) {
    let deadline = Instant::now() + WATCH_EVENT_DEADLINE;
    let mut observed_events = 0;
    loop {
        let remaining = deadline.checked_duration_since(Instant::now()).unwrap();
        let event = receiver.recv_timeout(remaining).unwrap();
        observed_events += 1;
        if event.error.as_deref() == Some(TOPOLOGY_RESYNC_MESSAGE) {
            return (event, observed_events);
        }
    }
}

#[test]
fn remote_profile_treats_rebase_recovery_metadata_like_objects_and_logs() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let repo_path = directory.path().to_str().unwrap();
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("recovery-session", "recovery-grant").unwrap();
    let request =
        service.begin_subscription("recovery-session", "recovery-grant").unwrap().unwrap();
    let subscription = service.subscribe("recovery-session", request, repo_path, 1).unwrap();

    let roots = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    let expected_roots = 2;
    assert_eq!(roots.len(), expected_roots, "single main worktree recovery/sequencer roots");
    for root in &roots {
        assert!(!root.exists(), "recovery roots must not exist before the first fast-forward");
    }
    for root in &roots {
        std::fs::create_dir_all(root).unwrap();
        std::fs::write(root.join("entry.json"), b"{}").unwrap();
    }
    let event = recover_event(&receiver);
    assert_eq!(event.subscription, subscription.subscription);
    assert!(event.error.is_none(), "recovery metadata churn must not force a topology resync");
    service.shutdown().unwrap();
}

#[test]
fn remote_profile_flags_a_recovery_prefix_sibling_as_topology_change() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let repo_path = directory.path().to_str().unwrap();
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("sibling-session", "sibling-grant").unwrap();
    let request = service.begin_subscription("sibling-session", "sibling-grant").unwrap().unwrap();
    service.subscribe("sibling-session", request, repo_path, 1).unwrap();

    let roots = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    let recovery_root = &roots[0];
    let sibling_name = format!("{}-sibling", recovery_root.file_name().unwrap().to_str().unwrap());
    let sibling = recovery_root.with_file_name(sibling_name);
    std::fs::create_dir_all(&sibling).unwrap();

    let (event, _) = recover_topology_event(&receiver);
    assert_eq!(
        event.error.as_deref(),
        Some(TOPOLOGY_RESYNC_MESSAGE),
        "a same-prefix sibling directory must not be exempted"
    );
    service.shutdown().unwrap();
}

#[test]
fn remote_profile_flags_an_unknown_metadata_directory_as_topology_change() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let repo_path = directory.path().to_str().unwrap();
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("unknown-session", "unknown-grant").unwrap();
    let request = service.begin_subscription("unknown-session", "unknown-grant").unwrap().unwrap();
    service.subscribe("unknown-session", request, repo_path, 1).unwrap();

    let common = git_engine::repository_identity(repo_path).unwrap();
    std::fs::create_dir_all(common.join("ngg-unknown-metadata")).unwrap();

    let (event, _) = recover_topology_event(&receiver);
    assert_eq!(
        event.error.as_deref(),
        Some(TOPOLOGY_RESYNC_MESSAGE),
        "an unrecognized gitdir child must force a topology resync"
    );
    service.shutdown().unwrap();
}

#[test]
fn remote_profile_flags_a_new_refs_heads_namespace_folder_as_topology_change() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    git(
        directory.path(),
        &[
            "-c",
            "user.name=Test Author",
            "-c",
            "user.email=author@example.test",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    );
    let repo_path = directory.path().to_str().unwrap();
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("refs-session", "refs-grant").unwrap();
    let request = service.begin_subscription("refs-session", "refs-grant").unwrap().unwrap();
    service.subscribe("refs-session", request, repo_path, 1).unwrap();

    let common = git_engine::repository_identity(repo_path).unwrap();
    std::fs::create_dir_all(common.join("refs").join("heads").join("nested-namespace")).unwrap();

    let (event, _) = recover_topology_event(&receiver);
    assert_eq!(
        event.error.as_deref(),
        Some(TOPOLOGY_RESYNC_MESSAGE),
        "a new refs/heads namespace folder is real topology"
    );
    service.shutdown().unwrap();
}

#[test]
fn remote_profile_flags_a_new_linked_worktree_as_topology_change() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    git(
        directory.path(),
        &[
            "-c",
            "user.name=Test Author",
            "-c",
            "user.email=author@example.test",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    );
    let repo_path = directory.path().to_str().unwrap();
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("worktree-session", "worktree-grant").unwrap();
    let request =
        service.begin_subscription("worktree-session", "worktree-grant").unwrap().unwrap();
    service.subscribe("worktree-session", request, repo_path, 1).unwrap();

    let linked_directory = tempfile::tempdir_in(directory.path().parent().unwrap()).unwrap();
    let linked = linked_directory.path().join("linked-worktree");
    git(directory.path(), &["worktree", "add", "-b", "linked-branch", linked.to_str().unwrap()]);

    let (event, observed_events) = recover_topology_event(&receiver);
    assert!(observed_events > 0, "the watch must deliver an event");
    assert_eq!(
        event.error.as_deref(),
        Some(TOPOLOGY_RESYNC_MESSAGE),
        "a genuinely new linked worktree is real topology"
    );
    service.shutdown().unwrap();
}

#[test]
fn remote_profile_flags_a_new_worktree_directory_as_topology_change() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    git(
        directory.path(),
        &[
            "-c",
            "user.name=Test Author",
            "-c",
            "user.email=author@example.test",
            "commit",
            "--allow-empty",
            "-m",
            "initial",
        ],
    );
    let repo_path = directory.path().to_str().unwrap();
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("plain-dir-session", "plain-dir-grant").unwrap();
    let request =
        service.begin_subscription("plain-dir-session", "plain-dir-grant").unwrap().unwrap();
    service.subscribe("plain-dir-session", request, repo_path, 1).unwrap();

    std::fs::create_dir_all(directory.path().join("ordinary-folder")).unwrap();

    let (event, _) = recover_topology_event(&receiver);
    assert_eq!(
        event.error.as_deref(),
        Some(TOPOLOGY_RESYNC_MESSAGE),
        "a new worktree directory must force a topology resync"
    );
    service.shutdown().unwrap();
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

#[derive(Default)]
struct RefusingCredentials;
impl CredentialSource for RefusingCredentials {
    fn credential(&self, request: &CredentialRequest) -> EngineResult<GitCredential> {
        Err(Error::MissingCredential { host: request.remote().host().into(), username: None })
    }
}

const RECOVERY_SIBLING_NAME: &str = "unrelated-namespace";
const RECOVERY_SENTINEL_FILE: &str = "sentinel.txt";
const RECOVERY_SENTINEL_CONTENT: &str = "external sentinel\n";

fn init_producer_consumer(scratch: &Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let producer = scratch.join("producer");
    let consumer = scratch.join("consumer");
    std::fs::create_dir_all(&producer).unwrap();
    git(&producer, &["init"]);
    std::fs::write(producer.join("file.txt"), "initial\n").unwrap();
    git(&producer, &["add", "file.txt"]);
    git(
        &producer,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-m",
            "initial",
        ],
    );
    let clone = Command::new("git")
        .args(["clone", producer.to_str().unwrap(), consumer.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(clone.status.success(), "{}", String::from_utf8_lossy(&clone.stderr));
    (producer, consumer)
}

// NGG-302: the first fast-forward pull mints refs/ngg/rebase ancestors under
// the common gitdir; the remote watcher must recover into that namespace
// without losing the ability to flag a genuinely unrelated sibling.
#[test]
fn native_watcher_recovers_the_ref_namespace_minted_by_the_first_fast_forward_pull() {
    use workspace_runtime::repository_watch::WatchProfile;
    const ADVANCED_CONTENT: &str = "advanced\n";
    let scratch = tempfile::tempdir().unwrap();
    let (producer, consumer) = init_producer_consumer(scratch.path());
    let repo_path = consumer.to_str().unwrap();

    let ref_root = git_engine::repository_recovery_ref_watch_root(repo_path).unwrap();
    let ref_parent = ref_root.parent().unwrap().to_path_buf();
    assert!(!ref_root.exists(), "the ref namespace must not exist before the first fast-forward");
    assert!(
        !ref_parent.exists(),
        "the ref root's parent must not exist before the first fast-forward"
    );
    let metadata_roots_before = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    let expected_metadata_roots = 2;
    assert_eq!(metadata_roots_before.len(), expected_metadata_roots);
    for root in &metadata_roots_before {
        assert!(!root.exists(), "{root:?} must not exist before the first fast-forward");
    }

    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("recovery-ref-session", "recovery-ref-grant").unwrap();
    let request =
        service.begin_subscription("recovery-ref-session", "recovery-ref-grant").unwrap().unwrap();
    service.subscribe("recovery-ref-session", request, repo_path, 1).unwrap();

    std::fs::write(producer.join("file.txt"), ADVANCED_CONTENT).unwrap();
    git(&producer, &["add", "file.txt"]);
    git(
        &producer,
        &[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.test",
            "commit",
            "-m",
            "advance",
        ],
    );

    let outcome = git_engine::pull_branch(
        repo_path,
        &PullRequest { policy: PullPolicy::FastForwardOnly },
        &RefusingCredentials,
        &|| false,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(outcome.status, shared_types::PullStatus::FastForwarded);

    let event = receiver.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(
        event.error.is_none(),
        "the first fast-forward's own ref-namespace creation must not error"
    );

    assert_eq!(
        std::fs::read_to_string(consumer.join("file.txt")).unwrap(),
        ADVANCED_CONTENT,
        "the fast-forward must actually update the worktree file"
    );
    let reopened = git2::Repository::open(&consumer).unwrap();
    assert_eq!(
        reopened.head().unwrap().target().map(|oid| oid.to_string()),
        outcome.head_oid,
        "HEAD must match the pull outcome's reported head_oid"
    );
    assert!(
        reopened.statuses(None).unwrap().is_empty(),
        "the worktree must be clean after the fast-forward"
    );

    let metadata_roots = git_engine::repository_recovery_watch_roots(repo_path).unwrap();
    assert_eq!(metadata_roots.len(), expected_metadata_roots);
    for root in &metadata_roots {
        assert!(root.exists(), "{root:?} must exist after the first fast-forward");
    }
    assert!(
        ref_root.exists(),
        "the recovery ref namespace must exist after the first fast-forward"
    );

    while let Ok(drained) = receiver.try_recv() {
        assert!(
            drained.error.is_none(),
            "draining pre-sibling events must not surface a resync error"
        );
    }
    let sibling = ref_root.parent().unwrap().join(RECOVERY_SIBLING_NAME);
    std::fs::create_dir_all(&sibling).unwrap();

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    let terminal = loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!remaining.is_zero(), "no topology-resync event arrived before the deadline");
        let event = receiver.recv_timeout(remaining).unwrap();
        if event.error.as_deref() == Some(TOPOLOGY_RESYNC_MESSAGE) {
            break event;
        }
    };
    assert!(
        terminal.error.is_some(),
        "an unknown sibling under the ref root's parent must still force a topology resync"
    );
    service.shutdown().unwrap();
}

#[cfg(unix)]
#[test]
fn native_watcher_flags_a_symlinked_recovery_ref_ancestor_as_topology_change() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let repo_path = directory.path().to_str().unwrap();

    let ref_root = git_engine::repository_recovery_ref_watch_root(repo_path).unwrap();
    let ancestor = ref_root.parent().unwrap().to_path_buf();
    assert!(
        !ancestor.exists(),
        "the ref root's ancestor must be absent before the first fast-forward"
    );

    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("symlink-session", "symlink-grant").unwrap();
    let request = service.begin_subscription("symlink-session", "symlink-grant").unwrap().unwrap();
    service.subscribe("symlink-session", request, repo_path, 1).unwrap();

    let external = tempfile::tempdir().unwrap();
    std::fs::write(external.path().join(RECOVERY_SENTINEL_FILE), RECOVERY_SENTINEL_CONTENT)
        .unwrap();
    let entries_before = read_dir_names(external.path());
    let expected_entries_before = 1;
    assert_eq!(
        entries_before.len(),
        expected_entries_before,
        "the fixture must seed exactly one entry"
    );
    std::os::unix::fs::symlink(external.path(), &ancestor).unwrap();

    let (event, _) = recover_topology_event(&receiver);
    assert!(
        event.error.as_deref() == Some(TOPOLOGY_RESYNC_MESSAGE),
        "a symlinked recovery-ref ancestor must force a topology resync"
    );

    assert_eq!(
        std::fs::read_to_string(external.path().join(RECOVERY_SENTINEL_FILE)).unwrap(),
        RECOVERY_SENTINEL_CONTENT,
        "the external symlink target must be untouched"
    );
    let entries_after = read_dir_names(external.path());
    assert_eq!(entries_after, entries_before, "the external directory must gain no extra entries");
    service.shutdown().unwrap();
}

fn read_dir_names(directory: &Path) -> std::collections::HashSet<std::ffi::OsString> {
    std::fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().file_name()).collect()
}

#[cfg(unix)]
#[test]
fn native_watcher_refuses_a_preexisting_symlinked_recovery_ref_ancestor() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    let repo_path = directory.path().to_str().unwrap();

    let ref_root = git_engine::repository_recovery_ref_watch_root(repo_path).unwrap();
    let ancestor = ref_root.parent().unwrap().to_path_buf();
    let external = tempfile::tempdir().unwrap();
    std::fs::write(external.path().join(RECOVERY_SENTINEL_FILE), RECOVERY_SENTINEL_CONTENT)
        .unwrap();
    std::os::unix::fs::symlink(external.path(), &ancestor).unwrap();

    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, |_| Ok(()));
    service.reset_owner("preexisting-symlink-session", "preexisting-symlink-grant").unwrap();
    let request = service
        .begin_subscription("preexisting-symlink-session", "preexisting-symlink-grant")
        .unwrap()
        .unwrap();
    let outcome = service.subscribe("preexisting-symlink-session", request, repo_path, 1);
    assert!(
        outcome.is_err(),
        "a preexisting symlinked ancestor must refuse the subscription up front"
    );
    service.shutdown().unwrap();
}

#[test]
fn subscription_dto_reports_the_actual_watched_population_and_releases_capacity() {
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    for child in ["alpha", "beta", "gamma"] {
        std::fs::create_dir_all(directory.path().join(child)).unwrap();
    }
    let repo_path = directory.path().to_str().unwrap();
    let expected_directories = git_engine::repository_watch_paths(repo_path).unwrap().len();
    assert!(expected_directories >= 4, "the fixture must populate more than the bare gitdir");

    let service = RepositoryWatchService::new(|_| Ok(()));
    let subscribers = MAX_SUBSCRIPTIONS - 1;
    assert!(subscribers < MAX_SUBSCRIPTIONS, "the loop must stop short of the owner capacity");
    for index in 0..subscribers {
        let owner = format!("tab-{index}");
        service.reset_owner("main", &owner).unwrap();
        let request = service.begin_subscription("main", &owner).unwrap().unwrap();
        let subscription = service.subscribe("main", request, repo_path, 1).unwrap();
        assert_eq!(
            subscription.watched_directories as usize, expected_directories,
            "the DTO must report the actual watched population, not a reserved constant"
        );
        assert!(service.unsubscribe("main", &owner, subscription.subscription).is_ok());
    }
    assert_eq!(service.owner_count().unwrap(), 0, "each unsubscribe must release its owner slot");

    service.reset_owner("main", "tab-final").unwrap();
    let request = service.begin_subscription("main", "tab-final").unwrap().unwrap();
    let subscription = service.subscribe("main", request, repo_path, 2).unwrap();
    assert_eq!(subscription.watched_directories as usize, expected_directories);
    service.shutdown().unwrap();
}

const REMOTE_CAPACITY_FIXTURE_DIRECTORIES: usize = 400;

// NGG-302: a fixture large enough that the aggregate native-watch path
// budget binds before the per-owner subscription count does.
#[test]
fn remote_aggregate_watch_capacity_binds_before_the_owner_subscription_limit() {
    use workspace_runtime::repository_watch::WatchProfile;
    let directory = tempfile::tempdir().unwrap();
    git(directory.path(), &["init"]);
    for index in 0..REMOTE_CAPACITY_FIXTURE_DIRECTORIES {
        std::fs::create_dir_all(directory.path().join(format!("dir-{index}"))).unwrap();
    }
    let repo_path = directory.path().to_str().unwrap();
    let expected_directories = git_engine::repository_watch_paths(repo_path).unwrap().len();
    assert!(
        expected_directories > REMOTE_CAPACITY_FIXTURE_DIRECTORIES,
        "the fixture must contribute more watched directories than the bare gitdir"
    );

    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        sender.send(event).map_err(|error| shared_errors::Error::Ipc { detail: error.to_string() })
    });

    let mut admitted = Vec::new();
    let refusal = loop {
        assert!(
            admitted.len() < MAX_SUBSCRIPTIONS,
            "aggregate watch capacity must bind before the owner subscription limit"
        );
        let owner = format!("tab-{}", admitted.len());
        service.reset_owner("main", &owner).unwrap();
        let request = service.begin_subscription("main", &owner).unwrap().unwrap();
        match service.subscribe("main", request, repo_path, 1) {
            Ok(subscription) => {
                assert_eq!(
                    subscription.watched_directories as usize, expected_directories,
                    "each admitted DTO must report the actual watched population"
                );
                admitted.push((owner, subscription));
            }
            Err(error) => break error,
        }
    };
    match refusal {
        Error::Ipc { detail } => assert!(
            detail.contains("native watcher capacity"),
            "unexpected refusal detail: {detail}"
        ),
        other => panic!("expected a typed capacity refusal, got {other:?}"),
    }
    let admitted_population = admitted.len();
    assert!(admitted_population > 0, "at least one subscription must be admitted");
    assert!(
        admitted_population < MAX_SUBSCRIPTIONS,
        "the aggregate cap must bind strictly below the owner limit"
    );

    let (first_owner, first_subscription) = admitted.remove(0);
    let ref_root = git_engine::repository_recovery_ref_watch_root(repo_path).unwrap();
    std::fs::create_dir_all(&ref_root).unwrap();
    std::fs::write(ref_root.join("entry.json"), b"{}").unwrap();

    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "no event for the first admitted subscription arrived before the deadline"
        );
        let event = receiver.recv_timeout(remaining).unwrap();
        assert!(
            event.error.is_none(),
            "materializing the already-reserved ref root must not force a resync"
        );
        if event.subscription == first_subscription.subscription {
            break;
        }
    }

    let directories_after_ref_root = git_engine::repository_watch_paths(repo_path).unwrap().len();
    assert!(
        directories_after_ref_root > expected_directories,
        "materializing the ref root must grow the watched directory population"
    );

    service.unsubscribe("main", &first_owner, first_subscription.subscription).unwrap();

    assert_eq!(
        service.owner_count().unwrap(),
        admitted.len() + 1,
        "the refused owner's registration must still occupy a slot after removing the first admitted owner"
    );

    service.reset_owner("main", "tab-replacement").unwrap();
    let request = service.begin_subscription("main", "tab-replacement").unwrap().unwrap();
    let replacement = service.subscribe("main", request, repo_path, 2).unwrap();
    assert_eq!(replacement.watched_directories as usize, directories_after_ref_root);
    service.unsubscribe("main", "tab-replacement", replacement.subscription).unwrap();

    for (owner, subscription) in &admitted {
        service.unsubscribe("main", owner, subscription.subscription).unwrap();
    }
    assert_eq!(
        service.owner_count().unwrap(),
        1,
        "the refused owner's idle registration must remain until the window is released"
    );
    let released = service.release_window("main").unwrap();
    assert!(released > 0, "releasing the window must clear the refused owner's idle registration");
    assert_eq!(
        service.owner_count().unwrap(),
        0,
        "release_window must clear the refused owner's slot"
    );
    assert_eq!(service.active_subscription_count().unwrap(), 0);
    service.shutdown().unwrap();
}

fn git_output(path: &Path, args: &[&str]) -> std::process::Output {
    Command::new("git").arg("-C").arg(path).args(args).output().unwrap()
}

fn git_lines(path: &Path, args: &[&str]) -> usize {
    let output = git_output(path, args);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8_lossy(&output.stdout).lines().count()
}

#[test]
fn watch_relevance_drops_ignored_and_non_state_git_dir_paths() {
    const FORCED: [&str; 3] = ["target/tracked/source.rs", "build/x", "conflict.log"];

    let directory = tempfile::tempdir().unwrap();
    let scratch = directory.path().canonicalize().unwrap();
    let root = scratch.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init"]);
    git(&root, &["config", "user.name", "Watch Test"]);
    git(&root, &["config", "user.email", "watch@example.test"]);
    std::fs::write(root.join(".gitignore"), "*.log\ntarget/\nbuild\n").unwrap();
    for forced in FORCED {
        let path = root.join(forced);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "base\n").unwrap();
    }
    git(&root, &["add", ".gitignore"]);
    git(&root, &[&["add", "-f"][..], &FORCED[..]].concat());
    git(&root, &["commit", "-m", "base"]);
    git(&root, &["checkout", "-b", "side"]);
    std::fs::write(root.join("conflict.log"), "side\n").unwrap();
    git(&root, &["commit", "-am", "side"]);
    git(&root, &["checkout", "-"]);
    std::fs::write(root.join("conflict.log"), "main\n").unwrap();
    git(&root, &["commit", "-am", "main"]);
    assert!(!git_output(&root, &["merge", "side"]).status.success());
    assert_eq!(git_lines(&root, &["ls-files", "--", "target", "build"]), 2);
    let unmerged = git_lines(&root, &["ls-files", "-u", "--", "conflict.log"]);
    assert!(unmerged >= 2);
    assert_eq!(git_lines(&root, &["ls-files", "-s", "--", "conflict.log"]), unmerged);
    std::fs::rename(root.join("build"), scratch.join("moved-build")).unwrap();
    assert!(!root.join("build").exists());
    let git_dir = root.join(".git");
    let relevance = git_engine::repository_watch_relevance(root.to_str().unwrap()).unwrap();
    let relevant = [
        root.join("changed.txt"),
        root.join(".gitignore"),
        root.join("target"),
        root.join("target/tracked"),
        root.join("target/tracked/source.rs"),
        root.join("build"),
        root.join("conflict.log"),
        git_dir.join("HEAD"),
        git_dir.join("index"),
        git_dir.join("index.lock"),
        git_dir.join("config.lock"),
        git_dir.join("MERGE_HEAD"),
        git_dir.join("refs/heads/feature"),
        git_dir.join("worktrees/linked/HEAD"),
    ];
    let irrelevant = [
        root.join("gate.log"),
        root.join("target/build/output.o"),
        root.join("target/track"),
        root.join("target/tracked-output"),
        git_dir.join("gate.raw.log"),
        git_dir.join("gate.lock/pid"),
        git_dir.join("FETCH_HEAD"),
    ];
    let invalidates = |path: &std::path::PathBuf| {
        relevance.affects_repository(std::slice::from_ref(path)).unwrap()
    };
    let wrongly_dropped: Vec<_> = relevant.iter().filter(|path| !invalidates(path)).collect();
    let wrongly_kept: Vec<_> = irrelevant.iter().filter(|path| invalidates(path)).collect();
    let classified_relevant =
        relevant.iter().chain(&irrelevant).filter(|path| invalidates(path)).count();
    let classified_irrelevant =
        relevant.iter().chain(&irrelevant).filter(|path| !invalidates(path)).count();
    assert!(wrongly_dropped.is_empty(), "must invalidate: {wrongly_dropped:?}");
    assert!(wrongly_kept.is_empty(), "must not invalidate: {wrongly_kept:?}");
    assert!(classified_relevant > 0 && classified_irrelevant > 0);
    assert!(relevance.affects_repository(&[]).unwrap());
    assert!(relevance.affects_repository(&[irrelevant[0].clone(), relevant[0].clone()]).unwrap());
}

#[test]
fn local_watcher_stays_quiet_for_ignored_and_gate_log_writes() {
    const QUIET_WINDOW: Duration = Duration::from_millis(1_500);
    const WRITE_ROUNDS: usize = 20;
    const DELIVERY_DEADLINE: Duration = Duration::from_secs(10);

    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    git(&root, &["init"]);
    std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
    let (sender, receiver) = mpsc::channel();
    let service = RepositoryWatchService::new(move |event| {
        sender.send(event).map_err(|error| Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("main", "main").unwrap();
    let request = service.begin_subscription("main", "main").unwrap().unwrap();
    let subscription = service.subscribe("main", request, root.to_str().unwrap(), 1).unwrap();
    while receiver.recv_timeout(QUIET_WINDOW).is_ok() {}
    let noisy = [root.join("gate.log"), root.join(".git/gate.raw.log")];
    let mut writes = 0;
    for round in 0..WRITE_ROUNDS {
        for path in &noisy {
            std::fs::write(path, format!("line {round}\n")).unwrap();
            writes += 1;
        }
    }
    assert_eq!(writes, WRITE_ROUNDS * noisy.len());
    assert!(
        receiver.recv_timeout(QUIET_WINDOW).is_err(),
        "writes to ignored and non-state git-dir files invalidated the repository"
    );
    std::fs::write(root.join("tracked.txt"), "change\n").unwrap();
    let event = receiver.recv_timeout(DELIVERY_DEADLINE).unwrap();
    assert_eq!(event.subscription, subscription.subscription);
    assert!(event.error.is_none());
    service.shutdown().unwrap();
}
