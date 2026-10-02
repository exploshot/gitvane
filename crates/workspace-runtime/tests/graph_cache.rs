use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use git_engine::CommitGraphBuild;
use shared_errors::Error;
use shared_types::{CommitNode, Signature};
use workspace_runtime::graph_cache::GraphCacheService;

fn node(number: usize) -> CommitNode {
    let signature = Signature {
        name: "fixture".to_string(),
        email: "fixture@example.test".to_string(),
        timestamp: 100,
        offset_minutes: 0,
    };
    CommitNode {
        sha: format!("{number:040x}"),
        parents: vec![],
        author: signature.clone(),
        committer: signature,
        summary: format!("commit {number}"),
        body: None,
    }
}

fn build(number: usize) -> CommitGraphBuild {
    let nodes = vec![node(number)];
    CommitGraphBuild { new_nodes: nodes.clone(), nodes }
}

fn snapshot_key(repository: &str, tip: usize) -> Vec<u8> {
    store::commit_graph_cache_key(repository, &[("refs/heads/topic", &format!("{tip:040x}"))])
}

#[test]
fn memo_hit_serializes_shared_nodes_without_copying_the_window() {
    let database = Arc::new(store::open_in_memory().unwrap());
    let service = GraphCacheService::new(database).unwrap();
    let key = snapshot_key("repository", 1);
    let first = service.load_with("repository", &key, |_| Ok(build(1))).unwrap();
    let second =
        service.load_with("repository", &key, |_| panic!("memo hit must not recompute")).unwrap();

    assert!(Arc::ptr_eq(&first, &second));
    let graph = workspace_runtime::graph_layout::commit_graph(second, None);
    assert!(Arc::ptr_eq(&first, &graph.nodes));
    assert_eq!(
        serde_json::to_value(&graph.nodes).unwrap(),
        serde_json::to_value(vec![node(1)]).unwrap()
    );
    service.shutdown().unwrap();
}

#[test]
fn load_returns_while_persistence_is_blocked_and_memo_survives_between_calls() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let service = Arc::new(GraphCacheService::new(Arc::clone(&database)).unwrap());
    let transaction = database.begin_write().unwrap();
    let key = snapshot_key("repository", 1);
    let (sender, receiver) = mpsc::channel();
    let worker_service = Arc::clone(&service);
    let worker_key = key.clone();
    let worker = std::thread::spawn(move || {
        let result = worker_service.load_with("repository", &worker_key, |cached| {
            assert!(cached.is_empty());
            Ok(build(1))
        });
        sender.send(result).unwrap();
    });
    let result = receiver.recv_timeout(Duration::from_secs(5));
    drop(transaction);
    let first = result.expect("load must not wait for a database writer").unwrap();
    worker.join().unwrap();
    assert_eq!(first.len(), 1);
    let second = service
        .load_with("repository", &key, |_| {
            panic!("unchanged all-ref snapshot must hit the process memo")
        })
        .unwrap();
    assert_eq!(second.len(), first.len());
    assert_eq!(second[0].sha, first[0].sha);
    service.shutdown().unwrap();
    assert_eq!(store::get_commit_graph(&database, &key).unwrap().unwrap().len(), 1);
    assert_eq!(
        store::get_repository_cached_commit_nodes(&database, "repository").unwrap().len(),
        1
    );
    assert!(matches!(
        service.load_with("repository", &key, |_| Ok(build(1))),
        Err(Error::Store { operation: "cache_service_closed", .. })
    ));
}

#[test]
fn moved_non_head_ref_reuses_previous_memo_nodes_before_disk_persistence() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let service = GraphCacheService::new(Arc::clone(&database)).unwrap();
    let transaction = database.begin_write().unwrap();
    let first_key = snapshot_key("repository", 1);
    let second_key = snapshot_key("repository", 2);
    let first = service.load_with("repository", &first_key, |_| Ok(build(1))).unwrap();
    assert_eq!(first.len(), 1);
    let second = service
        .load_with("repository", &second_key, |cached| {
            assert_eq!(cached.len(), first.len());
            assert_eq!(cached[0].sha, first[0].sha);
            let mut nodes = vec![node(2)];
            nodes.extend(cached.iter().cloned());
            Ok(CommitGraphBuild { nodes, new_nodes: vec![node(2)] })
        })
        .unwrap();
    drop(transaction);
    assert_eq!(second.len(), 2);
    service.shutdown().unwrap();
    assert_eq!(
        store::get_repository_cached_commit_nodes(&database, "repository").unwrap().len(),
        2
    );
}

