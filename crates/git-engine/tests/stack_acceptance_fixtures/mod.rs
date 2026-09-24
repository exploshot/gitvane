use std::path::PathBuf;

use git2::{Oid, Repository};
use git_engine::{StackRepository, ValidatedStack, STACK_ANCESTRY_MAX_COMMITS};
use rusqlite::Connection;
use shared_types::{Stack, StackEdge, StackId, StackNode, StackProvenance, STACK_SCHEMA_VERSION};

use crate::common::bare_remote::{BareRemoteFixture, MAIN_BRANCH, MAIN_REF};
use crate::stack_interop_support::{branch_commit, commit_on, git_dir, main_tip, set_branch};

pub const A: &str = "stack/a";
pub const B: &str = "stack/b";
pub const C: &str = "stack/c";
pub const D: &str = "stack/d";
pub const REPOSITORY_IDENTITY: &str = "directory:stack-acceptance";
pub const NOW_UNIX_MS: i64 = 1_760_000_000_000;
const STACK_ID: &str = "acceptance-stack";
const REF_LOG: &str = "acceptance fixture";
const FILE_MODE: i32 = 0o100644;

#[derive(Clone, Copy)]
pub enum Shape {
    Linear,
    FanOut,
    Diamond,
}

pub struct GraphFixture {
    pub git: BareRemoteFixture,
    pub stack: Stack,
}

impl GraphFixture {
    pub fn new(name: &str, shape: Shape) -> Self {
        let git = BareRemoteFixture::new(name);
        let repo = &git.local;
        let main = main_tip(repo);
        let first_a = branch_commit(repo, A, main);
        let a = if matches!(shape, Shape::Linear) {
            let next = commit_on(repo, &[first_a], "stack/a-followup");
            set_branch(repo, A, next);
            next
        } else {
            first_a
        };
        let b = branch_commit(repo, B, a);
        let c = branch_commit(repo, C, if matches!(shape, Shape::Linear) { b } else { a });
        let mut nodes = vec![node(A, a), node(B, b), node(C, c)];
        let mut edges = vec![edge(A, MAIN_BRANCH, main, true), edge(B, A, a, true)];
        edges.push(edge(
            C,
            if matches!(shape, Shape::Linear) { B } else { A },
            if matches!(shape, Shape::Linear) { b } else { a },
            true,
        ));
        if matches!(shape, Shape::Diamond) {
            let d = merge_commit(repo, b, c);
            set_branch(repo, D, d);
            nodes.push(node(D, d));
            edges.push(edge(D, B, b, true));
            edges.push(edge(D, C, c, false));
        }
        let stack = Stack {
            id: StackId::new(STACK_ID.to_string()),
            repository_identity: REPOSITORY_IDENTITY.to_string(),
            trunk_branch: MAIN_BRANCH.to_string(),
            schema_version: STACK_SCHEMA_VERSION,
            provenance: StackProvenance::Native {},
            nodes,
            edges,
            native_chain_overrides: Vec::new(),
            frozen_branches: Vec::new(),
        };
        Self { git, stack }
    }

    pub fn repo(&self) -> &Repository {
        &self.git.local
    }

    pub fn path(&self) -> &str {
        self.repo().workdir().unwrap().to_str().unwrap()
    }

    pub fn validated(&self) -> ValidatedStack {
        let repository = StackRepository::open(self.path(), STACK_ANCESTRY_MAX_COMMITS).unwrap();
        git_engine::validate_stack(&self.stack, &repository).unwrap()
    }

    pub fn advance_trunk(&self) -> Oid {
        let tip = main_tip(self.repo());
        let advanced = commit_on(self.repo(), &[tip], "acceptance-trunk-advance");
        self.repo().reference(MAIN_REF, advanced, true, REF_LOG).unwrap();
        advanced
    }

    pub fn tip(&self, branch: &str) -> Oid {
        self.repo().refname_to_id(&format!("refs/heads/{branch}")).unwrap()
    }
}

pub fn node(branch: &str, tip: Oid) -> StackNode {
    StackNode { branch_name: branch.to_string(), tip_oid: tip.to_string(), provider_binding: None }
}

pub fn edge(child: &str, parent: &str, fork: Oid, primary: bool) -> StackEdge {
    StackEdge {
        child_branch: child.to_string(),
        parent_branch: parent.to_string(),
        fork_oid: fork.to_string(),
        primary,
    }
}

pub fn merge_commit(repo: &Repository, primary: Oid, secondary: Oid) -> Oid {
    let first = repo.find_commit(primary).unwrap();
    let second = repo.find_commit(secondary).unwrap();
    let mut tree_builder = repo.treebuilder(Some(&first.tree().unwrap())).unwrap();
    let second_tree = second.tree().unwrap();
    for entry in second_tree.iter() {
        tree_builder.insert(entry.name().unwrap(), entry.id(), entry.filemode()).unwrap();
    }
    let tree = repo.find_tree(tree_builder.write().unwrap()).unwrap();
    let signature = crate::common::test_signature();
    repo.commit(None, &signature, &signature, "join", &tree, &[&first, &second]).unwrap()
}

