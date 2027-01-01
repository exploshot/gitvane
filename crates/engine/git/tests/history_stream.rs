use engine_git::{
    capture_commit_history_snapshot, capture_first_window_preview, get_commit_graph_from_snapshot,
    stream_commit_history,
};
use git2::{Oid, Repository, Signature, Time};
use shared_errors::Error;
use shared_types::GraphSeedFilter;
use std::cell::Cell;
use std::collections::HashMap;
use test_support::commit_blob_tree;

fn commit(repo: &Repository, reference: &str, message: &str, time: i64, parents: &[Oid]) -> Oid {
    let signature = Signature::new("Author", "author@example.test", &Time::new(time, 60)).unwrap();
    commit_blob_tree(repo, Some(reference), parents, &[], message, &signature)
}
fn fixture() -> (tempfile::TempDir, Repository, Oid) {
    let (directory, repo) = test_support::repository();
    let root = commit(&repo, "refs/heads/root", "root", 500, &[]);
    let left = commit(&repo, "refs/heads/main", "left", 100, &[root]);
    let right = commit(&repo, "refs/heads/right", "right", 300, &[root]);
    let merge = commit(&repo, "refs/heads/main", "merge\n\nbody", 50, &[left, right]);
    commit(&repo, "refs/heads/other", "independent", 600, &[]);
    repo.set_head("refs/heads/main").unwrap();
    (directory, repo, merge)
}