#[test]
fn queue_saturation_is_reported_without_blocking_valid_graphs() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&diagnostics);
    let service = GraphCacheService::with_diagnostics(Arc::clone(&database), move |error| {
        recorded.lock().unwrap().push(error.to_string());
        Ok(())
    })
    .unwrap();
    let transaction = database.begin_write().unwrap();
    let mut successes = 0;
    for tip in 0..20 {
        let nodes = service
            .load_with("repository", &snapshot_key("repository", tip), |_| Ok(build(tip)))
            .unwrap();
        assert_eq!(nodes.len(), 1);
        successes += 1;
    }
    drop(transaction);
    assert_eq!(successes, 20);
    service.shutdown().unwrap();
    let diagnostics = diagnostics.lock().unwrap();
    assert!(!diagnostics.is_empty());
    assert!(diagnostics.iter().any(|message| message.contains("cache_queue_full")));
}

#[test]
fn cache_read_failure_is_diagnosed_and_reconstructed_then_repaired() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let key = snapshot_key("repository", 1);
    let transaction = database.begin_write().unwrap();
    transaction
        .open_table(store::COMMIT_GRAPH_CACHE_TABLE)
        .unwrap()
        .insert(key.as_slice(), b"invalid".as_slice())
        .unwrap();
    transaction.commit().unwrap();
    let errors = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::clone(&errors);
    let service = GraphCacheService::with_diagnostics(Arc::clone(&database), move |error| {
        assert!(matches!(error, Error::Store { operation: "decode", .. }));
        recorded.fetch_add(1, Ordering::Relaxed);
        Ok(())
    })
    .unwrap();
    let nodes = service.load_with("repository", &key, |_| Ok(build(1))).unwrap();
    assert_eq!(nodes.len(), 1);
    service.shutdown().unwrap();
    assert_eq!(errors.load(Ordering::Relaxed), 1);
    assert_eq!(store::get_commit_graph(&database, &key).unwrap().unwrap()[0].sha, nodes[0].sha);
}

#[test]
fn cached_node_read_failure_is_returned_without_computing() {
    let database = Arc::new(store::open_in_memory().unwrap());
    let transaction = database.begin_write().unwrap();
    transaction.delete_table(store::COMMIT_NODE_CACHE_TABLE).unwrap();
    transaction.commit().unwrap();

    let service = GraphCacheService::new(Arc::clone(&database)).unwrap();
    let result = service.load_with("repository", &snapshot_key("repository", 1), |_| {
        panic!("cached-node read failure must stop graph computation")
    });
    assert!(matches!(result, Err(Error::Store { operation: "open_table", .. })));
    service.shutdown().unwrap();
}

#[test]
fn writer_failure_is_reported_and_the_process_memo_remains_usable() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let errors = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&errors);
    let service = GraphCacheService::with_diagnostics(Arc::clone(&database), move |error| {
        recorded.lock().unwrap().push(error.to_string());
        Ok(())
    })
    .unwrap();
    let transaction = database.begin_write().unwrap();
    transaction.delete_table(store::CACHE_TOTAL_BYTES_TABLE).unwrap();
    transaction.commit().unwrap();
    let key = snapshot_key("repository", 1);
    assert_eq!(service.load_with("repository", &key, |_| Ok(build(1))).unwrap().len(), 1);
    assert_eq!(
        service.load_with("repository", &key, |_| panic!("memo hit required")).unwrap().len(),
        1
    );
    service.shutdown().unwrap();
    let errors = errors.lock().unwrap();
    assert_eq!(errors.len(), 2);
    assert!(errors.iter().all(|message| message.contains("retention_total_missing")));
}

#[test]
fn stores_with_identical_repository_and_snapshot_keys_never_share_process_memos() {
    let directory = tempfile::tempdir().unwrap();
    let first_database =
        Arc::new(store::open_or_create(&directory.path().join("first.redb")).unwrap());
    let second_database =
        Arc::new(store::open_or_create(&directory.path().join("second.redb")).unwrap());
    let first_service = GraphCacheService::new(first_database).unwrap();
    let second_service = GraphCacheService::new(second_database).unwrap();
    let key = snapshot_key("repository", 1);
    let first = first_service.load_with("repository", &key, |_| Ok(build(1))).unwrap();
    let second = second_service.load_with("repository", &key, |_| Ok(build(2))).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_ne!(first[0].sha, second[0].sha);
    first_service.shutdown().unwrap();
    second_service.shutdown().unwrap();
}

