use crate::common;

use common::{
    bare_remote::{BareRemoteFixture, FETCH_REFSPEC, MAIN_BRANCH, MAIN_REF, ORIGIN, TRACKING_REF},
    test_signature,
};
use git_engine::{
    CommitAncestry, ProviderBaseLink, STACK_ANCESTRY_MAX_COMMITS, STACK_DISCOVERY_MAX_BRANCHES,
    STACK_MAX_NODES, StackDiscovery, StackRepository, ValidatedStack, validate_stack,
};
use git2::{Commit, Oid, Repository};
use shared_errors::{Error, StackRejection};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{
    StackEdge, StackNode, StackNodeOutcome, StackProvenance, StackProviderBinding,
    StackReconciliation,
};

const BRANCH_A: &str = "stack/a";
const BRANCH_B: &str = "stack/b";
const BRANCH_C: &str = "stack/c";
const BRANCH_D: &str = "stack/d";
const LATE_PARENT_BRANCH: &str = "stack/z";
const OTHER_BOTTOM_BRANCH: &str = "other/bottom";
const OTHER_TOP_BRANCH: &str = "other/top";
const OTHER_LEAF_BRANCH: &str = "other/leaf";
const AMENDED_LABEL: &str = "stack/a-amended";
const SOLO_BRANCH: &str = "solo";
const PARKED_BRANCH: &str = "parked";
const REMOTE_ONLY_BRANCH: &str = "stack/remote-only";
const BULK_BRANCH_PREFIX: &str = "bulk/";
const ORIGIN_HEAD_REF: &str = "refs/remotes/origin/HEAD";
const REF_PREFIX: &str = "refs/heads/";
const REF_LOG: &str = "stack fixture";
const FILE_MODE: i32 = 0o100644;
const REPOSITORY_IDENTITY: &str = "directory:stack-fixture";
const ACCOUNT_ID: &str = "account-1";
const REMOTE_REPOSITORY_ID: &str = "remote-1";
const OTHER_REMOTE_REPOSITORY_ID: &str = "remote-2";
const ABBREVIATED_OID_LENGTH: usize = 12;
const MISSING_COMMIT_OID: &str = "1234567890abcdef1234567890abcdef12345678";
const SMALL_WALK_BOUND: usize = 2;
const EMPTY_WALK_BOUND: usize = 0;
const FIRST_CHANGE_REQUEST: u64 = 11;
const LATER_CHANGE_REQUEST: u64 = 20;
const LINEAR_BRANCHES: [&str; 3] = [BRANCH_A, BRANCH_B, BRANCH_C];
const AUTOMATIC_BRANCHES: [&str; 3] = [BRANCH_C, BRANCH_A, BRANCH_B];
const FAN_OUT_BRANCHES: [&str; 3] = [BRANCH_A, BRANCH_B, BRANCH_C];
const JOIN_BRANCHES: [&str; 4] = [BRANCH_A, BRANCH_B, BRANCH_C, BRANCH_D];
const REJECTED_PROVIDER_INPUTS: usize = 3;

fn repo_path(fixture: &BareRemoteFixture) -> &str {
    fixture.local.workdir().unwrap().to_str().unwrap()
}

fn open(fixture: &BareRemoteFixture) -> StackRepository {
    StackRepository::open(repo_path(fixture), STACK_ANCESTRY_MAX_COMMITS).unwrap()
}

fn main_tip(repo: &Repository) -> Oid {
    repo.refname_to_id(MAIN_REF).unwrap()
}

fn commit_on(repo: &Repository, parents: &[Oid], label: &str) -> Oid {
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

fn set_branch(repo: &Repository, branch_name: &str, oid: Oid) {
    repo.reference(&format!("{REF_PREFIX}{branch_name}"), oid, true, REF_LOG).unwrap();
}

fn branch_commit(repo: &Repository, branch_name: &str, parents: &[Oid]) -> Oid {
    let oid = commit_on(repo, parents, branch_name);
    set_branch(repo, branch_name, oid);
    oid
}

struct Linear {
    a: Oid,
    b: Oid,
    c: Oid,
}

fn linear(repo: &Repository) -> Linear {
    let a = branch_commit(repo, BRANCH_A, &[main_tip(repo)]);
    let b = branch_commit(repo, BRANCH_B, &[a]);
    let c = branch_commit(repo, BRANCH_C, &[b]);
    Linear { a, b, c }
}

fn only_stack(discovery: StackDiscovery) -> ValidatedStack {
    assert!(discovery.rejected.is_empty(), "no candidate stack may be rejected");
    assert_eq!(discovery.stacks.len(), 1, "exactly one candidate stack expected");
    discovery.stacks.into_iter().next().unwrap()
}

fn edge_of<'a>(validated: &'a ValidatedStack, child: &str, parent: &str) -> &'a StackEdge {
    validated
        .stack()
        .edges
        .iter()
        .find(|edge| edge.child_branch == child && edge.parent_branch == parent)
        .unwrap_or_else(|| panic!("edge {child} -> {parent} must be discovered"))
}

fn node_names(validated: &ValidatedStack) -> Vec<&str> {
    validated.ordered_nodes().iter().map(|node: &StackNode| node.branch_name.as_str()).collect()
}

fn outcome(outcomes: &[StackReconciliation], branch_name: &str) -> StackNodeOutcome {
    outcomes
        .iter()
        .find(|entry| entry.branch_name == branch_name)
        .map(|entry| entry.outcome.clone())
        .unwrap_or_else(|| panic!("{branch_name} must be reconciled"))
}

fn stack_rejection(error: Error) -> StackRejection {
    match error {
        Error::Stack { reason } => reason,
        other => panic!("expected a stack rejection: {other:?}"),
    }
}

fn binding(target_branch: &str, number: u64, state: ProviderRequestState) -> StackProviderBinding {
    StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: ACCOUNT_ID.to_string(),
        remote_repository_id: REMOTE_REPOSITORY_ID.to_string(),
        source_repository_id: None,
        change_request_number: number,
        last_seen_head_oid: Oid::ZERO_SHA1.to_string(),
        target_branch: target_branch.to_string(),
        state,
    }
}

fn link(head: &str, base: &str, number: u64, state: ProviderRequestState) -> ProviderBaseLink {
    ProviderBaseLink { head_branch: head.to_string(), binding: binding(base, number, state) }
}

fn assert_drifted_parent_is_not_discovered(stacks: &StackRepository) {
    let validated =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());
    assert_eq!(node_names(&validated), vec![BRANCH_B, BRANCH_C]);
    assert_eq!(validated.stack().nodes.len(), 2);
    assert_eq!(edge_of(&validated, BRANCH_B, MAIN_BRANCH).parent_branch, MAIN_BRANCH);
    assert_eq!(edge_of(&validated, BRANCH_C, BRANCH_B).parent_branch, BRANCH_B);
    let outcomes = stacks.reconcile(&validated).unwrap();
    assert_eq!(outcomes.len(), 2);
    assert_eq!(outcome(&outcomes, BRANCH_B), StackNodeOutcome::InSync);
    assert_eq!(outcome(&outcomes, BRANCH_C), StackNodeOutcome::InSync);
}

