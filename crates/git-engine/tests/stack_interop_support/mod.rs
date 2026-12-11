use std::path::{Path, PathBuf};
use std::time::SystemTime;

use git_engine::ForeignStackImportRequest;
use git2::{Commit, ObjectType, Oid, Repository};
use shared_errors::{Error, StackRejection};
use shared_types::{
    ForeignStackTool, STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNode, StackProvenance,
};

use crate::common::bare_remote::{BareRemoteFixture, MAIN_BRANCH, MAIN_REF};
use crate::common::test_signature;

pub const REPOSITORY_IDENTITY: &str = "directory:stack-interop-fixture";
pub const PREVIEWED_AT_UNIX_MS: i64 = 1_760_000_000_000;
pub const IMPORTED_AT_UNIX_MS: i64 = 1_760_000_100_000;
const REF_PREFIX: &str = "refs/heads/";
const REF_LOG: &str = "stack interop fixture";
const FILE_MODE: i32 = 0o100644;
const GRAPHITE_REF_PREFIX: &str = "refs/branch-metadata/";
const GRAPHITE_CONFIG: &[u8] =
    include_bytes!("../fixtures/stack_interop/graphite/repo_config.json");
const GRAPHITE_BLOBS: [(&str, &[u8], &str); 6] = [
    (
        "CI_add_report_generation",
        include_bytes!(
            "../fixtures/stack_interop/graphite/branch_metadata/CI_add_report_generation.json"
        ),
        "0000000000000000000000000000000000000008",
    ),
    (
        "ABC-101-nested-report-hierarchy",
        include_bytes!(
            "../fixtures/stack_interop/graphite/branch_metadata/ABC-101-nested-report-hierarchy.json"
        ),
        "000000000000000000000000000000000000000f",
    ),
    (
        "ABC-102-services-missing-from-report",
        include_bytes!(
            "../fixtures/stack_interop/graphite/branch_metadata/ABC-102-services-missing-from-report.json"
        ),
        "0000000000000000000000000000000000000002",
    ),
    (
        "dependencies_try_overrides",
        include_bytes!(
            "../fixtures/stack_interop/graphite/branch_metadata/dependencies_try_overrides.json"
        ),
        "0000000000000000000000000000000000000005",
    ),
    (
        "fix-ci-with-package-feed",
        include_bytes!(
            "../fixtures/stack_interop/graphite/branch_metadata/fix-ci-with-package-feed.json"
        ),
        "000000000000000000000000000000000000000d",
    ),
    (
        "main",
        include_bytes!("../fixtures/stack_interop/graphite/branch_metadata/main.json"),
        "0000000000000000000000000000000000000015",
    ),
];
const GRAPHITE_CHILD: &str = "dependencies_try_overrides";
const GRAPHITE_PARENT: &str = "CI_add_report_generation";
const GRAPHITE_REF_LOG: &str = "Graphite fixture";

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

pub fn install_graphite_ref_capture(fixture: &BareRemoteFixture) -> Vec<PathBuf> {
    let repo = &fixture.local;
    let main = main_tip(repo);
    let mut tips = std::collections::BTreeMap::new();
    for (name, _, _) in GRAPHITE_BLOBS {
        if name != MAIN_BRANCH && name != GRAPHITE_CHILD {
            tips.insert(name, branch_commit(repo, name, main));
        }
    }
    let parent = *tips.get(GRAPHITE_PARENT).unwrap();
    tips.insert(GRAPHITE_CHILD, branch_commit(repo, GRAPHITE_CHILD, parent));
    let config_path = git_dir(fixture).join(".graphite_repo_config");
    std::fs::write(&config_path, GRAPHITE_CONFIG).unwrap();
    let mut paths = vec![config_path];
    for (name, bytes, expected_oid) in GRAPHITE_BLOBS {
        assert_eq!(Oid::hash_object(ObjectType::Blob, bytes).unwrap().to_string(), expected_oid);
        let mut document: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        let tip = if name == MAIN_BRANCH { main } else { *tips.get(name).unwrap() };
        document["branchRevision"] = serde_json::json!(tip.to_string());
        if let Some(parent_name) = document["parentBranchName"].as_str() {
            let parent_tip =
                if parent_name == MAIN_BRANCH { main } else { *tips.get(parent_name).unwrap() };
            document["parentBranchRevision"] = serde_json::json!(parent_tip.to_string());
        }
        if let Some(submitted) = document.get_mut("lastSubmittedVersion") {
            submitted["headSha"] = serde_json::json!(tip.to_string());
            submitted["baseSha"] = serde_json::json!(main.to_string());
        }
        let blob = repo.blob(&serde_json::to_vec(&document).unwrap()).unwrap();
        repo.reference(&format!("{GRAPHITE_REF_PREFIX}{name}"), blob, true, GRAPHITE_REF_LOG)
            .unwrap();
        paths.push(git_dir(fixture).join("refs").join("branch-metadata").join(name));
    }
    paths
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
        display_name: None,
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
