use std::any::Any;
use std::collections::HashSet;
use std::io::ErrorKind;
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Once};
use std::thread;
use std::time::Duration;

use gitvane_core::issue_trackers::{
    JiraIssueAction, PROJECT_LIST_CACHE_CAPACITY, ProjectListCache, ProjectListVersion,
    TrackerService, bindings_from_sources, branch_issue_short_name, connect_impl,
    detected_prefixes, jira_action_admitted, limit_verified_bindings, matched_projects,
    resolve_bindings,
};
use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi};
use keyring::mock::MockCredential;
use providers::issue_tracker::{TrackerClient, ValidatedTrackerConnection};
use shared_errors::{CredentialStoreUnavailableReason, Error, JobCancellationCause};
use shared_types::{
    BranchRef, RefKind, RepositoryTrackerBinding, TrackerConnection, TrackerIssueListFailure,
    TrackerSource,
};

#[path = "gitlab_token_scope_map.rs"]
mod gitlab_token_scope_map;

#[path = "live_guest_layers.rs"]
mod live_guest_layers;

static TRACKER_CREDENTIALS: Once = Once::new();
const LOCKED_CONNECTION_ID: &str = "locked-tracker";
const LOCKED_BASE_URL: &str = "https://locked.example/";
const HEALTHY_CONNECTION_ID: &str = "healthy-tracker";
const HEALTHY_BASE_URL: &str = "https://healthy.example/";
const HEALTHY_TOKEN: &[u8] = b"healthy-token";
const INDEPENDENT_FETCH_TIMEOUT: Duration = Duration::from_secs(5);
const UNVERIFIED_PREFIX_MESSAGE: &str = "issue prefix is not configured for this repository";

fn project_list_version() -> ProjectListVersion {
    ProjectListVersion::new(TrackerSource::YouTrack, "https://tracker.example/", None)
}

struct TrackerCredentialFixture;

impl CredentialBuilderApi for TrackerCredentialFixture {
    fn build(
        &self,
        _target: Option<&str>,
        _service: &str,
        user: &str,
    ) -> keyring::Result<Box<Credential>> {
        let locked = TrackerConnection {
            connection_id: LOCKED_CONNECTION_ID.to_owned(),
            base_url: LOCKED_BASE_URL.to_owned(),
            label: "Locked".to_owned(),
            source: Default::default(),
        };
        let healthy = TrackerConnection {
            connection_id: HEALTHY_CONNECTION_ID.to_owned(),
            base_url: HEALTHY_BASE_URL.to_owned(),
            label: "Healthy".to_owned(),
            source: Default::default(),
        };
        let locked_account = ValidatedTrackerConnection::new(&locked).unwrap().credential_account();
        let healthy_account =
            ValidatedTrackerConnection::new(&healthy).unwrap().credential_account();
        let credential = MockCredential::default();
        if user == locked_account {
            credential.set_error(keyring::Error::Invalid(
                "credential locked".to_owned(),
                "credential locked".to_owned(),
            ));
        } else if user == healthy_account {
            credential.set_secret(HEALTHY_TOKEN)?;
        }
        Ok(Box::new(credential))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn install_tracker_credentials() {
    TRACKER_CREDENTIALS.call_once(|| {
        keyring::set_default_credential_builder(Box::new(TrackerCredentialFixture));
    });
}

#[tokio::test]
async fn origin_change_rejects_without_verifying_the_new_origin() {
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let existing = TrackerConnection {
        connection_id: "work".to_string(),
        base_url: "https://tracker.example/".to_string(),
        label: "Work".to_string(),
        source: Default::default(),
    };
    store::put_tracker_connection(&store, &existing).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let (stop_sender, stop_receiver) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut accepted = 0;
        while stop_receiver.try_recv().is_err() {
            match listener.accept() {
                Ok((socket, _)) => {
                    accepted += 1;
                    drop(socket);
                }
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("listener failed: {error}"),
            }
        }
        accepted
    });
    let changed = TrackerConnection { base_url: format!("https://{address}/"), ..existing };
    let result = connect_impl(&TrackerService::new(store), changed, "secret".to_string()).await;
    stop_sender.send(()).unwrap();
    let accepted = server.join().unwrap();
    assert!(matches!(
        result,
        Err(Error::Validation { reason })
            if reason == "remove the connection before changing its base URL"
    ));
    assert_eq!(accepted, 0);
}