#[test]
fn linear_stack_is_discovered_from_local_fork_points_and_reconciles_in_sync() {
    let fixture = BareRemoteFixture::new("stack-linear");
    let repo = &fixture.local;
    let trunk = main_tip(repo);
    let commits = linear(repo);
    branch_commit(repo, SOLO_BRANCH, &[trunk]);
    set_branch(repo, PARKED_BRANCH, trunk);
    let stacks = open(&fixture);

    let validated =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());
    assert_eq!(node_names(&validated), LINEAR_BRANCHES.to_vec());
    assert_eq!(validated.stack().edges.len(), LINEAR_BRANCHES.len());
    assert_eq!(validated.stack().provenance, StackProvenance::Native {});
    assert_eq!(edge_of(&validated, BRANCH_A, MAIN_BRANCH).fork_oid, trunk.to_string());
    assert_eq!(edge_of(&validated, BRANCH_B, BRANCH_A).fork_oid, commits.a.to_string());
    assert_eq!(edge_of(&validated, BRANCH_C, BRANCH_B).fork_oid, commits.b.to_string());
    assert!(validated.stack().edges.iter().all(|edge| edge.primary));

    let outcomes = stacks.reconcile(&validated).unwrap();
    assert_eq!(outcomes.len(), LINEAR_BRANCHES.len());
    assert!(outcomes.iter().all(|entry| entry.outcome == StackNodeOutcome::InSync));
}

#[test]
fn merged_stack_child_is_not_inferred_as_parent_or_child() {
    const PHASE: &str = "phase4";
    const POLISH: &str = "p4/polish";
    const OTHER_BRANCHES: [&str; 4] = ["int26", "p4/flows", "p4/insights", "p4/msg"];
    let fixture = BareRemoteFixture::new("stack-merged-child");
    let repo = &fixture.local;
    let phase_base = branch_commit(repo, PHASE, &[main_tip(repo)]);
    for branch in OTHER_BRANCHES {
        branch_commit(repo, branch, &[phase_base]);
    }
    let polish_tip = branch_commit(repo, POLISH, &[phase_base]);
    branch_commit(repo, PHASE, &[phase_base, polish_tip]);

    let discovery = open(&fixture).discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap();
    assert!(discovery.rejected.is_empty());
    assert!(discovery.stacks.is_empty());
}

#[test]
fn local_discovery_excludes_equal_tips_and_merged_branches_from_a_strict_chain() {
    const MERGED: &str = "p4/merged";
    const ALIASES: [&str; 4] = ["p4/1799", "p4/1805", "p4/1807", "p4/1808"];
    const PARENT: &str = "p4/1806";
    const PHASE: &str = "phase4";
    const EXPECTED_BRANCHES: usize = 8;
    const EXPECTED_NODES: [&str; 2] = [PARENT, PHASE];
    let fixture = BareRemoteFixture::new("stack-equal-tip-merged");
    let repo = &fixture.local;
    let merged_tip = branch_commit(repo, MERGED, &[main_tip(repo)]);
    branch_commit(repo, MAIN_BRANCH, &[merged_tip]);
    let shared_tip = commit_on(repo, &[main_tip(repo)], "shared-tip");
    for alias in ALIASES {
        set_branch(repo, alias, shared_tip);
    }
    set_branch(repo, PHASE, shared_tip);
    let parent_tip = branch_commit(repo, PARENT, &[shared_tip]);
    let phase_tip = branch_commit(repo, PHASE, &[parent_tip]);
    assert_eq!(repo.branches(Some(git2::BranchType::Local)).unwrap().count(), EXPECTED_BRANCHES);

    let discovery = open(&fixture).discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap();
    let validated = only_stack(discovery);
    assert_eq!(node_names(&validated), EXPECTED_NODES.to_vec());
    assert_eq!(validated.stack().nodes.len(), EXPECTED_NODES.len());
    assert_eq!(validated.stack().edges.len(), EXPECTED_NODES.len());
    assert_eq!(edge_of(&validated, PARENT, MAIN_BRANCH).fork_oid, main_tip(repo).to_string());
    assert_eq!(edge_of(&validated, PHASE, PARENT).fork_oid, parent_tip.to_string());
    assert_eq!(validated.stack().nodes.last().unwrap().tip_oid, phase_tip.to_string());
}

#[test]
fn automatic_local_discovery_orders_three_branches_and_excludes_a_sibling() {
    let fixture = BareRemoteFixture::new("stack-automatic-linear");
    let repo = &fixture.local;
    let trunk = main_tip(repo);
    let first = branch_commit(repo, AUTOMATIC_BRANCHES[0], &[trunk]);
    let second = branch_commit(repo, AUTOMATIC_BRANCHES[1], &[first]);
    branch_commit(repo, AUTOMATIC_BRANCHES[2], &[second]);
    branch_commit(repo, SOLO_BRANCH, &[trunk]);
    repo.set_head(&format!("{REF_PREFIX}{}", AUTOMATIC_BRANCHES[2])).unwrap();

    let validated =
        only_stack(open(&fixture).discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap());
    assert_eq!(node_names(&validated), AUTOMATIC_BRANCHES.to_vec());
    assert_eq!(validated.stack().nodes.len(), AUTOMATIC_BRANCHES.len());
    let stored_order: Vec<&str> =
        validated.stack().nodes.iter().map(|node| node.branch_name.as_str()).collect();
    assert_eq!(stored_order, AUTOMATIC_BRANCHES);
    assert!(!validated.stack().nodes.iter().any(|node| node.branch_name == SOLO_BRANCH));
    assert_eq!(edge_of(&validated, BRANCH_A, BRANCH_C).parent_branch, BRANCH_C);
    assert_eq!(edge_of(&validated, BRANCH_B, BRANCH_A).parent_branch, BRANCH_A);
    assert_eq!(validated.stack().trunk_branch, MAIN_BRANCH);

    let listed_id = validated.stack().id.clone();
    let previous = repo.refname_to_id(&format!("{REF_PREFIX}{}", AUTOMATIC_BRANCHES[2])).unwrap();
    branch_commit(repo, AUTOMATIC_BRANCHES[2], &[previous]);
    let changed =
        only_stack(open(&fixture).discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap());
    assert_eq!(changed.stack().nodes.len(), AUTOMATIC_BRANCHES.len());
    assert_ne!(changed.stack().id, listed_id);
}

#[test]
fn automatic_local_discovery_detects_plain_chain_without_reflogs() {
    let fixture = BareRemoteFixture::new("stack-automatic-no-reflogs");
    let repo = &fixture.local;
    let trunk = main_tip(repo);
    let commits = linear(repo);
    branch_commit(repo, SOLO_BRANCH, &[trunk]);
    for branch in [BRANCH_A, BRANCH_B, BRANCH_C, SOLO_BRANCH] {
        let log_path = repo.path().join("logs").join(REF_PREFIX).join(branch);
        assert!(log_path.is_file());
        std::fs::remove_file(log_path).unwrap();
    }

    let validated =
        only_stack(open(&fixture).discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap());
    assert_eq!(node_names(&validated), LINEAR_BRANCHES.to_vec());
    assert_eq!(edge_of(&validated, BRANCH_A, MAIN_BRANCH).fork_oid, trunk.to_string());
    assert_eq!(edge_of(&validated, BRANCH_B, BRANCH_A).fork_oid, commits.a.to_string());
    assert_eq!(edge_of(&validated, BRANCH_C, BRANCH_B).fork_oid, commits.b.to_string());
    assert!(!validated.stack().nodes.iter().any(|node| node.branch_name == SOLO_BRANCH));
}