#[test]
fn graph_cache_read_failure_is_propagated_when_diagnostics_fail() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let key = snapshot_key("repository", 1);
    let transaction = database.begin_write().unwrap();
    transaction
        .open_table(store::COMMIT_GRAPH_CACHE_TABLE)
        .unwrap()
        .insert(key.as_slice(), b"invalid".as_slice())
        .unwrap();
    transaction.commit().unwrap();
    let diagnostics = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::clone(&diagnostics);
    let service = GraphCacheService::with_diagnostics(database, move |error| {
        recorded.fetch_add(1, Ordering::Relaxed);
        Err(error.clone())
    })
    .unwrap();
    let mut computed = false;
    let result = service.load_with("repository", &key, |_| {
        computed = true;
        Ok(build(1))
    });
    assert!(matches!(result, Err(Error::Store { operation: "decode", .. })));
    assert!(!computed);
    assert_eq!(diagnostics.load(Ordering::Relaxed), 1);
    service.shutdown().unwrap();
}

#[test]
fn memo_entry_limit_evicts_old_repositories_without_waiting_for_persistence() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let diagnostics = Arc::new(AtomicUsize::new(0));
    let recorded = Arc::clone(&diagnostics);
    let service = GraphCacheService::with_diagnostics(Arc::clone(&database), move |_| {
        recorded.fetch_add(1, Ordering::Relaxed);
        Ok(())
    })
    .unwrap();
    let transaction = database.begin_write().unwrap();
    let calls = AtomicUsize::new(0);
    for number in 0..18 {
        let repository = format!("repository-{number}");
        let key = snapshot_key(&repository, 1);
        assert_eq!(
            service
                .load_with(&repository, &key, |_| {
                    calls.fetch_add(1, Ordering::Relaxed);
                    Ok(build(number))
                })
                .unwrap()
                .len(),
            1
        );
    }
    assert_eq!(calls.load(Ordering::Relaxed), 18);
    let key = snapshot_key("repository-0", 1);
    assert_eq!(
        service
            .load_with("repository-0", &key, |_| {
                calls.fetch_add(1, Ordering::Relaxed);
                Ok(build(0))
            })
            .unwrap()
            .len(),
        1
    );
    drop(transaction);
    assert_eq!(calls.load(Ordering::Relaxed), 19);
    service.shutdown().unwrap();
    assert!(diagnostics.load(Ordering::Relaxed) > 0);
}

#[test]
fn oversized_graphs_are_returned_without_unbounded_memo_or_queue_entries() {
    let directory = tempfile::tempdir().unwrap();
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let diagnostics = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&diagnostics);
    let service = GraphCacheService::with_diagnostics(database, move |error| {
        recorded.lock().unwrap().push(error.to_string());
        Ok(())
    })
    .unwrap();
    let key = snapshot_key("repository", 1);
    let calls = AtomicUsize::new(0);
    for _ in 0..2 {
        let result = service
            .load_with("repository", &key, |_| {
                calls.fetch_add(1, Ordering::Relaxed);
                let mut node = node(1);
                node.body = Some("x".repeat(store::REPOSITORY_CACHE_BUDGET_BYTES));
                Ok(CommitGraphBuild { nodes: vec![node.clone()], new_nodes: vec![node] })
            })
            .unwrap();
        assert_eq!(result.len(), 1);
    }
    assert_eq!(calls.load(Ordering::Relaxed), 2);
    service.shutdown().unwrap();
    let diagnostics = diagnostics.lock().unwrap();
    assert_eq!(diagnostics.len(), 4);
    assert!(diagnostics.iter().any(|message| message.contains("cache_memo_oversized")));
    assert!(diagnostics.iter().any(|message| message.contains("cache_queue_oversized")));
}

