use git_engine::{CredentialRequest, CredentialSource, GitCredential};
use git_fixtures::git;
use shared_errors::{Error, Result as EngineResult};
use shared_types::{PullPolicy, PullRequest};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use workspace_runtime::repository_watch::RepositoryWatchService;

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
    assert!(subscription.watched_directories >= 1);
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
    let mut delivered = receiver.recv_timeout(DELIVERY_DEADLINE).unwrap();
    while delivered == failed.subscription {
        delivered = receiver.recv_timeout(DELIVERY_DEADLINE).unwrap();
    }
    assert_eq!(delivered, recovered.subscription);
    service.shutdown().unwrap();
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

// NGG-302: first fast-forward publication creates ngg-rebase-recoveries/
// ngg-rebase-sequencers directly under the watched gitdir; the remote
// profile must treat that folder churn like objects/logs, not new topology.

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
        git_dir.join("index.lock"),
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

// GIT-74: a sustained write burst must not flush faster than the emit gap.
#[test]
fn emit_gap_remaining_holds_back_a_second_flush_until_the_gap_has_passed() {
    use workspace_runtime::repository_watch::emit_gap_remaining;
    let gap = Duration::from_millis(250);
    assert_eq!(emit_gap_remaining(None, gap), None);
    assert_eq!(
        emit_gap_remaining(Some(Duration::from_millis(100)), gap),
        Some(Duration::from_millis(150))
    );
    assert_eq!(emit_gap_remaining(Some(gap), gap), None);
}

#[tokio::test]
async fn remote_status_cycles_do_not_request_repository_reload() {
    use workspace_runtime::jobs::GitScheduler;
    use workspace_runtime::reads::{ReadOperation, ReadServices, execute_read};
    use workspace_runtime::repository_scope::{
        GrantSource, RepositoryScope, repository_identity_from_directory,
    };
    use workspace_runtime::repository_watch::WatchProfile;

    const TRACKED: &str = "tracked.txt";
    const CONTENT: &str = "unchanged\n";
    const STAT_DRIFT: Duration = Duration::from_secs(5);
    const QUIET_WINDOW: Duration = Duration::from_secs(1);
    const READ_CYCLES: usize = 3;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path();
    let repository = git2::Repository::init(path).unwrap();
    std::fs::write(path.join(TRACKED), CONTENT).unwrap();
    let mut index = repository.index().unwrap();
    index.add_path(Path::new(TRACKED)).unwrap();
    index.write().unwrap();
    let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "seed", &tree, &[]).unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("filter.slow.clean", "sleep 0.3; cat").unwrap();
    config.set_str("filter.slow.smudge", "cat").unwrap();
    std::fs::write(path.join(".gitattributes"), "*.txt filter=slow\n").unwrap();
    let tracked = std::fs::File::options().write(true).open(path.join(TRACKED)).unwrap();
    tracked.set_modified(tracked.metadata().unwrap().modified().unwrap() + STAT_DRIFT).unwrap();
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(path).unwrap();
    scope.grant_repository_identity(identity, path, GrantSource::UserDialog).unwrap();
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let (reload, reloads) = mpsc::channel();
    let service = RepositoryWatchService::with_profile(WatchProfile::Remote, move |event| {
        reload.send(event).map_err(|error| Error::Ipc { detail: error.to_string() })
    });
    service.reset_owner("main", "main").unwrap();
    let request = service.begin_subscription("main", "main").unwrap().unwrap();
    let subscription = service.subscribe("main", request, path.to_str().unwrap(), 1).unwrap();
    assert!(subscription.watched_directories > 0);
    let head_path = repository.path().join("HEAD");
    std::fs::write(&head_path, std::fs::read(&head_path).unwrap()).unwrap();
    assert_eq!(
        reloads.recv_timeout(WATCH_EVENT_DEADLINE).unwrap().subscription,
        subscription.subscription
    );
    while reloads.recv_timeout(QUIET_WINDOW).is_ok() {}
    let before = std::fs::read(repository.path().join("index")).unwrap();
    let mut completed = 0;
    for _ in 0..READ_CYCLES {
        for operation in [
            ReadOperation::Status {},
            ReadOperation::RefreshedStatus {},
            ReadOperation::BranchRefs {},
            ReadOperation::Remotes {},
            ReadOperation::Stashes {},
            ReadOperation::InProgressOperations {},
            ReadOperation::Tags {},
            ReadOperation::Worktrees {},
            ReadOperation::Submodules {},
            ReadOperation::Subtrees {},
        ] {
            execute_read(
                Arc::clone(&scope),
                &scheduler,
                ReadServices::default(),
                path.to_path_buf(),
                operation,
                None,
                git_engine::GitEnvironmentPolicy::ScrubInherited,
            )
            .await
            .unwrap();
            completed += 1;
        }
    }
    assert!(completed >= READ_CYCLES);
    assert!(matches!(reloads.recv_timeout(QUIET_WINDOW), Err(mpsc::RecvTimeoutError::Timeout)));
    assert_eq!(std::fs::read(repository.path().join("index")).unwrap(), before);
    assert!(!repository.path().join("gitvane-status-refresh").exists());
    let mut entry = index.get_path(Path::new(TRACKED), 0).unwrap();
    entry.mode = 0o100755;
    index.add(&entry).unwrap();
    index.write().unwrap();
    let changed = reloads.recv_timeout(WATCH_EVENT_DEADLINE).unwrap();
    assert_eq!(changed.subscription, subscription.subscription);
    assert!(changed.error.is_none());
    service.shutdown().unwrap();
}