#[test]
fn local_discovery_excludes_trunk_and_branches_at_its_tip() {
    const PHASE: &str = "phase4";
    const CAL: &str = "p4/cal";
    const KC: &str = "p4/kc";
    const PHASE_TRACKING_REF: &str = "refs/remotes/origin/phase4";
    const LOCAL_BRANCHES: usize = 4;
    let fixture = BareRemoteFixture::new("stack-trunk-aliases");
    let repo = &fixture.local;
    let phase_tip = branch_commit(repo, PHASE, &[main_tip(repo)]);
    set_branch(repo, CAL, phase_tip);
    set_branch(repo, KC, phase_tip);
    assert_eq!(repo.branches(Some(git2::BranchType::Local)).unwrap().count(), LOCAL_BRANCHES);

    let discovery = open(&fixture).discover_local_stacks(REPOSITORY_IDENTITY, PHASE).unwrap();
    assert!(discovery.stacks.is_empty());
    assert!(discovery.rejected.is_empty());

    repo.reference(PHASE_TRACKING_REF, phase_tip, true, REF_LOG).unwrap();
    repo.reference_symbolic(ORIGIN_HEAD_REF, PHASE_TRACKING_REF, true, REF_LOG).unwrap();
    let automatic = open(&fixture).discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap();
    assert!(automatic.stacks.is_empty());
    assert!(automatic.rejected.is_empty());
}

#[test]
fn automatic_local_discovery_finds_init_develop_without_config_or_origin_head() {
    const DEVELOP: &str = "develop";
    let directory = tempfile::tempdir().unwrap();
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(DEVELOP).unwrap();
    let repo = Repository::init_opts(directory.path(), &options).unwrap();
    let root = commit_on(&repo, &[], "root");
    set_branch(&repo, DEVELOP, root);
    let first = branch_commit(&repo, BRANCH_A, &[root]);
    branch_commit(&repo, BRANCH_B, &[first]);
    repo.set_head(&format!("{REF_PREFIX}{BRANCH_B}")).unwrap();
    assert!(
        repo.config()
            .unwrap()
            .open_level(git2::ConfigLevel::Local)
            .unwrap()
            .get_string("init.defaultBranch")
            .is_err()
    );
    assert!(repo.find_reference("refs/remotes/origin/HEAD").is_err());

    let repository =
        StackRepository::open(directory.path().to_str().unwrap(), STACK_ANCESTRY_MAX_COMMITS)
            .unwrap();
    let discovery = repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap();
    let stack = only_stack(discovery);
    assert_eq!(stack.stack().trunk_branch, DEVELOP);
    assert_eq!(stack.stack().nodes.len(), 2);
}

#[test]
fn automatic_local_discovery_ignores_unrelated_orphan_branch_when_finding_trunk() {
    const ORPHAN_BRANCH: &str = "gh-pages";
    let directory = tempfile::tempdir().unwrap();
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(MAIN_BRANCH).unwrap();
    let repo = Repository::init_opts(directory.path(), &options).unwrap();
    let trunk = commit_on(&repo, &[], "main-root");
    set_branch(&repo, MAIN_BRANCH, trunk);
    let first = branch_commit(&repo, BRANCH_A, &[trunk]);
    branch_commit(&repo, BRANCH_B, &[first]);
    let orphan = commit_on(&repo, &[], "orphan-root");
    set_branch(&repo, ORPHAN_BRANCH, orphan);
    repo.set_head(&format!("{REF_PREFIX}{BRANCH_B}")).unwrap();

    let local_branch_count = repo.branches(Some(git2::BranchType::Local)).unwrap().count();
    assert!(local_branch_count >= 4);
    assert!(repo.find_reference("refs/remotes/origin/HEAD").is_err());
    assert!(
        repo.config()
            .unwrap()
            .open_level(git2::ConfigLevel::Local)
            .unwrap()
            .get_string("init.defaultBranch")
            .is_err()
    );

    let repository =
        StackRepository::open(directory.path().to_str().unwrap(), STACK_ANCESTRY_MAX_COMMITS)
            .unwrap();
    let stack = only_stack(repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap());
    assert_eq!(stack.stack().trunk_branch, MAIN_BRANCH);
    assert_eq!(stack.stack().nodes.len(), 2);
}

#[test]
fn automatic_local_discovery_ignores_side_branch_from_older_trunk_tip() {
    const SIDE_BRANCH: &str = "side/older-main";
    const LOCAL_BRANCHES: [&str; 4] = [MAIN_BRANCH, SIDE_BRANCH, BRANCH_A, BRANCH_B];
    const STACK_NODES: [&str; 2] = [BRANCH_A, BRANCH_B];
    let directory = tempfile::tempdir().unwrap();
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(MAIN_BRANCH).unwrap();
    let repo = Repository::init_opts(directory.path(), &options).unwrap();
    let original_trunk = commit_on(&repo, &[], "main-root");
    set_branch(&repo, MAIN_BRANCH, original_trunk);
    let side = branch_commit(&repo, SIDE_BRANCH, &[original_trunk]);
    let current_trunk = commit_on(&repo, &[original_trunk], "main-advanced");
    set_branch(&repo, MAIN_BRANCH, current_trunk);
    let first = branch_commit(&repo, BRANCH_A, &[current_trunk]);
    branch_commit(&repo, BRANCH_B, &[first]);
    repo.set_head(&format!("{REF_PREFIX}{BRANCH_B}")).unwrap();

    let local_branch_count = repo.branches(Some(git2::BranchType::Local)).unwrap().count();
    assert!(local_branch_count >= LOCAL_BRANCHES.len());
    assert_eq!(repo.merge_base(side, current_trunk).unwrap(), original_trunk);
    assert!(repo.find_reference("refs/remotes/origin/HEAD").is_err());
    assert!(
        repo.config()
            .unwrap()
            .open_level(git2::ConfigLevel::Local)
            .unwrap()
            .get_string("init.defaultBranch")
            .is_err()
    );

    let repository =
        StackRepository::open(directory.path().to_str().unwrap(), STACK_ANCESTRY_MAX_COMMITS)
            .unwrap();
    let stack = only_stack(repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap());
    assert!(stack.stack().nodes.len() >= STACK_NODES.len());
    assert_eq!(stack.stack().trunk_branch, MAIN_BRANCH);
    assert_eq!(node_names(&stack), STACK_NODES);
    assert_eq!(edge_of(&stack, BRANCH_A, MAIN_BRANCH).fork_oid, current_trunk.to_string());
}