#[test]
fn merge_chunks_are_contiguous_and_match_existing_global_topological_order() {
    let (directory, _, _) = fixture();
    let snapshot =
        capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    let expected = get_commit_graph_from_snapshot(snapshot.refs()).unwrap();
    assert_eq!(expected.len(), 5);
    let mut actual = Vec::new();
    let mut starts = Vec::new();
    let count = stream_commit_history(
        &snapshot,
        2,
        || Ok(()),
        |start, nodes| {
            assert!(!nodes.is_empty());
            assert!(nodes.len() <= 2);
            assert_eq!(start, actual.len() as u64);
            starts.push(start);
            actual.extend_from_slice(nodes);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(count, 5);
    assert_eq!(starts, [0, 2, 4]);
    assert_eq!(serde_json::to_value(&actual).unwrap(), serde_json::to_value(&expected).unwrap());
    let positions = actual
        .iter()
        .enumerate()
        .map(|(index, node)| (node.sha.as_str(), index))
        .collect::<HashMap<_, _>>();
    assert_eq!(positions.len(), 5);
    for (index, node) in actual.iter().enumerate() {
        for parent in &node.parents {
            assert!(index < positions[parent.as_str()]);
        }
    }
    assert!(
        actual.iter().any(|node| node.parents.len() == 2 && node.body.as_deref() == Some("body"))
    );
}

#[test]
fn streaming_keeps_captured_tips_while_all_ref_changes_invalidate_new_identity() {
    let (directory, repo, merge) = fixture();
    let path = directory.path().to_str().unwrap();
    let filter = GraphSeedFilter { hidden_refs: vec!["refs/heads/other".into()], solo_ref: None };
    let snapshot = capture_commit_history_snapshot(path, Some(&filter), || Ok(())).unwrap();
    let other = repo.find_reference("refs/heads/other").unwrap().target().unwrap();
    commit(&repo, "refs/heads/other", "hidden advance", 700, &[other]);
    let next = capture_commit_history_snapshot(path, Some(&filter), || Ok(())).unwrap();
    assert_ne!(snapshot.identity(), next.identity());
    let new = commit(&repo, "refs/heads/main", "later", 800, &[merge]);
    let mut nodes = Vec::new();
    assert_eq!(
        stream_commit_history(
            &snapshot,
            2,
            || Ok(()),
            |_, batch| {
                nodes.extend_from_slice(batch);
                Ok(())
            }
        )
        .unwrap(),
        4
    );
    assert_eq!(nodes.len(), 4);
    assert!(!nodes.iter().any(|node| node.sha == new.to_string()));
    let filtered = capture_commit_history_snapshot(
        path,
        Some(&GraphSeedFilter { hidden_refs: vec![], solo_ref: Some("refs/heads/other".into()) }),
        || Ok(()),
    )
    .unwrap();
    assert_ne!(next.identity(), filtered.identity());
}

#[test]
fn cancellation_stops_before_publishing_the_next_batch_and_during_prepass() {
    let (directory, _, _) = fixture();
    let snapshot =
        capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    let cancelled = Cell::new(false);
    let mut published = 0;
    let result = stream_commit_history(
        &snapshot,
        2,
        || {
            if cancelled.get() {
                Err(Error::Validation { reason: "cancelled".into() })
            } else {
                Ok(())
            }
        },
        |_, batch| {
            published += batch.len();
            cancelled.set(true);
            Ok(())
        },
    );
    assert!(matches!(result, Err(Error::Validation { reason }) if reason == "cancelled"));
    assert_eq!(published, 2);
    let checkpoints = Cell::new(0);
    let result = stream_commit_history(
        &snapshot,
        2,
        || {
            checkpoints.set(checkpoints.get() + 1);
            if checkpoints.get() == 3 {
                Err(Error::Validation { reason: "prepass cancelled".into() })
            } else {
                Ok(())
            }
        },
        |_, _| panic!("cancelled prepass must not publish"),
    );
    assert!(matches!(result, Err(Error::Validation { reason }) if reason == "prepass cancelled"));
    assert_eq!(checkpoints.get(), 3);
}

#[test]
fn shallow_boundary_preserves_real_parent_ids_without_traversing_missing_history() {
    let (directory, repo, merge) = fixture();
    std::fs::write(repo.path().join("shallow"), format!("{merge}\n")).unwrap();
    let snapshot =
        capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    let expected = get_commit_graph_from_snapshot(snapshot.refs()).unwrap();
    assert_eq!(expected.len(), 4);
    let mut actual = Vec::new();
    stream_commit_history(
        &snapshot,
        1,
        || Ok(()),
        |start, batch| {
            assert_eq!(start, actual.len() as u64);
            actual.extend_from_slice(batch);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(actual.len(), expected.len());
    let positions = actual
        .iter()
        .enumerate()
        .map(|(index, node)| (node.sha.as_str(), index))
        .collect::<HashMap<_, _>>();
    assert_eq!(positions.len(), 4);
    for (index, node) in actual.iter().enumerate() {
        for parent in &node.parents {
            if let Some(parent_index) = positions.get(parent.as_str()) {
                assert!(index < *parent_index);
            }
        }
    }
    let merge = actual.iter().find(|node| node.sha == merge.to_string()).unwrap();
    assert_eq!(merge.parents.len(), 2);
    assert!(merge.parents.iter().any(|parent| !actual.iter().any(|node| &node.sha == parent)));
}

#[test]
fn a_renamed_file_adds_and_deletes_no_lines() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().to_str().unwrap();
    let repository = git2::Repository::init(path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    let mut index = repository.index().unwrap();
    std::fs::write(directory.path().join("old.txt"), "one\ntwo\nthree\n").unwrap();
    for (from, to) in [(None, "old.txt"), (Some("old.txt"), "new.txt")] {
        if let Some(from) = from {
            std::fs::rename(directory.path().join(from), directory.path().join(to)).unwrap();
            index.remove_path(std::path::Path::new(from)).unwrap();
        }
        index.add_path(std::path::Path::new(to)).unwrap();
        let tree = repository.find_tree(index.write_tree().unwrap()).unwrap();
        let parent = repository.head().ok().map(|head| head.peel_to_commit().unwrap());
        let parents = parent.iter().collect::<Vec<_>>();
        repository.commit(Some("HEAD"), &signature, &signature, to, &tree, &parents).unwrap();
    }
    let snapshot = capture_commit_history_snapshot(path, None, || Ok(())).unwrap();
    let mut nodes = engine_git::get_commit_graph(path).unwrap();
    nodes.retain(|node| node.summary == "new.txt");
    assert_eq!(nodes.len(), 1);
    let churn = engine_git::commit_churn(&snapshot, &nodes, || Ok(())).unwrap();
    assert_eq!(churn, vec![(0, 0)]);
}

#[test]
fn a_move_of_more_files_than_are_compared_still_finds_the_exact_renames() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().to_str().unwrap();
    let repository = git2::Repository::init(path).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
    let blobs = (0..1_001)
        .map(|number| repository.blob(format!("file {number}\n").as_bytes()).unwrap())
        .collect::<Vec<_>>();
    assert!(blobs.len() > 1_000);
    for message in ["old", "new"] {
        let mut builder = repository.treebuilder(None).unwrap();
        for (number, blob) in blobs.iter().enumerate() {
            builder.insert(format!("{message}-{number}"), *blob, 0o100_644).unwrap();
        }
        let tree = repository.find_tree(builder.write().unwrap()).unwrap();
        let parent = repository.head().ok().map(|head| head.peel_to_commit().unwrap());
        let parents = parent.iter().collect::<Vec<_>>();
        repository.commit(Some("HEAD"), &signature, &signature, message, &tree, &parents).unwrap();
    }
    let snapshot = capture_commit_history_snapshot(path, None, || Ok(())).unwrap();
    let mut nodes = engine_git::get_commit_graph(path).unwrap();
    nodes.retain(|node| node.summary == "new");
    assert_eq!(nodes.len(), 1);
    let churn = engine_git::commit_churn(&snapshot, &nodes, || Ok(())).unwrap();
    assert_eq!(churn, vec![(0, 0)]);
}

#[test]
fn the_preview_orders_a_stack_of_one_second_child_before_parent() {
    let (directory, repo) = test_support::repository();
    let mut stack: Vec<Oid> = Vec::new();
    for branch in ["bottom", "middle", "top"] {
        let parents = stack.last().copied().into_iter().collect::<Vec<_>>();
        let oid = (0..)
            .map(|attempt| {
                let signature =
                    Signature::new("Author", "author@example.test", &Time::new(500, 0)).unwrap();
                let message = format!("{branch} {attempt}");
                commit_blob_tree(&repo, None, &parents, &[], &message, &signature)
            })
            .find(|oid| parents.iter().all(|parent| oid < parent))
            .unwrap();
        repo.reference(&format!("refs/heads/{branch}"), oid, false, "stack").unwrap();
        stack.push(oid);
    }
    repo.set_head("refs/heads/top").unwrap();

    let (nodes, _) =
        capture_first_window_preview(directory.path().to_str().unwrap(), None, &[]).unwrap();

    let shown = nodes.iter().map(|node| node.sha.clone()).collect::<Vec<_>>();
    let expected = stack.iter().rev().map(Oid::to_string).collect::<Vec<_>>();
    assert_eq!(shown, expected);
}