#[test]
fn detects_project_keys_in_branches_and_commit_subjects() {
    let subjects = ["feature/ngg-978-issues", "fix NGG-973 and ABC_2-42", "not A-0suffix"];
    let found = detected_prefixes(subjects);
    assert!(subjects.len() >= 2);
    assert_eq!(found, vec!["NGG".to_owned(), "ABC_2".to_owned()]);
}

#[test]
fn issue_prefix_detection_bounds_scanned_text_and_retained_candidates() {
    let candidates: Vec<_> = (0..=gitvane_core::issue_trackers::MAX_DETECTED_ISSUE_PREFIXES)
        .map(|index| format!("P{index}-1"))
        .collect();
    assert!(candidates.len() > gitvane_core::issue_trackers::MAX_DETECTED_ISSUE_PREFIXES);
    let ranked = detected_prefixes(candidates.iter().map(String::as_str));
    assert_eq!(ranked.len(), gitvane_core::issue_trackers::MAX_DETECTED_ISSUE_PREFIXES);

    let repeated_issue = "HOT-1 "
        .repeat(gitvane_core::issue_trackers::MAX_ISSUE_PREFIX_SCAN_BYTES / "HOT-1 ".len() + 1);
    let late_issue = "LATE-1";
    assert!(repeated_issue.len() > gitvane_core::issue_trackers::MAX_ISSUE_PREFIX_SCAN_BYTES);
    assert_eq!(detected_prefixes([repeated_issue.as_str(), late_issue]), vec!["HOT"]);
}

#[test]
fn detects_project_keys_in_branch_refs_without_tag_refs() {
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let commit_id = repo
        .commit(Some("refs/heads/main"), &signature, &signature, "Routine change", &tree, &[])
        .unwrap();
    repo.set_head("refs/heads/main").unwrap();
    repo.reference("refs/heads/feature/NGG-978", commit_id, false, "fixture").unwrap();
    repo.tag_lightweight(
        "release/OTHER-123",
        repo.find_commit(commit_id).unwrap().as_object(),
        false,
    )
    .unwrap();
    let store = store::open_app_sql_store(root.path()).unwrap();
    store::put_tracker_connection(
        &store,
        &TrackerConnection {
            connection_id: "work".to_owned(),
            base_url: "https://tracker.example/".to_owned(),
            label: "Work".to_owned(),
            source: Default::default(),
        },
    )
    .unwrap();
    let bindings = bindings_of(&store, root.path().to_str().unwrap());
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].prefixes, vec!["NGG".to_owned()]);
}

#[test]
fn issue_prefix_discovery_stops_at_the_bounded_branch_ref_window() {
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let commit_id = repo
        .commit(Some("refs/heads/main"), &signature, &signature, "Routine change", &tree, &[])
        .unwrap();
    repo.set_head("refs/heads/main").unwrap();
    for index in 0..gitvane_core::issue_trackers::MAX_ISSUE_PREFIX_REFS {
        repo.reference(&format!("refs/heads/feature/HOT-1-{index}"), commit_id, false, "fixture")
            .unwrap();
    }
    repo.reference("refs/heads/zzzz-NGG-1", commit_id, false, "fixture").unwrap();
    let reference_population = repo.references().unwrap().count();
    assert!(reference_population >= gitvane_core::issue_trackers::MAX_ISSUE_PREFIX_REFS + 2);
    drop(tree);
    drop(repo);

    let store = store::open_app_sql_store(root.path()).unwrap();
    store::put_tracker_connection(
        &store,
        &TrackerConnection {
            connection_id: "work".to_owned(),
            base_url: "https://tracker.example/".to_owned(),
            label: "Work".to_owned(),
            source: Default::default(),
        },
    )
    .unwrap();
    let bindings = bindings_of(&store, root.path().to_str().unwrap());
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].prefixes, vec!["HOT".to_owned()]);
    assert!(!bindings.iter().any(|binding| binding.prefixes.iter().any(|prefix| prefix == "NGG")));
}

