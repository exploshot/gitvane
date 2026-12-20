use git2::{ObjectFormat, Repository, RepositoryInitOptions, Signature};

// see NGG-4257
const TRACKED: &str = "tracked.txt";
const UNTRACKED: &str = "untracked.txt";
const CONTENT: &[u8] = b"sha256\n";
const SUMMARY: &str = "initial";
const AUTHOR: &str = "GitVane";
const EMAIL: &str = "gitvane@example.invalid";
const HEAD_REF: &str = "HEAD";
const EXPECTED_COMMITS: usize = 1;
const EXPECTED_ENTRIES: usize = 1;

#[test]
fn sha256_repository_loads_graph_and_status() {
    let directory = tempfile::tempdir().expect("temporary directory");
    let mut options = RepositoryInitOptions::new();
    options.object_format(ObjectFormat::Sha256);
    let repo = Repository::init_opts(directory.path(), &options).expect("sha256 repository");
    assert_eq!(repo.object_format(), ObjectFormat::Sha256);
    std::fs::write(directory.path().join(TRACKED), CONTENT).expect("tracked file");
    let mut index = repo.index().expect("index");
    index.add_path(std::path::Path::new(TRACKED)).expect("stage tracked file");
    index.write().expect("write index");
    let tree_id = index.write_tree().expect("write tree");
    let tree = repo.find_tree(tree_id).expect("tree");
    let signature = Signature::now(AUTHOR, EMAIL).expect("signature");
    let commit = repo
        .commit(Some(HEAD_REF), &signature, &signature, SUMMARY, &tree, &[])
        .expect("commit")
        .to_string();
    assert_eq!(commit.len(), git_engine::SHA256_OID_HEX_LEN);
    std::fs::write(directory.path().join(UNTRACKED), CONTENT).expect("untracked file");
    let path = directory.path().to_str().expect("utf-8 path");

    let status = git_engine::get_repository_status_with_checkpoint(path, &|| Ok(()))
        .expect("sha256 repository status");
    assert_eq!(status.head_sha.as_deref(), Some(commit.as_str()));
    assert_eq!(status.entries.len(), EXPECTED_ENTRIES);

    let graph = git_engine::get_commit_graph(path).expect("sha256 commit graph");
    assert_eq!(graph.len(), EXPECTED_COMMITS);
    assert_eq!(graph[0].sha, commit);
    assert!(graph[0].parents.is_empty());
}