#[test]
fn narrowed_seed_snapshots_never_receive_all_ref_cached_pages() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path().join("repository")).unwrap();
    let tree_oid = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = git2::Signature::now("Test", "test@example.test").unwrap();
    let main =
        repo.commit(Some("refs/heads/main"), &signature, &signature, "main", &tree, &[]).unwrap();
    let other =
        repo.commit(Some("refs/heads/other"), &signature, &signature, "other", &tree, &[]).unwrap();
    repo.set_head("refs/heads/main").unwrap();
    let path = repo.workdir().unwrap().to_str().unwrap();
    let full = git_engine::capture_commit_graph_refs(path).unwrap();
    let filter = shared_types::GraphSeedFilter {
        hidden_refs: vec![],
        solo_ref: Some("refs/heads/main".into()),
    };
    let narrowed = git_engine::capture_commit_graph_refs_filtered(path, Some(&filter)).unwrap();
    assert_eq!(full.tips().len(), 3);
    assert_eq!(narrowed.tips().len(), 2);
    let key = |snapshot: &git_engine::CommitGraphRefSnapshot| {
        let tips: Vec<_> =
            snapshot.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect();
        store::commit_graph_cache_key(snapshot.repository_id(), &tips)
    };
    assert_ne!(key(&full), key(&narrowed));
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    let service = GraphCacheService::new(Arc::clone(&database)).unwrap();
    let all = service.load(&full).unwrap();
    assert_eq!(all.len(), 2);
    assert!(all.iter().any(|node| node.sha == other.to_string()));
    let filtered = service.load(&narrowed).unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].sha, main.to_string());
    service.shutdown().unwrap();
    let reopened = GraphCacheService::new(database).unwrap();
    assert_eq!(reopened.load(&narrowed).unwrap().len(), 1);
    assert_eq!(reopened.load(&full).unwrap().len(), 2);
    reopened.shutdown().unwrap();
}

