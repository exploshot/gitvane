use git2::{Oid, Repository, Signature};
use gitvane_core::stack_commands::{STACK_SERVICES, StackJobContext, create_stack_impl};
use shared_errors::Result;
use shared_types::{STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNode, StackProvenance};
use std::sync::Arc;

const REPOSITORY_A: &str = "repository-a";
const REPOSITORY_B: &str = "repository-b";
const REPOSITORY_ALIAS: &str = "repository-alias";
const STORE_DIRECTORY: &str = "store";
const TRUNK_BRANCH: &str = "main";
const FEATURE_BRANCH: &str = "feature";
const STACK_ID: &str = "stack";
const COMMIT_MESSAGE: &str = "fixture";
const SIGNATURE_NAME: &str = "fixture";
const SIGNATURE_EMAIL: &str = "fixture@example.com";

struct JobContext;

impl StackJobContext for JobContext {
    fn cancellation_requested(&self) -> Result<bool> {
        Ok(false)
    }

    fn complete_safe_point_cancellation(&self) -> Result<()> {
        Ok(())
    }
}

fn commit(repository: &Repository, parent: Option<Oid>) -> Oid {
    let tree_id = repository.treebuilder(None).expect("tree builder").write().expect("tree");
    let tree = repository.find_tree(tree_id).expect("empty tree");
    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL).expect("signature");
    let parents = parent
        .map(|oid| repository.find_commit(oid).expect("parent commit"))
        .into_iter()
        .collect::<Vec<_>>();
    let parent_refs = parents.iter().collect::<Vec<_>>();
    repository
        .commit(None, &signature, &signature, COMMIT_MESSAGE, &tree, &parent_refs)
        .expect("commit")
}

#[tokio::test(flavor = "multi_thread")]
async fn stack_creation_validates_the_admitted_repository_path() {
    let root = tempfile::tempdir().expect("fixture root");
    let repository_a_path = root.path().join(REPOSITORY_A);
    let repository_b_path = root.path().join(REPOSITORY_B);
    let alias_path = root.path().join(REPOSITORY_ALIAS);
    let repository_a = Repository::init(&repository_a_path).expect("repository A");
    let repository_b = Repository::init(&repository_b_path).expect("repository B");
    std::os::unix::fs::symlink(&repository_a_path, &alias_path).expect("initial repository alias");
    let admitted_path = alias_path.canonicalize().expect("admitted path");
    let trunk_oid = commit(&repository_b, None);
    repository_b
        .reference(&format!("refs/heads/{TRUNK_BRANCH}"), trunk_oid, true, COMMIT_MESSAGE)
        .expect("trunk reference");
    let feature_oid = commit(&repository_b, Some(trunk_oid));
    repository_b
        .reference(&format!("refs/heads/{FEATURE_BRANCH}"), feature_oid, true, COMMIT_MESSAGE)
        .expect("feature reference");
    std::fs::remove_file(&alias_path).expect("remove initial alias");
    std::os::unix::fs::symlink(&repository_b_path, &alias_path).expect("repository alias");

    let admitted_identity =
        git_engine::repository_identity(admitted_path.to_str().expect("admitted path is UTF-8"))
            .expect("repository identity");
    let stack = Stack {
        id: StackId::new(STACK_ID.to_string()),
        repository_identity: admitted_identity.to_str().expect("identity is UTF-8").to_string(),
        trunk_branch: TRUNK_BRANCH.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![StackNode {
            branch_name: FEATURE_BRANCH.to_string(),
            tip_oid: feature_oid.to_string(),
            provider_binding: None,
        }],
        edges: vec![StackEdge {
            child_branch: FEATURE_BRANCH.to_string(),
            parent_branch: TRUNK_BRANCH.to_string(),
            fork_oid: trunk_oid.to_string(),
            primary: true,
        }],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let store =
        Arc::new(store::open_app_sql_store(&root.path().join(STORE_DIRECTORY)).expect("store"));
    let result = create_stack_impl(
        &STACK_SERVICES,
        store,
        alias_path.to_str().expect("alias is UTF-8").to_string(),
        stack,
        admitted_path,
        &JobContext,
    );

    assert!(result.is_err());
    drop(repository_a);
}