#[test]
fn automatic_local_discovery_excludes_an_older_two_branch_chain() {
    const CURRENT_CHAIN: [&str; 2] = [BRANCH_A, BRANCH_B];
    const OLDER_CHAIN: [&str; 2] = [OTHER_BOTTOM_BRANCH, OTHER_TOP_BRANCH];
    let directory = tempfile::tempdir().unwrap();
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(MAIN_BRANCH).unwrap();
    let repo = Repository::init_opts(directory.path(), &options).unwrap();
    let original_trunk = commit_on(&repo, &[], "main-root");
    set_branch(&repo, MAIN_BRANCH, original_trunk);
    let older_bottom = branch_commit(&repo, OLDER_CHAIN[0], &[original_trunk]);
    let older_top = branch_commit(&repo, OLDER_CHAIN[1], &[older_bottom]);
    let current_trunk = commit_on(&repo, &[original_trunk], "main-advanced");
    set_branch(&repo, MAIN_BRANCH, current_trunk);
    let current_bottom = branch_commit(&repo, CURRENT_CHAIN[0], &[current_trunk]);
    branch_commit(&repo, CURRENT_CHAIN[1], &[current_bottom]);

    let repository =
        StackRepository::open(directory.path().to_str().unwrap(), STACK_ANCESTRY_MAX_COMMITS)
            .unwrap();
    let explicit = repository.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap();
    assert_eq!(explicit.stacks.len(), 2);
    let stack = only_stack(repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap());
    assert_eq!(stack.stack().nodes.len(), CURRENT_CHAIN.len());
    assert_eq!(node_names(&stack), CURRENT_CHAIN);
    assert_eq!(edge_of(&stack, BRANCH_A, MAIN_BRANCH).fork_oid, current_trunk.to_string());

    branch_commit(&repo, OTHER_LEAF_BRANCH, &[older_top]);
    repo.config().unwrap().set_str("init.defaultBranch", OTHER_BOTTOM_BRANCH).unwrap();
    let configured_stack =
        only_stack(repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap());
    assert_eq!(configured_stack.stack().trunk_branch, OTHER_BOTTOM_BRANCH);

    repo.reference(TRACKING_REF, current_trunk, true, REF_LOG).unwrap();
    repo.reference_symbolic(ORIGIN_HEAD_REF, TRACKING_REF, true, REF_LOG).unwrap();
    let origin_stack =
        only_stack(repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap());
    assert_eq!(origin_stack.stack().nodes.len(), CURRENT_CHAIN.len());
    assert_eq!(node_names(&origin_stack), CURRENT_CHAIN);
}

#[test]
fn automatic_local_discovery_preserves_an_oversized_chain_rejection() {
    let directory = tempfile::tempdir().unwrap();
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(MAIN_BRANCH).unwrap();
    let repo = Repository::init_opts(directory.path(), &options).unwrap();
    let root = commit_on(&repo, &[], "main-root");
    set_branch(&repo, MAIN_BRANCH, root);
    let mut parent = root;
    for index in 0..=STACK_MAX_NODES {
        parent = branch_commit(&repo, &format!("{BULK_BRANCH_PREFIX}{index}"), &[parent]);
    }

    let repository =
        StackRepository::open(directory.path().to_str().unwrap(), STACK_ANCESTRY_MAX_COMMITS)
            .unwrap();
    let explicit = repository.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap();
    assert_eq!(explicit.rejected.len(), 1);
    assert_eq!(explicit.rejected[0].branch_names.len(), STACK_MAX_NODES + 1);
    assert_eq!(explicit.stacks.len(), 0);
    let automatic = repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap();
    assert_eq!(automatic.rejected.len(), explicit.rejected.len());
    assert_eq!(automatic.stacks.len(), 0);
    assert_eq!(automatic.rejected[0].branch_names, explicit.rejected[0].branch_names);
    assert_eq!(
        automatic.rejected[0].reason,
        StackRejection::TooManyNodes { count: STACK_MAX_NODES + 1, max: STACK_MAX_NODES }
    );
}

#[test]
fn automatic_local_discovery_excludes_an_oversized_old_chain_that_merged_current_trunk() {
    let directory = tempfile::tempdir().unwrap();
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(MAIN_BRANCH).unwrap();
    let repo = Repository::init_opts(directory.path(), &options).unwrap();
    let original_trunk = commit_on(&repo, &[], "main-root");
    set_branch(&repo, MAIN_BRANCH, original_trunk);
    let mut old_top = original_trunk;
    for index in 0..=STACK_MAX_NODES {
        old_top = branch_commit(&repo, &format!("{BULK_BRANCH_PREFIX}{index}"), &[old_top]);
    }
    let current_trunk = commit_on(&repo, &[original_trunk], "main-advanced");
    set_branch(&repo, MAIN_BRANCH, current_trunk);
    let merged_top = commit_on(&repo, &[old_top, current_trunk], "merge-current-trunk");
    set_branch(&repo, &format!("{BULK_BRANCH_PREFIX}{STACK_MAX_NODES}"), merged_top);
    repo.reference(TRACKING_REF, current_trunk, true, REF_LOG).unwrap();
    repo.reference_symbolic(ORIGIN_HEAD_REF, TRACKING_REF, true, REF_LOG).unwrap();

    let local_branch_count = repo.branches(Some(git2::BranchType::Local)).unwrap().count();
    assert!(local_branch_count > STACK_MAX_NODES);
    assert_eq!(repo.merge_base(merged_top, current_trunk).unwrap(), current_trunk);
    let repository =
        StackRepository::open(directory.path().to_str().unwrap(), STACK_ANCESTRY_MAX_COMMITS)
            .unwrap();
    let explicit = repository.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap();
    assert_eq!(explicit.rejected.len(), 1);
    assert!(explicit.rejected[0].branch_names.len() > STACK_MAX_NODES);
    assert_eq!(
        explicit.rejected[0].reason,
        StackRejection::TooManyNodes { count: STACK_MAX_NODES + 1, max: STACK_MAX_NODES }
    );

    let automatic = repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap();
    assert!(automatic.stacks.is_empty());
    assert!(automatic.rejected.is_empty());
}

#[test]
fn automatic_local_discovery_ignores_an_unavailable_default_and_checked_out_tip() {
    const DEVELOP: &str = "develop";
    const MISSING: &str = "missing";
    const FEATURE_ROOT: &str = "feature/base";
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
    let root = commit_on(&repo, &[], "root");
    set_branch(&repo, DEVELOP, root);
    branch_commit(&repo, MAIN_BRANCH, &[root]);
    let first = branch_commit(&repo, BRANCH_A, &[root]);
    branch_commit(&repo, BRANCH_B, &[first]);
    repo.set_head(&format!("{REF_PREFIX}{BRANCH_B}")).unwrap();
    repo.config().unwrap().set_str("init.defaultBranch", MISSING).unwrap();

    let repository =
        StackRepository::open(directory.path().to_str().unwrap(), STACK_ANCESTRY_MAX_COMMITS)
            .unwrap();
    let stack = only_stack(repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap());
    assert_eq!(stack.stack().trunk_branch, DEVELOP);
    assert_eq!(stack.stack().nodes.len(), 2);
    repo.config().unwrap().set_str("init.defaultBranch", MAIN_BRANCH).unwrap();
    let stack = only_stack(repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap());
    assert_eq!(stack.stack().trunk_branch, DEVELOP);

    let directory = tempfile::tempdir().unwrap();
    let mut options = git2::RepositoryInitOptions::new();
    options.initial_head(FEATURE_ROOT).unwrap();
    let repo = Repository::init_opts(directory.path(), &options).unwrap();
    let root = commit_on(&repo, &[], "root");
    set_branch(&repo, FEATURE_ROOT, root);
    let first = branch_commit(&repo, BRANCH_A, &[root]);
    branch_commit(&repo, BRANCH_B, &[first]);
    repo.config().unwrap().set_str("init.defaultBranch", MISSING).unwrap();
    assert_eq!(repo.branches(Some(git2::BranchType::Local)).unwrap().count(), 3);

    let repository =
        StackRepository::open(directory.path().to_str().unwrap(), STACK_ANCESTRY_MAX_COMMITS)
            .unwrap();
    let discovery = repository.discover_local_stacks_auto(REPOSITORY_IDENTITY).unwrap();
    assert!(discovery.stacks.is_empty());
}

