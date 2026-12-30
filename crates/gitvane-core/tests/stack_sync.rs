use git2::{Oid, Repository};
use gitvane_core::stack_commands::{
    AdoptedRewrite, STACK_SERVICES, create_stack_impl, sync_stack_impl,
};
use shared_types::{STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNode, StackProvenance};
use std::sync::Arc;

const REPOSITORY: &str = "repository";
const STORE_DIRECTORY: &str = "store";
const TRUNK: &str = "main";
const PARENT: &str = "parent";
const CHILD: &str = "child";
const STACK_ID: &str = "stack";
const SIGNATURE_NAME: &str = "fixture";
const SIGNATURE_EMAIL: &str = "fixture@example.com";

fn commit_on(repository: &Repository, branch: &str, parents: &[Oid], message: &str) -> Oid {
    let signature = test_support::signature(SIGNATURE_NAME, SIGNATURE_EMAIL);
    let oid = test_support::commit_blob_tree(repository, None, parents, &[], message, &signature);
    repository.reference(&format!("refs/heads/{branch}"), oid, true, message).expect("branch");
    oid
}

fn node(branch: &str, tip: Oid) -> StackNode {
    StackNode { branch_name: branch.to_owned(), tip_oid: tip.to_string(), provider_binding: None }
}

fn edge(child: &str, parent: &str, fork: Oid) -> StackEdge {
    StackEdge {
        child_branch: child.to_owned(),
        parent_branch: parent.to_owned(),
        fork_oid: fork.to_string(),
        primary: true,
    }
}

fn rewrite(branch: &str, tip: Oid) -> AdoptedRewrite {
    AdoptedRewrite { branch_name: branch.to_owned(), confirmed_tip: Some(tip.to_string()) }
}

#[tokio::test(flavor = "multi_thread")]
async fn amended_parent_and_child_keep_the_recorded_child_fork() {
    let root = tempfile::tempdir().expect("fixture root");
    let path = root.path().join(REPOSITORY);
    let repository = Repository::init(&path).expect("repository");
    let trunk = commit_on(&repository, TRUNK, &[], "trunk");
    let parent = commit_on(&repository, PARENT, &[trunk], "parent");
    let child = commit_on(&repository, CHILD, &[parent], "child");
    let canonical = path.canonicalize().expect("canonical path");
    let repo_path = canonical.to_str().expect("path is UTF-8").to_owned();
    let identity = git_engine::repository_identity(&repo_path).expect("repository identity");
    let stack = Stack {
        id: StackId::new(STACK_ID.to_string()),
        repository_identity: identity.to_str().expect("identity is UTF-8").to_string(),
        trunk_branch: TRUNK.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![node(PARENT, parent), node(CHILD, child)],
        edges: vec![edge(PARENT, TRUNK, trunk), edge(CHILD, PARENT, parent)],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let store =
        Arc::new(store::open_app_sql_store(&root.path().join(STORE_DIRECTORY)).expect("store"));
    create_stack_impl(&STACK_SERVICES, Arc::clone(&store), stack.clone(), canonical.clone())
        .expect("created stack");
    let record = store
        .load_stack_with_import(STACK_ID.to_string(), stack.repository_identity.clone())
        .await
        .expect("stack record")
        .expect("stored record");
    let stored = (STACK_SERVICES.stack_with_import_to_dto)(record).expect("stored stack");
    let amended_parent = commit_on(&repository, PARENT, &[trunk], "parent amended");
    let amended_child = commit_on(&repository, CHILD, &[parent], "child amended");
    let sync = |rewrites: Vec<AdoptedRewrite>| {
        sync_stack_impl(
            &STACK_SERVICES,
            Arc::clone(&store),
            repo_path.clone(),
            stored.clone(),
            &rewrites,
            canonical.clone(),
        )
    };

    assert!(sync(vec![rewrite(PARENT, amended_parent), rewrite(CHILD, child)]).is_err());
    let synced = sync(vec![rewrite(PARENT, amended_parent), rewrite(CHILD, amended_child)])
        .expect("adopted stack");

    let child_edge =
        synced.edges.iter().find(|edge| edge.child_branch == CHILD).expect("child edge");
    assert_eq!(child_edge.fork_oid, parent.to_string());
}
