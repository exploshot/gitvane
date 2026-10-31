use git_engine::{
    capture_commit_history_snapshot, get_commit_graph_from_snapshot, stream_commit_history,
};
use git2::{Oid, Repository, Signature, Time};
use shared_errors::Error;
use shared_types::GraphSeedFilter;
use std::cell::Cell;
use std::collections::HashMap;

fn commit(repo: &Repository, reference: &str, message: &str, time: i64, parents: &[Oid]) -> Oid {
    let tree = repo.find_tree(repo.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let signature = Signature::new("Author", "author@example.test", &Time::new(time, 60)).unwrap();
    let parents = parents.iter().map(|oid| repo.find_commit(*oid).unwrap()).collect::<Vec<_>>();
    let parents = parents.iter().collect::<Vec<_>>();
    repo.commit(Some(reference), &signature, &signature, message, &tree, &parents).unwrap()
}
fn fixture() -> (tempfile::TempDir, Repository, Oid) {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let root = commit(&repo, "refs/heads/root", "root", 500, &[]);
    let left = commit(&repo, "refs/heads/main", "left", 100, &[root]);
    let right = commit(&repo, "refs/heads/right", "right", 300, &[root]);
    let merge = commit(&repo, "refs/heads/main", "merge\n\nbody", 50, &[left, right]);
    commit(&repo, "refs/heads/other", "independent", 600, &[]);
    repo.set_head("refs/heads/main").unwrap();
    (directory, repo, merge)
}

#[test]
fn commit_churn_skips_merges_and_diffs_root_against_empty_tree() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let signature = Signature::new("Author", "author@example.test", &Time::new(100, 0)).unwrap();
    let first_blob = repo.blob(b"one\n").unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert("file.txt", first_blob, 0o100644).unwrap();
    let first_tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let first =
        repo.commit(Some("HEAD"), &signature, &signature, "first", &first_tree, &[]).unwrap();
    let first_commit = repo.find_commit(first).unwrap();
    let second_blob = repo.blob(b"two\n").unwrap();
    let mut builder = repo.treebuilder(Some(&first_tree)).unwrap();
    builder.insert("file.txt", second_blob, 0o100644).unwrap();
    let second_tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let second = repo
        .commit(Some("HEAD"), &signature, &signature, "second", &second_tree, &[&first_commit])
        .unwrap();
    let side_blob = repo.blob(b"side\n").unwrap();
    let mut builder = repo.treebuilder(Some(&first_tree)).unwrap();
    builder.insert("file.txt", side_blob, 0o100644).unwrap();
    let side_tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let side = repo
        .commit(
            Some("refs/heads/side"),
            &signature,
            &signature,
            "side",
            &side_tree,
            &[&first_commit],
        )
        .unwrap();
    let second_commit = repo.find_commit(second).unwrap();
    let side_commit = repo.find_commit(side).unwrap();
    let merge_blob = repo.blob(b"integration\n").unwrap();
    let mut builder = repo.treebuilder(Some(&second_tree)).unwrap();
    builder.insert("integration.txt", merge_blob, 0o100644).unwrap();
    let merge_tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let merge = repo
        .commit(
            Some("HEAD"),
            &signature,
            &signature,
            "merge",
            &merge_tree,
            &[&second_commit, &side_commit],
        )
        .unwrap();
    let snapshot =
        capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    let mut nodes = Vec::new();
    let count = stream_commit_history(
        &snapshot,
        2,
        || Ok(()),
        |_, batch| {
            nodes.extend_from_slice(batch);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(count, 4);
    assert_eq!(nodes.len(), 4);
    let checkpoints = Cell::new(0);
    let churn = git_engine::commit_churn(&snapshot, &nodes, || {
        checkpoints.set(checkpoints.get() + 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(churn.len(), nodes.len());
    assert!(checkpoints.get() >= nodes.len());
    let by_sha = nodes
        .iter()
        .zip(churn.iter().copied())
        .map(|(node, churn)| (node.sha.as_str(), churn))
        .collect::<HashMap<_, _>>();
    assert_eq!(by_sha.len(), 4);
    assert_eq!(by_sha.get(first.to_string().as_str()), Some(&(1, 0)));
    assert_eq!(by_sha.get(second.to_string().as_str()), Some(&(1, 1)));
    assert_eq!(by_sha.get(merge.to_string().as_str()), Some(&(0, 0)));
    let activity = nodes
        .iter()
        .zip(churn)
        .map(|(node, (additions, deletions))| shared_types::repository_insights::ActivityCommit {
            sha: node.sha.clone(),
            summary: node.summary.clone(),
            author: node.author.name.clone(),
            timestamp: node.committer.timestamp,
            additions,
            deletions,
        })
        .collect::<Vec<_>>();
    assert_eq!(activity.len(), nodes.len());
    let db = store::open_in_memory().unwrap();
    store::begin_repository_activity(&db, "repo", "head", 0).unwrap();
    store::append_repository_activity(&db, "repo", "head", 0, activity.len(), &activity).unwrap();
    store::begin_repository_activity_lines(&db, "repo", "head", activity.len() as u64).unwrap();
    store::append_repository_activity_lines(&db, "repo", "head", 0, &activity).unwrap();
    store::finish_repository_activity_lines(&db, "repo", "head", activity.len() as u64, || Ok(()))
        .unwrap();
    let (_, days) =
        store::get_repository_activity_days(&db, "repo", "head", 0, 0).unwrap().unwrap();
    assert_eq!(days.len(), 1);
    assert_eq!(days[0].commits, nodes.len() as u64);
    assert_eq!(days[0].additions, 3);
    assert_eq!(days[0].deletions, 2);
    assert_eq!(days[0].largest.len(), nodes.len() - 1);
    assert!(!days[0].largest.iter().any(|item| item.sha == merge.to_string()));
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
fn indexed_history_accepts_a_canonical_commit_id_seed() {
    let (directory, repo, merge) = fixture();
    let parent = repo.find_commit(merge).unwrap().parent_id(0).unwrap();
    let filter = GraphSeedFilter { hidden_refs: Vec::new(), solo_ref: Some(parent.to_string()) };
    let snapshot =
        capture_commit_history_snapshot(directory.path().to_str().unwrap(), Some(&filter), || {
            Ok(())
        })
        .unwrap();
    assert_eq!(snapshot.refs().tips().len(), 1);
    assert_eq!(snapshot.refs().tips()[0].target_oid(), parent.to_string());
    let mut nodes = Vec::new();
    let count = stream_commit_history(
        &snapshot,
        2,
        || Ok(()),
        |_, batch| {
            nodes.extend_from_slice(batch);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(count, 2);
    assert_eq!(nodes.len(), count as usize);
    assert!(nodes.iter().any(|node| node.sha == parent.to_string()));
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
fn capture_recovers_a_changed_ref_set_and_batch_limits_are_enforced() {
    let (directory, repo, merge) = fixture();
    let checkpoints = Cell::new(0);
    let result = capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || {
        checkpoints.set(checkpoints.get() + 1);
        if checkpoints.get() == 2 {
            commit(&repo, "refs/heads/main", "changed", 900, &[merge]);
        }
        Ok(())
    });
    let recovered = result.unwrap();
    assert_eq!(checkpoints.get(), 7);
    let expected_tip = repo.refname_to_id("refs/heads/main").unwrap().to_string();
    assert_eq!(
        recovered
            .refs()
            .tips()
            .iter()
            .find(|tip| tip.name() == "refs/heads/main")
            .map(|tip| tip.target_oid()),
        Some(expected_tip.as_str())
    );
    let snapshot =
        capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    for count in [0, 10_001] {
        assert!(matches!(
            stream_commit_history(
                &snapshot,
                count,
                || Ok(()),
                |_, _| panic!("invalid batch must not emit")
            ),
            Err(Error::Validation { .. })
        ));
    }
}

#[test]
fn capture_stops_after_bounded_ref_churn() {
    let (directory, repo, merge) = fixture();
    let checkpoints = Cell::new(0);
    let mut tip = merge;
    let result = capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || {
        let count = checkpoints.get() + 1;
        checkpoints.set(count);
        if count % 3 == 2 {
            tip = commit(
                &repo,
                "refs/heads/main",
                &format!("changed-{count}"),
                900 + count as i64,
                &[tip],
            );
        }
        Ok(())
    });
    assert!(matches!(
        result,
        Err(Error::HistoryIndexRetry {
            reason: shared_errors::HistoryIndexRetry::ReferencesChanged
        })
    ));
    assert_eq!(checkpoints.get(), 12);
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
fn progress_reports_selected_population_before_any_nonempty_batch() {
    let (directory, _, _) = fixture();
    let filter = GraphSeedFilter { hidden_refs: vec!["refs/heads/other".into()], solo_ref: None };
    let snapshot = capture_commit_history_snapshot(
        directory.path().to_str().expect("path"),
        Some(&filter),
        || Ok(()),
    )
    .expect("snapshot");
    let total = Cell::new(None);
    let calls = Cell::new(0);
    let count = git_engine::stream_commit_history_with_progress(
        &snapshot,
        2,
        || Ok(()),
        |population| {
            assert_eq!(calls.get(), 0);
            assert_eq!(population, 4);
            total.set(Some(population));
            Ok(())
        },
        |_, nodes| {
            assert_eq!(total.get(), Some(4));
            assert!(!nodes.is_empty());
            calls.set(calls.get() + 1);
            Ok(())
        },
    )
    .expect("stream");
    assert_eq!(count, 4);
    assert_eq!(calls.get(), 2);
}

#[test]
fn raw_preparation_uses_committer_time_and_ignores_message_and_signature_headers() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let tree = repo.treebuilder(None).unwrap().write().unwrap();
    let times = ["-120 -1100", "300 +1400", "300 -1200", "0 +0000", "\x0b200 +0000"];
    for (index, time) in times.iter().enumerate() {
        let raw = format!(
            "tree {tree}\nauthor Other <other@example.test> 99999 +0000\ncommitter Name > Alias <committer@example.test> {time}\ngpgsig fake\n committer Fake <fake@example.test> 999999 +0000\n\ncommit {index}\n\ncommitter Message <message@example.test> 999999 +0000\nparent {}\n",
            Oid::ZERO_SHA1
        );
        let oid = repo.odb().unwrap().write(git2::ObjectType::Commit, raw.as_bytes()).unwrap();
        repo.reference(&format!("refs/heads/time-{index}"), oid, false, "fixture").unwrap();
    }
    repo.set_head("refs/heads/time-0").unwrap();
    let snapshot =
        capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    let expected = get_commit_graph_from_snapshot(snapshot.refs()).unwrap();
    assert_eq!(expected.len(), times.len());
    let mut actual = Vec::new();
    let count = stream_commit_history(
        &snapshot,
        2,
        || Ok(()),
        |_, nodes| {
            actual.extend_from_slice(nodes);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(count, times.len() as u64);
    assert_eq!(serde_json::to_value(actual).unwrap(), serde_json::to_value(expected).unwrap());
}

#[test]
fn preparation_rejects_oversized_objects_before_reporting_population() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let oversized_message = "x".repeat(8 * 1024 * 1024 + 1);
    commit(&repo, "refs/heads/main", &oversized_message, 123, &[]);
    repo.set_head("refs/heads/main").unwrap();
    let snapshot =
        capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    let result = git_engine::stream_commit_history_with_progress(
        &snapshot,
        1,
        || Ok(()),
        |_| panic!("oversized object must fail during preparation"),
        |_, _| panic!("oversized object must not emit"),
    );
    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason.contains("bounded batch payload"))
    );
}

#[test]
fn replacement_refs_do_not_rewrite_captured_parent_edges() {
    let (directory, repo, merge) = fixture();
    let replacement = commit(&repo, "refs/heads/replacement", "replacement", 2000, &[]);
    repo.reference(&format!("refs/replace/{merge}"), replacement, false, "fixture").unwrap();
    let snapshot =
        capture_commit_history_snapshot(directory.path().to_str().unwrap(), None, || Ok(()))
            .unwrap();
    let expected = get_commit_graph_from_snapshot(snapshot.refs()).unwrap();
    assert_eq!(expected.len(), 6);
    let mut actual = Vec::new();
    stream_commit_history(
        &snapshot,
        2,
        || Ok(()),
        |_, nodes| {
            actual.extend_from_slice(nodes);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(actual.len(), 6);
    let original = actual.iter().find(|node| node.sha == merge.to_string()).unwrap();
    assert_eq!(original.parents.len(), 2);
    assert_eq!(original.summary, "merge");
    assert_eq!(serde_json::to_value(actual).unwrap(), serde_json::to_value(expected).unwrap());
}