#[test]
fn fan_out_is_discovered_with_both_children_on_the_shared_parent() {
    let fixture = BareRemoteFixture::new("stack-fan-out");
    let repo = &fixture.local;
    let a = branch_commit(repo, BRANCH_A, &[main_tip(repo)]);
    branch_commit(repo, BRANCH_B, &[a]);
    branch_commit(repo, BRANCH_C, &[a]);
    let stacks = open(&fixture);

    let validated =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());
    let mut names = node_names(&validated);
    names.sort_unstable();
    assert_eq!(names, FAN_OUT_BRANCHES.to_vec());
    assert_eq!(validated.stack().edges.len(), FAN_OUT_BRANCHES.len());
    assert_eq!(edge_of(&validated, BRANCH_B, BRANCH_A).fork_oid, a.to_string());
    assert_eq!(edge_of(&validated, BRANCH_C, BRANCH_A).fork_oid, a.to_string());
    assert_eq!(node_names(&validated).first().copied(), Some(BRANCH_A));

    let outcomes = stacks.reconcile(&validated).unwrap();
    assert_eq!(outcomes.len(), FAN_OUT_BRANCHES.len());
    assert!(outcomes.iter().all(|entry| entry.outcome == StackNodeOutcome::InSync));
}

#[test]
fn join_is_discovered_with_the_first_parent_line_as_primary() {
    let fixture = BareRemoteFixture::new("stack-join");
    let repo = &fixture.local;
    let a = branch_commit(repo, BRANCH_A, &[main_tip(repo)]);
    let c_tip = branch_commit(repo, BRANCH_C, &[a]);
    let b_tip = branch_commit(repo, BRANCH_B, &[a]);
    let integration = commit_on(repo, &[c_tip, b_tip], BRANCH_D);
    branch_commit(repo, BRANCH_D, &[integration]);
    let stacks = open(&fixture);

    let validated =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());
    let mut names = node_names(&validated);
    names.sort_unstable();
    assert_eq!(names, JOIN_BRANCHES.to_vec());
    let join_edges: Vec<&StackEdge> =
        validated.stack().edges.iter().filter(|edge| edge.child_branch == BRANCH_D).collect();
    assert_eq!(join_edges.len(), 2);
    assert!(edge_of(&validated, BRANCH_D, BRANCH_C).primary);
    assert!(!edge_of(&validated, BRANCH_D, BRANCH_B).primary);
    assert_eq!(node_names(&validated).last().copied(), Some(BRANCH_D));
    assert!(stacks.is_ancestor(&c_tip.to_string(), &integration.to_string()).unwrap());
    assert!(!stacks.is_ancestor(&c_tip.to_string(), &b_tip.to_string()).unwrap());
}

#[test]
fn rejoined_siblings_use_the_live_fork_parent_and_keep_other_stacks() {
    let fixture = BareRemoteFixture::new("stack-rejoined-siblings");
    let repo = &fixture.local;
    let fork = branch_commit(repo, LATE_PARENT_BRANCH, &[main_tip(repo)]);
    set_branch(repo, BRANCH_B, fork);
    set_branch(repo, BRANCH_C, fork);
    let b_tip = branch_commit(repo, BRANCH_B, &[fork]);
    let c_tip = branch_commit(repo, BRANCH_C, &[fork]);
    branch_commit(repo, BRANCH_D, &[b_tip, c_tip]);
    let other_bottom = branch_commit(repo, OTHER_BOTTOM_BRANCH, &[main_tip(repo)]);
    branch_commit(repo, OTHER_TOP_BRANCH, &[other_bottom]);
    let stacks = open(&fixture);

    assert!(!stacks.is_ancestor(&b_tip.to_string(), &c_tip.to_string()).unwrap());
    assert!(!stacks.is_ancestor(&c_tip.to_string(), &b_tip.to_string()).unwrap());
    let discovery = stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap();
    assert!(discovery.rejected.is_empty());
    assert_eq!(discovery.stacks.len(), 2);
    let joined = discovery
        .stacks
        .iter()
        .find(|stack| stack.stack().nodes.iter().any(|node| node.branch_name == BRANCH_D))
        .unwrap();
    assert_eq!(joined.stack().nodes.len(), 4);
    assert!(edge_of(joined, BRANCH_B, LATE_PARENT_BRANCH).primary);
    assert!(edge_of(joined, BRANCH_C, LATE_PARENT_BRANCH).primary);
    assert!(edge_of(joined, BRANCH_D, BRANCH_B).primary);
    assert!(!edge_of(joined, BRANCH_D, BRANCH_C).primary);
    assert!(!joined.stack().edges.iter().any(|edge| {
        (edge.child_branch == BRANCH_B && edge.parent_branch == BRANCH_C)
            || (edge.child_branch == BRANCH_C && edge.parent_branch == BRANCH_B)
    }));
    let other = discovery
        .stacks
        .iter()
        .find(|stack| stack.stack().nodes.iter().any(|node| node.branch_name == OTHER_TOP_BRANCH))
        .unwrap();
    assert_eq!(other.stack().nodes.len(), 2);
    assert!(edge_of(other, OTHER_TOP_BRANCH, OTHER_BOTTOM_BRANCH).primary);
}

#[test]
fn ambiguous_historical_fork_positions_do_not_create_a_cycle() {
    let fixture = BareRemoteFixture::new("stack-ambiguous-siblings");
    let repo = &fixture.local;
    let fork = branch_commit(repo, LATE_PARENT_BRANCH, &[main_tip(repo)]);
    set_branch(repo, BRANCH_B, fork);
    set_branch(repo, BRANCH_C, fork);
    let b_tip = branch_commit(repo, BRANCH_B, &[fork]);
    let c_tip = branch_commit(repo, BRANCH_C, &[fork]);
    branch_commit(repo, LATE_PARENT_BRANCH, &[fork]);
    branch_commit(repo, BRANCH_D, &[b_tip, c_tip]);
    let stacks = open(&fixture);

    let discovery = stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap();
    assert!(discovery.rejected.is_empty());
    let joined = only_stack(discovery);
    assert_eq!(joined.stack().nodes.len(), 3);
    assert!(edge_of(&joined, BRANCH_B, MAIN_BRANCH).primary);
    assert!(edge_of(&joined, BRANCH_C, MAIN_BRANCH).primary);
    assert!(edge_of(&joined, BRANCH_D, BRANCH_B).primary);
    assert!(!edge_of(&joined, BRANCH_D, BRANCH_C).primary);
}

#[test]
fn externally_amended_tip_is_reported_for_that_node_only() {
    let fixture = BareRemoteFixture::new("stack-amended");
    let repo = &fixture.local;
    let commits = linear(repo);
    let stacks = open(&fixture);
    let validated =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());

    let amended = commit_on(repo, &[commits.b], REF_LOG);
    assert_ne!(amended, commits.c);
    set_branch(repo, BRANCH_C, amended);

    let outcomes = stacks.reconcile(&validated).unwrap();
    assert_eq!(outcomes.len(), LINEAR_BRANCHES.len());
    assert_eq!(outcome(&outcomes, BRANCH_C), StackNodeOutcome::TipMovedExternally);
    assert_eq!(outcome(&outcomes, BRANCH_A), StackNodeOutcome::InSync);
    assert_eq!(outcome(&outcomes, BRANCH_B), StackNodeOutcome::InSync);
    assert_eq!(stacks.branch_tip(BRANCH_C).unwrap(), amended.to_string());
}

