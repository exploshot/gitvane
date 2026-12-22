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
