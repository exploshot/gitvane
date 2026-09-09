use git2::{Oid, Repository, Signature, Time};
use git_engine::{
    capture_commit_history_snapshot, get_commit_graph_from_snapshot, stream_first_parent_history,
    CommitHistorySnapshot,
};
use shared_errors::Error;
use shared_types::GraphSeedFilter;
use std::cell::Cell;

const PIN: &str = "refs/heads/pinned";
fn commit(repo: &Repository, reference: &str, message: &str, parents: &[Oid]) -> Oid {
    let blob = repo.blob(message.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert("tracked", blob, 0o100644).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = Signature::new("Fixture", "fixture@example.test", &Time::new(100, 0)).unwrap();
    let owned: Vec<_> = parents.iter().map(|oid| repo.find_commit(*oid).unwrap()).collect();
    let refs: Vec<_> = owned.iter().collect();
    repo.commit(Some(reference), &signature, &signature, message, &tree, &refs).unwrap()
}
struct Fixture {
    _directory: tempfile::TempDir,
    repo: Repository,
    root: Oid,
    left: Oid,
    right: Oid,
    tip: Oid,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let repo = Repository::init(directory.path()).unwrap();
        let root = commit(&repo, "refs/heads/base", "root", &[]);
        let left = commit(&repo, PIN, "left", &[root]);
        let right = commit(&repo, "refs/heads/visible", "right", &[root]);
        let tip = commit(&repo, PIN, "merge", &[left, right]);
        repo.set_head("refs/heads/visible").unwrap();
        Self { _directory: directory, repo, root, left, right, tip }
    }
    fn capture(&self) -> CommitHistorySnapshot {
        let filter = GraphSeedFilter { hidden_refs: vec![PIN.into()], solo_ref: None };
        capture_commit_history_snapshot(
            self.repo.workdir().unwrap().to_str().unwrap(),
            Some(&filter),
            || Ok(()),
        )
        .unwrap()
    }
}
fn chain(snapshot: &CommitHistorySnapshot, name: &str, tip: Oid) -> Vec<Oid> {
    let mut values = Vec::new();
    let count = stream_first_parent_history(
        snapshot,
        name,
        &tip.to_string(),
        || Ok(()),
        |oid| {
            values.push(oid);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(count, values.len() as u64);
    assert!(count > 0);
    values
}
#[test]
fn hidden_pin_uses_captured_first_parent_chain_and_excludes_second_parent() {
    let fixture = Fixture::new();
    let snapshot = fixture.capture();
    let visible = get_commit_graph_from_snapshot(snapshot.refs()).unwrap();
    assert_eq!(visible.len(), 2);
    assert!(visible.iter().any(|node| node.sha == fixture.root.to_string()));
    assert!(!visible.iter().any(|node| node.sha == fixture.tip.to_string()));
    assert_eq!(chain(&snapshot, PIN, fixture.tip), [fixture.tip, fixture.left, fixture.root]);
    assert_eq!(fixture.repo.find_reference(PIN).unwrap().target(), Some(fixture.tip));
    assert_eq!(fixture.repo.find_commit(fixture.tip).unwrap().tree().unwrap().len(), 1);
    let right = fixture.repo.find_commit(fixture.right).unwrap();
    assert_eq!(right.parent_id(0).unwrap(), fixture.root);
}
#[test]
fn moved_ref_and_annotated_tag_keep_immutable_peeled_binding() {
    let fixture = Fixture::new();
    let object = fixture.repo.find_object(fixture.tip, None).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.test").unwrap();
    let tag = fixture.repo.tag("pin", &object, &signature, "annotated", false).unwrap();
    assert_ne!(tag, fixture.tip);
    let captured = fixture.capture();
    let moved = commit(&fixture.repo, PIN, "later", &[fixture.tip]);
    assert_ne!(moved, fixture.tip);
    assert_eq!(chain(&captured, PIN, fixture.tip), [fixture.tip, fixture.left, fixture.root]);
    assert_eq!(chain(&captured, "refs/tags/pin", fixture.tip).len(), 3);
    assert!(captured.bound_pin_tip(PIN, &moved.to_string()).is_err());
    let fresh = fixture.capture();
    assert_ne!(fresh.identity(), captured.identity());
    assert_eq!(chain(&fresh, PIN, moved), [moved, fixture.tip, fixture.left, fixture.root]);
    assert_eq!(fixture.repo.find_reference(PIN).unwrap().target(), Some(moved));
}
#[test]
fn captured_shallow_boundary_stops_before_available_older_parent() {
    let fixture = Fixture::new();
    std::fs::write(fixture.repo.path().join("shallow"), format!("{}\n", fixture.left)).unwrap();
    let captured = fixture.capture();
    assert_eq!(captured.refs().shallow_boundaries().count(), 1);
    std::fs::remove_file(fixture.repo.path().join("shallow")).unwrap();
    assert_eq!(chain(&captured, PIN, fixture.tip), [fixture.tip, fixture.left]);
    assert_eq!(fixture.repo.find_commit(fixture.left).unwrap().parent_id(0).unwrap(), fixture.root);
}
#[test]
fn cancellation_and_emitter_errors_never_report_complete_population() {
    let fixture = Fixture::new();
    let snapshot = fixture.capture();
    let emitted = Cell::new(0);
    let result = stream_first_parent_history(
        &snapshot,
        PIN,
        &fixture.tip.to_string(),
        || {
            if emitted.get() == 1 {
                Err(Error::Validation { reason: "cancelled fixture".into() })
            } else {
                Ok(())
            }
        },
        |_| {
            emitted.set(emitted.get() + 1);
            Ok(())
        },
    );
    assert_eq!(emitted.get(), 1);
    assert!(matches!(result, Err(Error::Validation { reason }) if reason == "cancelled fixture"));
    let mut calls = 0;
    let failed = stream_first_parent_history(
        &snapshot,
        PIN,
        &fixture.tip.to_string(),
        || Ok(()),
        |_| {
            calls += 1;
            Err(Error::Validation { reason: "sink refused".into() })
        },
    );
    assert_eq!(calls, 1);
    assert!(matches!(failed, Err(Error::Validation { reason }) if reason == "sink refused"));
    assert_eq!(chain(&snapshot, PIN, fixture.tip).len(), 3);
}
#[test]
fn malformed_missing_and_mismatched_bindings_refuse_before_emission() {
    let fixture = Fixture::new();
    let snapshot = fixture.capture();
    let tip = fixture.tip.to_string();
    let rejected = [
        ("HEAD", tip.clone()),
        ("refs/heads/missing", tip.clone()),
        (PIN, "invalid".into()),
        (PIN, fixture.right.to_string()),
        ("refs/heads/../bad", tip),
    ];
    let mut emissions = 0;
    let results: Vec<_> = rejected
        .iter()
        .map(|(name, oid)| {
            stream_first_parent_history(
                &snapshot,
                name,
                oid,
                || Ok(()),
                |_| {
                    emissions += 1;
                    Ok(())
                },
            )
        })
        .collect();
    assert_eq!(results.len(), 5);
    assert!(results.iter().all(Result::is_err));
    assert_eq!(emissions, 0);
    assert_eq!(snapshot.bound_pin_tip(PIN, &fixture.tip.to_string()).unwrap(), fixture.tip);
}

#[test]
fn shallow_added_after_capture_does_not_truncate_immutable_chain() {
    let fixture = Fixture::new();
    let captured = fixture.capture();
    assert_eq!(captured.refs().shallow_boundaries().count(), 0);
    std::fs::write(fixture.repo.path().join("shallow"), format!("{}\n", fixture.tip)).unwrap();
    let changed = Repository::open(fixture.repo.workdir().unwrap()).unwrap();
    assert_eq!(changed.find_commit(fixture.tip).unwrap().parent_count(), 0);
    assert_eq!(chain(&captured, PIN, fixture.tip), [fixture.tip, fixture.left, fixture.root]);
    let fresh = fixture.capture();
    assert_eq!(fresh.refs().shallow_boundaries().count(), 1);
    assert_eq!(chain(&fresh, PIN, fixture.tip), [fixture.tip]);
}

#[test]
fn graft_added_after_capture_cannot_redirect_first_parent_to_second_parent() {
    let fixture = Fixture::new();
    let captured = fixture.capture();
    std::fs::create_dir_all(fixture.repo.path().join("info")).unwrap();
    std::fs::write(
        fixture.repo.path().join("info/grafts"),
        format!("{} {}\n", fixture.tip, fixture.right),
    )
    .unwrap();
    let changed = Repository::open(fixture.repo.workdir().unwrap()).unwrap();
    let redirected = changed.find_commit(fixture.tip).unwrap();
    assert_eq!(redirected.parent_count(), 1);
    assert_eq!(redirected.parent_id(0).unwrap(), fixture.right);
    assert_ne!(fixture.right, fixture.left);
    assert_eq!(chain(&captured, PIN, fixture.tip), [fixture.tip, fixture.left, fixture.root]);
    assert_eq!(changed.find_reference(PIN).unwrap().target(), Some(fixture.tip));
}

#[test]
fn missing_parent_after_capture_returns_error_after_exact_partial_prefix() {
    let fixture = Fixture::new();
    let captured = fixture.capture();
    let parent = fixture.left.to_string();
    let loose = fixture.repo.path().join("objects").join(&parent[..2]).join(&parent[2..]);
    assert!(loose.is_file());
    std::fs::remove_file(&loose).unwrap();
    let fresh = Repository::open(fixture.repo.workdir().unwrap()).unwrap();
    assert!(fresh.odb().unwrap().read(fixture.left).is_err());
    let mut prefix = Vec::new();
    let result = stream_first_parent_history(
        &captured,
        PIN,
        &fixture.tip.to_string(),
        || Ok(()),
        |oid| {
            prefix.push(oid);
            Ok(())
        },
    );
    assert_eq!(prefix, [fixture.tip]);
    assert!(matches!(result, Err(Error::Git { .. })));
    assert_eq!(fresh.find_reference(PIN).unwrap().target(), Some(fixture.tip));
}