pub fn commit_tree(repo: &Repository, parent: Oid, tree_source: Oid, message: &str) -> Oid {
    let parent = repo.find_commit(parent).unwrap();
    let tree = repo.find_commit(tree_source).unwrap().tree().unwrap();
    let signature = crate::common::test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&parent]).unwrap()
}

pub fn commit_file(
    repo: &Repository,
    parent: Oid,
    path: &str,
    content: &str,
    message: &str,
) -> Oid {
    let parent = repo.find_commit(parent).unwrap();
    let blob = repo.blob(content.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    builder.insert(path, blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = crate::common::test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&parent]).unwrap()
}

pub fn install_gh_capture(fixture: &BareRemoteFixture) -> PathBuf {
    let repo = &fixture.local;
    let main = main_tip(repo);
    let drifted = commit_on(repo, &[main], "trunk-advance-one");
    let advanced = commit_on(repo, &[drifted], "trunk-advance-two");
    set_branch(repo, MAIN_BRANCH, advanced);
    let alpha_one = branch_commit(repo, "feature/alpha-one", advanced);
    let alpha_two = branch_commit(repo, "feature/alpha-two", alpha_one);
    let beta_one = branch_commit(repo, "feature/beta-one", drifted);
    let beta_two = branch_commit(repo, "feature/beta-two", beta_one);
    let document = include_str!("../fixtures/stack_interop/gh_stack/captured.json")
        .replace("{{MAIN_HEAD}}", &advanced.to_string())
        .replace("{{ALPHA_ONE_HEAD}}", &alpha_one.to_string())
        .replace("{{ALPHA_TWO_HEAD}}", &alpha_two.to_string())
        .replace("{{DRIFTED_BASE}}", &drifted.to_string())
        .replace("{{BETA_ONE_HEAD}}", &beta_one.to_string())
        .replace("{{BETA_TWO_HEAD}}", &beta_two.to_string());
    assert!(!document.contains("{{"));
    let path = git_dir(fixture).join("gh-stack");
    std::fs::write(&path, document).unwrap();
    path
}

pub fn install_graphite_capture(fixture: &BareRemoteFixture) -> PathBuf {
    let repo = &fixture.local;
    let main = main_tip(repo);
    let parent = branch_commit(repo, "capture-parent", main);
    let left = branch_commit(repo, "capture-left", parent);
    let right = branch_commit(repo, "capture-right", parent);
    let sql = include_str!("../fixtures/stack_interop/graphite/captured_tree.sql")
        .replace("{{MAIN_OID}}", &main.to_string())
        .replace("{{PARENT_OID}}", &parent.to_string())
        .replace("{{LEFT_OID}}", &left.to_string())
        .replace("{{RIGHT_OID}}", &right.to_string());
    assert!(!sql.contains("{{"));
    let path = git_dir(fixture).join(".graphite_metadata.db");
    let connection = Connection::open(&path).unwrap();
    connection.execute_batch(&sql).unwrap();
    connection.close().unwrap();
    std::fs::write(
        git_dir(fixture).join(".graphite_repo_config"),
        include_str!("../fixtures/stack_interop/graphite/captured_tree_config.json"),
    )
    .unwrap();
    std::fs::write(
        git_dir(fixture).join(".graphite_pr_info"),
        include_str!("../fixtures/stack_interop/graphite/captured_tree_pr_info.json"),
    )
    .unwrap();
    path
}

pub fn install_gitbutler_capture(fixture: &BareRemoteFixture) -> PathBuf {
    let repo = &fixture.local;
    repo.config()
        .unwrap()
        .set_str("gitbutler.project.targetref", "refs/remotes/origin/main")
        .unwrap();
    let main = main_tip(repo);
    let a = branch_commit(repo, "lane-a", main);
    let b = branch_commit(repo, "lane-b", a);
    let c = branch_commit(repo, "lane-c2", b);
    let sql = include_str!("../fixtures/stack_interop/git_butler/captured_state.sql")
        .replace("b4f8bcd7803fdffecb746059f65a0a38cb9f7809", &a.to_string())
        .replace("250d44ac583afcf47970f8ab6231f0424d97ac95", &b.to_string())
        .replace("5db61fc92388404390e0ce869e9ec35446a6763e", &c.to_string());
    let directory = git_dir(fixture).join("gitbutler");
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("but.sqlite");
    let connection = Connection::open(&path).unwrap();
    connection.execute_batch(&sql).unwrap();
    connection.close().unwrap();
    path
}