#[test]
fn connected_tracker_resolves_detected_keys_without_persisted_mapping() {
    let connections = vec![TrackerConnection {
        connection_id: "work".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Work".to_owned(),
        source: Default::default(),
    }];
    let detected = vec!["NGG".to_owned()];
    assert!(!connections.is_empty());
    let bindings = resolve_bindings("/repo", Vec::new(), &connections, &detected);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].prefixes, detected);
}

#[test]
fn explicit_owner_keeps_its_prefix_and_adds_unclaimed_detection() {
    let connections = vec![TrackerConnection {
        connection_id: "work".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Work".to_owned(),
        source: Default::default(),
    }];
    let override_binding = RepositoryTrackerBinding {
        repository_path: "/repo".to_owned(),
        connection_id: "work".to_owned(),
        prefixes: vec!["NGG".to_owned()],
    };
    assert!(!connections.is_empty());
    let bindings = resolve_bindings(
        "/repo",
        vec![override_binding.clone()],
        &connections,
        &["NGG".to_owned(), "OTHER".to_owned()],
    );
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].prefixes, vec!["NGG".to_owned(), "OTHER".to_owned()]);
    assert_eq!(bindings[0].connection_id, override_binding.connection_id);
}

#[test]
fn manual_old_binding_keeps_new_detected_project_on_the_same_connection() {
    let connections = vec![TrackerConnection {
        connection_id: "work".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Work".to_owned(),
        source: Default::default(),
    }];
    let manual = RepositoryTrackerBinding {
        repository_path: "/repo".to_owned(),
        connection_id: "work".to_owned(),
        prefixes: vec!["OLD".to_owned()],
    };
    let detected = detected_prefixes(["feature/NGG-978"]);
    let bindings = resolve_bindings("/repo", vec![manual], &connections, &detected);
    assert_eq!(detected, vec!["NGG".to_owned()]);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].prefixes, vec!["OLD".to_owned(), "NGG".to_owned()]);
    let branch = BranchRef {
        name: "team/fork/issue/NGG-978-fix".to_owned(),
        full_name: "refs/remotes/team/fork/issue/NGG-978-fix".to_owned(),
        kind: RefKind::RemoteBranch,
        remote_name: Some("team/fork".to_owned()),
        target_sha: "sha".to_owned(),
        is_head: false,
        upstream: None,
        ahead: 0,
        behind: 0,
    };
    assert_eq!(branch_issue_short_name(&branch), Some("issue/NGG-978-fix"));
    assert_eq!(detected_prefixes(branch_issue_short_name(&branch)), vec!["NGG".to_owned()]);
    let mismatched = BranchRef { remote_name: Some("other".to_owned()), ..branch };
    assert_eq!(branch_issue_short_name(&mismatched), None);
}

#[test]
fn detected_project_is_considered_on_each_connected_tracker() {
    let connections = ["first", "second"].map(|id| TrackerConnection {
        connection_id: id.to_owned(),
        base_url: format!("https://{id}.example/"),
        label: id.to_owned(),
        source: Default::default(),
    });
    let bindings = resolve_bindings("/repo", Vec::new(), &connections, &["NGG".to_owned()]);
    assert_eq!(connections.len(), 2);
    assert_eq!(bindings.len(), 2);
    assert!(
        bindings.iter().all(|binding| binding.prefixes.len() == 1 && binding.prefixes[0] == "NGG")
    );
}

