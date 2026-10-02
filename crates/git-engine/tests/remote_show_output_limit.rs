use git2::{Repository, Signature};

const REMOTE_NAME: &str = "origin";
const REMOTE_BRANCH_COUNT: usize = 12000;
const EMPTY_TREE_MESSAGE: &str = "remote output fixture";
const TEST_AUTHOR: &str = "Output Limit Fixture";
const TEST_EMAIL: &str = "output-limit@example.test";
const FETCH_REFSPEC: &str = "+refs/heads/*:refs/remotes/origin/*";

#[test]
fn remote_show_rejects_oversized_advertised_branch_output() {
    let directory = tempfile::tempdir().unwrap();
    let local = Repository::init(directory.path()).unwrap();
    let remote_path = directory.path().join("remote.git");
    let remote = Repository::init_bare(&remote_path).unwrap();
    let tree = remote.find_tree(remote.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let signature = Signature::now(TEST_AUTHOR, TEST_EMAIL).unwrap();
    let commit = remote
        .commit(Some("refs/heads/main"), &signature, &signature, EMPTY_TREE_MESSAGE, &tree, &[])
        .unwrap();
    remote.set_head("refs/heads/main").unwrap();
    for branch_index in 0..REMOTE_BRANCH_COUNT {
        let branch = format!("refs/heads/generated/branch-{branch_index:05}");
        remote.reference(&branch, commit, false, EMPTY_TREE_MESSAGE).unwrap();
    }
    let remote_url = remote_path.to_str().unwrap();
    local.remote(REMOTE_NAME, remote_url).unwrap();
    local.config().unwrap().set_str("remote.origin.fetch", FETCH_REFSPEC).unwrap();

    let result = git_engine::show_remote(
        directory.path().to_str().unwrap(),
        REMOTE_NAME,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );

    assert!(matches!(
        result,
        Err(shared_errors::Error::OutputLimitExceeded { operation: "remote_show", .. })
    ));
}
