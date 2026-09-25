use std::path::{Path, PathBuf};
use std::time::SystemTime;

use git2::{Commit, Oid, Repository};
use git_engine::ForeignStackImportRequest;
use shared_errors::{Error, StackRejection};
use shared_types::{
    ForeignStackTool, Stack, StackEdge, StackId, StackNode, StackProvenance, STACK_SCHEMA_VERSION,
};

use crate::common::bare_remote::{BareRemoteFixture, MAIN_BRANCH, MAIN_REF};
use crate::common::test_signature;

pub const REPOSITORY_IDENTITY: &str = "directory:stack-interop-fixture";
pub const PREVIEWED_AT_UNIX_MS: i64 = 1_760_000_000_000;
pub const IMPORTED_AT_UNIX_MS: i64 = 1_760_000_100_000;
const REF_PREFIX: &str = "refs/heads/";
const REF_LOG: &str = "stack interop fixture";
const FILE_MODE: i32 = 0o100644;

type EdgeTriple = (String, String, String);

pub struct FileState {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub modified: SystemTime,
}

pub fn repo_path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

pub fn git_dir(fixture: &BareRemoteFixture) -> &Path {
    fixture.local.path()
}

pub fn install_capture(
    fixture: &BareRemoteFixture,
    objects: &Path,
    refs: &str,
    expected_refs: usize,
) {
    let pack_files: Vec<PathBuf> =
        std::fs::read_dir(objects).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(pack_files.len(), 2);
    let destination = git_dir(fixture).join("objects/pack");
    for path in pack_files {
        std::fs::copy(&path, destination.join(path.file_name().unwrap())).unwrap();
    }
    let entries: Vec<(&str, &str)> =
        refs.lines().map(|line| line.split_once(' ').unwrap()).collect();
    assert_eq!(entries.len(), expected_refs);
    for (name, target) in entries {
        fixture.local.reference(name, Oid::from_str(target).unwrap(), true, REF_LOG).unwrap();
    }
}

pub fn request(
    fixture: &BareRemoteFixture,
    tool: ForeignStackTool,
) -> ForeignStackImportRequest<'_> {
    ForeignStackImportRequest {
        repo_path: repo_path(fixture),
        tool,
        repository_identity: REPOSITORY_IDENTITY,
    }
}

pub fn main_tip(repo: &Repository) -> Oid {
    repo.refname_to_id(MAIN_REF).unwrap()
}

pub fn commit_on(repo: &Repository, parents: &[Oid], label: &str) -> Oid {
    let parent_commits: Vec<Commit<'_>> =
        parents.iter().map(|parent| repo.find_commit(*parent).unwrap()).collect();
    let base_tree = parent_commits.first().map(|parent| parent.tree().unwrap());
    let blob = repo.blob(label.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(base_tree.as_ref()).unwrap();
    builder.insert(format!("{}.txt", label.replace('/', "-")), blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let parent_refs: Vec<&Commit<'_>> = parent_commits.iter().collect();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, label, &tree, &parent_refs).unwrap()
}

pub fn set_branch(repo: &Repository, branch_name: &str, oid: Oid) {
    repo.reference(&format!("{REF_PREFIX}{branch_name}"), oid, true, REF_LOG).unwrap();
}

pub fn branch_commit(repo: &Repository, branch_name: &str, parent: Oid) -> Oid {
    let oid = commit_on(repo, &[parent], branch_name);
    set_branch(repo, branch_name, oid);
    oid
}

pub fn file_states(paths: &[PathBuf]) -> Vec<FileState> {
    paths
        .iter()
        .map(|path| FileState {
            path: path.clone(),
            bytes: std::fs::read(path).unwrap(),
            modified: std::fs::metadata(path).unwrap().modified().unwrap(),
        })
        .collect()
}

pub fn assert_files_unchanged(before: &[FileState]) {
    assert!(!before.is_empty());
    for state in before {
        assert_eq!(std::fs::read(&state.path).unwrap(), state.bytes, "{:?}", state.path);
        assert_eq!(
            std::fs::metadata(&state.path).unwrap().modified().unwrap(),
            state.modified,
            "{:?}",
            state.path
        );
    }
}

pub fn ref_snapshot(repo: &Repository) -> Vec<(String, Oid)> {
    let mut refs: Vec<(String, Oid)> = repo
        .references()
        .unwrap()
        .map(|reference| {
            let reference = reference.unwrap();
            let name = reference.name().unwrap().to_string();
            let target = reference.resolve().unwrap().target().unwrap();
            (name, target)
        })
        .collect();
    refs.sort();
    refs
}

pub fn stack_rejection(error: Error) -> StackRejection {
    match error {
        Error::Stack { reason } => reason,
        other => panic!("expected a stack rejection: {other:?}"),
    }
}

pub fn assert_validation(error: Error) {
    assert!(matches!(error, Error::Validation { .. }), "{error:?}");
}

pub fn edge_triples(stack: &Stack) -> Vec<EdgeTriple> {
    let mut triples: Vec<EdgeTriple> = stack
        .edges
        .iter()
        .map(|edge| {
            assert!(edge.primary);
            (edge.child_branch.clone(), edge.parent_branch.clone(), edge.fork_oid.clone())
        })
        .collect();
    triples.sort();
    triples
}

pub fn node_names(stack: &Stack) -> Vec<String> {
    stack.nodes.iter().map(|node| node.branch_name.clone()).collect()
}

pub fn native_stack(repo: &Repository, id: &str, branch_name: &str, fork: Oid) -> Stack {
    Stack {
        id: StackId::new(id.to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![StackNode {
            branch_name: branch_name.to_string(),
            tip_oid: repo.refname_to_id(&format!("{REF_PREFIX}{branch_name}")).unwrap().to_string(),
            provider_binding: None,
        }],
        edges: vec![StackEdge {
            child_branch: branch_name.to_string(),
            parent_branch: MAIN_BRANCH.to_string(),
            fork_oid: fork.to_string(),
            primary: true,
        }],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}