#[test]
fn detects_project_only_in_the_four_thousandth_commit() {
    const HISTORY_LENGTH: usize = 4_100;
    const ISSUE_COMMIT_AGE: usize = 4_000;
    let root = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(root.path()).unwrap();
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let mut parent = None;
    for index in 0..HISTORY_LENGTH {
        let parents: Vec<_> = parent.iter().map(|id| repo.find_commit(*id).unwrap()).collect();
        let references: Vec<_> = parents.iter().collect();
        let subject = if index == HISTORY_LENGTH - ISSUE_COMMIT_AGE {
            "Fix NGG-978"
        } else {
            "Routine change"
        };
        parent = Some(
            repo.commit(
                Some("refs/heads/main"),
                &signature,
                &signature,
                subject,
                &tree,
                &references,
            )
            .unwrap(),
        );
    }
    repo.set_head("refs/heads/main").unwrap();
    let store = store::open_app_sql_store(root.path()).unwrap();
    let connection = TrackerConnection {
        connection_id: "work".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Work".to_owned(),
        source: Default::default(),
    };
    store::put_tracker_connection(&store, &connection).unwrap();
    let bindings = bindings_of(&store, root.path().to_str().unwrap());
    assert_eq!(HISTORY_LENGTH, 4_100);
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].prefixes, vec!["NGG".to_owned()]);
}

#[test]
fn intersects_before_limiting_and_ranks_matched_projects_by_occurrence() {
    let mut subjects: Vec<String> = (0..16).map(|index| format!("A{index}-1")).collect();
    subjects.extend(["NGG-1", "NGG-2", "NGG-3"].map(str::to_owned));
    let ranked = detected_prefixes(subjects.iter().map(String::as_str));
    assert_eq!(ranked.len(), 17);
    let projects = HashSet::from(["NGG".to_owned()]);
    assert_eq!(matched_projects(ranked, &projects), vec!["NGG".to_owned()]);
}

#[test]
fn verified_prefixes_keep_frequent_issue_chips_with_sixteen_unrelated_keys() {
    let mut subjects: Vec<String> = (0..16).map(|index| format!("A{index}-1")).collect();
    subjects.extend(["NGG-978", "NGG-973", "NGG-123"].map(str::to_owned));
    let ranked = detected_prefixes(subjects.iter().map(String::as_str));
    let projects: HashSet<_> = ranked.iter().cloned().collect();
    let matched = matched_projects(ranked.clone(), &projects);
    assert_eq!(matched.len(), shared_types::MAX_REPOSITORY_ISSUE_PREFIXES);
    assert!(matched.contains(&"NGG".to_owned()));
    let unrelated = RepositoryTrackerBinding {
        repository_path: "/repo".to_owned(),
        connection_id: "first".to_owned(),
        prefixes: (0..16).map(|index| format!("A{index}")).collect(),
    };
    let relevant = RepositoryTrackerBinding {
        repository_path: "/repo".to_owned(),
        connection_id: "second".to_owned(),
        prefixes: vec!["NGG".to_owned()],
    };
    let limited = limit_verified_bindings(vec![unrelated, relevant], &ranked);
    assert_eq!(subjects.len(), 19);
    assert_eq!(projects.len(), 17);
    assert_eq!(limited.len(), 2);
    assert_eq!(
        limited.iter().map(|binding| binding.prefixes.len()).sum::<usize>(),
        shared_types::MAX_REPOSITORY_ISSUE_PREFIXES
    );
    assert!(limited[1].prefixes.contains(&"NGG".to_owned()));
    assert!(!limited[0].prefixes.contains(&"A15".to_owned()));
}

#[tokio::test]
async fn sixteen_detected_keys_fetch_one_project_list_per_connection() {
    let cache = ProjectListCache::new();
    let keys: Vec<_> = (0..16).map(|index| format!("A{index}")).collect();
    let projects = HashSet::from(["A15".to_owned()]);
    let mut calls = 0;
    for connection_id in ["work", "personal"] {
        for key in &keys {
            let available = cache
                .get_or_fetch(connection_id, &project_list_version(), &keys, false, || {
                    calls += 1;
                    std::future::ready(Ok(Ok(projects.clone())))
                })
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                matched_projects([key.clone()], &available).len(),
                usize::from(key == "A15")
            );
        }
    }
    assert_eq!(keys.len(), 16);
    assert_eq!(calls, 2);
    cache.invalidate("work").await;
    let _ = cache
        .get_or_fetch("work", &project_list_version(), &keys, false, || {
            calls += 1;
            std::future::ready(Ok(Err(TrackerIssueListFailure::Network)))
        })
        .await
        .unwrap();
    assert_eq!(calls, 3);
}

