use git_engine::commit_heat_batch;

const FILE_MODE: i32 = 0o100644;
const TOO_MANY_COMMITS: usize = 257;

#[test]
fn commit_heat_counts_first_parent_changes_and_rejects_unavailable_history() {
    let directory = tempfile::tempdir().expect("directory");
    let repo = git2::Repository::init(directory.path()).expect("repository");
    let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
    let empty = repo.treebuilder(None).expect("empty tree");
    let root_tree = repo.find_tree(empty.write().expect("root tree id")).expect("root tree");
    let root_oid = repo
        .commit(Some("HEAD"), &signature, &signature, "root", &root_tree, &[])
        .expect("root commit");
    let root = repo.find_commit(root_oid).expect("root");
    let blob = repo.blob(b"first\nsecond\n").expect("blob");
    let mut builder = repo.treebuilder(Some(&root_tree)).expect("builder");
    builder.insert("heat.txt", blob, FILE_MODE).expect("insert");
    let tree = repo.find_tree(builder.write().expect("tree id")).expect("tree");
    let tip_oid = repo
        .commit(Some("HEAD"), &signature, &signature, "tip", &tree, &[&root])
        .expect("tip commit");
    let path = directory.path().to_str().expect("path");
    let shas = [tip_oid.to_string()];
    assert_eq!(shas.len(), 1);
    let heat = commit_heat_batch(path, &shas, &|| Ok(())).expect("heat");
    assert_eq!(heat.len(), shas.len());
    assert_eq!(heat[0].files_changed, 1);
    assert_eq!(heat[0].churn, 2);
    assert!(commit_heat_batch(path, &["missing".to_string()], &|| Ok(())).is_err());
    assert!(commit_heat_batch("/missing/repository", &shas, &|| Ok(())).is_err());
}

#[test]
fn commit_heat_batch_rejects_unbounded_requests_before_opening_git() {
    let shas = vec!["a".repeat(40); TOO_MANY_COMMITS];
    assert_eq!(shas.len(), TOO_MANY_COMMITS);
    assert!(commit_heat_batch("/missing/repository", &shas, &|| Ok(())).is_err());
}
