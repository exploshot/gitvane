use std::collections::BTreeMap;

use git2::{ObjectType, Repository, Signature};

fn commit(repo: &Repository) -> git2::Oid {
    let tree_id = repo.treebuilder(None).unwrap().write().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let signature = Signature::now("Seed test", "seed@example.test").unwrap();
    repo.commit(Some("HEAD"), &signature, &signature, "seed", &tree, &[]).unwrap()
}

#[test]
fn header_snapshot_matches_peeling_for_direct_symbolic_and_nested_tag_refs() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let id = commit(&repo);
    let object = repo.find_object(id, None).unwrap();
    repo.reference("refs/remotes/origin/duplicate", id, true, "fixture").unwrap();
    repo.reference_symbolic(
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/duplicate",
        true,
        "fixture",
    )
    .unwrap();
    let signature = Signature::now("Seed test", "seed@example.test").unwrap();
    let tag = repo.tag("annotated", &object, &signature, "tag", false).unwrap();
    repo.tag("nested", &repo.find_object(tag, None).unwrap(), &signature, "nested", false).unwrap();
    repo.tag_lightweight("light", &object, false).unwrap();
    let blob = repo.blob(b"not a commit").unwrap();
    repo.tag_lightweight("blob", &repo.find_object(blob, None).unwrap(), false).unwrap();
    let tree = repo.find_commit(id).unwrap().tree().unwrap();
    repo.tag("tree", tree.as_object(), &signature, "tree tag", false).unwrap();

    let mut expected = BTreeMap::new();
    expected.insert("HEAD".to_string(), id.to_string());
    let refs = repo.references().unwrap().collect::<Result<Vec<_>, _>>().unwrap();
    assert_eq!(refs.len(), 8);
    for reference in refs {
        let peeled = reference.peel(ObjectType::Any).unwrap();
        if peeled.kind() == Some(ObjectType::Commit) {
            expected.insert(reference.name().unwrap().to_string(), peeled.id().to_string());
        }
    }
    let snapshot =
        git_engine::capture_commit_graph_refs(directory.path().to_str().unwrap()).unwrap();
    let actual = snapshot
        .tips()
        .iter()
        .map(|tip| (tip.name().to_string(), tip.target_oid().to_string()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(actual, expected);
}

#[test]
fn missing_direct_ref_object_is_still_an_error() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    commit(&repo);
    std::fs::write(
        repo.path().join("refs/heads/missing"),
        "1111111111111111111111111111111111111111\n",
    )
    .unwrap();
    assert!(git_engine::capture_commit_graph_refs(directory.path().to_str().unwrap()).is_err());
}

#[test]
fn snapshot_reads_commit_headers_but_graph_still_validates_payloads() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    commit(&repo);
    let invalid =
        repo.odb().unwrap().write(ObjectType::Commit, b"invalid commit payload\n").unwrap();
    std::fs::write(repo.path().join("refs/heads/invalid"), format!("{invalid}\n")).unwrap();
    let path = directory.path().to_str().unwrap();
    let snapshot = git_engine::capture_commit_graph_refs(path).unwrap();
    assert!(
        snapshot.tips().iter().any(
            |tip| tip.name() == "refs/heads/invalid" && tip.target_oid() == invalid.to_string()
        )
    );
    assert!(git_engine::get_commit_graph(path).is_err());
}