#[tokio::test]
async fn project_list_cache_evicts_least_recently_used_connection_at_capacity() {
    let cache = ProjectListCache::new();
    let calls = AtomicUsize::new(0);
    let connection_ids: Vec<_> =
        (0..=PROJECT_LIST_CACHE_CAPACITY).map(|index| format!("connection-{index}")).collect();
    assert!(connection_ids.len() > PROJECT_LIST_CACHE_CAPACITY);

    for connection_id in &connection_ids[..PROJECT_LIST_CACHE_CAPACITY] {
        cache
            .get_or_fetch(connection_id, &project_list_version(), &[], false, || {
                calls.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Ok(Ok(HashSet::new())))
            })
            .await
            .unwrap()
            .unwrap();
    }

    cache
        .get_or_fetch(&connection_ids[0], &project_list_version(), &[], false, || {
            calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Ok(Ok(HashSet::new())))
        })
        .await
        .unwrap()
        .unwrap();

    cache
        .get_or_fetch(
            &connection_ids[PROJECT_LIST_CACHE_CAPACITY],
            &project_list_version(),
            &[],
            false,
            || {
                calls.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Ok(Ok(HashSet::new())))
            },
        )
        .await
        .unwrap()
        .unwrap();

    cache
        .get_or_fetch(&connection_ids[0], &project_list_version(), &[], false, || {
            calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Ok(Ok(HashSet::new())))
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), PROJECT_LIST_CACHE_CAPACITY + 1);

    cache
        .get_or_fetch(&connection_ids[1], &project_list_version(), &[], false, || {
            calls.fetch_add(1, Ordering::SeqCst);
            std::future::ready(Ok(Ok(HashSet::new())))
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), PROJECT_LIST_CACHE_CAPACITY + 2);
}

#[tokio::test]
async fn evicted_in_flight_project_list_returns_successful_fetch() {
    let cache = Arc::new(ProjectListCache::new());
    let connection_ids: Vec<_> =
        (0..=PROJECT_LIST_CACHE_CAPACITY).map(|index| format!("connection-{index}")).collect();
    assert!(connection_ids.len() > PROJECT_LIST_CACHE_CAPACITY);
    let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
    let (release_sender, release_receiver) = tokio::sync::oneshot::channel();
    let slow_cache = Arc::clone(&cache);
    let slow_id = connection_ids[0].clone();
    let slow = tokio::spawn(async move {
        slow_cache
            .get_or_fetch(&slow_id, &project_list_version(), &[], false, || async move {
                started_sender.send(()).unwrap();
                release_receiver.await.unwrap();
                let fetched: Result<Result<HashSet<String>, TrackerIssueListFailure>, Error> =
                    Ok(Ok(HashSet::from(["SLOW".to_owned()])));
                fetched
            })
            .await
    });
    started_receiver.await.unwrap();

    for connection_id in &connection_ids[1..PROJECT_LIST_CACHE_CAPACITY] {
        cache
            .get_or_fetch(connection_id, &project_list_version(), &[], false, || -> std::future::Ready<
                    Result<Result<HashSet<String>, TrackerIssueListFailure>, Error>,
                > {
                std::future::ready(Ok(Ok(HashSet::new())))
            })
            .await
            .unwrap()
            .unwrap();
    }
    cache
        .get_or_fetch(&connection_ids[PROJECT_LIST_CACHE_CAPACITY], &project_list_version(), &[], false, || -> std::future::Ready<
                Result<Result<HashSet<String>, TrackerIssueListFailure>, Error>,
            > {
            std::future::ready(Ok(Ok(HashSet::new())))
        })
        .await
        .unwrap()
        .unwrap();

    release_sender.send(()).unwrap();
    let fetched = slow.await.unwrap().unwrap().unwrap();
    assert!(fetched.contains("SLOW"));
}