#[test]
fn deleted_branch_reconciles_as_orphaned_without_hiding_live_nodes() {
    let fixture = BareRemoteFixture::new("stack-deleted");
    let repo = &fixture.local;
    linear(repo);
    let stacks = open(&fixture);
    let validated =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());

    repo.find_reference(&format!("{REF_PREFIX}{BRANCH_B}")).unwrap().delete().unwrap();

    let outcomes = stacks.reconcile(&validated).unwrap();
    assert_eq!(outcomes.len(), 3);
    assert_eq!(outcome(&outcomes, BRANCH_A), StackNodeOutcome::InSync);
    assert_eq!(outcome(&outcomes, BRANCH_B), StackNodeOutcome::Orphaned);
    assert_eq!(outcome(&outcomes, BRANCH_C), StackNodeOutcome::Orphaned);
    assert!(matches!(stacks.observed_branch_tips(&validated), Err(Error::GitRefNotFound { .. })));
}

#[test]
fn advanced_parent_is_reported_on_its_children() {
    let fixture = BareRemoteFixture::new("stack-parent-advanced");
    let repo = &fixture.local;
    let commits = linear(repo);
    let stacks = open(&fixture);
    let validated =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());

    branch_commit(repo, BRANCH_A, &[commits.a]);

    let outcomes = stacks.reconcile(&validated).unwrap();
    assert_eq!(outcomes.len(), LINEAR_BRANCHES.len());
    assert_eq!(
        outcome(&outcomes, BRANCH_B),
        StackNodeOutcome::ParentMoved { moved_parents: vec![BRANCH_A.to_string()] }
    );
    assert_eq!(outcome(&outcomes, BRANCH_A), StackNodeOutcome::TipMovedExternally);
    assert_eq!(outcome(&outcomes, BRANCH_C), StackNodeOutcome::InSync);
}

#[test]
fn advanced_parent_is_excluded_from_new_discovery() {
    let fixture = BareRemoteFixture::new("stack-discover-after-advance");
    let repo = &fixture.local;
    let commits = linear(repo);
    branch_commit(repo, BRANCH_A, &[commits.a]);
    let stacks = open(&fixture);

    assert_drifted_parent_is_not_discovered(&stacks);
}

#[test]
fn amended_parent_keeps_its_descendants_in_new_discovery() {
    let fixture = BareRemoteFixture::new("stack-discover-after-amend");
    let repo = &fixture.local;
    linear(repo);
    let amended = commit_on(repo, &[main_tip(repo)], AMENDED_LABEL);
    set_branch(repo, BRANCH_A, amended);
    let stacks = open(&fixture);

    let validated =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());
    assert_eq!(node_names(&validated), LINEAR_BRANCHES.to_vec());
    assert_eq!(edge_of(&validated, BRANCH_A, MAIN_BRANCH).parent_branch, MAIN_BRANCH);
    assert_eq!(edge_of(&validated, BRANCH_B, BRANCH_A).parent_branch, BRANCH_A);
    assert_eq!(edge_of(&validated, BRANCH_C, BRANCH_B).parent_branch, BRANCH_B);
}

#[test]
fn trunk_advanced_through_the_bare_remote_is_reported_on_the_bottom_node() {
    let fixture = BareRemoteFixture::new("stack-trunk-advanced");
    let repo = &fixture.local;
    linear(repo);
    let stacks = open(&fixture);
    let validated =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());

    let remote_commit = fixture.advance_remote();
    repo.find_remote(ORIGIN).unwrap().fetch(&[FETCH_REFSPEC], None, None).unwrap();
    assert_eq!(repo.refname_to_id(TRACKING_REF).unwrap(), remote_commit);
    repo.reference(MAIN_REF, remote_commit, true, REF_LOG).unwrap();

    let outcomes = stacks.reconcile(&validated).unwrap();
    assert_eq!(outcomes.len(), LINEAR_BRANCHES.len());
    assert_eq!(
        outcome(&outcomes, BRANCH_A),
        StackNodeOutcome::ParentMoved { moved_parents: vec![MAIN_BRANCH.to_string()] }
    );
    assert_eq!(outcome(&outcomes, BRANCH_B), StackNodeOutcome::InSync);
}