#[test]
fn blocked_repository_compute_does_not_block_other_cold_or_warm_graphs() {
    let database = Arc::new(store::open_in_memory().unwrap());
    let service = Arc::new(GraphCacheService::new(database).unwrap());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let blocked = Arc::clone(&service);
    let first = std::thread::spawn(move || {
        blocked.load_with("slow", &snapshot_key("slow", 1), |_| {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            Ok(build(1))
        })
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let (done_tx, done_rx) = mpsc::channel();
    let other = Arc::clone(&service);
    let second = std::thread::spawn(move || {
        let key = snapshot_key("fast", 2);
        let cold = other.load_with("fast", &key, |_| Ok(build(2))).unwrap();
        let warm =
            other.load_with("fast", &key, |_| panic!("warm graph must be memoized")).unwrap();
        done_tx.send((cold, warm)).unwrap();
    });
    let completed = done_rx.recv_timeout(Duration::from_secs(5));
    release_tx.send(()).unwrap();
    let slow = first.join().unwrap().unwrap();
    second.join().unwrap();
    let (cold, warm) = completed.expect("another repository must load while compute is blocked");
    assert_eq!(slow.len(), 1);
    assert_eq!(cold.len(), 1);
    assert_eq!(warm.len(), 1);
    assert_eq!(slow[0].sha, node(1).sha);
    assert_eq!(cold[0].sha, node(2).sha);
    assert_eq!(warm[0].sha, cold[0].sha);
    service.shutdown().unwrap();
}

#[test]
fn late_snapshot_completion_cannot_replace_newer_memo_or_mix_graph_keys() {
    let database = Arc::new(store::open_in_memory().unwrap());
    let service = Arc::new(GraphCacheService::new(Arc::clone(&database)).unwrap());
    let transaction = database.begin_write().unwrap();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let old_service = Arc::clone(&service);
    let old = std::thread::spawn(move || {
        old_service.load_with("repo", &snapshot_key("repo", 1), |_| {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            Ok(build(1))
        })
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let (done_tx, done_rx) = mpsc::channel();
    let new_service = Arc::clone(&service);
    let new = std::thread::spawn(move || {
        done_tx
            .send(new_service.load_with("repo", &snapshot_key("repo", 2), |_| Ok(build(2))))
            .unwrap();
    });
    let completed = done_rx.recv_timeout(Duration::from_secs(5));
    release_tx.send(()).unwrap();
    let old_nodes = old.join().unwrap().unwrap();
    new.join().unwrap();
    let new_nodes = completed.expect("new snapshot cannot wait for old compute").unwrap();
    let memo = service
        .load_with("repo", &snapshot_key("repo", 2), |_| {
            panic!("late old snapshot replaced new memo")
        })
        .unwrap();
    assert_eq!(old_nodes.len(), 1);
    assert_eq!(new_nodes.len(), 1);
    assert_eq!(memo.len(), 1);
    assert_eq!(old_nodes[0].sha, node(1).sha);
    assert_eq!(new_nodes[0].sha, node(2).sha);
    assert_eq!(memo[0].sha, new_nodes[0].sha);
    drop(transaction);
    service.shutdown().unwrap();
    for number in [1, 2] {
        let nodes =
            store::get_commit_graph(&database, &snapshot_key("repo", number)).unwrap().unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].sha, node(number).sha);
    }
}

#[test]
fn shutdown_finishes_without_waiting_for_compute_and_rejects_late_publication() {
    let database = Arc::new(store::open_in_memory().unwrap());
    let service = Arc::new(GraphCacheService::new(Arc::clone(&database)).unwrap());
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let computing = Arc::clone(&service);
    let load = std::thread::spawn(move || {
        computing.load_with("repo", &snapshot_key("repo", 1), |_| {
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            Ok(build(1))
        })
    });
    entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let (done_tx, done_rx) = mpsc::channel();
    let closing = Arc::clone(&service);
    let shutdown = std::thread::spawn(move || done_tx.send(closing.shutdown()).unwrap());
    let closed = done_rx.recv_timeout(Duration::from_secs(5));
    release_tx.send(()).unwrap();
    let result = load.join().unwrap();
    shutdown.join().unwrap();
    closed.expect("shutdown must not wait for caller computation").unwrap();
    assert!(matches!(result, Err(Error::Store { operation: "cache_service_closed", .. })));
    assert!(store::get_commit_graph(&database, &snapshot_key("repo", 1)).unwrap().is_none());
    assert!(matches!(
        service.load_with("repo", &snapshot_key("repo", 1), |_| panic!("closed service computed")),
        Err(Error::Store { operation: "cache_service_closed", .. })
    ));
}

#[test]
fn initial_window_does_not_reuse_legacy_large_snapshot_cache() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path().join("repository")).unwrap();
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = git2::Signature::now("fixture", "fixture@example.test").unwrap();
    let population = git_engine::INITIAL_COMMIT_GRAPH_NODES + 10;
    let mut parent = None;
    for index in 0..population {
        let parents: Vec<_> = parent.iter().map(|id| repo.find_commit(*id).unwrap()).collect();
        let references: Vec<_> = parents.iter().collect();
        parent = Some(
            repo.commit(
                Some("HEAD"),
                &signature,
                &signature,
                &format!("commit {index}"),
                &tree,
                &references,
            )
            .unwrap(),
        );
    }
    let snapshot =
        git_engine::capture_commit_graph_refs(repo.workdir().unwrap().to_str().unwrap()).unwrap();
    let tips: Vec<_> = snapshot.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect();
    let legacy_key = store::commit_graph_cache_key(snapshot.repository_id(), &tips);
    let legacy = git_engine::get_commit_graph_from_snapshot(&snapshot).unwrap();
    assert_eq!(legacy.len(), population);
    assert!(legacy.len() > git_engine::INITIAL_COMMIT_GRAPH_NODES);
    let database = Arc::new(store::open_or_create(&directory.path().join("state.redb")).unwrap());
    store::put_commit_graph(&database, &legacy_key, &legacy).unwrap();
    let service = GraphCacheService::new(Arc::clone(&database)).unwrap();
    let initial = service.load(&snapshot).unwrap();
    assert_eq!(initial.len(), git_engine::INITIAL_COMMIT_GRAPH_NODES);
    assert_eq!(
        serde_json::to_value(service.load(&snapshot).unwrap()).unwrap(),
        serde_json::to_value(&initial).unwrap()
    );
    service.shutdown().unwrap();
    assert_eq!(
        serde_json::to_value(store::get_commit_graph(&database, &legacy_key).unwrap().unwrap())
            .unwrap(),
        serde_json::to_value(&legacy).unwrap()
    );
    let reopened = GraphCacheService::new(database).unwrap();
    assert_eq!(
        serde_json::to_value(reopened.load(&snapshot).unwrap()).unwrap(),
        serde_json::to_value(&initial).unwrap()
    );
    reopened.shutdown().unwrap();
}