#[tokio::test]
async fn slow_project_list_fetch_does_not_block_another_connection() {
    let cache = Arc::new(ProjectListCache::new());
    let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
    let (release_sender, release_receiver) = tokio::sync::oneshot::channel();
    let slow_cache = Arc::clone(&cache);
    let slow = tokio::spawn(async move {
        slow_cache
            .get_or_fetch("slow", &project_list_version(), &[], false, || async move {
                started_sender.send(()).unwrap();
                release_receiver.await.unwrap();
                Ok(Ok(HashSet::from(["SLOW".to_owned()])))
            })
            .await
            .unwrap()
            .unwrap()
    });
    started_receiver.await.unwrap();
    let shared_cache = Arc::clone(&cache);
    let shared = tokio::spawn(async move {
        shared_cache
            .get_or_fetch("slow", &project_list_version(), &[], false, || async {
                Ok(Ok(HashSet::from(["DUPLICATE".to_owned()])))
            })
            .await
            .unwrap()
            .unwrap()
    });
    tokio::task::yield_now().await;
    let fast = tokio::time::timeout(
        INDEPENDENT_FETCH_TIMEOUT,
        cache.get_or_fetch("fast", &project_list_version(), &[], false, || async {
            Ok(Ok(HashSet::from(["FAST".to_owned()])))
        }),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert!(fast.contains("FAST"));
    release_sender.send(()).unwrap();
    assert!(slow.await.unwrap().contains("SLOW"));
    let shared = shared.await.unwrap();
    assert!(shared.contains("SLOW"));
    assert!(!shared.contains("DUPLICATE"));
}

#[tokio::test]
async fn invalidated_project_list_fetch_does_not_return_stale_projects() {
    let cache = Arc::new(ProjectListCache::new());
    let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
    let (release_sender, release_receiver) = tokio::sync::oneshot::channel();
    let fetch_cache = Arc::clone(&cache);
    let request = tokio::spawn(async move {
        fetch_cache
            .get_or_fetch("work", &project_list_version(), &[], false, || async move {
                started_sender.send(()).unwrap();
                release_receiver.await.unwrap();
                Ok(Ok(HashSet::from(["STALE".to_owned()])))
            })
            .await
    });
    started_receiver.await.unwrap();
    cache.invalidate("work").await;
    release_sender.send(()).unwrap();
    assert!(matches!(
        request.await.unwrap(),
        Err(Error::JobCancelled { cause: JobCancellationCause::SupersededByNewerRequest, .. })
    ));
}

#[tokio::test]
async fn invalidated_project_list_waiter_does_not_refetch() {
    let cache = Arc::new(ProjectListCache::new());
    let (started_sender, started_receiver) = tokio::sync::oneshot::channel();
    let (release_sender, release_receiver) = tokio::sync::oneshot::channel();
    let fetch_cache = Arc::clone(&cache);
    let request = tokio::spawn(async move {
        fetch_cache
            .get_or_fetch("work", &project_list_version(), &[], false, || async move {
                started_sender.send(()).unwrap();
                release_receiver.await.unwrap();
                let fetched: Result<Result<HashSet<String>, TrackerIssueListFailure>, Error> =
                    Ok(Ok(HashSet::from(["STALE".to_owned()])));
                fetched
            })
            .await
    });
    started_receiver.await.unwrap();

    let (waiter_started_sender, waiter_started_receiver) = tokio::sync::oneshot::channel();
    let waiter_calls = Arc::new(AtomicUsize::new(0));
    let waiter_cache = Arc::clone(&cache);
    let waiter_call_count = Arc::clone(&waiter_calls);
    let waiter = tokio::spawn(async move {
        waiter_started_sender.send(()).unwrap();
        waiter_cache
            .get_or_fetch("work", &project_list_version(), &[], false, || -> std::future::Ready<
                Result<Result<HashSet<String>, TrackerIssueListFailure>, Error>,
            > {
                waiter_call_count.fetch_add(1, Ordering::SeqCst);
                std::future::ready(Ok(Ok(HashSet::from(["REFETCHED".to_owned()]))))
            })
            .await
    });
    waiter_started_receiver.await.unwrap();

    cache.invalidate("work").await;
    release_sender.send(()).unwrap();

    assert!(matches!(
        request.await.unwrap(),
        Err(Error::JobCancelled { cause: JobCancellationCause::SupersededByNewerRequest, .. })
    ));
    assert!(matches!(
        waiter.await.unwrap(),
        Err(Error::JobCancelled { cause: JobCancellationCause::SupersededByNewerRequest, .. })
    ));
    assert_eq!(waiter_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn newly_created_project_refreshes_cached_connection_once_for_all_missing_keys() {
    let cache = ProjectListCache::new();
    let mut calls = 0;
    let old = HashSet::from(["OLD".to_owned()]);
    let initial = cache
        .get_or_fetch("work", &project_list_version(), &["OLD".to_owned()], true, || {
            calls += 1;
            std::future::ready(Ok(Ok(old)))
        })
        .await
        .unwrap()
        .unwrap();
    assert!(initial.contains("OLD"));
    let created = HashSet::from(["OLD".to_owned(), "NGG".to_owned(), "NEW".to_owned()]);
    let detected = ["NGG".to_owned(), "NEW".to_owned()];
    let refreshed = cache
        .get_or_fetch("work", &project_list_version(), &detected, true, || {
            calls += 1;
            std::future::ready(Ok(Ok(created)))
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(matched_projects(detected.clone(), &refreshed), detected.to_vec());
    let retained = cache
        .get_or_fetch("work", &project_list_version(), &["NGG".to_owned()], false, || {
            calls += 1;
            std::future::ready(Ok(Err(TrackerIssueListFailure::Network)))
        })
        .await
        .unwrap()
        .unwrap();
    assert!(retained.contains("NGG"));
    assert_eq!(calls, 2);
}

#[tokio::test]
async fn explicit_issues_refresh_discovers_project_created_after_initial_lookup() {
    let cache = ProjectListCache::new();
    let old = HashSet::from(["OLD".to_owned()]);
    let first = cache
        .get_or_fetch("work", &project_list_version(), &["NGG".to_owned()], false, || {
            std::future::ready(Ok(Ok(old)))
        })
        .await
        .unwrap()
        .unwrap();
    assert!(!first.contains("NGG"));
    cache.invalidate_all(["work"]).await;
    let refreshed = cache
        .get_or_fetch("work", &project_list_version(), &["NGG".to_owned()], false, || {
            std::future::ready(Ok(Ok(HashSet::from(["OLD".to_owned(), "NGG".to_owned()]))))
        })
        .await
        .unwrap()
        .unwrap();
    assert!(refreshed.contains("NGG"));
}

#[tokio::test]
async fn failed_detected_project_lookup_reports_connection_without_a_manual_binding() {
    install_tracker_credentials();
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let connection = TrackerConnection {
        connection_id: "lookup-failure-test".to_owned(),
        base_url: "https://tracker.example/".to_owned(),
        label: "Work".to_owned(),
        source: Default::default(),
    };
    store::put_tracker_connection(&store, &connection).unwrap();
    let candidate = RepositoryTrackerBinding {
        repository_path: root.path().to_str().unwrap().to_owned(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    let repo_path = candidate.repository_path.clone();
    let verified = TrackerService::new(store)
        .verify_detected_bindings(&repo_path, vec![candidate], false)
        .await
        .unwrap();
    assert_eq!(verified.bindings.len(), 0);
    assert_eq!(verified.lookup_failures.len(), 1);
    assert_eq!(verified.lookup_failures[0].connection_id, connection.connection_id);
    assert_eq!(verified.lookup_failures[0].project_key, "NGG");
    assert_eq!(verified.lookup_failures[0].reason, TrackerIssueListFailure::SignInRequired);
}

#[tokio::test]
async fn jira_actions_reject_unverified_detected_prefixes() {
    install_tracker_credentials();
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let repo_path = root.path().to_str().unwrap().to_owned();
    let connection = TrackerConnection {
        connection_id: "unverified-jira-action".to_owned(),
        base_url: "https://unverified.atlassian.net/".to_owned(),
        label: "Unverified Jira".to_owned(),
        source: TrackerSource::Jira,
    };
    store::put_tracker_connection(&store, &connection).unwrap();
    let candidate = RepositoryTrackerBinding {
        repository_path: repo_path.clone(),
        connection_id: connection.connection_id.clone(),
        prefixes: vec!["NGG".to_owned()],
    };
    let actions = [
        JiraIssueAction::Transitions,
        JiraIssueAction::Transition("31".to_owned()),
        JiraIssueAction::Comment("Reviewed".to_owned()),
        JiraIssueAction::RemotePrLink {
            url: "https://example.com/pull/1".to_owned(),
            title: "Review".to_owned(),
        },
    ];
    assert_eq!(actions.len(), 4);
    let service = TrackerService::new(store);
    for action in actions {
        let candidate = candidate.clone();
        let result: Result<Vec<_>, Error> = jira_action_admitted(
            &service,
            repo_path.clone(),
            connection.connection_id.clone(),
            "NGG-123".to_owned(),
            action,
            move |_, _| async move { Ok(vec![candidate]) },
        )
        .await;
        assert!(matches!(
            result,
            Err(Error::Validation { reason }) if reason == UNVERIFIED_PREFIX_MESSAGE
        ));
    }
}

#[tokio::test]
async fn locked_tracker_credential_error_is_propagated() {
    install_tracker_credentials();
    let root = tempfile::tempdir().unwrap();
    let store = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let repo_path = root.path().to_str().unwrap().to_owned();
    let locked = TrackerConnection {
        connection_id: LOCKED_CONNECTION_ID.to_owned(),
        base_url: LOCKED_BASE_URL.to_owned(),
        label: "Locked".to_owned(),
        source: Default::default(),
    };
    let healthy = TrackerConnection {
        connection_id: HEALTHY_CONNECTION_ID.to_owned(),
        base_url: HEALTHY_BASE_URL.to_owned(),
        label: "Healthy".to_owned(),
        source: Default::default(),
    };
    assert!(TrackerClient::from_keychain(&healthy).unwrap().is_some());
    store::put_tracker_connection(&store, &locked).unwrap();
    store::put_tracker_connection(&store, &healthy).unwrap();
    let healthy_binding = RepositoryTrackerBinding {
        repository_path: repo_path.clone(),
        connection_id: healthy.connection_id.clone(),
        prefixes: vec!["HEALTHY".to_owned()],
    };
    store::put_repository_tracker_binding(&store, &healthy_binding).unwrap();
    let candidates = [locked, healthy].map(|connection| RepositoryTrackerBinding {
        repository_path: repo_path.clone(),
        prefixes: vec![if connection.connection_id == LOCKED_CONNECTION_ID {
            "NGG".to_owned()
        } else {
            "HEALTHY".to_owned()
        }],
        connection_id: connection.connection_id,
    });
    assert_eq!(candidates.len(), 2);
    let result = TrackerService::new(store)
        .verify_detected_bindings(&repo_path, candidates.to_vec(), false)
        .await;
    assert!(matches!(
        result,
        Err(Error::CredentialStoreUnavailable { reason: CredentialStoreUnavailableReason::Locked })
    ));
}

fn bindings_of(store: &store::SqlStore, path: &str) -> Vec<shared_types::RepositoryTrackerBinding> {
    bindings_from_sources(
        store,
        path,
        &workspace_runtime::reads::issue_prefix_sources(path).unwrap(),
    )
    .unwrap()
}