#[test]
fn ancestry_walk_over_the_bound_fails_with_a_typed_rejection() {
    let fixture = BareRemoteFixture::new("stack-walk-bound");
    let repo = &fixture.local;
    let commits = linear(repo);
    let trunk = main_tip(repo);
    let bounded = StackRepository::open(repo_path(&fixture), SMALL_WALK_BOUND).unwrap();

    let rejection = stack_rejection(
        bounded.is_ancestor(&trunk.to_string(), &commits.c.to_string()).unwrap_err(),
    );
    assert_eq!(
        rejection,
        StackRejection::AncestryWalkBoundExceeded {
            descendant_oid: commits.c.to_string(),
            max_commits: SMALL_WALK_BOUND,
        }
    );
    assert!(bounded.is_ancestor(&commits.b.to_string(), &commits.c.to_string()).unwrap());
    assert!(!bounded.is_ancestor(&commits.c.to_string(), &trunk.to_string()).unwrap());
    let discovery = bounded.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap_err();
    assert!(matches!(
        stack_rejection(discovery),
        StackRejection::AncestryWalkBoundExceeded { max_commits: SMALL_WALK_BOUND, .. }
    ));
    assert!(matches!(
        StackRepository::open(repo_path(&fixture), EMPTY_WALK_BOUND),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        StackRepository::open(repo_path(&fixture), STACK_ANCESTRY_MAX_COMMITS + 1),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn ancestry_treats_a_missing_fork_as_not_ancestor_and_rejects_abbreviated_oids() {
    let fixture = BareRemoteFixture::new("stack-missing-fork");
    let repo = &fixture.local;
    let commits = linear(repo);
    let stacks = open(&fixture);

    assert!(repo.find_commit(Oid::from_str(MISSING_COMMIT_OID).unwrap()).is_err());
    assert!(!stacks.is_ancestor(MISSING_COMMIT_OID, &commits.c.to_string()).unwrap());
    let abbreviated = &commits.a.to_string()[..ABBREVIATED_OID_LENGTH];
    assert!(matches!(
        stacks.is_ancestor(abbreviated, &commits.c.to_string()),
        Err(Error::Validation { .. })
    ));
    assert!(matches!(
        stacks.is_ancestor(&commits.a.to_string(), abbreviated),
        Err(Error::Validation { .. })
    ));
}

#[test]
fn repository_ancestry_rejects_a_fork_that_is_not_an_ancestor() {
    let fixture = BareRemoteFixture::new("stack-fork-not-ancestor");
    let repo = &fixture.local;
    let a = branch_commit(repo, BRANCH_A, &[main_tip(repo)]);
    let b = branch_commit(repo, BRANCH_B, &[a]);
    let sibling = branch_commit(repo, BRANCH_C, &[a]);
    let stacks = open(&fixture);
    let mut candidate =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap())
            .stack()
            .clone();
    let retargeted: Vec<&mut StackEdge> =
        candidate.edges.iter_mut().filter(|edge| edge.child_branch == BRANCH_B).collect();
    assert_eq!(retargeted.len(), 1);
    for edge in retargeted {
        edge.fork_oid = sibling.to_string();
    }

    let rejection = stack_rejection(validate_stack(&candidate, &stacks).unwrap_err());
    assert_eq!(
        rejection,
        StackRejection::EdgeForkNotAncestor {
            branch_name: BRANCH_B.to_string(),
            parent_branch: BRANCH_A.to_string(),
            fork_oid: sibling.to_string(),
        }
    );
    assert_ne!(b, sibling);
}

#[test]
fn local_discovery_over_the_branch_bound_fails_with_a_typed_rejection() {
    let fixture = BareRemoteFixture::new("stack-branch-bound");
    let repo = &fixture.local;
    let trunk = main_tip(repo);
    for index in 0..STACK_DISCOVERY_MAX_BRANCHES {
        set_branch(repo, &format!("{BULK_BRANCH_PREFIX}{index}"), trunk);
    }
    let local_branches = repo.branches(Some(git2::BranchType::Local)).unwrap().count();
    assert!(local_branches > STACK_DISCOVERY_MAX_BRANCHES);
    let stacks = open(&fixture);

    assert_eq!(
        stack_rejection(
            stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap_err()
        ),
        StackRejection::TooManyLocalBranches { max: STACK_DISCOVERY_MAX_BRANCHES }
    );
}

#[test]
fn provider_base_chain_is_discovered_from_open_local_change_requests() {
    let fixture = BareRemoteFixture::new("stack-provider-chain");
    let repo = &fixture.local;
    let commits = linear(repo);
    let trunk = main_tip(repo);
    branch_commit(repo, SOLO_BRANCH, &[trunk]);
    let stacks = open(&fixture);
    let mut links = vec![
        link(BRANCH_A, MAIN_BRANCH, FIRST_CHANGE_REQUEST, ProviderRequestState::Open),
        link(BRANCH_B, BRANCH_A, FIRST_CHANGE_REQUEST + 1, ProviderRequestState::Open),
        link(BRANCH_C, BRANCH_B, FIRST_CHANGE_REQUEST + 2, ProviderRequestState::Open),
        link(REMOTE_ONLY_BRANCH, BRANCH_C, FIRST_CHANGE_REQUEST + 3, ProviderRequestState::Open),
        link(SOLO_BRANCH, MAIN_BRANCH, FIRST_CHANGE_REQUEST + 4, ProviderRequestState::Closed),
    ];

    let validated = only_stack(
        stacks.discover_provider_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH, &links).unwrap(),
    );
    assert_eq!(node_names(&validated), LINEAR_BRANCHES.to_vec());
    assert_eq!(
        validated.stack().provenance,
        StackProvenance::DiscoveredFromProvider { provider: ProviderKind::GitHub }
    );
    assert!(validated.stack().nodes.iter().all(|node| node.provider_binding.is_some()));
    assert_eq!(edge_of(&validated, BRANCH_B, BRANCH_A).fork_oid, commits.a.to_string());
    assert_eq!(edge_of(&validated, BRANCH_C, BRANCH_B).fork_oid, commits.b.to_string());
    assert_eq!(edge_of(&validated, BRANCH_A, MAIN_BRANCH).fork_oid, trunk.to_string());

    let local = only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());
    assert_ne!(local.stack().id, validated.stack().id);

    links.iter_mut().find(|link| link.head_branch == BRANCH_C).unwrap().binding.target_branch =
        BRANCH_A.to_string();
    let changed = only_stack(
        stacks.discover_provider_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH, &links).unwrap(),
    );
    assert_eq!(changed.stack().nodes.len(), validated.stack().nodes.len());
    assert_eq!(changed.stack().edges.len(), validated.stack().edges.len());
    let listed_tips: Vec<&str> =
        validated.stack().nodes.iter().map(|node| node.tip_oid.as_str()).collect();
    let changed_tips: Vec<&str> =
        changed.stack().nodes.iter().map(|node| node.tip_oid.as_str()).collect();
    assert_eq!(listed_tips, changed_tips);
    assert_ne!(changed.stack().edges, validated.stack().edges);
    assert_ne!(changed.stack().id, validated.stack().id);
}

#[test]
fn provider_discovery_accepts_zero_last_seen_head_oid() {
    let fixture = BareRemoteFixture::new("stack-provider-zero-head");
    linear(&fixture.local);
    let stacks = open(&fixture);
    let links = [
        link(BRANCH_A, MAIN_BRANCH, FIRST_CHANGE_REQUEST, ProviderRequestState::Open),
        link(BRANCH_B, BRANCH_A, FIRST_CHANGE_REQUEST + 1, ProviderRequestState::Open),
    ];
    assert!(links.iter().all(|link| link.binding.last_seen_head_oid == Oid::ZERO_SHA1.to_string()));

    let discovered = only_stack(
        stacks
            .discover_provider_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH, &links)
            .expect("zero is an accepted last-seen head oid"),
    );
    assert_eq!(node_names(&discovered), vec![BRANCH_A, BRANCH_B]);
    assert!(discovered.stack().nodes.iter().all(|node| {
        node.provider_binding.as_ref().expect("provider binding").last_seen_head_oid
            == Oid::ZERO_SHA1.to_string()
    }));
}

#[test]
fn provider_discovery_excludes_trunk_and_heads_without_parent_commits() {
    let fixture = BareRemoteFixture::new("stack-provider-trunk-aliases");
    let repo = &fixture.local;
    let trunk = main_tip(repo);
    set_branch(repo, BRANCH_A, trunk);
    set_branch(repo, BRANCH_B, trunk);
    let links = [
        link(MAIN_BRANCH, MAIN_BRANCH, FIRST_CHANGE_REQUEST, ProviderRequestState::Open),
        link(BRANCH_A, MAIN_BRANCH, FIRST_CHANGE_REQUEST + 1, ProviderRequestState::Open),
        link(BRANCH_B, BRANCH_A, FIRST_CHANGE_REQUEST + 2, ProviderRequestState::Open),
    ];
    assert_eq!(links.len(), 3);
    let discovery =
        open(&fixture).discover_provider_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH, &links).unwrap();
    assert!(discovery.stacks.is_empty());
    assert!(discovery.rejected.is_empty());
}

#[test]
fn closed_change_request_on_a_reused_head_does_not_abort_provider_discovery() {
    let fixture = BareRemoteFixture::new("stack-provider-reused-head");
    let repo = &fixture.local;
    linear(repo);
    let stacks = open(&fixture);
    let links = vec![
        link(BRANCH_A, MAIN_BRANCH, FIRST_CHANGE_REQUEST, ProviderRequestState::Closed),
        link(BRANCH_A, MAIN_BRANCH, LATER_CHANGE_REQUEST, ProviderRequestState::Open),
        link(BRANCH_B, BRANCH_A, LATER_CHANGE_REQUEST + 1, ProviderRequestState::Open),
    ];

    let validated = only_stack(
        stacks.discover_provider_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH, &links).unwrap(),
    );
    assert_eq!(node_names(&validated), vec![BRANCH_A, BRANCH_B]);
    let bottom_binding = validated
        .stack()
        .nodes
        .iter()
        .find(|node| node.branch_name == BRANCH_A)
        .and_then(|node| node.provider_binding.as_ref())
        .unwrap();
    assert_eq!(bottom_binding.change_request_number, LATER_CHANGE_REQUEST);
}

#[test]
fn rejected_provider_component_does_not_hide_valid_stacks() {
    let fixture = BareRemoteFixture::new("stack-provider-partial");
    let repo = &fixture.local;
    linear(repo);
    let other_bottom = branch_commit(repo, OTHER_BOTTOM_BRANCH, &[main_tip(repo)]);
    branch_commit(repo, OTHER_TOP_BRANCH, &[other_bottom]);
    let stacks = open(&fixture);
    let mut incomplete_bottom =
        link(OTHER_BOTTOM_BRANCH, MAIN_BRANCH, LATER_CHANGE_REQUEST, ProviderRequestState::Open);
    incomplete_bottom.binding.account_id = String::new();
    let links = vec![
        link(BRANCH_A, MAIN_BRANCH, FIRST_CHANGE_REQUEST, ProviderRequestState::Open),
        link(BRANCH_B, BRANCH_A, FIRST_CHANGE_REQUEST + 1, ProviderRequestState::Open),
        incomplete_bottom,
        link(
            OTHER_TOP_BRANCH,
            OTHER_BOTTOM_BRANCH,
            LATER_CHANGE_REQUEST + 1,
            ProviderRequestState::Open,
        ),
    ];

    let discovery =
        stacks.discover_provider_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH, &links).unwrap();
    assert_eq!(discovery.stacks.len(), 1);
    assert_eq!(node_names(&discovery.stacks[0]), vec![BRANCH_A, BRANCH_B]);
    assert_eq!(discovery.rejected.len(), 1);
    assert_eq!(
        discovery.rejected[0].branch_names,
        vec![OTHER_BOTTOM_BRANCH.to_string(), OTHER_TOP_BRANCH.to_string()]
    );
    assert_eq!(
        discovery.rejected[0].reason,
        StackRejection::ProviderBindingIncomplete { branch_name: OTHER_BOTTOM_BRANCH.to_string() }
    );
}

#[test]
fn provider_links_over_the_bound_fail_with_a_typed_rejection() {
    let fixture = BareRemoteFixture::new("stack-provider-bound");
    let stacks = open(&fixture);
    let links: Vec<ProviderBaseLink> = (0..=STACK_DISCOVERY_MAX_BRANCHES)
        .map(|index| {
            link(
                &format!("{BULK_BRANCH_PREFIX}{index}"),
                MAIN_BRANCH,
                FIRST_CHANGE_REQUEST,
                ProviderRequestState::Open,
            )
        })
        .collect();
    assert!(links.len() > STACK_DISCOVERY_MAX_BRANCHES);

    assert_eq!(
        stack_rejection(
            stacks.discover_provider_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH, &links).unwrap_err()
        ),
        StackRejection::TooManyNodes {
            count: STACK_DISCOVERY_MAX_BRANCHES + 1,
            max: STACK_DISCOVERY_MAX_BRANCHES,
        }
    );
}

#[test]
fn provider_links_are_validated_as_untrusted_input() {
    let fixture = BareRemoteFixture::new("stack-provider-untrusted");
    let repo = &fixture.local;
    let commits = linear(repo);
    let stacks = open(&fixture);

    let mut mixed = link(BRANCH_B, BRANCH_A, FIRST_CHANGE_REQUEST + 1, ProviderRequestState::Open);
    mixed.binding.remote_repository_id = OTHER_REMOTE_REPOSITORY_ID.to_string();
    let mut abbreviated =
        link(BRANCH_A, MAIN_BRANCH, FIRST_CHANGE_REQUEST, ProviderRequestState::Open);
    abbreviated.binding.last_seen_head_oid =
        commits.a.to_string()[..ABBREVIATED_OID_LENGTH].to_string();
    let validation_inputs = [
        vec![link(BRANCH_A, MAIN_BRANCH, FIRST_CHANGE_REQUEST, ProviderRequestState::Open), mixed],
        vec![link("../escape", MAIN_BRANCH, FIRST_CHANGE_REQUEST, ProviderRequestState::Open)],
        vec![abbreviated],
    ];
    let validation_failures = validation_inputs
        .iter()
        .map(|links| stacks.discover_provider_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH, links))
        .filter(|result| matches!(result, Err(Error::Validation { .. })))
        .count();
    assert_eq!(validation_failures, REJECTED_PROVIDER_INPUTS);

    let duplicate_open = vec![
        link(BRANCH_A, MAIN_BRANCH, FIRST_CHANGE_REQUEST, ProviderRequestState::Open),
        link(BRANCH_A, MAIN_BRANCH, FIRST_CHANGE_REQUEST + 1, ProviderRequestState::Open),
    ];
    assert_eq!(
        stack_rejection(
            stacks
                .discover_provider_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH, &duplicate_open)
                .unwrap_err()
        ),
        StackRejection::DuplicateBranchName { branch_name: BRANCH_A.to_string() }
    );

    let cyclic = vec![
        link(BRANCH_A, BRANCH_B, FIRST_CHANGE_REQUEST, ProviderRequestState::Open),
        link(BRANCH_B, BRANCH_A, FIRST_CHANGE_REQUEST + 1, ProviderRequestState::Open),
    ];
    let cyclic_discovery =
        stacks.discover_provider_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH, &cyclic).unwrap();
    assert!(cyclic_discovery.stacks.is_empty());
    assert!(cyclic_discovery.rejected.is_empty());
}

#[test]
fn reconciliation_of_a_deleted_join_parent_keeps_live_sibling_outcomes() {
    let fixture = BareRemoteFixture::new("stack-orphaned-join");
    let repo = &fixture.local;
    let a = branch_commit(repo, BRANCH_A, &[main_tip(repo)]);
    let b = branch_commit(repo, BRANCH_B, &[a]);
    let c = branch_commit(repo, BRANCH_C, &[a]);
    branch_commit(repo, BRANCH_D, &[b, c]);
    let stacks = open(&fixture);
    let validated =
        only_stack(stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());
    repo.find_reference(&format!("{REF_PREFIX}{BRANCH_C}")).unwrap().delete().unwrap();
    let outcomes = stacks.reconcile(&validated).unwrap();
    assert_eq!(outcomes.len(), 4);
    assert_eq!(outcome(&outcomes, BRANCH_A), StackNodeOutcome::InSync);
    assert_eq!(outcome(&outcomes, BRANCH_B), StackNodeOutcome::InSync);
    assert_eq!(outcome(&outcomes, BRANCH_C), StackNodeOutcome::Orphaned);
    assert_eq!(outcome(&outcomes, BRANCH_D), StackNodeOutcome::Orphaned);
}

#[test]
fn reconciliation_does_not_treat_corrupt_refs_as_deleted_branches() {
    let fixture = BareRemoteFixture::new("stack-corrupt-ref");
    linear(&fixture.local);
    let validated =
        only_stack(open(&fixture).discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap());
    std::fs::write(
        fixture.local.path().join(format!("{REF_PREFIX}{BRANCH_B}")),
        b"not-an-object-id\n",
    )
    .unwrap();
    let error = open(&fixture).reconcile(&validated).unwrap_err();
    assert!(!matches!(error, Error::GitRefNotFound { .. }));
}
