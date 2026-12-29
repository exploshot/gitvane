#[path = "stack_restack/branch_ownership.rs"]
mod branch_ownership;

#[path = "stack_restack/external_tips.rs"]
mod external_tips;

use crate::common;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::common::commit_file;
use common::{
    bare_remote::{BareRemoteFixture, INITIAL_CONTENT, MAIN_BRANCH, MAIN_REF, TRACKED_FILE},
    test_signature,
};
use git_engine::{
    STACK_ANCESTRY_MAX_COMMITS, STACK_MERGE_DETECTION_MAX_COMMITS, STACK_RESTACK_BACKUP_REF_PREFIX,
    STACK_RESTACK_BASE_REF_PREFIX, STACK_RESTACK_CARRY_REF_PREFIX,
    STACK_RESTACK_MAX_REPLAY_COMMITS, STACK_RESTACK_PICK_REF_PREFIX,
    STACK_RESTACK_REPAUSE_BASE_REF_PREFIX, STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX,
    STACK_RESTACK_REPAUSE_PICK_REF_PREFIX, STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX,
    STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX, STACK_RESTACK_RESTORE_REF_PREFIX,
    STACK_RESTACK_SECONDARY_REF_PREFIX, StackMergeDetector, StackOperationJournal,
    StackOperationsInFlight, StackRepository, StackResolutionKey, StackRestackCancellation,
    StackRestackContext, ValidatedStack, abort_restack, apply_restack, apply_restack_with_drops,
    continue_restack, continue_restack_with_drops, delete_restore_points, has_abort_residue,
    inspect_stack_restore_point, list_stack_restore_point_refs, list_worktrees, preview_restack,
    refresh_stack_restore_checkouts, reparent_onto_merged_upstream, restore_stack_backup,
    skip_restack_node, validate_stack,
};
use git2::{Oid, Repository, RepositoryState, ResetType, WorktreeAddOptions};
use shared_errors::{Error, StackRejection};
use shared_types::{
    STACK_SCHEMA_VERSION, Stack, StackBackupRestore, StackCheckoutRefresh, StackEdge, StackId,
    StackMergeDetection, StackMergeKind, StackMergePatchPairing, StackMergeProviderHint, StackNode,
    StackNodePreviewVerdict, StackOperation, StackOperationId, StackOperationState,
    StackOperationStep, StackPauseReason, StackPreview, StackProvenance, StackResolutionTier,
    StackRestorePointRefusal, StackRestorePointStatus, StackStepAction, StackStepState,
};

const BRANCH_A: &str = "stack/a";
const BRANCH_B: &str = "stack/b";
const BRANCH_C: &str = "stack/c";
const BRANCH_D: &str = "stack/d";
const REF_PREFIX: &str = "refs/heads/";
const REFLOG_BLOCKER: &str = "nonempty";
const REF_LOG: &str = "stack restack fixture";
const FILE_MODE: i32 = 0o100644;
const REPOSITORY_IDENTITY: &str = "directory:stack-restack-fixture";
const OPERATION_ID: &str = "restack-op-1";
const NOW_UNIX_MS: i64 = 1_700_000_000_000;
const PAUSE_ROOT: &str = "restack-pauses";
const LINKED_WORKTREE: &str = "linked-worktree";
const LINKED_WORKTREE_NAME: &str = "linked";
const RECREATED_CONTENT: &str = "user recreated this file\n";
const NESTED_BLOB_PATH: &str = "a/b";
const NESTED_UNTRACKED_PATH: &str = "a/b/notes.txt";
const NESTED_TREE_NAME: &str = "a";
const NESTED_BLOB_NAME: &str = "b";
const TREE_MODE: i32 = 0o040000;
const TRUNK_REMOVAL_MESSAGE: &str = "remove tracked file";
const TRUNK_CONTENT: &str = "trunk moved\n";
const BRANCH_CONTENT: &str = "branch edit\n";
const RESOLVED_CONTENT: &str = "resolved by hand\n";
const RESTACK_GIT_CONFIG_TRAVERSAL: &str = "../../config";
const SECOND_CONTENT: &str = "second branch edit\n";
const INJECTED_FAULT: &str = "injected journal fault";
const UNTRACKED_FILE: &str = "scratch.txt";
const CONFLICT_MARKER: &str = "<<<<<<<";
const INDEX_LOCK_FILE: &str = "index.lock";
const CHERRY_PICK_HEAD_FILE: &str = "CHERRY_PICK_HEAD";
const HELD_LOCK: &[u8] = b"held";
const WORKTREE_LOCK_REASON: &str = "held by the fixture";
const SWAPPED_CHECKOUT_CONTENT: &str = "substituted checkout\n";
const SWAPPED_INDEX_CONTENT: &str = "substituted index\n";
const REPAUSE_PREFIXES: [&str; 5] = [
    STACK_RESTACK_REPAUSE_BASE_REF_PREFIX,
    STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX,
    STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX,
    STACK_RESTACK_REPAUSE_PICK_REF_PREFIX,
    STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX,
];
const NGG_REF_PREFIX: &str = "refs/ngg/";
const PAUSE_BRANCH_PREFIX: &str = "refs/heads/ngg-restack-";
const TRUNK_MESSAGE: &str = "trunk moves";
const ONE_RESTORE_SCOPE: usize = 1;
const SIBLING_OPERATION_ID: &str = "restack-op-2";
const SECOND_RESTACK_OPERATION_ID: &str = "restack-op-second";
const FOREIGN_OPERATION_ID: &str = "restack-op-3";
const MALFORMED_RESTORE_OPERATION_ID: &str = "restack-malformed";
const FOREIGN_STACK_ID: &str = "stack-two";
const IGNORED_OPERATIONS: usize = 2;
const PACKED_REFS_FILE: &str = "packed-refs";
const HOSTILE_LISTING_GROUPS: usize = 3;
const DELETED_STACK_FOREIGN_OPERATION_ID: &str = "restack-op-foreign-stack";
const DELETED_STACK_FOREIGN_BRANCH: &str = "other/kept-branch";
const FOREIGN_SCOPE_AND_DELETED_SCOPE: usize = 2;
const LINEAR_BRANCHES: [&str; 3] = [BRANCH_A, BRANCH_B, BRANCH_C];
const CANCEL_BEFORE_FIRST_NODE: usize = 0;
const CANCEL_AFTER_FIRST_NODE: usize = 1;
const ONE_BOUNDARY: usize = 1;
const BLOCKED_BY_SUSPENSION: usize = 1;
const CARRY_THEN_REPAIR_EXTRA_STEPS: usize = 1;
const ONE_CARRIED_BRANCH: usize = 1;
const USER_TRACKED_CONTENT: &str = "user edit on the carried branch\n";
const HAND_MERGED_CONTENT: &str = "merged by hand on the carried branch\n";
const USER_FILE: &str = "user-follow-up.txt";
const USER_CONTENT: &str = "committed on the carried branch\n";
const TREE_BRANCHES: [&str; 4] = [BRANCH_A, BRANCH_B, BRANCH_C, BRANCH_D];
const CARRY_BRANCHES: [&str; 5] = [BRANCH_A, BRANCH_B, BRANCH_C, BRANCH_D, BRANCH_E];
const SIBLING_SUBTREE_ROOTS: usize = 1;
const ONE_PAUSE: usize = 1;
const BRANCH_E: &str = "stack/e";
const DIAMOND_STACK_ID: &str = "diamond-join-fixture";
const JOIN_FILE: &str = "join-target.txt";
const JOIN_MESSAGE: &str = "stack/d join";
const LEADING_MESSAGE: &str = "stack/d lead";
// squash/revert fixtures with separated and conflicting edits.
const PR2_BRANCH: &str = "pr2";
const PR3_BRANCH: &str = "pr3";
const PR4_BRANCH: &str = "pr4";
const SYNTHETIC_STACK_ID: &str = "synthetic-anchor-fixture";
const ROOT_CONTENT: &str = "a\nb\nc\nd\ne\n";
const PR1_EDIT_CONTENT: &str = "a\nb\nc\nd-pr1\ne\n";
const BRANCH_C_EDIT_CONTENT: &str = "a\nb\nc-branch\nd-pr1\ne\n";
const TRUNK_NEAR_EDIT_CONTENT: &str = "a-trunk\nb\nc-branch\nd-pr1\ne\n";
const TRUNK_TOUCHING_EDIT_CONTENT: &str = "a\nb\nc-concurrent\nd-pr1\ne\n";
const PR3_REVERT_CONTENT: &str = "a\nb\nc\nd-pr1\ne\n";
const PR4_EDIT_CONTENT: &str = "a\nb\nc\nd-pr1\ne-pr4\n";
const SYNTHETIC_ANCHOR_RESULT_CONTENT: &str = "a-trunk\nb\nc\nd-pr1\ne\n";
const SYNTHETIC_ANCHOR_PR4_RESULT_CONTENT: &str = "a-trunk\nb\nc\nd-pr1\ne-pr4\n";
const ANCHOR_BRANCHES: [&str; 2] = [PR3_BRANCH, PR4_BRANCH];
const ANCHOR_LEAD_MESSAGE: &str = "trunk edits a before the squash lands";
const PARTIAL_STACK_ID: &str = "partial-anchor-fixture";
const ROOT_MESSAGE: &str = "root";
const PR1_MESSAGE: &str = "pr1 edits d";
const PR2_MESSAGE: &str = "pr2 edits c";
const PR3_MESSAGE: &str = "pr3 edit";
const PR4_MESSAGE: &str = "pr4 edit";
const REBASE_PR1_MESSAGE: &str = "pr1 edits e";
const REBASE_PR2_MESSAGE: &str = "pr2 edits a";
const REBASE_FIRST_LAYER_CONTENT: &str = "a\nb\nc\nd\ne-pr1\n";
const REBASE_BRANCH_HEAD_CONTENT: &str = "a-pr2\nb\nc\nd\ne-pr1\n";
const UPSTREAM_REWRITTEN_TAIL_CONTENT: &str = "a\nb\nc\nd\ne-upstream\n";
const UPSTREAM_REWRITTEN_TAIL_MESSAGE: &str = "maintainer rewrites e";
const TRUNK_REFINED_TAIL_CONTENT: &str = "a-pr2\nb\nc\nd\ne-final\n";
const TRUNK_REFINED_TAIL_MESSAGE: &str = "trunk refines e";
const REBASE_UPSTREAM_IMAGE_CONTENT: &str = "a-pr2\nb\nc\nd\ne-upstream\n";
const PARTIAL_REBASE_PR4_CONTENT: &str = "a-pr2\nb-pr4\nc\nd\ne-upstream\n";
const MERGED_AND_UNMERGED_LAYERS: usize = 2;
const SOURCE_CORPUS_DIRECTORY: &str = "tests/fixtures/stack_restack_source";
const SOURCE_CORPUS_BRANCH: &str = BRANCH_A;
const SOURCE_CORPUS_STACK_ID: &str = "source-language-conflict-corpus";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fault {
    AppendSteps,
    StepState,
    Completion,
    CompletionCrash,
    LeavePauseCrash,
    RepauseCrash,
}

#[derive(Default)]
struct RecordingJournal {
    operation: Option<StackOperation>,
    dropped: Vec<git_engine::RestackDroppedEntity>,
    committed_drop_count: usize,
    drop_commit_calls: usize,
    drop_record_calls: usize,
    transitions: Vec<StackOperationState>,
    fault: Option<Fault>,
    resolutions: BTreeMap<StackResolutionKey, Oid>,
    malformed_resolution: Option<String>,
}

impl RecordingJournal {
    fn listed_drops(&self) -> &[git_engine::RestackDroppedEntity] {
        if self.committed_drop_count != 0
            && self
                .operation
                .as_ref()
                .is_some_and(|operation| operation.state == StackOperationState::Completed)
        {
            &self.dropped[..self.committed_drop_count]
        } else {
            &[]
        }
    }

    fn recorded(&mut self) -> &mut StackOperation {
        self.operation.as_mut().expect("the operation must have begun")
    }

    fn trip(&mut self, fault: Fault) -> Result<(), Error> {
        if self.fault == Some(fault) {
            self.fault = None;
            return Err(Error::Validation { reason: INJECTED_FAULT.to_string() });
        }
        Ok(())
    }
}

fn allowed_transition(from: &StackOperationState, to: &StackOperationState) -> bool {
    use StackOperationState as State;
    matches!(
        (from, to),
        (State::Planned, State::Running | State::Aborted)
            | (
                State::Running,
                State::Paused { .. } | State::Completed | State::Aborted | State::Failed { .. }
            )
            | (State::Paused { .. }, State::Running | State::Aborted | State::Failed { .. })
            | (State::Failed { .. }, State::Aborted | State::Completed)
    )
}

fn terminal(state: &StackOperationState) -> bool {
    matches!(
        state,
        StackOperationState::Completed
            | StackOperationState::Aborted
            | StackOperationState::Failed { .. }
    )
}

impl StackOperationJournal for RecordingJournal {
    fn commit_dropped_entities(&mut self, _: &StackOperationId) -> Result<(), Error> {
        self.drop_commit_calls += 1;
        self.committed_drop_count = self.dropped.len();
        Ok(())
    }

    fn record_dropped_entities(
        &mut self,
        _: &StackId,
        _: &StackOperationId,
        _: i64,
        entities: &[git_engine::RestackDroppedEntity],
    ) -> Result<(), Error> {
        self.drop_record_calls += 1;
        for entity in entities {
            if !self.dropped.contains(entity) {
                self.dropped.push(entity.clone());
            }
        }
        Ok(())
    }

    fn delete_dropped_entities(
        &mut self,
        _: &StackOperationId,
        branch_name: Option<&str>,
    ) -> Result<(), Error> {
        match branch_name {
            Some(branch_name) => {
                let committed = self.committed_drop_count;
                self.dropped = self
                    .dropped
                    .drain(..)
                    .enumerate()
                    .filter_map(|(index, entry)| {
                        (index < committed || entry.branch_name != branch_name).then_some(entry)
                    })
                    .collect();
            }
            None => self.dropped.truncate(self.committed_drop_count),
        }
        Ok(())
    }

    fn load_resolution(&self, key: &StackResolutionKey) -> Result<Option<String>, Error> {
        Ok(self
            .malformed_resolution
            .clone()
            .or_else(|| self.resolutions.get(key).map(ToString::to_string)))
    }

    fn record_resolution(&mut self, key: &StackResolutionKey, tree: String) -> Result<(), Error> {
        let tree = Oid::from_str(&tree).unwrap();
        self.resolutions.insert(*key, tree);
        Ok(())
    }

    fn begin(&mut self, operation: &StackOperation) -> Result<(), Error> {
        assert!(self.operation.is_none(), "an operation may begin only once");
        assert_eq!(operation.state, StackOperationState::Planned);
        self.operation = Some(operation.clone());
        Ok(())
    }

    fn append_steps(
        &mut self,
        operation_id: &StackOperationId,
        steps: &[StackOperationStep],
        updated_at_unix_ms: i64,
    ) -> Result<(), Error> {
        self.trip(Fault::AppendSteps)?;
        let recorded = self.recorded();
        assert_eq!(&recorded.id, operation_id);
        assert!(!terminal(&recorded.state), "steps may not be appended to a finished operation");
        for step in steps {
            assert_eq!(step.ordinal as usize, recorded.steps.len());
            recorded.steps.push(step.clone());
        }
        recorded.updated_at_unix_ms = updated_at_unix_ms;
        Ok(())
    }

    fn set_step_state(
        &mut self,
        operation_id: &StackOperationId,
        ordinal: u32,
        state: StackStepState,
        updated_at_unix_ms: i64,
    ) -> Result<(), Error> {
        self.trip(Fault::StepState)?;
        let recorded = self.recorded();
        assert_eq!(&recorded.id, operation_id);
        assert!(
            !terminal(&recorded.state)
                || (matches!(recorded.state, StackOperationState::Failed { .. })
                    && state == StackStepState::RolledBack),
            "a finished operation's steps are immutable"
        );
        let step = recorded.steps.iter_mut().find(|step| step.ordinal == ordinal).unwrap();
        step.state = state;
        recorded.updated_at_unix_ms = updated_at_unix_ms;
        Ok(())
    }

    fn transition(
        &mut self,
        operation_id: &StackOperationId,
        state: &StackOperationState,
        updated_at_unix_ms: i64,
    ) -> Result<(), Error> {
        if *state == StackOperationState::Running
            && self.fault == Some(Fault::LeavePauseCrash)
            && matches!(&self.recorded().state, StackOperationState::Paused { .. })
        {
            self.fault = None;
            panic!("simulated crash before leaving pause");
        }
        if *state == StackOperationState::Completed {
            if self.fault == Some(Fault::CompletionCrash) {
                self.fault = None;
                panic!("simulated crash before completion journal write");
            }
            self.trip(Fault::Completion)?;
        }
        if matches!(state, StackOperationState::Paused { .. })
            && self.fault == Some(Fault::RepauseCrash)
        {
            self.fault = None;
            panic!("simulated crash before repause journal write");
        }
        let recorded = self.recorded();
        assert_eq!(&recorded.id, operation_id);
        assert!(
            allowed_transition(&recorded.state, state),
            "disallowed transition {:?} -> {state:?}",
            recorded.state
        );
        recorded.state = state.clone();
        recorded.updated_at_unix_ms = updated_at_unix_ms;
        self.transitions.push(state.clone());
        Ok(())
    }
}

struct Scenario {
    fixture: BareRemoteFixture,
    validated: ValidatedStack,
    originals: Vec<(String, Oid)>,
    trunk: Oid,
    structural_policy: git_engine::StructuralPolicy,
}

impl Scenario {
    fn repo(&self) -> &Repository {
        &self.fixture.local
    }

    fn repo_path(&self) -> &str {
        self.fixture.local.workdir().unwrap().to_str().unwrap()
    }

    fn pause_root(&self) -> PathBuf {
        self.fixture.root().join(PAUSE_ROOT)
    }

    fn original(&self, branch_name: &str) -> Oid {
        self.originals.iter().find(|(name, _)| name == branch_name).unwrap().1
    }

    fn operation_id(&self) -> StackOperationId {
        StackOperationId::new(OPERATION_ID.to_string())
    }

    fn preview(&self) -> StackPreview {
        preview_restack(
            self.repo_path(),
            &self.validated,
            STACK_RESTACK_MAX_REPLAY_COMMITS,
            self.structural_policy,
        )
        .unwrap()
    }

    fn context<'a>(&'a self, pause_root: &'a Path) -> StackRestackContext<'a> {
        StackRestackContext {
            environment: git_engine::GitEnvironmentPolicy::ScrubInherited,
            repo_path: self.repo_path(),
            worktree_root: pause_root,
            now_unix_ms: NOW_UNIX_MS,
            synthetic_anchor_max_commits: STACK_RESTACK_MAX_REPLAY_COMMITS,
            structural_policy: self.structural_policy,
        }
    }

    fn with_policy(mut self, policy: git_engine::StructuralPolicy) -> Self {
        self.structural_policy = policy;
        self
    }

    fn assert_refs_at_originals(&self) {
        assert!(self.originals.len() >= self.validated.ordered_nodes().len());
        for (branch_name, original) in &self.originals {
            assert_eq!(tip(self.repo(), branch_name), *original, "{branch_name} must not move");
        }
    }
}

fn tip(repo: &Repository, branch_name: &str) -> Oid {
    repo.refname_to_id(&format!("{REF_PREFIX}{branch_name}")).unwrap()
}

fn branch_file_commit(
    repo: &Repository,
    branch_name: &str,
    parent: Oid,
    path: &str,
    content: &str,
) -> Oid {
    let oid = commit_file(repo, parent, path, content, branch_name);
    repo.reference(&format!("{REF_PREFIX}{branch_name}"), oid, true, REF_LOG).unwrap();
    oid
}

fn own_file(branch_name: &str) -> String {
    format!("{}.txt", branch_name.replace('/', "-"))
}

fn branch_commit(repo: &Repository, branch_name: &str, parent: Oid) -> Oid {
    branch_file_commit(repo, branch_name, parent, &own_file(branch_name), branch_name)
}

fn discover(fixture: &BareRemoteFixture) -> ValidatedStack {
    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    let stacks = StackRepository::open(path, STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let discovery = stacks.discover_local_stacks(REPOSITORY_IDENTITY, MAIN_BRANCH).unwrap();
    assert!(discovery.rejected.is_empty());
    assert_eq!(discovery.stacks.len(), 1);
    discovery.stacks.into_iter().next().unwrap()
}

fn advance_trunk(repo: &Repository) -> Oid {
    let parent = repo.refname_to_id(MAIN_REF).unwrap();
    let oid = commit_file(repo, parent, TRACKED_FILE, TRUNK_CONTENT, TRUNK_MESSAGE);
    repo.reference(MAIN_REF, oid, true, REF_LOG).unwrap();
    oid
}

fn scenario(name: &str, branches: &[&str], build: impl Fn(&Repository, Oid)) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    build(&fixture.local, base);
    let validated = discover(&fixture);
    assert_eq!(validated.ordered_nodes().len(), branches.len());
    let originals = branches
        .iter()
        .map(|branch_name| (branch_name.to_string(), tip(&fixture.local, branch_name)))
        .collect();
    let trunk = advance_trunk(&fixture.local);
    Scenario {
        fixture,
        validated,
        originals,
        trunk,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    }
}

fn linear_scenario(name: &str) -> Scenario {
    scenario(name, &LINEAR_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        let b = branch_commit(repo, BRANCH_B, a);
        branch_commit(repo, BRANCH_C, b);
    })
}

fn nested_blob_removal_scenario(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let repo = &fixture.local;
    let (validated, originals, trunk) = {
        let base = repo.find_commit(repo.refname_to_id(MAIN_REF).unwrap()).unwrap();
        let blob = repo.blob(BRANCH_CONTENT.as_bytes()).unwrap();
        let mut nested_builder = repo.treebuilder(None).unwrap();
        nested_builder.insert(NESTED_BLOB_NAME, blob, FILE_MODE).unwrap();
        let nested_tree = nested_builder.write().unwrap();
        let mut original_builder = repo.treebuilder(Some(&base.tree().unwrap())).unwrap();
        original_builder.insert(NESTED_TREE_NAME, nested_tree, TREE_MODE).unwrap();
        let original_tree = repo.find_tree(original_builder.write().unwrap()).unwrap();
        let signature = test_signature();
        let original_trunk = repo
            .commit(None, &signature, &signature, BRANCH_CONTENT, &original_tree, &[&base])
            .unwrap();
        repo.reference(MAIN_REF, original_trunk, true, REF_LOG).unwrap();
        let a = branch_commit(repo, BRANCH_A, original_trunk);
        let b = branch_commit(repo, BRANCH_B, a);
        branch_commit(repo, BRANCH_C, b);
        let validated = discover(&fixture);
        assert_eq!(validated.ordered_nodes().len(), LINEAR_BRANCHES.len());
        let originals = LINEAR_BRANCHES
            .iter()
            .map(|branch_name| (branch_name.to_string(), tip(repo, branch_name)))
            .collect();
        let mut restored_builder = repo.treebuilder(Some(&original_tree)).unwrap();
        restored_builder.remove(NESTED_TREE_NAME).unwrap();
        let restored_tree = repo.find_tree(restored_builder.write().unwrap()).unwrap();
        let original_commit = repo.find_commit(original_trunk).unwrap();
        let trunk = repo
            .commit(
                None,
                &signature,
                &signature,
                TRUNK_REMOVAL_MESSAGE,
                &restored_tree,
                &[&original_commit],
            )
            .unwrap();
        repo.reference(MAIN_REF, trunk, true, REF_LOG).unwrap();
        (validated, originals, trunk)
    };
    Scenario {
        fixture,
        validated,
        originals,
        trunk,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    }
}

fn forked_scenario(name: &str) -> Scenario {
    scenario(name, &TREE_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        let b = branch_commit(repo, BRANCH_B, a);
        branch_commit(repo, BRANCH_C, a);
        branch_commit(repo, BRANCH_D, b);
    })
}

fn up_to_date_linear_scenario(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let a = branch_commit(&fixture.local, BRANCH_A, base);
    let b = branch_commit(&fixture.local, BRANCH_B, a);
    branch_commit(&fixture.local, BRANCH_C, b);
    let validated = discover(&fixture);
    assert_eq!(validated.ordered_nodes().len(), LINEAR_BRANCHES.len());
    let originals = LINEAR_BRANCHES
        .iter()
        .map(|branch_name| (branch_name.to_string(), tip(&fixture.local, branch_name)))
        .collect();
    let trunk = fixture.local.refname_to_id(MAIN_REF).unwrap();
    Scenario {
        fixture,
        validated,
        originals,
        trunk,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    }
}

fn ordered_branches(scenario: &Scenario) -> Vec<String> {
    scenario.validated.ordered_nodes().iter().map(|node| node.branch_name.clone()).collect()
}

fn parent_branch(scenario: &Scenario, branch_name: &str) -> String {
    scenario
        .validated
        .stack()
        .edges
        .iter()
        .find(|edge| edge.child_branch == branch_name)
        .unwrap()
        .parent_branch
        .clone()
}

fn conflicted_tree_scenario(name: &str) -> Scenario {
    scenario(name, &TREE_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        let b = branch_file_commit(repo, BRANCH_B, a, TRACKED_FILE, BRANCH_CONTENT);
        branch_commit(repo, BRANCH_C, a);
        branch_commit(repo, BRANCH_D, b);
    })
}

fn conflicted_fanout_scenario(name: &str) -> Scenario {
    scenario(name, &CARRY_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        let b = branch_file_commit(repo, BRANCH_B, a, TRACKED_FILE, BRANCH_CONTENT);
        branch_commit(repo, BRANCH_C, b);
        branch_commit(repo, BRANCH_D, b);
        branch_commit(repo, BRANCH_E, a);
    })
}

#[test]
fn a_conflicting_restack_preview_names_its_file() {
    let preview = conflicted_fanout_scenario("restack-preview-conflict-file").preview();
    let node = preview.nodes.iter().find(|node| node.branch_name == BRANCH_B).unwrap();
    assert_eq!(node.verdict, StackNodePreviewVerdict::NeedsResolution);
    assert_eq!(node.conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(node.more_conflicted_paths, 0);
}

fn stack_rejection(error: Error) -> StackRejection {
    match error {
        Error::Stack { reason } => reason,
        other => panic!("expected a stack rejection: {other:?}"),
    }
}

fn all_ref_names(repo: &Repository) -> Vec<String> {
    repo.references()
        .unwrap()
        .map(|reference| reference.unwrap().name().unwrap().to_string())
        .collect()
}

fn assert_no_restack_residue(scenario: &Scenario, restore_scopes: &[&str]) {
    let names = all_ref_names(scenario.repo());
    assert!(names.len() >= scenario.validated.ordered_nodes().len());
    let (recorded, remaining): (Vec<String>, Vec<String>) =
        names.into_iter().partition(|name| name.starts_with(STACK_RESTACK_RESTORE_REF_PREFIX));
    let residue: Vec<&String> = remaining
        .iter()
        .filter(|name| {
            name.starts_with(NGG_REF_PREFIX)
                || name.starts_with(STACK_RESTACK_BACKUP_REF_PREFIX)
                || name.starts_with(STACK_RESTACK_PICK_REF_PREFIX)
                || name.starts_with(STACK_RESTACK_BASE_REF_PREFIX)
                || name.starts_with(STACK_RESTACK_SECONDARY_REF_PREFIX)
                || name.starts_with(PAUSE_BRANCH_PREFIX)
        })
        .collect();
    assert!(residue.is_empty(), "restack refs must be removed: {residue:?}");
    assert_restore_point_shape(scenario, &recorded, restore_scopes);
    let listed = list_worktrees(scenario.repo_path()).unwrap();
    assert!(!listed.is_empty(), "the main worktree must be listed");
    let registered = scenario.repo().worktrees().unwrap();
    assert!(registered.is_empty(), "no restack worktree may remain registered");
    let root = scenario.pause_root();
    let leftovers = match std::fs::read_dir(&root) {
        Ok(entries) => entries.count(),
        Err(err) => {
            assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
            0
        }
    };
    assert_eq!(leftovers, 0, "no pause worktree directory may remain");
}

fn verdict(preview: &StackPreview, branch_name: &str) -> StackNodePreviewVerdict {
    preview.nodes.iter().find(|node| node.branch_name == branch_name).unwrap().verdict
}

fn tier_of(operation: &StackOperation, branch_name: &str) -> Option<StackResolutionTier> {
    operation
        .steps
        .iter()
        .rev()
        .find(|step| step.branch_name == branch_name)
        .and_then(|step| step.resolution)
}

fn proposed(preview: &StackPreview, branch_name: &str) -> Oid {
    let ref_name = format!("{REF_PREFIX}{branch_name}");
    let entry = preview.affected_refs.iter().find(|entry| entry.ref_name == ref_name).unwrap();
    Oid::from_str(entry.proposed_oid.as_deref().unwrap()).unwrap()
}

fn parent_of(repo: &Repository, oid: Oid) -> Oid {
    let commit = repo.find_commit(oid).unwrap();
    assert_eq!(commit.parent_count(), 1);
    commit.parent_id(0).unwrap()
}

// Preview proposes oids without persisting objects; this replays
// the same cherry-pick as an oracle, persisted, to compare against and
// inspect instead of resolving `proposed_oid` via `find_commit`.
fn expected_rewrite(repo: &Repository, onto: Oid, original_tip: Oid) -> Oid {
    let picked = repo.find_commit(original_tip).unwrap();
    let base = repo.find_commit(onto).unwrap();
    let mut index = repo.cherrypick_commit(&picked, &base, 0, None).unwrap();
    let tree_oid = index.write_tree_to(repo).unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let message = picked.message_raw().unwrap();
    let author = picked.author();
    let committer = picked.committer();
    repo.commit(None, &author, &committer, message, &tree, &[&base]).unwrap()
}

fn file_at(repo: &Repository, oid: Oid, path: &str) -> String {
    let tree = repo.find_commit(oid).unwrap().tree().unwrap();
    let entry = tree.get_path(Path::new(path)).unwrap();
    let blob = repo.find_blob(entry.id()).unwrap();
    String::from_utf8(blob.content().to_vec()).unwrap()
}

fn path_absent(repo: &Repository, oid: Oid, path: &str) -> bool {
    let tree = repo.find_commit(oid).unwrap().tree().unwrap();
    tree.get_path(Path::new(path)).is_err()
}

fn link_worktree(scenario: &Scenario, branch_name: &str) -> Repository {
    link_named_worktree(scenario, branch_name, LINKED_WORKTREE_NAME, LINKED_WORKTREE)
}

fn link_named_worktree(
    scenario: &Scenario,
    branch_name: &str,
    name: &str,
    directory: &str,
) -> Repository {
    let repo = scenario.repo();
    let branch = repo.find_branch(branch_name, git2::BranchType::Local).unwrap();
    let mut options = WorktreeAddOptions::new();
    options.reference(Some(branch.get()));
    let path = scenario.fixture.root().join(directory);
    let worktree = repo.worktree(name, &path, Some(&options)).unwrap();
    Repository::open_from_worktree(&worktree).unwrap()
}

fn unlink_worktree(scenario: &Scenario) {
    unlink_named_worktree(scenario, LINKED_WORKTREE_NAME);
}

fn unlink_named_worktree(scenario: &Scenario, name: &str) {
    let worktree = scenario.repo().find_worktree(name).unwrap();
    let mut options = git2::WorktreePruneOptions::new();
    options.valid(true).working_tree(true);
    worktree.prune(Some(&mut options)).unwrap();
}

fn paused(operation: &StackOperation) -> &[shared_types::StackPause] {
    match &operation.state {
        StackOperationState::Paused { pauses } => pauses,
        other => panic!("expected a paused operation: {other:?}"),
    }
}

fn apply_with(
    scenario: &Scenario,
    cancellation: &dyn StackRestackCancellation,
    journal: &mut RecordingJournal,
) -> Result<StackOperation, Error> {
    apply_preview(scenario, &scenario.preview(), cancellation, journal)
}

fn apply_preview(
    scenario: &Scenario,
    preview: &StackPreview,
    cancellation: &dyn StackRestackCancellation,
    journal: &mut RecordingJournal,
) -> Result<StackOperation, Error> {
    let root = scenario.pause_root();
    apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        preview,
        cancellation,
        journal,
    )
}

fn apply_conflicted(scenario: &Scenario, journal: &mut RecordingJournal) -> StackOperation {
    apply_with(scenario, &(), journal).unwrap()
}

#[test]
fn gui_resolves_a_restack_conflict_in_a_worktree_under_the_git_directory() {
    let scenario = conflicted_tree_scenario("restack-gui-conflict");
    let root = scenario.repo().path().join(git_engine::STACK_RESTACK_WORKTREE_DIR_NAME);
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();
    let operation = apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap();
    let pauses = paused(&operation);
    let population = pauses.len();
    assert!(population >= ONE_PAUSE);
    assert_eq!(population, ONE_PAUSE);
    let pause = &pauses[0];
    let conflicts = git_engine::get_merge_conflicts(&pause.worktree_path).unwrap();
    let conflict_population = conflicts.len();
    assert!(conflict_population >= 1);
    assert_eq!(conflict_population, pause.conflicted_paths.len());
    let git_config = scenario.repo().path().join("config");
    let config_before = fs::read(&git_config).unwrap();
    let traversal = [shared_types::ConflictResolution {
        workdir_oid: None,
        path: "../config".to_string(),
        choice: shared_types::ConflictResolutionChoice::Merged {
            content: RESOLVED_CONTENT.as_bytes().to_vec(),
        },
    }];
    let refused =
        git_engine::resolve_merge_conflicts(&pause.worktree_path, &traversal).unwrap_err();
    assert!(matches!(refused, Error::Validation { .. }));
    assert_eq!(fs::read(&git_config).unwrap(), config_before);
    assert_eq!(
        Path::new(&pause.worktree_path).join(RESTACK_GIT_CONFIG_TRAVERSAL).canonicalize().unwrap(),
        git_config.canonicalize().unwrap()
    );
    let metadata_traversal = [shared_types::ConflictResolution {
        workdir_oid: None,
        path: RESTACK_GIT_CONFIG_TRAVERSAL.to_string(),
        choice: shared_types::ConflictResolutionChoice::Merged {
            content: RESOLVED_CONTENT.as_bytes().to_vec(),
        },
    }];
    let refused =
        git_engine::resolve_merge_conflicts(&pause.worktree_path, &metadata_traversal).unwrap_err();
    assert!(matches!(
        refused,
        Error::Validation { reason }
            if reason == format!(
                "path '{RESTACK_GIT_CONFIG_TRAVERSAL}' contains a disallowed path component"
            )
    ));
    assert_eq!(fs::read(&git_config).unwrap(), config_before);
    let resolutions = conflicts
        .into_iter()
        .map(|conflict| shared_types::ConflictResolution {
            workdir_oid: conflict.workdir_oid,
            path: conflict.path,
            choice: shared_types::ConflictResolutionChoice::Merged {
                content: RESOLVED_CONTENT.as_bytes().to_vec(),
            },
        })
        .collect::<Vec<_>>();
    git_engine::resolve_merge_conflicts(&pause.worktree_path, &resolutions).unwrap();
    let completed = continue_restack(
        scenario.context(&root),
        &scenario.validated,
        &operation,
        &pause.branch_name,
        &mut journal,
    )
    .unwrap();
    assert!(matches!(completed.state, StackOperationState::Completed));
}

fn repeat_original_restack(scenario: &Scenario, journal: &mut RecordingJournal) -> StackOperation {
    assert!(!scenario.originals.is_empty());
    for (branch_name, original) in &scenario.originals {
        scenario
            .repo()
            .reference(&format!("{REF_PREFIX}{branch_name}"), *original, true, REF_LOG)
            .unwrap();
    }
    journal.operation = None;
    let preview = scenario.preview();
    let root = scenario.pause_root();
    apply_restack(
        scenario.context(&root),
        &StackOperationId::new(SECOND_RESTACK_OPERATION_ID.to_string()),
        &scenario.validated,
        &preview,
        &(),
        journal,
    )
    .unwrap()
}

struct CancelAfter {
    boundaries: Cell<usize>,
}

impl CancelAfter {
    fn new(boundaries: usize) -> Self {
        Self { boundaries: Cell::new(boundaries) }
    }
}

impl StackRestackCancellation for CancelAfter {
    fn cancellation_requested(&self) -> Result<bool, Error> {
        let remaining = self.boundaries.get();
        if remaining == CANCEL_BEFORE_FIRST_NODE {
            return Ok(true);
        }
        self.boundaries.set(remaining - ONE_BOUNDARY);
        Ok(false)
    }
}

fn tree_at(repo: &Repository, branch_name: &str) -> Oid {
    repo.find_commit(tip(repo, branch_name)).unwrap().tree_id()
}

fn trees_of(scenario: &Scenario, branches: &[&str]) -> Vec<(String, Oid)> {
    branches
        .iter()
        .map(|branch_name| (branch_name.to_string(), tree_at(scenario.repo(), branch_name)))
        .collect()
}

fn cancelled_operation(
    scenario: &Scenario,
    boundaries: usize,
    journal: &mut RecordingJournal,
) -> StackOperation {
    let refused = apply_with(scenario, &CancelAfter::new(boundaries), journal).unwrap_err();
    match stack_rejection(refused) {
        StackRejection::RestackCancelled { operation_id } => assert_eq!(operation_id, OPERATION_ID),
        other => panic!("expected a cancelled restack: {other:?}"),
    }
    journal.operation.clone().unwrap()
}

fn run_continue(
    scenario: &Scenario,
    operation: &StackOperation,
    branch_name: &str,
    journal: &mut RecordingJournal,
) -> Result<StackOperation, Error> {
    let root = scenario.pause_root();
    continue_restack(scenario.context(&root), &scenario.validated, operation, branch_name, journal)
}

fn run_skip(
    scenario: &Scenario,
    operation: &StackOperation,
    branch_name: &str,
    journal: &mut RecordingJournal,
) -> Result<StackOperation, Error> {
    let root = scenario.pause_root();
    skip_restack_node(scenario.context(&root), &scenario.validated, operation, branch_name, journal)
}

fn run_abort(
    scenario: &Scenario,
    operation: &StackOperation,
    journal: &mut RecordingJournal,
) -> Result<StackOperation, Error> {
    let root = scenario.pause_root();
    abort_restack(scenario.context(&root), &scenario.validated, operation, journal)
}

fn resolve_pause_file(
    operation: &StackOperation,
    branch_name: &str,
    tracked_path: &str,
    content: &str,
) -> PathBuf {
    let pause = paused(operation).iter().find(|pause| pause.branch_name == branch_name).unwrap();
    let path = PathBuf::from(&pause.worktree_path);
    let isolated = Repository::open(&path).unwrap();
    std::fs::write(path.join(tracked_path), content).unwrap();
    test_support::stage(&isolated, tracked_path);
    path
}

fn resolve_pause(operation: &StackOperation, branch_name: &str, content: &str) -> PathBuf {
    resolve_pause_file(operation, branch_name, TRACKED_FILE, content)
}

fn multi_commit_scenario(name: &str) -> Scenario {
    scenario(name, &TREE_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        let first = branch_file_commit(repo, BRANCH_B, a, TRACKED_FILE, BRANCH_CONTENT);
        let b = branch_file_commit(repo, BRANCH_B, first, TRACKED_FILE, SECOND_CONTENT);
        branch_commit(repo, BRANCH_C, a);
        branch_commit(repo, BRANCH_D, b);
    })
}

fn site_ref(prefix: &str) -> String {
    format!("{prefix}{OPERATION_ID}/{BRANCH_B}")
}

fn site_tip(scenario: &Scenario, prefix: &str) -> Option<Oid> {
    scenario.repo().refname_to_id(&site_ref(prefix)).ok()
}

fn set_site_ref(scenario: &Scenario, prefix: &str, target: Oid) {
    scenario.repo().reference(&site_ref(prefix), target, true, REF_LOG).unwrap();
}

fn assert_no_repause_intent(scenario: &Scenario) {
    let names = all_ref_names(scenario.repo());
    assert!(!names.is_empty());
    let armed: Vec<&String> = names
        .iter()
        .filter(|name| REPAUSE_PREFIXES.iter().any(|prefix| name.starts_with(prefix)))
        .collect();
    assert!(armed.is_empty(), "no re-pause intent may remain: {armed:?}");
}

struct RepauseSites {
    old_base: Oid,
    old_pick: Oid,
    new_base: Oid,
    new_pick: Oid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickMarker {
    Written,
    Absent,
}

#[derive(Clone, Copy)]
enum PickCrash {
    BeforeCherryPickHead,
    AfterCherryPickHead,
}

fn repaused_multi_commit(
    scenario: &Scenario,
    journal: &mut RecordingJournal,
) -> (StackOperation, RepauseSites) {
    let operation = apply_conflicted(scenario, journal);
    let old_base = site_tip(scenario, STACK_RESTACK_BASE_REF_PREFIX).unwrap();
    let old_pick = site_tip(scenario, STACK_RESTACK_PICK_REF_PREFIX).unwrap();
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let repaused = run_continue(scenario, &operation, BRANCH_B, journal).unwrap();
    assert_eq!(paused(&repaused).len(), ONE_PAUSE);
    let new_base = site_tip(scenario, STACK_RESTACK_BASE_REF_PREFIX).unwrap();
    let new_pick = site_tip(scenario, STACK_RESTACK_PICK_REF_PREFIX).unwrap();
    assert_ne!(old_base, new_base);
    assert_ne!(old_pick, new_pick);
    assert_no_repause_intent(scenario);
    (repaused, RepauseSites { old_base, old_pick, new_base, new_pick })
}

fn interrupt_repause(
    scenario: &Scenario,
    site: (Oid, Oid),
    sites: &RepauseSites,
    marker: PickMarker,
) {
    let (base, pick) = site;
    set_site_ref(scenario, STACK_RESTACK_BASE_REF_PREFIX, base);
    set_site_ref(scenario, STACK_RESTACK_PICK_REF_PREFIX, pick);
    set_site_ref(scenario, STACK_RESTACK_REPAUSE_PICK_REF_PREFIX, sites.new_pick);
    if marker == PickMarker::Written {
        set_site_ref(scenario, STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX, sites.new_pick);
    }
    set_site_ref(scenario, STACK_RESTACK_REPAUSE_BASE_REF_PREFIX, sites.new_base);
}

fn assert_site_at(scenario: &Scenario, sites: &RepauseSites) {
    assert_eq!(site_tip(scenario, STACK_RESTACK_BASE_REF_PREFIX), Some(sites.new_base));
    assert_eq!(site_tip(scenario, STACK_RESTACK_PICK_REF_PREFIX), Some(sites.new_pick));
    assert_no_repause_intent(scenario);
}

fn assert_multi_commit_completed(scenario: &Scenario, completed: &StackOperation) {
    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    let b = tip(repo, BRANCH_B);
    let first = parent_of(repo, b);
    assert_eq!(parent_of(repo, first), tip(repo, BRANCH_A));
    assert_eq!(file_at(repo, first, TRACKED_FILE), RESOLVED_CONTENT);
    assert_eq!(file_at(repo, b, TRACKED_FILE), SECOND_CONTENT);
    assert_eq!(parent_of(repo, tip(repo, BRANCH_D)), b);
    assert_no_restack_residue(scenario, &[OPERATION_ID]);
}

fn picked_repause_recovers(name: &str, rewind: fn(&RepauseSites) -> (Oid, Oid)) {
    let scenario = multi_commit_scenario(name);
    let mut journal = RecordingJournal::default();
    let (repaused, sites) = repaused_multi_commit(&scenario, &mut journal);
    interrupt_repause(&scenario, rewind(&sites), &sites, PickMarker::Written);
    resolve_pause(&repaused, BRANCH_B, SECOND_CONTENT);

    let recovered = run_continue(&scenario, &repaused, BRANCH_B, &mut journal).unwrap();

    let pauses = paused(&recovered);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].branch_name, BRANCH_B);
    assert_eq!(pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_site_at(&scenario, &sites);
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));

    let completed = run_continue(&scenario, &recovered, BRANCH_B, &mut journal).unwrap();

    assert_multi_commit_completed(&scenario, &completed);
}

fn interrupted_repick_recovers_the_conflict(name: &str, crash: PickCrash) {
    let scenario = multi_commit_scenario(name);
    let mut journal = RecordingJournal::default();
    let (repaused, sites) = repaused_multi_commit(&scenario, &mut journal);
    interrupt_repause(&scenario, (sites.old_base, sites.old_pick), &sites, PickMarker::Absent);
    let worktree_path = PathBuf::from(&paused(&repaused)[0].worktree_path);
    let isolated = Repository::open(&worktree_path).unwrap();
    {
        let base = isolated.find_object(sites.new_base, None).unwrap();
        isolated.reset(&base, ResetType::Hard, None).unwrap();
    }
    let expected_state = match crash {
        PickCrash::BeforeCherryPickHead => RepositoryState::Clean,
        PickCrash::AfterCherryPickHead => {
            let pick_head = format!("{}\n", sites.new_pick);
            std::fs::write(isolated.path().join(CHERRY_PICK_HEAD_FILE), pick_head).unwrap();
            RepositoryState::CherryPick
        }
    };
    assert_eq!(isolated.state(), expected_state);
    assert!(!isolated.index().unwrap().has_conflicts());
    drop(isolated);

    let recovered = run_continue(&scenario, &repaused, BRANCH_B, &mut journal).unwrap();

    let pauses = paused(&recovered);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].branch_name, BRANCH_B);
    assert_eq!(pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_site_at(&scenario, &sites);
    let conflicted = std::fs::read_to_string(worktree_path.join(TRACKED_FILE)).unwrap();
    assert!(conflicted.contains(CONFLICT_MARKER), "{conflicted}");
    resolve_pause(&recovered, BRANCH_B, SECOND_CONTENT);

    let completed = run_continue(&scenario, &recovered, BRANCH_B, &mut journal).unwrap();

    assert_multi_commit_completed(&scenario, &completed);
}

fn assert_injected(error: Error) {
    match error {
        Error::Validation { reason } => assert_eq!(reason, INJECTED_FAULT),
        other => panic!("expected the injected journal fault: {other:?}"),
    }
}

fn backup_name(branch_name: &str) -> String {
    format!("{STACK_RESTACK_BACKUP_REF_PREFIX}{OPERATION_ID}/{branch_name}")
}

fn restack_backups(repo: &Repository) -> Vec<String> {
    all_ref_names(repo)
        .into_iter()
        .filter(|name| name.starts_with(STACK_RESTACK_BACKUP_REF_PREFIX))
        .collect()
}

// The expected set is derived from the nodes the stack holds and
// the operations the test ran, so an empty restore namespace fails every site
// that ran one to completion.
fn assert_restore_point_shape(scenario: &Scenario, recorded: &[String], restore_scopes: &[&str]) {
    let members: BTreeSet<String> =
        scenario.validated.ordered_nodes().iter().map(|node| node.branch_name.clone()).collect();
    assert!(!members.is_empty(), "the stack under test must hold nodes");
    let mut expected: BTreeSet<String> = BTreeSet::new();
    for operation_id in restore_scopes {
        assert!(!operation_id.is_empty(), "a restore scope must name an operation");
        for branch_name in &members {
            expected
                .insert(format!("{STACK_RESTACK_RESTORE_REF_PREFIX}{operation_id}/{branch_name}"));
        }
    }
    assert_eq!(
        expected.len(),
        restore_scopes.len() * members.len(),
        "every named operation must expect one restore ref per node: {restore_scopes:?}"
    );
    let recorded: BTreeSet<String> = recorded.iter().cloned().collect();
    assert_eq!(
        recorded, expected,
        "each completed operation keeps one restore ref per node and nothing else may survive"
    );
}

fn assert_restore_point_covers(scenario: &Scenario, branch_names: &[&str]) {
    assert!(!branch_names.is_empty(), "a restore point must cover at least one node");
    let expected: BTreeSet<String> =
        branch_names.iter().map(|branch_name| restore_name(branch_name)).collect();
    let recorded: BTreeSet<String> = restore_points(scenario.repo()).into_iter().collect();
    assert_eq!(recorded, expected);
    assert_restore_point_shape(scenario, &restore_points(scenario.repo()), &[OPERATION_ID]);
}

struct InFlight(Vec<StackOperation>);

impl StackOperationsInFlight for InFlight {
    fn in_flight_operation(&self, stack_id: &StackId) -> Result<Option<StackOperationId>, Error> {
        Ok(self
            .0
            .iter()
            .find(|candidate| {
                &candidate.stack_id == stack_id
                    && matches!(
                        candidate.state,
                        StackOperationState::Planned
                            | StackOperationState::Running
                            | StackOperationState::Paused { .. }
                    )
            })
            .map(|candidate| candidate.id.clone()))
    }
}

fn restore(
    scenario: &Scenario,
    validated: &ValidatedStack,
    operation: &StackOperation,
) -> Result<StackBackupRestore, Error> {
    restore_with(scenario, validated, operation, &InFlight(Vec::new()))
}

fn restore_with(
    scenario: &Scenario,
    validated: &ValidatedStack,
    operation: &StackOperation,
    in_flight: &dyn StackOperationsInFlight,
) -> Result<StackBackupRestore, Error> {
    restore_stack_backup(
        scenario.repo_path(),
        validated,
        operation,
        in_flight,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
}

fn refresh(
    scenario: &Scenario,
    validated: &ValidatedStack,
    operation: &StackOperation,
) -> Result<StackCheckoutRefresh, Error> {
    refresh_stack_restore_checkouts(
        scenario.repo_path(),
        validated,
        operation,
        &InFlight(Vec::new()),
    )
}

fn revert_ref(scenario: &Scenario, branch_name: &str) {
    scenario
        .repo()
        .reference(
            &format!("{REF_PREFIX}{branch_name}"),
            scenario.original(branch_name),
            true,
            REF_LOG,
        )
        .unwrap();
}

fn sibling_operation(
    operation: &StackOperation,
    operation_id: &str,
    state: StackOperationState,
) -> StackOperation {
    let mut sibling = operation.clone();
    sibling.id = StackOperationId::new(operation_id.to_string());
    sibling.state = state;
    sibling
}

fn restore_name(branch_name: &str) -> String {
    format!("{STACK_RESTACK_RESTORE_REF_PREFIX}{OPERATION_ID}/{branch_name}")
}

fn restore_points(repo: &Repository) -> Vec<String> {
    all_ref_names(repo)
        .into_iter()
        .filter(|name| name.starts_with(STACK_RESTACK_RESTORE_REF_PREFIX))
        .collect()
}

fn completed_linear_restack(name: &str) -> (Scenario, StackOperation, StackPreview) {
    let scenario = linear_scenario(name);
    assert!(!scenario.validated.ordered_nodes().is_empty());
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert!(restack_backups(scenario.repo()).is_empty());
    let mut recorded = restore_points(scenario.repo());
    recorded.sort();
    let mut expected: Vec<String> =
        LINEAR_BRANCHES.iter().map(|branch_name| restore_name(branch_name)).collect();
    expected.sort();
    assert_eq!(recorded.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(recorded, expected);
    (scenario, operation, preview)
}

struct AnchorLayers<'c> {
    root: &'c str,
    first_edit: &'c str,
    branch_head: &'c str,
    trunk_lead: Option<&'c str>,
    squash: &'c str,
    trunk_edit: &'c str,
    revert: &'c str,
    descendant_edit: &'c str,
}

fn synthetic_anchor_fixture(
    name: &str,
    trunk_edit_content: &str,
    pr3_revert_content: &str,
) -> Scenario {
    anchor_fixture(
        name,
        AnchorLayers {
            root: ROOT_CONTENT,
            first_edit: PR1_EDIT_CONTENT,
            branch_head: BRANCH_C_EDIT_CONTENT,
            trunk_lead: None,
            squash: BRANCH_C_EDIT_CONTENT,
            trunk_edit: trunk_edit_content,
            revert: pr3_revert_content,
            descendant_edit: PR4_EDIT_CONTENT,
        },
    )
}

// The upstream squash lands on a trunk commit that already edited line
// one, so the anchor tree differs from the fork tree. pr3 repeats that same edit,
// which a plain cherry-pick cannot reconcile with trunk's later refinement.
// Detect the real PR1+PR2 squash and derive PR3's reparented edge.
fn anchor_fixture(name: &str, layers: AnchorLayers<'_>) -> Scenario {
    anchor_fixture_in(BareRemoteFixture::new(name), layers)
}

fn anchor_fixture_in(fixture: BareRemoteFixture, layers: AnchorLayers<'_>) -> Scenario {
    let start = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let root = commit_file(&fixture.local, start, TRACKED_FILE, layers.root, ROOT_MESSAGE);
    let pr1_tip = commit_file(&fixture.local, root, TRACKED_FILE, layers.first_edit, PR1_MESSAGE);
    let branch_head =
        commit_file(&fixture.local, pr1_tip, TRACKED_FILE, layers.branch_head, PR2_MESSAGE);
    fixture
        .local
        .reference(&format!("{REF_PREFIX}{PR2_BRANCH}"), branch_head, true, REF_LOG)
        .unwrap();
    let squash_base = match layers.trunk_lead {
        Some(lead) => commit_file(&fixture.local, root, TRACKED_FILE, lead, ANCHOR_LEAD_MESSAGE),
        None => root,
    };
    let squash =
        commit_file(&fixture.local, squash_base, TRACKED_FILE, layers.squash, "squash pr1+pr2");
    fixture.local.reference(MAIN_REF, squash, true, REF_LOG).unwrap();
    let trunk_tip =
        commit_file(&fixture.local, squash, TRACKED_FILE, layers.trunk_edit, "concurrent edit");
    fixture.local.reference(MAIN_REF, trunk_tip, true, REF_LOG).unwrap();
    let pr3_tip = commit_file(&fixture.local, branch_head, TRACKED_FILE, layers.revert, "revert");
    fixture.local.reference(&format!("{REF_PREFIX}{PR3_BRANCH}"), pr3_tip, true, REF_LOG).unwrap();
    let pr4_tip = commit_file(&fixture.local, pr3_tip, TRACKED_FILE, layers.descendant_edit, "pr4");
    fixture.local.reference(&format!("{REF_PREFIX}{PR4_BRANCH}"), pr4_tip, true, REF_LOG).unwrap();

    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    let detector = StackMergeDetector::open(path, STACK_MERGE_DETECTION_MAX_COMMITS).unwrap();
    let detection = detector
        .detect(
            &branch_head.to_string(),
            &root.to_string(),
            &squash.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();
    assert!(matches!(
        detection,
        StackMergeDetection::Merged { merge_kind: StackMergeKind::Squash, .. }
    ));
    let edge_before_merge = StackEdge {
        child_branch: PR3_BRANCH.to_string(),
        parent_branch: PR2_BRANCH.to_string(),
        fork_oid: branch_head.to_string(),
        primary: true,
    };
    let pr3_edge =
        reparent_onto_merged_upstream(&edge_before_merge, MAIN_BRANCH, &detection).unwrap();
    assert_eq!(pr3_edge.parent_branch, MAIN_BRANCH);
    assert_eq!(pr3_edge.fork_oid, branch_head.to_string());
    fixture.local.find_reference(&format!("{REF_PREFIX}{PR2_BRANCH}")).unwrap().delete().unwrap();

    let stack = Stack {
        id: StackId::new(SYNTHETIC_STACK_ID.to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![
            StackNode {
                branch_name: PR3_BRANCH.to_string(),
                tip_oid: pr3_tip.to_string(),
                provider_binding: None,
            },
            StackNode {
                branch_name: PR4_BRANCH.to_string(),
                tip_oid: pr4_tip.to_string(),
                provider_binding: None,
            },
        ],
        edges: vec![
            pr3_edge,
            StackEdge {
                child_branch: PR4_BRANCH.to_string(),
                parent_branch: PR3_BRANCH.to_string(),
                fork_oid: pr3_tip.to_string(),
                primary: true,
            },
        ],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let ancestry = StackRepository::open(path, STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    let originals = vec![(PR3_BRANCH.to_string(), pr3_tip), (PR4_BRANCH.to_string(), pr4_tip)];
    Scenario {
        fixture,
        validated,
        originals,
        trunk: trunk_tip,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    }
}

struct PartialAnchorLayers<'c> {
    first_layer: &'c str,
    first_message: &'c str,
    branch_head: &'c str,
    branch_message: &'c str,
    pr3_equal_to_upstream_image: &'c str,
    pr4_beyond_upstream_image: &'c str,
}

fn upstream_rebases_only_the_branch_head(repo: &Repository, root: Oid, branch_head: Oid) -> Oid {
    let rewritten = commit_file(
        repo,
        root,
        TRACKED_FILE,
        UPSTREAM_REWRITTEN_TAIL_CONTENT,
        UPSTREAM_REWRITTEN_TAIL_MESSAGE,
    );
    let twin = expected_rewrite(repo, rewritten, branch_head);
    commit_file(repo, twin, TRACKED_FILE, TRUNK_REFINED_TAIL_CONTENT, TRUNK_REFINED_TAIL_MESSAGE)
}

fn partially_merged_anchor_fixture(
    name: &str,
    layers: PartialAnchorLayers<'_>,
    build_trunk: fn(&Repository, Oid, Oid) -> Oid,
) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let start = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let root = commit_file(&fixture.local, start, TRACKED_FILE, ROOT_CONTENT, ROOT_MESSAGE);
    let first_layer =
        commit_file(&fixture.local, root, TRACKED_FILE, layers.first_layer, layers.first_message);
    let branch_head = commit_file(
        &fixture.local,
        first_layer,
        TRACKED_FILE,
        layers.branch_head,
        layers.branch_message,
    );
    let trunk_tip = build_trunk(&fixture.local, root, branch_head);
    fixture.local.reference(MAIN_REF, trunk_tip, true, REF_LOG).unwrap();
    let pr3_tip = commit_file(
        &fixture.local,
        branch_head,
        TRACKED_FILE,
        layers.pr3_equal_to_upstream_image,
        PR3_MESSAGE,
    );
    fixture.local.reference(&format!("{REF_PREFIX}{PR3_BRANCH}"), pr3_tip, true, REF_LOG).unwrap();
    let pr4_tip = commit_file(
        &fixture.local,
        pr3_tip,
        TRACKED_FILE,
        layers.pr4_beyond_upstream_image,
        PR4_MESSAGE,
    );
    fixture.local.reference(&format!("{REF_PREFIX}{PR4_BRANCH}"), pr4_tip, true, REF_LOG).unwrap();

    let stack = Stack {
        id: StackId::new(PARTIAL_STACK_ID.to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![
            StackNode {
                branch_name: PR3_BRANCH.to_string(),
                tip_oid: pr3_tip.to_string(),
                provider_binding: None,
            },
            StackNode {
                branch_name: PR4_BRANCH.to_string(),
                tip_oid: pr4_tip.to_string(),
                provider_binding: None,
            },
        ],
        edges: vec![
            StackEdge {
                child_branch: PR3_BRANCH.to_string(),
                parent_branch: MAIN_BRANCH.to_string(),
                fork_oid: branch_head.to_string(),
                primary: true,
            },
            StackEdge {
                child_branch: PR4_BRANCH.to_string(),
                parent_branch: PR3_BRANCH.to_string(),
                fork_oid: pr3_tip.to_string(),
                primary: true,
            },
        ],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    let ancestry = StackRepository::open(path, STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    let originals = vec![(PR3_BRANCH.to_string(), pr3_tip), (PR4_BRANCH.to_string(), pr4_tip)];
    Scenario {
        fixture,
        validated,
        originals,
        trunk: trunk_tip,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    }
}

// Rebase both layers onto an independent landing commit.
// The untouched landing base exercises NotMerged.
fn detection_synthetic_anchor_would_see(scenario: &Scenario) -> (Oid, Oid, StackMergeDetection) {
    let repo = scenario.repo();
    let fork = fork_of(scenario, PR3_BRANCH);
    assert_ne!(fork, scenario.trunk);
    assert!(!repo.graph_descendant_of(scenario.trunk, fork).unwrap());
    let split = repo.merge_base(fork, scenario.trunk).unwrap();
    let detector =
        StackMergeDetector::open(scenario.repo_path(), STACK_RESTACK_MAX_REPLAY_COMMITS).unwrap();
    let detection = detector
        .detect(
            &fork.to_string(),
            &split.to_string(),
            &scenario.trunk.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();
    (fork, split, detection)
}

fn branch_range_len(repo: &Repository, tip: Oid, fork: Oid, upstream_tip: Oid) -> usize {
    let mut walk = repo.revwalk().unwrap();
    walk.push(tip).unwrap();
    walk.hide(fork).unwrap();
    walk.hide(upstream_tip).unwrap();
    walk.count()
}

fn anchor_candidate_paired_with_fork(matched: &[StackMergePatchPairing], fork: Oid) -> Oid {
    let fork_oid = fork.to_string();
    let pairing = matched.iter().find(|pairing| pairing.branch_commit_oid == fork_oid).unwrap();
    Oid::from_str(&pairing.upstream_commit_oid).unwrap()
}

fn assert_anchor_would_discard_the_replayed_commit(scenario: &Scenario, candidate: Oid) {
    let repo = scenario.repo();
    let fork = fork_of(scenario, PR3_BRANCH);
    assert_ne!(tree_of(repo, candidate), tree_of(repo, fork));
    assert_ne!(tree_of(repo, candidate), tree_of(repo, scenario.trunk));
    assert_eq!(tree_of(repo, candidate), tree_of(repo, scenario.original(PR3_BRANCH)));
}

fn join_commit(repo: &Repository, primary: Oid, secondary: Oid, message: &str) -> Oid {
    let primary_commit = repo.find_commit(primary).unwrap();
    let secondary_commit = repo.find_commit(secondary).unwrap();
    let mut index = repo.merge_commits(&primary_commit, &secondary_commit, None).unwrap();
    assert!(!index.has_conflicts());
    let tree_oid = index.write_tree_to(repo).unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&primary_commit, &secondary_commit])
        .unwrap()
}

fn manual_join_commit(
    repo: &Repository,
    primary: Oid,
    secondary: Oid,
    resolved_content: &str,
    message: &str,
) -> Oid {
    let primary_commit = repo.find_commit(primary).unwrap();
    let secondary_commit = repo.find_commit(secondary).unwrap();
    let mut builder = repo.treebuilder(Some(&primary_commit.tree().unwrap())).unwrap();
    let resolved_blob = repo.blob(resolved_content.as_bytes()).unwrap();
    builder.insert(JOIN_FILE, resolved_blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&primary_commit, &secondary_commit])
        .unwrap()
}

fn ours_join_commit(repo: &Repository, primary: Oid, secondary: Oid, message: &str) -> Oid {
    let primary_commit = repo.find_commit(primary).unwrap();
    let secondary_commit = repo.find_commit(secondary).unwrap();
    let tree = primary_commit.tree().unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&primary_commit, &secondary_commit])
        .unwrap()
}

fn ours_join_scenario(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let a = branch_commit(&fixture.local, BRANCH_A, base);
    let b = branch_commit(&fixture.local, BRANCH_B, a);
    let c = branch_commit(&fixture.local, BRANCH_C, a);
    let join = ours_join_commit(&fixture.local, b, c, JOIN_MESSAGE);
    let d = branch_commit(&fixture.local, BRANCH_D, join);
    diamond_scenario(fixture, base, a, b, c, d)
}

fn diamond_scenario(
    fixture: BareRemoteFixture,
    base: Oid,
    a: Oid,
    b: Oid,
    c: Oid,
    d: Oid,
) -> Scenario {
    let stack = Stack {
        id: StackId::new(DIAMOND_STACK_ID.to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![
            StackNode {
                branch_name: BRANCH_A.to_string(),
                tip_oid: a.to_string(),
                provider_binding: None,
            },
            StackNode {
                branch_name: BRANCH_B.to_string(),
                tip_oid: b.to_string(),
                provider_binding: None,
            },
            StackNode {
                branch_name: BRANCH_C.to_string(),
                tip_oid: c.to_string(),
                provider_binding: None,
            },
            StackNode {
                branch_name: BRANCH_D.to_string(),
                tip_oid: d.to_string(),
                provider_binding: None,
            },
        ],
        edges: vec![
            StackEdge {
                child_branch: BRANCH_A.to_string(),
                parent_branch: MAIN_BRANCH.to_string(),
                fork_oid: base.to_string(),
                primary: true,
            },
            StackEdge {
                child_branch: BRANCH_B.to_string(),
                parent_branch: BRANCH_A.to_string(),
                fork_oid: a.to_string(),
                primary: true,
            },
            StackEdge {
                child_branch: BRANCH_C.to_string(),
                parent_branch: BRANCH_A.to_string(),
                fork_oid: a.to_string(),
                primary: true,
            },
            StackEdge {
                child_branch: BRANCH_D.to_string(),
                parent_branch: BRANCH_B.to_string(),
                fork_oid: b.to_string(),
                primary: true,
            },
            StackEdge {
                child_branch: BRANCH_D.to_string(),
                parent_branch: BRANCH_C.to_string(),
                fork_oid: c.to_string(),
                primary: false,
            },
        ],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    let ancestry = StackRepository::open(path, STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    let originals = vec![
        (BRANCH_A.to_string(), a),
        (BRANCH_B.to_string(), b),
        (BRANCH_C.to_string(), c),
        (BRANCH_D.to_string(), d),
    ];
    let trunk = advance_trunk(&fixture.local);
    Scenario {
        fixture,
        validated,
        originals,
        trunk,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    }
}

fn diamond_join_scenario(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let a = branch_commit(&fixture.local, BRANCH_A, base);
    let b = branch_commit(&fixture.local, BRANCH_B, a);
    let c = branch_commit(&fixture.local, BRANCH_C, a);
    let d_join = join_commit(&fixture.local, b, c, JOIN_MESSAGE);
    let d = branch_commit(&fixture.local, BRANCH_D, d_join);
    diamond_scenario(fixture, base, a, b, c, d)
}

fn diamond_join_conflict_scenario(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let a = branch_commit(&fixture.local, BRANCH_A, base);
    let b = branch_file_commit(&fixture.local, BRANCH_B, a, JOIN_FILE, BRANCH_CONTENT);
    let c = branch_file_commit(&fixture.local, BRANCH_C, a, JOIN_FILE, SECOND_CONTENT);
    let d = manual_join_commit(&fixture.local, b, c, RESOLVED_CONTENT, JOIN_MESSAGE);
    fixture.local.reference(&format!("{REF_PREFIX}{BRANCH_D}"), d, true, REF_LOG).unwrap();
    diamond_scenario(fixture, base, a, b, c, d)
}

fn leading_commit_join_scenario(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let a = branch_commit(&fixture.local, BRANCH_A, base);
    let b = branch_commit(&fixture.local, BRANCH_B, a);
    let c = branch_commit(&fixture.local, BRANCH_C, a);
    let lead = commit_file(&fixture.local, b, JOIN_FILE, BRANCH_CONTENT, LEADING_MESSAGE);
    let d = join_commit(&fixture.local, lead, c, JOIN_MESSAGE);
    fixture.local.reference(&format!("{REF_PREFIX}{BRANCH_D}"), d, true, REF_LOG).unwrap();
    diamond_scenario(fixture, base, a, b, c, d)
}

fn stack_edge(child: &str, parent: &str, fork: Oid, primary: bool) -> StackEdge {
    StackEdge {
        child_branch: child.to_string(),
        parent_branch: parent.to_string(),
        fork_oid: fork.to_string(),
        primary,
    }
}

fn fork_of(scenario: &Scenario, branch_name: &str) -> Oid {
    let edge = scenario
        .validated
        .stack()
        .edges
        .iter()
        .find(|edge| edge.child_branch == branch_name && edge.primary)
        .unwrap();
    Oid::from_str(&edge.fork_oid).unwrap()
}

fn tree_of(repo: &Repository, oid: Oid) -> Oid {
    repo.find_commit(oid).unwrap().tree_id()
}

fn paused_branches(operation: &StackOperation) -> Vec<&str> {
    paused(operation).iter().map(|pause| pause.branch_name.as_str()).collect()
}

fn tier1_direct_merge_conflicts(scenario: &Scenario) -> bool {
    let repo = scenario.repo();
    let pr3_original = repo.find_commit(scenario.original(PR3_BRANCH)).unwrap();
    let branch_head = pr3_original.parent(0).unwrap();
    let ancestor = branch_head.tree().unwrap();
    let ours = repo.find_commit(scenario.trunk).unwrap().tree().unwrap();
    let theirs = pr3_original.tree().unwrap();
    let index = repo.merge_trees(&ancestor, &ours, &theirs, None).unwrap();
    index.has_conflicts()
}

#[test]
fn linear_preview_rewrites_every_layer_onto_the_moved_trunk_without_writing() {
    let scenario = linear_scenario("restack-linear-preview");
    let refs_before = all_ref_names(scenario.repo());

    let preview = scenario.preview();

    assert_eq!(preview.stack_id, scenario.validated.stack().id);
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(preview.affected_refs.len(), scenario.validated.ordered_nodes().len());
    assert!(preview.nodes.iter().all(|node| node.verdict == StackNodePreviewVerdict::Clean));
    for entry in &preview.affected_refs {
        let branch_name = entry.ref_name.strip_prefix(REF_PREFIX).unwrap();
        assert_eq!(entry.current_oid, scenario.original(branch_name).to_string());
        assert!(entry.proposed_oid.is_some());
        assert_ne!(entry.proposed_oid.as_deref(), Some(entry.current_oid.as_str()));
    }
    let a_expected = expected_rewrite(scenario.repo(), scenario.trunk, scenario.original(BRANCH_A));
    let b_expected = expected_rewrite(scenario.repo(), a_expected, scenario.original(BRANCH_B));
    let c_expected = expected_rewrite(scenario.repo(), b_expected, scenario.original(BRANCH_C));
    assert_eq!(proposed(&preview, BRANCH_A), a_expected);
    assert_eq!(proposed(&preview, BRANCH_B), b_expected);
    assert_eq!(proposed(&preview, BRANCH_C), c_expected);
    assert_eq!(file_at(scenario.repo(), c_expected, TRACKED_FILE), TRUNK_CONTENT);
    assert_eq!(file_at(scenario.repo(), c_expected, &own_file(BRANCH_A)), BRANCH_A);
    assert_eq!(
        preview_restack(
            scenario.repo_path(),
            &scenario.validated,
            STACK_RESTACK_MAX_REPLAY_COMMITS,
            git_engine::StructuralPolicy::Enabled
        )
        .unwrap(),
        preview
    );
    scenario.assert_refs_at_originals();
    assert_eq!(all_ref_names(scenario.repo()), refs_before);
}

#[test]
pub(super) fn apply_moves_every_linear_ref_and_refreshes_a_clean_checkout() {
    let scenario = linear_scenario("restack-linear-apply");
    let linked = link_worktree(&scenario, BRANCH_C);
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();

    let operation = apply_preview(&scenario, &preview, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    assert_eq!(journal.operation.as_ref(), Some(&operation));
    assert_eq!(
        journal.transitions,
        vec![StackOperationState::Running, StackOperationState::Completed]
    );
    assert_eq!(operation.steps.len(), preview.affected_refs.len());
    assert!(operation.steps.iter().all(|step| step.state == StackStepState::Applied));
    for branch_name in LINEAR_BRANCHES {
        assert_eq!(tip(scenario.repo(), branch_name), proposed(&preview, branch_name));
    }
    assert_eq!(linked.head().unwrap().target(), Some(proposed(&preview, BRANCH_C)));
    let linked_file = linked.workdir().unwrap().join(TRACKED_FILE);
    assert_eq!(std::fs::read_to_string(linked_file).unwrap(), TRUNK_CONTENT);
    for unchanged in LINEAR_BRANCHES.map(own_file) {
        assert!(linked.workdir().unwrap().join(&unchanged).is_file(), "{unchanged} is gone");
    }
    assert!(linked.statuses(None).unwrap().is_empty());
    drop(linked);
    unlink_worktree(&scenario);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn apply_refuses_before_any_write_when_a_branch_moved_after_preview() {
    let scenario = linear_scenario("restack-cas");
    let preview = scenario.preview();
    let moved = branch_commit(scenario.repo(), BRANCH_B, scenario.original(BRANCH_B));
    let mut journal = RecordingJournal::default();

    let error = apply_preview(&scenario, &preview, &(), &mut journal).unwrap_err();

    external_tips::assert_refresh_required(error, BRANCH_B);
    assert!(journal.operation.is_none());
    assert_eq!(tip(scenario.repo(), BRANCH_A), scenario.original(BRANCH_A));
    assert_eq!(tip(scenario.repo(), BRANCH_C), scenario.original(BRANCH_C));
    assert_eq!(tip(scenario.repo(), BRANCH_B), moved);
    assert_no_restack_residue(&scenario, &[]);
}

#[test]
fn apply_refuses_to_overwrite_an_ignored_file_in_a_checkout() {
    const ADDED: &str = "local.env";
    let scenario = linear_scenario("restack-ignored");
    let linked = link_worktree(&scenario, BRANCH_C);
    let trunk = scenario.repo().refname_to_id(MAIN_REF).unwrap();
    branch_file_commit(scenario.repo(), MAIN_BRANCH, trunk, ADDED, TRUNK_CONTENT);
    let exclude = scenario.repo().commondir().join("info");
    std::fs::create_dir_all(&exclude).unwrap();
    std::fs::write(exclude.join("exclude"), ADDED).unwrap();
    let ignored = linked.workdir().unwrap().join(ADDED);
    std::fs::write(&ignored, BRANCH_CONTENT).unwrap();
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();

    let error = apply_preview(&scenario, &preview, &(), &mut journal).unwrap_err();

    match stack_rejection(error) {
        StackRejection::StackCheckoutRefreshUntrackedCollision { untracked_path, .. } => {
            assert_eq!(untracked_path, ADDED)
        }
        other => panic!("expected an ignored file rejection: {other:?}"),
    }
    assert_eq!(std::fs::read_to_string(ignored).unwrap(), BRANCH_CONTENT);
    assert!(journal.operation.is_none());
    scenario.assert_refs_at_originals();
    drop(linked);
    unlink_worktree(&scenario);
    assert_no_restack_residue(&scenario, &[]);
}

#[test]
fn apply_refuses_a_dirty_checked_out_branch() {
    let scenario = linear_scenario("restack-dirty");
    let linked = link_worktree(&scenario, BRANCH_A);
    std::fs::write(linked.workdir().unwrap().join(UNTRACKED_FILE), BRANCH_CONTENT).unwrap();
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();

    let error = apply_preview(&scenario, &preview, &(), &mut journal).unwrap_err();

    match stack_rejection(error) {
        StackRejection::CheckedOutBranchDirty { branch_name, .. } => {
            assert_eq!(branch_name, BRANCH_A)
        }
        other => panic!("expected a dirty checkout rejection: {other:?}"),
    }
    assert!(journal.operation.is_none());
    scenario.assert_refs_at_originals();
    drop(linked);
    unlink_worktree(&scenario);
    assert_no_restack_residue(&scenario, &[]);
}

#[test]
fn conflicted_fanout_carries_independent_children_and_repairs_them_after_resolution() {
    let scenario = conflicted_fanout_scenario("restack-carry-fanout");
    let population = scenario.validated.ordered_nodes().len();
    assert_eq!(population, CARRY_BRANCHES.len());
    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), population);
    assert_eq!(verdict(&preview, BRANCH_B), StackNodePreviewVerdict::NeedsResolution);
    for branch_name in [BRANCH_C, BRANCH_D] {
        assert_eq!(
            verdict(&preview, branch_name),
            StackNodePreviewVerdict::BlockedByUpstreamConflict
        );
        let ref_name = format!("{REF_PREFIX}{branch_name}");
        let affected =
            preview.affected_refs.iter().find(|entry| entry.ref_name == ref_name).unwrap();
        assert!(affected.proposed_oid.is_some());
    }
    assert_eq!(verdict(&preview, BRANCH_E), StackNodePreviewVerdict::Clean);
    let mut journal = RecordingJournal::default();

    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].branch_name, BRANCH_B);
    assert_eq!(pauses[0].blocked_descendants, vec![BRANCH_C.to_string(), BRANCH_D.to_string()]);
    let repo = scenario.repo();
    assert_eq!(tip(repo, BRANCH_B), scenario.original(BRANCH_B));
    for branch_name in [BRANCH_C, BRANCH_D] {
        assert_eq!(tip(repo, branch_name), scenario.original(branch_name));
        let carried = proposed(&preview, branch_name);
        assert_ne!(carried, scenario.original(branch_name));
        assert!(file_at(repo, carried, TRACKED_FILE).contains(CONFLICT_MARKER));
        assert_eq!(file_at(repo, carried, &own_file(branch_name)), branch_name);
    }
    assert_eq!(tip(repo, BRANCH_E), proposed(&preview, BRANCH_E));

    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    for branch_name in [BRANCH_C, BRANCH_D] {
        let repaired = tip(repo, branch_name);
        assert_eq!(file_at(repo, repaired, TRACKED_FILE), RESOLVED_CONTENT);
        assert_eq!(file_at(repo, repaired, &own_file(branch_name)), branch_name);
        assert_eq!(parent_of(repo, repaired), tip(repo, BRANCH_B));
    }
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn carried_descendant_ref_change_refuses_resolution_without_replacing_the_new_tip() {
    let scenario = conflicted_fanout_scenario("restack-carry-tip-changed");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let expected = scenario.original(BRANCH_C);
    let observed = branch_file_commit(scenario.repo(), BRANCH_C, expected, USER_FILE, USER_CONTENT);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);

    let error = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap_err();

    assert_eq!(
        stack_rejection(error),
        StackRejection::ExpectedTipMismatch {
            branch_name: BRANCH_C.to_string(),
            expected_oid: expected.to_string(),
            observed_oid: observed.to_string(),
        }
    );
    assert_eq!(tip(scenario.repo(), BRANCH_C), observed);
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
}

#[test]
fn continue_after_resolution_restacks_the_paused_subtree_and_completes() {
    let scenario = conflicted_tree_scenario("restack-continue");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let pause_path = PathBuf::from(&paused(&operation)[0].worktree_path);

    let unfinished = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap_err();
    assert_eq!(
        stack_rejection(unfinished),
        StackRejection::RestackResolutionUnfinished {
            branch_name: BRANCH_B.to_string(),
            conflicted_paths: vec![TRACKED_FILE.to_string()],
        }
    );
    let not_paused = run_continue(&scenario, &operation, BRANCH_C, &mut journal).unwrap_err();
    assert_eq!(
        stack_rejection(not_paused),
        StackRejection::RestackNodeNotPaused { branch_name: BRANCH_C.to_string() }
    );

    assert_eq!(resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT), pause_path);

    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.operation.as_ref(), Some(&completed));
    let repo = scenario.repo();
    let a = tip(repo, BRANCH_A);
    let b = tip(repo, BRANCH_B);
    let d = tip(repo, BRANCH_D);
    assert_eq!(parent_of(repo, b), a);
    assert_eq!(parent_of(repo, d), b);
    assert_eq!(file_at(repo, b, TRACKED_FILE), RESOLVED_CONTENT);
    assert_eq!(file_at(repo, d, &own_file(BRANCH_D)), BRANCH_D);
    let original_b = repo.find_commit(scenario.original(BRANCH_B)).unwrap();
    let restacked_b = repo.find_commit(b).unwrap();
    assert_eq!(restacked_b.message_raw(), original_b.message_raw());
    assert_eq!(restacked_b.author().when(), original_b.author().when());
    let moved: Vec<&StackOperationStep> =
        completed.steps.iter().filter(|step| step.state == StackStepState::Applied).collect();
    assert_eq!(
        moved.len(),
        scenario.validated.ordered_nodes().len() + CARRY_THEN_REPAIR_EXTRA_STEPS
    );
    let ordinals: Vec<u32> = completed.steps.iter().map(|step| step.ordinal).collect();
    let expected: Vec<u32> = (0..).take(completed.steps.len()).collect();
    assert_eq!(ordinals, expected);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_recorded_resolution_prefills_the_same_three_way_conflict_on_a_later_restack() {
    let scenario = conflicted_tree_scenario("restack-recorded-resolution");
    let mut journal = RecordingJournal::default();
    let first = apply_conflicted(&scenario, &mut journal);
    assert!(!paused(&first).is_empty());
    assert_eq!(paused(&first)[0].branch_name, BRANCH_B);
    resolve_pause(&first, BRANCH_B, RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &first, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert!(!journal.resolutions.is_empty(), "the hand resolution must be recorded");

    assert!(!scenario.originals.is_empty());
    for (branch_name, original) in &scenario.originals {
        scenario
            .repo()
            .reference(&format!("{REF_PREFIX}{branch_name}"), *original, true, REF_LOG)
            .unwrap();
    }
    journal.operation = None;
    let preview = scenario.preview();
    let root = scenario.pause_root();
    let second = apply_restack(
        scenario.context(&root),
        &StackOperationId::new(SECOND_RESTACK_OPERATION_ID.to_string()),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap();
    assert!(!paused(&second).is_empty());
    let cached_pause = paused(&second).iter().find(|pause| pause.branch_name == BRANCH_B).unwrap();
    assert!(cached_pause.conflicted_paths.is_empty());
    let isolated = Repository::open(&cached_pause.worktree_path).unwrap();
    assert!(!isolated.index().unwrap().has_conflicts());
    assert_eq!(
        std::fs::read_to_string(Path::new(&cached_pause.worktree_path).join(TRACKED_FILE)).unwrap(),
        RESOLVED_CONTENT
    );

    let resumed = run_continue(&scenario, &second, BRANCH_B, &mut journal).unwrap();
    assert_eq!(resumed.state, StackOperationState::Completed);
    assert_eq!(
        file_at(scenario.repo(), tip(scenario.repo(), BRANCH_B), TRACKED_FILE),
        RESOLVED_CONTENT
    );
}

#[test]
fn changed_ours_content_never_reuses_a_recorded_resolution() {
    let scenario = conflicted_tree_scenario("restack-changed-ours-resolution");
    let mut journal = RecordingJournal::default();
    let first = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&first, BRANCH_B, RESOLVED_CONTENT);
    run_continue(&scenario, &first, BRANCH_B, &mut journal).unwrap();
    assert_eq!(journal.resolutions.len(), 1);
    let original_main = scenario.repo().refname_to_id(MAIN_REF).unwrap();
    let changed_main =
        commit_file(scenario.repo(), original_main, TRACKED_FILE, SECOND_CONTENT, TRUNK_MESSAGE);
    scenario.repo().reference(MAIN_REF, changed_main, true, REF_LOG).unwrap();
    let second = repeat_original_restack(&scenario, &mut journal);
    let pause = paused(&second).iter().find(|pause| pause.branch_name == BRANCH_B).unwrap();
    assert_eq!(pause.conflicted_paths, vec![TRACKED_FILE.to_string()]);
    let content =
        std::fs::read_to_string(Path::new(&pause.worktree_path).join(TRACKED_FILE)).unwrap();
    assert_ne!(content, RESOLVED_CONTENT);
}

#[test]
fn skip_leaves_the_conflicted_subtree_in_place_and_completes() {
    let scenario = conflicted_tree_scenario("restack-skip");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);

    let completed = run_skip(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.operation.as_ref(), Some(&completed));
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    assert_eq!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));
    assert_eq!(parent_of(scenario.repo(), tip(scenario.repo(), BRANCH_A)), scenario.trunk);
    let skipped: Vec<&StackOperationStep> =
        completed.steps.iter().filter(|step| step.state == StackStepState::Skipped).collect();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].branch_name, BRANCH_B);
    match &skipped[0].action {
        StackStepAction::RefUpdate { expected_oid, new_oid, .. } => {
            assert_eq!(expected_oid, new_oid)
        }
        other => panic!("expected a ref update step: {other:?}"),
    }
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn abort_restores_every_ref_and_removes_backups_and_pause_worktrees() {
    let scenario = conflicted_tree_scenario("restack-abort");
    let clean = scenario
        .preview()
        .nodes
        .iter()
        .filter(|node| node.verdict == StackNodePreviewVerdict::Clean)
        .count();
    assert!(clean >= scenario.validated.ordered_nodes().len() / 2);
    let carried = scenario
        .preview()
        .nodes
        .iter()
        .filter(|node| node.verdict == StackNodePreviewVerdict::BlockedByUpstreamConflict)
        .count();
    assert_eq!(carried, ONE_CARRIED_BRANCH);
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let applied =
        operation.steps.iter().filter(|step| step.state == StackStepState::Applied).count();
    assert_eq!(applied, clean + carried);

    let aborted = run_abort(&scenario, &operation, &mut journal).unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    assert_eq!(journal.operation.as_ref(), Some(&aborted));
    assert_eq!(aborted.steps.len(), applied);
    assert!(aborted.steps.iter().all(|step| step.state == StackStepState::RolledBack));
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);

    let finished = run_continue(&scenario, &aborted, BRANCH_B, &mut journal).unwrap_err();
    assert_eq!(
        stack_rejection(finished),
        StackRejection::RestackOperationFinished { operation_id: OPERATION_ID.to_string() }
    );
}

// Abort journals Aborted before cleanup, so a cleanup that cannot
// lock every ref leaves residue that a retry of the recorded operation clears.
#[test]
fn abort_journals_before_cleanup_and_a_retry_clears_refs_it_could_not_lock() {
    let scenario = conflicted_tree_scenario("restack-abort-locked-backup");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let originals = &scenario.originals;
    assert!(originals.len() >= 2);
    for (branch_name, original) in originals {
        scenario.repo().reference(&restore_name(branch_name), *original, true, REF_LOG).unwrap();
    }
    let backups = restack_backups(scenario.repo());
    assert!(!backups.is_empty());
    let locked = backups.last().unwrap();
    let lock_path = scenario.repo().path().join(format!("{locked}.lock"));
    std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
    std::fs::write(&lock_path, HELD_LOCK).unwrap();

    let refused = run_abort(&scenario, &operation, &mut journal);

    assert!(refused.is_err());
    let recorded = journal.recorded().clone();
    assert_eq!(recorded.state, StackOperationState::Aborted);
    assert!(!recorded.steps.is_empty());
    assert!(recorded.steps.iter().all(|step| step.state == StackStepState::RolledBack));
    scenario.assert_refs_at_originals();
    assert_eq!(restack_backups(scenario.repo()), backups);
    assert_eq!(restore_points(scenario.repo()).len(), originals.len());
    let branch_names: Vec<String> =
        scenario.validated.ordered_nodes().iter().map(|node| node.branch_name.clone()).collect();
    assert!(!branch_names.is_empty());
    assert!(
        has_abort_residue(
            scenario.repo_path(),
            &scenario.pause_root(),
            &recorded.id,
            &branch_names,
        )
        .unwrap()
    );
    let journaled = journal.transitions.len();
    std::fs::remove_file(&lock_path).unwrap();

    let aborted = run_abort(&scenario, &recorded, &mut journal).unwrap();

    assert_eq!(aborted, recorded);
    assert_eq!(journal.transitions.len(), journaled);
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
    assert!(
        !has_abort_residue(
            scenario.repo_path(),
            &scenario.pause_root(),
            &recorded.id,
            &branch_names,
        )
        .unwrap()
    );
    let pauses = paused(&operation);
    assert!(!pauses.is_empty());
    std::fs::create_dir_all(&pauses[0].worktree_path).unwrap();
    assert!(
        has_abort_residue(
            scenario.repo_path(),
            &scenario.pause_root(),
            &recorded.id,
            &branch_names,
        )
        .unwrap()
    );
    run_abort(&scenario, &recorded, &mut journal).unwrap();
    assert!(
        !has_abort_residue(
            scenario.repo_path(),
            &scenario.pause_root(),
            &recorded.id,
            &branch_names,
        )
        .unwrap()
    );
}

// A crash before the abort journal write leaves the operation
// paused with its backups, so the retry rolls back from the recorded state.
// An abort already journaled only clears what cleanup left.
// An older abort deleted backups before journaling; with every
// branch already restored the retry must still reach Aborted.
#[test]
fn a_failed_journal_append_keeps_the_pause_and_refs_so_continue_can_retry() {
    let scenario = conflicted_tree_scenario("restack-append-fault");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let pause_path = resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let recorded_before = journal.recorded().clone();
    assert!(!recorded_before.steps.is_empty());
    journal.fault = Some(Fault::AppendSteps);

    let error = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap_err();

    assert_injected(error);
    assert_eq!(journal.recorded(), &recorded_before);
    assert_eq!(paused(journal.recorded()).len(), 1);
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    assert_eq!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));
    assert!(pause_path.join(TRACKED_FILE).exists());

    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(
        parent_of(scenario.repo(), tip(scenario.repo(), BRANCH_B)),
        tip(scenario.repo(), BRANCH_A)
    );
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_journal_failure_after_refs_moved_records_the_operation_as_failed() {
    let scenario = linear_scenario("restack-step-fault");
    let preview = scenario.preview();
    let mut journal = RecordingJournal { fault: Some(Fault::StepState), ..Default::default() };

    let error = apply_preview(&scenario, &preview, &(), &mut journal).unwrap_err();

    assert_injected(error);
    assert!(matches!(journal.recorded().state, StackOperationState::Failed { .. }));
    assert_eq!(journal.transitions.len(), 2);
    assert!(matches!(journal.transitions[1], StackOperationState::Failed { .. }));
    for branch_name in LINEAR_BRANCHES {
        assert_eq!(tip(scenario.repo(), branch_name), proposed(&preview, branch_name));
    }
    assert_eq!(restack_backups(scenario.repo()).len(), LINEAR_BRANCHES.len());
}

#[test]
fn a_locked_later_backup_keeps_every_backup_for_recovery() {
    let scenario = conflicted_tree_scenario("restack-backup-delete-lock");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let lock_path = scenario.repo().path().join(format!("{}.lock", backup_name(BRANCH_D)));
    std::fs::write(&lock_path, b"locked").unwrap();

    assert!(run_continue(&scenario, &operation, BRANCH_B, &mut journal).is_err());
    let failed = journal.recorded().clone();
    assert!(matches!(failed.state, StackOperationState::Failed { .. }));
    assert!(!scenario.validated.ordered_nodes().is_empty());
    assert_eq!(restack_backups(scenario.repo()).len(), scenario.validated.ordered_nodes().len());
    std::fs::remove_file(&lock_path).unwrap();

    let completed = run_abort(&scenario, &failed, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_failed_restack_can_abort_from_its_backups_but_cannot_continue() {
    let scenario = conflicted_tree_scenario("restack-failed-abort");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    journal.fault = Some(Fault::StepState);

    assert_injected(run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap_err());
    let failed = journal.recorded().clone();
    assert!(matches!(failed.state, StackOperationState::Failed { .. }));
    assert!(!scenario.validated.ordered_nodes().is_empty());
    assert_eq!(restack_backups(scenario.repo()).len(), scenario.validated.ordered_nodes().len());
    scenario
        .repo()
        .reference(&restore_name(BRANCH_A), scenario.original(BRANCH_A), false, REF_LOG)
        .unwrap();
    assert_eq!(restore_points(scenario.repo()).len(), 1);
    assert_eq!(
        stack_rejection(run_continue(&scenario, &failed, BRANCH_B, &mut journal).unwrap_err()),
        StackRejection::RestackOperationFinished { operation_id: OPERATION_ID.to_string() }
    );

    let aborted = run_abort(&scenario, &failed, &mut journal).unwrap();
    assert_eq!(aborted.state, StackOperationState::Aborted);
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
}

#[test]
fn continue_refuses_a_pause_worktree_whose_head_moved_off_the_conflict_base() {
    let scenario = conflicted_tree_scenario("restack-head-moved");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let recorded_before = journal.recorded().clone();
    let pause_path = resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let isolated = Repository::open(&pause_path).unwrap();
    let (base_oid, moved) = {
        let base = isolated.head().unwrap().peel_to_commit().unwrap();
        let base_oid = base.id().to_string();
        let tree = isolated.find_tree(isolated.index().unwrap().write_tree().unwrap()).unwrap();
        let signature = test_signature();
        let moved = isolated
            .commit(Some("HEAD"), &signature, &signature, RESOLVED_CONTENT, &tree, &[&base])
            .unwrap();
        (base_oid, moved)
    };
    drop(isolated);

    let error = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap_err();

    assert_eq!(
        stack_rejection(error),
        StackRejection::RestackPauseHeadMoved {
            branch_name: BRANCH_B.to_string(),
            expected_oid: base_oid,
            observed_oid: moved.to_string(),
        }
    );
    assert_eq!(journal.recorded(), &recorded_before);
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    assert_eq!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));
}

#[test]
fn abort_refuses_a_missing_or_diverged_backup_before_restoring_any_ref() {
    let scenario = conflicted_tree_scenario("restack-backup-missing");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let recorded_before = journal.recorded().clone();
    let restacked_a = tip(scenario.repo(), BRANCH_A);
    assert_ne!(restacked_a, scenario.original(BRANCH_A));
    scenario.repo().find_reference(&backup_name(BRANCH_A)).unwrap().delete().unwrap();

    let missing = run_abort(&scenario, &operation, &mut journal).unwrap_err();

    assert_eq!(
        stack_rejection(missing),
        StackRejection::RestackBackupMissing {
            branch_name: BRANCH_A.to_string(),
            backup_ref: backup_name(BRANCH_A),
        }
    );
    assert_eq!(tip(scenario.repo(), BRANCH_A), restacked_a);
    assert_eq!(journal.recorded(), &recorded_before);

    let repo = scenario.repo();
    repo.reference(&backup_name(BRANCH_A), scenario.original(BRANCH_A), false, REF_LOG).unwrap();
    repo.reference(&backup_name(BRANCH_C), scenario.trunk, true, REF_LOG).unwrap();

    let diverged = run_abort(&scenario, &operation, &mut journal).unwrap_err();

    assert_eq!(
        stack_rejection(diverged),
        StackRejection::RestackBackupDiverged {
            backup_ref: backup_name(BRANCH_C),
            expected_oid: scenario.original(BRANCH_C).to_string(),
            observed_oid: scenario.trunk.to_string(),
        }
    );
    assert_eq!(tip(repo, BRANCH_A), restacked_a);

    repo.reference(&backup_name(BRANCH_C), scenario.original(BRANCH_C), true, REF_LOG).unwrap();
    let aborted = run_abort(&scenario, &operation, &mut journal).unwrap();
    assert_eq!(aborted.state, StackOperationState::Aborted);
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
}

#[test]
fn a_pending_step_whose_ref_already_moved_is_rolled_back_by_abort() {
    let scenario = conflicted_tree_scenario("restack-crash-abort");
    let mut journal = RecordingJournal::default();
    let mut crashed = apply_conflicted(&scenario, &mut journal);
    let step = crashed.steps.iter_mut().find(|step| step.branch_name == BRANCH_A).unwrap();
    step.state = StackStepState::Pending;
    assert_ne!(tip(scenario.repo(), BRANCH_A), scenario.original(BRANCH_A));

    let aborted = run_abort(&scenario, &crashed, &mut journal).unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
}

#[test]
fn a_pending_step_whose_ref_already_moved_is_settled_by_continue() {
    let scenario = conflicted_tree_scenario("restack-crash-continue");
    let mut journal = RecordingJournal::default();
    let mut crashed = apply_conflicted(&scenario, &mut journal);
    let restacked_a = tip(scenario.repo(), BRANCH_A);
    let step = crashed.steps.iter_mut().find(|step| step.branch_name == BRANCH_A).unwrap();
    step.state = StackStepState::Pending;
    resolve_pause(&crashed, BRANCH_B, RESOLVED_CONTENT);

    let completed = run_continue(&scenario, &crashed, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    assert_eq!(tip(repo, BRANCH_A), restacked_a);
    assert_eq!(parent_of(repo, tip(repo, BRANCH_B)), restacked_a);
    assert_eq!(parent_of(repo, tip(repo, BRANCH_D)), tip(repo, BRANCH_B));
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn continue_re_pauses_on_a_later_commit_of_a_multi_commit_branch() {
    let scenario = multi_commit_scenario("restack-multi-commit");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);

    let repaused = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    let pauses = paused(&repaused);
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0].branch_name, BRANCH_B);
    assert_eq!(pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(pauses[0].blocked_descendants, vec![BRANCH_D.to_string()]);
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    resolve_pause(&repaused, BRANCH_B, SECOND_CONTENT);

    let completed = run_continue(&scenario, &repaused, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    let b = tip(repo, BRANCH_B);
    let first = parent_of(repo, b);
    assert_eq!(parent_of(repo, first), tip(repo, BRANCH_A));
    assert_eq!(file_at(repo, first, TRACKED_FILE), RESOLVED_CONTENT);
    assert_eq!(file_at(repo, b, TRACKED_FILE), SECOND_CONTENT);
    assert_eq!(parent_of(repo, tip(repo, BRANCH_D)), b);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

// A crash after the re-pick but before the pause site refs move
// recovers into the new pause instead of committing against the old pick.
// A pause site write torn between base and pick must not replay
// the second commit twice.
#[test]
fn a_torn_pause_site_write_recovers_without_replaying_a_commit_twice() {
    picked_repause_recovers("restack-repause-torn-site", |sites| (sites.new_base, sites.old_pick));
}

// A crash after CHERRY_PICK_HEAD but before the index write must
// re-pick rather than commit the parent tree and drop the change.
#[test]
fn a_repause_interrupted_near_cherry_pick_head_re_picks_the_conflict() {
    for (name, crash) in [
        ("restack-repause-cherry-pick-head", PickCrash::AfterCherryPickHead),
        ("restack-repause-clean-state", PickCrash::BeforeCherryPickHead),
    ] {
        println!("case {name}");
        interrupted_repick_recovers_the_conflict(name, crash);
    }
}

// The armed intent lets a retry finish the interrupted re-pause,
// so it pauses on the next commit instead of refusing on the moved HEAD.
#[test]
fn a_failed_repause_retries_into_the_new_pause_without_committing_the_parent_tree() {
    let scenario = multi_commit_scenario("restack-repause-fault");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let path = resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let isolated = Repository::open(&path).unwrap();
    let index_lock = isolated.path().join(INDEX_LOCK_FILE);
    std::fs::write(&index_lock, HELD_LOCK).unwrap();
    let old_pick = site_tip(&scenario, STACK_RESTACK_PICK_REF_PREFIX).unwrap();

    assert!(run_continue(&scenario, &operation, BRANCH_B, &mut journal).is_err());

    std::fs::remove_file(&index_lock).unwrap();
    let observed = isolated.head().unwrap().peel_to_commit().unwrap().id();
    assert_eq!(site_tip(&scenario, STACK_RESTACK_REPAUSE_BASE_REF_PREFIX), Some(observed));
    assert_eq!(site_tip(&scenario, STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX), None);
    assert_eq!(site_tip(&scenario, STACK_RESTACK_PICK_REF_PREFIX), Some(old_pick));
    assert!(matches!(journal.recorded().state, StackOperationState::Paused { .. }));

    let repaused = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    let pauses = paused(&repaused);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].branch_name, BRANCH_B);
    assert_eq!(pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    let new_pick = site_tip(&scenario, STACK_RESTACK_PICK_REF_PREFIX).unwrap();
    assert_ne!(new_pick, old_pick);
    assert_eq!(site_tip(&scenario, STACK_RESTACK_BASE_REF_PREFIX), Some(observed));
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    assert_no_repause_intent(&scenario);
    assert!(matches!(
        stack_rejection(run_continue(&scenario, &repaused, BRANCH_B, &mut journal).unwrap_err()),
        StackRejection::RestackResolutionUnfinished { .. }
    ));
    resolve_pause(&repaused, BRANCH_B, SECOND_CONTENT);

    let completed = run_continue(&scenario, &repaused, BRANCH_B, &mut journal).unwrap();

    assert_multi_commit_completed(&scenario, &completed);
}

// Keep one unchanged line between the trunk edit and the revert.
#[test]
fn squash_and_revert_layers_restack_cleanly_when_only_a_nearby_edit_is_concurrent() {
    let scenario = synthetic_anchor_fixture(
        "restack-synthetic-anchor-clean",
        TRUNK_NEAR_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(!tier1_direct_merge_conflicts(&scenario));
    let refs_before = all_ref_names(scenario.repo());
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, PR4_BRANCH), StackNodePreviewVerdict::Clean);

    let mut journal = RecordingJournal::default();
    let operation = apply_preview(&scenario, &preview, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    let repo = scenario.repo();
    let pr3_tip = tip(repo, PR3_BRANCH);
    let pr4_tip = tip(repo, PR4_BRANCH);
    assert_eq!(file_at(repo, pr3_tip, TRACKED_FILE), SYNTHETIC_ANCHOR_RESULT_CONTENT);
    assert_eq!(file_at(repo, pr4_tip, TRACKED_FILE), SYNTHETIC_ANCHOR_PR4_RESULT_CONTENT);
    assert_eq!(parent_of(repo, pr3_tip), scenario.trunk);
    assert_eq!(parent_of(repo, pr4_tip), pr3_tip);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
    assert_restore_point_covers(&scenario, &ANCHOR_BRANCHES);
    let mut expected_refs = refs_before;
    expected_refs.push(restore_name(PR3_BRANCH));
    expected_refs.push(restore_name(PR4_BRANCH));
    expected_refs.sort();
    let mut refs_after = all_ref_names(scenario.repo());
    refs_after.sort();
    assert_eq!(refs_after, expected_refs);
}

// The journal carries the tier each node resolved at, so a resumed
// operation can tell a synthetic-anchor replay from a plain cherry-pick.
// No fixture reached a successful tier-2 resolution, so the mapping from
// Replay's synthetic-anchor tier into the journal was only covered indirectly.
// The durable tier only earns its keep if a resumed operation still tells a
// synthetic-anchor replay from a plain cherry-pick on a node it never revisited.
#[test]
fn squash_and_revert_layers_pause_at_tier_three_when_the_concurrent_edit_truly_conflicts() {
    let scenario = synthetic_anchor_fixture(
        "restack-synthetic-anchor-conflict",
        TRUNK_TOUCHING_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::NeedsResolution);
    assert_eq!(verdict(&preview, PR4_BRANCH), StackNodePreviewVerdict::BlockedByUpstreamConflict);

    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    let pr3_pause = pauses.iter().find(|pause| pause.branch_name == PR3_BRANCH).unwrap();
    assert_eq!(pr3_pause.conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(tip(scenario.repo(), PR3_BRANCH), scenario.original(PR3_BRANCH));
    assert_eq!(tip(scenario.repo(), PR4_BRANCH), scenario.original(PR4_BRANCH));
}

// A tier two anchor that runs past its walk bound must decline by
// name instead of disappearing into an unexplained tier three pause.
// The graph merge base collapses to `root` once pr1+pr2 are squashed onto
// trunk, while the content-equivalent point is the squash commit itself. The preview
// must carry that collapse as a typed diagnostic rather than silently replaying against
// the stale ancestor.
// An ordinary linear stack with no rewritten parent must never report a
// collapsed merge base for any of its nodes.
// The collapse diagnostic is only computable while the restack replays, so
// the operation journal has to carry it across a continue on the node that paused.
// Skipping the paused node must not erase the diagnostic that explains why
// its merge base was unusable in the first place.
// Aborting appends no step, so a per-step journal could not carry the
// diagnostic; the operation-level record must still describe the collapse.
// The other direction. pr4 never reached the anchor machinery, and a linear
// stack never collapses at all, so neither may acquire a diagnostic on a resume.
// A stack whose parent was never rewritten journals no collapse at all.
// Preserve clean replay across a trunk line insertion.
// Retain the picked revert's trailing whitespace byte-for-byte.
#[test]
fn a_partially_rebased_upstream_declines_the_anchor_that_would_discard_the_replayed_commit() {
    let scenario = partially_merged_anchor_fixture(
        "restack-anchor-partial-rebase",
        PartialAnchorLayers {
            first_layer: REBASE_FIRST_LAYER_CONTENT,
            first_message: REBASE_PR1_MESSAGE,
            branch_head: REBASE_BRANCH_HEAD_CONTENT,
            branch_message: REBASE_PR2_MESSAGE,
            pr3_equal_to_upstream_image: REBASE_UPSTREAM_IMAGE_CONTENT,
            pr4_beyond_upstream_image: PARTIAL_REBASE_PR4_CONTENT,
        },
        upstream_rebases_only_the_branch_head,
    );
    let repo = scenario.repo();
    let (fork, split, detection) = detection_synthetic_anchor_would_see(&scenario);
    let population = branch_range_len(repo, fork, split, scenario.trunk);
    assert!(population >= MERGED_AND_UNMERGED_LAYERS);
    let candidate = match &detection {
        StackMergeDetection::PartiallyMerged {
            merge_kind: StackMergeKind::Rebase,
            matched,
            unmatched_branch_commits,
        } => {
            assert_eq!(matched.len() + unmatched_branch_commits.len(), population);
            anchor_candidate_paired_with_fork(matched, fork)
        }
        other => panic!("expected a partially rebased upstream: {other:?}"),
    };
    assert_eq!(file_at(repo, candidate, TRACKED_FILE), REBASE_UPSTREAM_IMAGE_CONTENT);
    assert_anchor_would_discard_the_replayed_commit(&scenario, candidate);

    assert!(tier1_direct_merge_conflicts(&scenario));
    let preview = scenario.preview();
    assert_eq!(scenario.validated.ordered_nodes().len(), ANCHOR_BRANCHES.len());
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::NeedsResolution);
    assert_eq!(verdict(&preview, PR4_BRANCH), StackNodePreviewVerdict::BlockedByUpstreamConflict);

    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(paused_branches(&operation), vec![PR3_BRANCH]);
    assert_eq!(pauses[0].reason, StackPauseReason::Conflict);
    assert_eq!(pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(pauses[0].blocked_descendants, vec![PR4_BRANCH.to_string()]);
    assert!(Path::new(&pauses[0].worktree_path).starts_with(scenario.pause_root()));
    let conflicted =
        std::fs::read_to_string(Path::new(&pauses[0].worktree_path).join(TRACKED_FILE));
    assert!(conflicted.unwrap().contains(CONFLICT_MARKER));
    scenario.assert_refs_at_originals();
}

// The decline is correct but was invisible: both pauses carry
// reason=Conflict over the same paths, so only the journalled anchor verdict can
// tell an upstream rewrite from a tier-1 content conflict.
#[test]
fn a_cancelled_restack_on_a_forked_stack_owes_every_unreplayed_node_and_resumes_all_of_them() {
    let twin = forked_scenario("restack-cancel-fork-twin");
    let mut twin_journal = RecordingJournal::default();
    assert_eq!(
        apply_with(&twin, &(), &mut twin_journal).unwrap().state,
        StackOperationState::Completed
    );
    let expected = trees_of(&twin, &TREE_BRANCHES);

    let scenario = forked_scenario("restack-cancel-fork");
    let population = scenario.validated.ordered_nodes().len();
    assert_eq!(population, twin.validated.ordered_nodes().len());
    assert!(
        population > CANCEL_AFTER_FIRST_NODE + BLOCKED_BY_SUSPENSION + SIBLING_SUBTREE_ROOTS,
        "the fork fixture needs a replayed node, a suspended node, a sibling subtree root and a \
         descendant behind the suspended node"
    );
    let ordered = ordered_branches(&scenario);
    let suspended = ordered[CANCEL_AFTER_FIRST_NODE].clone();
    let owed: Vec<String> = ordered[CANCEL_AFTER_FIRST_NODE + ONE_BOUNDARY..].to_vec();
    assert_eq!(owed.len(), population - CANCEL_AFTER_FIRST_NODE - ONE_BOUNDARY);
    let suspended_parent = parent_branch(&scenario, &suspended);
    let siblings: Vec<&String> = owed
        .iter()
        .filter(|branch_name| parent_branch(&scenario, branch_name) == suspended_parent)
        .collect();
    assert_eq!(
        siblings.len(),
        SIBLING_SUBTREE_ROOTS,
        "the suspended node must owe a sibling subtree that does not descend from it"
    );
    let mut journal = RecordingJournal::default();

    let operation = cancelled_operation(&scenario, CANCEL_AFTER_FIRST_NODE, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].branch_name, suspended);
    assert_eq!(pauses[0].reason, StackPauseReason::Cancelled);
    assert!(pauses[0].conflicted_paths.is_empty());
    assert_eq!(pauses[0].blocked_descendants, owed);
    assert_eq!(restack_backups(scenario.repo()).len(), population);
    for branch_name in &owed {
        assert_eq!(
            tip(scenario.repo(), branch_name),
            scenario.original(branch_name),
            "{branch_name} must not move while the restack is suspended"
        );
    }

    let resumed = run_continue(&scenario, &operation, &suspended, &mut journal).unwrap();

    assert_eq!(resumed.state, StackOperationState::Completed);
    assert_eq!(trees_of(&scenario, &TREE_BRANCHES), expected);
    assert_eq!(parent_of(scenario.repo(), tip(scenario.repo(), BRANCH_A)), scenario.trunk);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn aborting_a_cancelled_restack_restores_every_node_and_leaves_no_residue() {
    let scenario = forked_scenario("restack-cancel-fork-abort");
    let population = scenario.validated.ordered_nodes().len();
    assert!(
        population > CANCEL_AFTER_FIRST_NODE + BLOCKED_BY_SUSPENSION,
        "the fixture must carry a node behind the suspended one"
    );
    let mut journal = RecordingJournal::default();
    let operation = cancelled_operation(&scenario, CANCEL_AFTER_FIRST_NODE, &mut journal);
    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].reason, StackPauseReason::Cancelled);
    assert_ne!(tip(scenario.repo(), BRANCH_A), scenario.original(BRANCH_A));

    let aborted = run_abort(&scenario, &operation, &mut journal).unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
}

#[test]
fn diamond_apply_moves_every_ref_including_the_rebuilt_join() {
    let scenario = diamond_join_scenario("restack-diamond-apply");
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();

    let operation = apply_preview(&scenario, &preview, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    for branch_name in TREE_BRANCHES {
        assert_eq!(tip(scenario.repo(), branch_name), proposed(&preview, branch_name));
    }
    let new_b = tip(scenario.repo(), BRANCH_B);
    let new_c = tip(scenario.repo(), BRANCH_C);
    let new_d = tip(scenario.repo(), BRANCH_D);
    let rebuilt_join = parent_of(scenario.repo(), new_d);
    let rebuilt_join_commit = scenario.repo().find_commit(rebuilt_join).unwrap();
    assert_eq!(rebuilt_join_commit.parent_count(), 2);
    assert_eq!(rebuilt_join_commit.parent_id(0).unwrap(), new_b);
    assert_eq!(rebuilt_join_commit.parent_id(1).unwrap(), new_c);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_join_that_excluded_its_secondary_pauses_instead_of_rebuilding_it_two_way() {
    let scenario = ours_join_scenario("restack-join-ours-diverged");
    let repo = scenario.repo();
    let excluded = own_file(BRANCH_C);
    assert_eq!(file_at(repo, scenario.original(BRANCH_C), &excluded), BRANCH_C);
    assert!(path_absent(repo, scenario.original(BRANCH_D), &excluded));

    let preview = scenario.preview();
    assert_eq!(verdict(&preview, BRANCH_A), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_B), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_C), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_D), StackNodePreviewVerdict::JoinTreeDiverged);

    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    let pause = &pauses[0];
    assert_eq!(pause.branch_name, BRANCH_D);
    assert_eq!(pause.reason, StackPauseReason::JoinTreeDiverged);
    assert_eq!(pause.diverged_paths, vec![excluded.clone()]);
    let replayed_paths = pause.diverged_paths.len() + pause.conflicted_paths.len();
    assert_eq!(replayed_paths, pause.diverged_paths.len());
    assert!(replayed_paths >= ONE_PAUSE);
    assert!(pause.conflicted_paths.is_empty());
    assert!(Path::new(&pause.worktree_path).starts_with(scenario.pause_root()));
    assert!(Path::new(&pause.worktree_path).join(&excluded).exists());

    assert_eq!(tip(repo, BRANCH_A), proposed(&preview, BRANCH_A));
    assert_eq!(tip(repo, BRANCH_B), proposed(&preview, BRANCH_B));
    assert_eq!(tip(repo, BRANCH_C), proposed(&preview, BRANCH_C));
    assert_eq!(tip(repo, BRANCH_D), scenario.original(BRANCH_D));
    assert!(path_absent(repo, tip(repo, BRANCH_D), &excluded));
}

#[test]
fn a_join_merge_preceded_by_its_own_commit_is_rebuilt_in_place() {
    let scenario = leading_commit_join_scenario("restack-join-leading-commit");
    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    for branch_name in TREE_BRANCHES {
        assert_eq!(verdict(&preview, branch_name), StackNodePreviewVerdict::Clean);
    }
    let mut journal = RecordingJournal::default();

    let operation = apply_preview(&scenario, &preview, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    let repo = scenario.repo();
    for branch_name in TREE_BRANCHES {
        assert_eq!(tip(repo, branch_name), proposed(&preview, branch_name));
    }
    let new_b = tip(repo, BRANCH_B);
    let new_c = tip(repo, BRANCH_C);
    let rebuilt_join = repo.find_commit(tip(repo, BRANCH_D)).unwrap();
    assert_eq!(rebuilt_join.parent_count(), 2);
    let rebuilt_lead = rebuilt_join.parent_id(0).unwrap();
    assert_eq!(rebuilt_join.parent_id(1).unwrap(), new_c);
    assert_eq!(parent_of(repo, rebuilt_lead), new_b);
    assert_eq!(file_at(repo, rebuilt_lead, JOIN_FILE), BRANCH_CONTENT);
    assert_eq!(file_at(repo, tip(repo, BRANCH_D), &own_file(BRANCH_C)), BRANCH_C);
    assert_eq!(file_at(repo, tip(repo, BRANCH_D), &own_file(BRANCH_B)), BRANCH_B);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn continue_after_a_join_conflict_rebuilds_the_merge_from_the_hand_resolution() {
    let scenario = diamond_join_conflict_scenario("restack-join-conflict-continue");
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();

    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0].branch_name, BRANCH_D);
    assert_eq!(pauses[0].conflicted_paths, vec![JOIN_FILE.to_string()]);

    let unfinished = run_continue(&scenario, &operation, BRANCH_D, &mut journal).unwrap_err();
    assert_eq!(
        stack_rejection(unfinished),
        StackRejection::RestackResolutionUnfinished {
            branch_name: BRANCH_D.to_string(),
            conflicted_paths: vec![JOIN_FILE.to_string()],
        }
    );

    resolve_pause_file(&operation, BRANCH_D, JOIN_FILE, RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, BRANCH_D, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    let new_b = tip(repo, BRANCH_B);
    let new_c = tip(repo, BRANCH_C);
    let new_d = tip(repo, BRANCH_D);
    assert_eq!(new_b, proposed(&preview, BRANCH_B));
    assert_eq!(new_c, proposed(&preview, BRANCH_C));
    let rebuilt_join = repo.find_commit(new_d).unwrap();
    assert_eq!(rebuilt_join.parent_count(), 2);
    assert_eq!(rebuilt_join.parent_id(0).unwrap(), new_b);
    assert_eq!(rebuilt_join.parent_id(1).unwrap(), new_c);
    assert_eq!(file_at(repo, new_d, JOIN_FILE), RESOLVED_CONTENT);
    let original_join = repo.find_commit(scenario.original(BRANCH_D)).unwrap();
    assert_eq!(rebuilt_join.message_raw(), original_join.message_raw());
    assert_eq!(rebuilt_join.author().when(), original_join.author().when());
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

fn git_directory_snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(root: &Path, directory: &Path, entries: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(directory).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if entry.file_type().unwrap().is_dir() {
                visit(root, &path, entries);
            } else {
                entries.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    std::fs::read(&path).unwrap(),
                );
            }
        }
    }
    let mut entries = BTreeMap::new();
    visit(root, root, &mut entries);
    entries
}

#[test]
fn listing_restore_points_refuses_a_hostile_packed_ref_without_writing_any_git_file() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-hostile-ref");
    let hostile_name =
        format!("{STACK_RESTACK_RESTORE_REF_PREFIX}{OPERATION_ID}/../../../../tmp/x");
    let malformed_name =
        format!("{STACK_RESTACK_RESTORE_REF_PREFIX}{MALFORMED_RESTORE_OPERATION_ID}");
    let sibling_name =
        format!("{STACK_RESTACK_RESTORE_REF_PREFIX}{FOREIGN_OPERATION_ID}/{BRANCH_A}");
    let oid = scenario.original(BRANCH_A).to_string();
    append_packed_refs(
        &scenario,
        &[hostile_name.as_bytes(), malformed_name.as_bytes(), sibling_name.as_bytes()],
        &oid,
    );
    let before = git_directory_snapshot(scenario.repo().path());
    assert!(before.contains_key(Path::new("HEAD")));

    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();

    assert!(points.len() >= HOSTILE_LISTING_GROUPS);
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    assert!(point.invalid_ref);
    assert_eq!(point.branches.len(), LINEAR_BRANCHES.len());
    let malformed =
        points.iter().find(|point| point.operation_id == MALFORMED_RESTORE_OPERATION_ID).unwrap();
    assert!(malformed.invalid_ref);
    assert!(malformed.branches.is_empty());
    let sibling = points.iter().find(|point| point.operation_id == FOREIGN_OPERATION_ID).unwrap();
    assert!(!sibling.invalid_ref);
    assert_eq!(sibling.branches.len(), ONE_RESTORE_SCOPE);
    assert_eq!(sibling.branches[0].branch_name, BRANCH_A);
    assert_eq!(sibling.branches[0].target_oid, oid);
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &scenario.validated,
            &InFlight(Vec::new())
        )
        .unwrap(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::InvalidRef },
    );
    assert_eq!(git_directory_snapshot(scenario.repo().path()), before);
}

fn append_packed_refs(scenario: &Scenario, names: &[&[u8]], oid: &str) {
    let mut lines = Vec::new();
    for name in names {
        lines.extend_from_slice(oid.as_bytes());
        lines.push(b' ');
        lines.extend_from_slice(name);
        lines.push(b'\n');
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(scenario.repo().path().join(PACKED_REFS_FILE))
        .unwrap()
        .write_all(&lines)
        .unwrap();
}

// A non-UTF-8 name, inside the restore namespace or anywhere
// else in packed-refs, must not fail the whole listing.
// A half-applied restore whose worktree still holds the
// restacked tree lists as checkout stale, so the refresh stays reachable.
// A linked worktree whose directory was deleted without a prune
// holds no tree, so it neither breaks the listing nor reads as stale.
#[test]
fn restack_moves_a_branch_with_a_deleted_unpruned_checkout() {
    let scenario = linear_scenario("restack-deleted-checkout");
    let linked = link_worktree(&scenario, BRANCH_C);
    drop(linked);
    std::fs::remove_dir_all(scenario.fixture.root().join(LINKED_WORKTREE)).unwrap();
    let mut journal = RecordingJournal::default();

    let operation = apply_with(&scenario, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    assert_ne!(tip(scenario.repo(), BRANCH_C), scenario.original(BRANCH_C));
    let worktree = scenario.repo().find_worktree(LINKED_WORKTREE_NAME).unwrap();
    worktree.prune(Some(&mut git2::WorktreePruneOptions::new())).unwrap();
}

// A locked worktree whose directory is gone still binds its
// branch, so the restack refuses before it journals or moves a ref.
#[test]
fn restack_refuses_a_branch_held_by_a_locked_worktree_with_a_deleted_directory() {
    let scenario = linear_scenario("restack-locked-deleted-checkout");
    let linked = link_worktree(&scenario, BRANCH_C);
    drop(linked);
    let worktree = scenario.repo().find_worktree(LINKED_WORKTREE_NAME).unwrap();
    worktree.lock(Some(WORKTREE_LOCK_REASON)).unwrap();
    std::fs::remove_dir_all(scenario.fixture.root().join(LINKED_WORKTREE)).unwrap();
    let mut journal = RecordingJournal::default();

    let refused = apply_with(&scenario, &(), &mut journal).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::CheckedOutBranchMissing { branch_name, worktree_path } => {
            assert_eq!(branch_name, BRANCH_C);
            assert!(worktree_path.contains(LINKED_WORKTREE), "{worktree_path}");
        }
        other => panic!("expected a missing locked checkout refusal: {other:?}"),
    }
    assert!(journal.operation.is_none());
    scenario.assert_refs_at_originals();
    let mut options = git2::WorktreePruneOptions::new();
    options.locked(true);
    worktree.prune(Some(&mut options)).unwrap();
}

// Listing and restoring must agree on a locked worktree whose
// directory is gone; both refuse the same typed missing-checkout rejection.
// A restore that moved every branch back still leaves a stale
// checkout to refresh, so the listing must not call it already applied.
// The caller's own checkout cannot be refreshed, so the listing
// names it apart and the panel shows a hint instead of the refresh action.
#[test]
fn restore_returns_every_node_to_its_pre_restack_tip_and_replays_as_a_no_op() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-happy");

    let restored = restore(&scenario, &scenario.validated, &operation).unwrap();

    assert_eq!(restored.operation_id, scenario.operation_id());
    assert_eq!(restored.stack_id, scenario.validated.stack().id);
    assert_eq!(restored.restored_refs.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(restored.restored_refs.len(), LINEAR_BRANCHES.len());
    for branch_name in LINEAR_BRANCHES {
        let entry =
            restored.restored_refs.iter().find(|entry| entry.branch_name == branch_name).unwrap();
        assert_eq!(entry.ref_name, format!("{REF_PREFIX}{branch_name}"));
        assert_eq!(entry.restored_oid, scenario.original(branch_name).to_string());
        assert_eq!(entry.reverted_oid, proposed(&preview, branch_name).to_string());
    }
    scenario.assert_refs_at_originals();
    assert_restore_point_covers(&scenario, &LINEAR_BRANCHES);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);

    let replayed = restore(&scenario, &scenario.validated, &operation).unwrap();

    assert_eq!(replayed.restored_refs.len(), LINEAR_BRANCHES.len());
    for entry in &replayed.restored_refs {
        assert_eq!(entry.reverted_oid, entry.restored_oid);
    }
    scenario.assert_refs_at_originals();
    assert_restore_point_covers(&scenario, &LINEAR_BRANCHES);
}

#[test]
fn restore_refuses_a_missing_restore_point_without_moving_a_ref() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-missing");
    scenario.repo().find_reference(&restore_name(BRANCH_C)).unwrap().delete().unwrap();

    let refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::RestackRestorePointMissing { branch_name, restore_ref } => {
            assert_eq!(branch_name, BRANCH_C);
            assert_eq!(restore_ref, restore_name(BRANCH_C));
        }
        other => panic!("expected a missing restore point: {other:?}"),
    }
    let recorded = restore_points(scenario.repo());
    assert_eq!(recorded.len(), LINEAR_BRANCHES.len() - 1);
    assert!(!recorded.contains(&restore_name(BRANCH_C)));
    for branch_name in LINEAR_BRANCHES {
        assert_eq!(tip(scenario.repo(), branch_name), proposed(&preview, branch_name));
    }
}

#[test]
fn restore_refuses_a_node_that_moved_after_the_restack_without_moving_an_earlier_ref() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-diverged");
    let moved = branch_commit(scenario.repo(), BRANCH_C, tip(scenario.repo(), BRANCH_C));

    let refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::RestackRestoreTipDiverged { branch_name, restacked_oid, observed_oid } => {
            assert_eq!(branch_name, BRANCH_C);
            assert_eq!(restacked_oid, proposed(&preview, BRANCH_C).to_string());
            assert_eq!(observed_oid, moved.to_string());
        }
        other => panic!("expected a diverged tip: {other:?}"),
    }
    assert_eq!(tip(scenario.repo(), BRANCH_A), proposed(&preview, BRANCH_A));
    assert_eq!(tip(scenario.repo(), BRANCH_B), proposed(&preview, BRANCH_B));
    assert_eq!(restore_points(scenario.repo()).len(), LINEAR_BRANCHES.len());
}

#[test]
fn restore_refuses_an_operation_that_never_completed() {
    let scenario = conflicted_tree_scenario("restack-restore-unfinished");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused(&operation).len(), ONE_PAUSE);
    assert!(restore_points(scenario.repo()).is_empty());

    let refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::RestackRestoreOperationUnfinished { operation_id } => {
            assert_eq!(operation_id, OPERATION_ID)
        }
        other => panic!("expected an unfinished operation: {other:?}"),
    }
    let aborted = run_abort(&scenario, &operation, &mut journal).unwrap();
    assert_eq!(aborted.state, StackOperationState::Aborted);
    assert!(restore_points(scenario.repo()).is_empty());
    assert_no_restack_residue(&scenario, &[]);
}

// finish() writes the restore point and deletes backups before
// the terminal transition; when that transition itself fails, conclude()
// routes into fail(), leaving a Failed operation with a consumable point.
#[test]
fn restore_refuses_while_another_operation_on_the_stack_is_still_in_flight() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-in-flight");
    let running = sibling_operation(&operation, SIBLING_OPERATION_ID, StackOperationState::Running);

    let refused =
        restore_with(&scenario, &scenario.validated, &operation, &InFlight(vec![running]))
            .unwrap_err();

    match stack_rejection(refused) {
        StackRejection::RestackRestoreOperationInFlight { stack_id, operation_id } => {
            assert_eq!(stack_id, scenario.validated.stack().id.as_str());
            assert_eq!(operation_id, SIBLING_OPERATION_ID);
        }
        other => panic!("expected an in-flight operation: {other:?}"),
    }
    for branch_name in LINEAR_BRANCHES {
        assert_eq!(tip(scenario.repo(), branch_name), proposed(&preview, branch_name));
    }
    assert_eq!(restore_points(scenario.repo()).len(), LINEAR_BRANCHES.len());

    let mut foreign =
        sibling_operation(&operation, FOREIGN_OPERATION_ID, StackOperationState::Running);
    foreign.stack_id = StackId::new(FOREIGN_STACK_ID.to_string());
    let ignored = [
        sibling_operation(&operation, SIBLING_OPERATION_ID, StackOperationState::Aborted),
        foreign,
    ];
    assert_eq!(ignored.len(), IGNORED_OPERATIONS);

    let restored =
        restore_with(&scenario, &scenario.validated, &operation, &InFlight(ignored.to_vec()))
            .unwrap();

    assert_eq!(restored.restored_refs.len(), LINEAR_BRANCHES.len());
    scenario.assert_refs_at_originals();
    assert_restore_point_covers(&scenario, &LINEAR_BRANCHES);
}

#[test]
fn restore_finishes_a_partially_written_restore_instead_of_refusing_it() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-partial");
    scenario
        .repo()
        .reference(&format!("{REF_PREFIX}{BRANCH_A}"), scenario.original(BRANCH_A), true, REF_LOG)
        .unwrap();
    assert_eq!(tip(scenario.repo(), BRANCH_A), scenario.original(BRANCH_A));
    assert_eq!(tip(scenario.repo(), BRANCH_B), proposed(&preview, BRANCH_B));

    let restored = restore(&scenario, &scenario.validated, &operation).unwrap();

    assert_eq!(restored.restored_refs.len(), LINEAR_BRANCHES.len());
    let replayed = restored
        .restored_refs
        .iter()
        .find(|entry| entry.branch_name == BRANCH_A)
        .expect("the already restored node stays in the plan");
    assert_eq!(replayed.reverted_oid, replayed.restored_oid);
    scenario.assert_refs_at_originals();
    assert_restore_point_covers(&scenario, &LINEAR_BRANCHES);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

// A half-applied restore is a stale worktree, not uncommitted
// work, and the refusal must say so or the retry never resolves.
// A node whose ref this restore does not move must not be able to
// refuse it, however dirty its worktree is.
// The stuck retry resolves through an explicit refresh, never by
// the restore silently discarding the worktree itself.
#[test]
fn refresh_rejects_replaced_checkout_or_admin_directory() {
    for swap_admin in [false, true] {
        println!("case swap_admin={swap_admin}");
        run_refresh_directory_swap(swap_admin);
    }
}

fn run_refresh_directory_swap(swap_admin: bool) {
    let name = if swap_admin { "refresh-admin-swap" } else { "refresh-worktree-swap" };
    let (scenario, operation, _) = completed_linear_restack(name);
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    assert!(matches!(
        restore(&scenario, &scenario.validated, &operation),
        Err(Error::Stack {
            reason: StackRejection::CheckedOutBranchStale { branch_name, .. }
        }) if branch_name == BRANCH_C
    ));
    let workdir = linked.workdir().unwrap().to_path_buf();
    let admin = linked.path().to_path_buf();
    let swapped_path = if swap_admin { &admin } else { &workdir };
    let saved_path = scenario.fixture.root().join("saved-linked-directory");
    let substituted_file = if swap_admin { "index" } else { TRACKED_FILE };
    let substituted_content =
        if swap_admin { SWAPPED_INDEX_CONTENT } else { SWAPPED_CHECKOUT_CONTENT };
    fs::rename(swapped_path, &saved_path).unwrap();
    fs::create_dir(swapped_path).unwrap();
    fs::write(swapped_path.join(substituted_file), substituted_content).unwrap();

    let error = refresh(&scenario, &scenario.validated, &operation)
        .expect_err("replaced checkout directory must fail closed");
    if swap_admin {
        assert!(
            matches!(
                &error,
                Error::Repo { .. }
                    | Error::Git { .. }
                    | Error::Validation { .. }
                    | Error::RepositoryPathUnavailable { .. }
                    | Error::RepositoryNotFound { .. }
            ),
            "{error:?}"
        );
    } else {
        assert!(matches!(&error, Error::RepositoryPathUnavailable { .. }), "{error:?}");
    }
    assert_eq!(
        fs::read_to_string(swapped_path.join(substituted_file)).unwrap(),
        substituted_content
    );
    fs::remove_dir_all(swapped_path).unwrap();
    fs::rename(&saved_path, swapped_path).unwrap();
    drop(linked);
    unlink_worktree(&scenario);
}

// Refreshing discards a working tree, so the user's own checkout
// is never a target of the stack panel affordance.
fn restacked_without_the_tracked_file(label: &str) -> (Scenario, StackOperation) {
    let mut scenario = linear_scenario(label);
    let new_trunk = {
        let parent = scenario.repo().find_commit(scenario.trunk).unwrap();
        let mut builder = scenario.repo().treebuilder(Some(&parent.tree().unwrap())).unwrap();
        builder.remove(TRACKED_FILE).unwrap();
        let tree = scenario.repo().find_tree(builder.write().unwrap()).unwrap();
        let signature = test_signature();
        scenario
            .repo()
            .commit(None, &signature, &signature, TRUNK_REMOVAL_MESSAGE, &tree, &[&parent])
            .unwrap()
    };
    scenario.repo().reference(MAIN_REF, new_trunk, true, REF_LOG).unwrap();
    scenario.trunk = new_trunk;
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert!(path_absent(scenario.repo(), proposed(&preview, BRANCH_C), TRACKED_FILE));
    assert!(!path_absent(scenario.repo(), scenario.original(BRANCH_C), TRACKED_FILE));
    (scenario, operation)
}

#[test]
fn refresh_never_overwrites_an_untracked_file_that_differs_only_in_case() {
    let (scenario, operation) = restacked_without_the_tracked_file("refresh-case-alias");
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    linked.config().unwrap().set_bool("core.ignorecase", false).unwrap();
    let mine = linked.workdir().unwrap().join(TRACKED_FILE.to_uppercase());
    std::fs::write(&mine, RECREATED_CONTENT).unwrap();

    let refreshed = refresh(&scenario, &scenario.validated, &operation);

    assert_eq!(std::fs::read_to_string(&mine).unwrap(), RECREATED_CONTENT, "{refreshed:?}");
    drop(linked);
    unlink_worktree(&scenario);
}

#[test]
fn refresh_refuses_recreated_untracked_content_at_a_removed_restore_path() {
    let (scenario, operation) = restacked_without_the_tracked_file("refresh-recreated-untracked");
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    let recreated = linked.workdir().unwrap().join(TRACKED_FILE);
    std::fs::write(&recreated, RECREATED_CONTENT).unwrap();
    let index_path = linked.index().unwrap().path().unwrap().to_path_buf();
    let index_before = std::fs::read(&index_path).unwrap();

    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!points.is_empty());
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &scenario.validated,
            &InFlight(Vec::new()),
        )
        .unwrap(),
        StackRestorePointStatus::Refused {
            reason: StackRestorePointRefusal::CheckoutStaleUnrefreshable,
        },
    );

    let restore_refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();
    assert!(matches!(
        stack_rejection(restore_refused),
        StackRejection::CheckedOutBranchStale { .. }
    ));
    let refused = refresh(&scenario, &scenario.validated, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::StackCheckoutRefreshUntrackedCollision {
            branch_name,
            untracked_path,
            ..
        } => {
            assert_eq!(branch_name, BRANCH_C);
            assert_eq!(untracked_path, TRACKED_FILE);
        }
        other => panic!("expected an untracked checkout refusal: {other:?}"),
    }
    assert_eq!(std::fs::read_to_string(&recreated).unwrap(), RECREATED_CONTENT);
    assert_eq!(std::fs::read(&index_path).unwrap(), index_before);
    drop(linked);
    unlink_worktree(&scenario);
}

#[test]
fn refresh_refuses_untracked_content_beneath_a_restored_blob() {
    let scenario = nested_blob_removal_scenario("refresh-nested-blob-collision");
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert!(path_absent(scenario.repo(), proposed(&preview, BRANCH_C), NESTED_BLOB_PATH));
    assert!(!path_absent(scenario.repo(), scenario.original(BRANCH_C), NESTED_BLOB_PATH));
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    let notes = linked.workdir().unwrap().join(NESTED_UNTRACKED_PATH);
    std::fs::create_dir_all(notes.parent().unwrap()).unwrap();
    std::fs::write(&notes, RECREATED_CONTENT).unwrap();
    let index_path = linked.index().unwrap().path().unwrap().to_path_buf();
    let index_before = std::fs::read(&index_path).unwrap();

    let restore_refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();
    assert!(matches!(
        stack_rejection(restore_refused),
        StackRejection::CheckedOutBranchStale { .. }
    ));
    let refresh_refused = refresh(&scenario, &scenario.validated, &operation).unwrap_err();
    match stack_rejection(refresh_refused) {
        StackRejection::StackCheckoutRefreshUntrackedCollision {
            branch_name,
            untracked_path,
            ..
        } => {
            assert_eq!(branch_name, BRANCH_C);
            assert_eq!(untracked_path, NESTED_UNTRACKED_PATH);
        }
        other => panic!("expected a nested untracked collision: {other:?}"),
    }
    assert_eq!(std::fs::read_to_string(&notes).unwrap(), RECREATED_CONTENT);
    assert_eq!(std::fs::read(&index_path).unwrap(), index_before);
    drop(linked);
    unlink_worktree(&scenario);
}

#[test]
fn restore_refuses_a_dirty_checkout_and_refreshes_a_clean_one() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-checkout");
    let linked = link_worktree(&scenario, BRANCH_C);
    let untracked = linked.workdir().unwrap().join(UNTRACKED_FILE);
    std::fs::write(&untracked, BRANCH_CONTENT).unwrap();

    let refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::CheckedOutBranchDirty { branch_name, .. } => {
            assert_eq!(branch_name, BRANCH_C);
        }
        other => panic!("expected a dirty checkout rejection: {other:?}"),
    }
    for branch_name in LINEAR_BRANCHES {
        assert_eq!(tip(scenario.repo(), branch_name), proposed(&preview, branch_name));
    }
    assert_eq!(restore_points(scenario.repo()).len(), LINEAR_BRANCHES.len());

    std::fs::remove_file(&untracked).unwrap();
    let restored = restore(&scenario, &scenario.validated, &operation).unwrap();

    assert_eq!(restored.restored_refs.len(), LINEAR_BRANCHES.len());
    scenario.assert_refs_at_originals();
    assert_eq!(linked.head().unwrap().target(), Some(scenario.original(BRANCH_C)));
    assert!(linked.statuses(None).unwrap().is_empty());
    assert_restore_point_covers(&scenario, &LINEAR_BRANCHES);
    drop(linked);
    unlink_worktree(&scenario);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

// Repeated restacks each write their own operation-scoped restore
// point and nothing deletes the old ones; retention must bound the count.
// Two operations over one stack each keep their own restore scope,
// and the standard residue guard must accept that steady state.
// stack_operation rows are never FK'd to stack, so deleting a
// stack needs an explicit, separate git-ref cleanup step; it must not touch
// another operation's restore scope.
#[test]
fn deleting_a_stack_removes_every_restore_ref_in_its_scope_and_spares_foreign_scopes() {
    let (scenario, operation, _preview) = completed_linear_restack("restack-restore-delete-stack");
    let foreign = format!(
        "{STACK_RESTACK_RESTORE_REF_PREFIX}{DELETED_STACK_FOREIGN_OPERATION_ID}/{DELETED_STACK_FOREIGN_BRANCH}"
    );
    scenario.repo().reference(&foreign, scenario.trunk, true, REF_LOG).unwrap();

    let before = list_stack_restore_point_refs(scenario.repo_path())
        .map(|refs| refs.into_iter().map(|refs| refs.operation_id).collect::<BTreeSet<_>>())
        .unwrap();
    let population = before.len();
    assert!(
        population >= FOREIGN_SCOPE_AND_DELETED_SCOPE,
        "expected the deleted stack's scope plus the seeded foreign scope, saw {population}"
    );
    assert_eq!(population, FOREIGN_SCOPE_AND_DELETED_SCOPE);
    assert!(before.contains(operation.id.as_str()));
    assert!(before.contains(DELETED_STACK_FOREIGN_OPERATION_ID));

    let deleted_stack_operation_ids: BTreeSet<String> =
        [operation.id.as_str().to_string()].into_iter().collect();
    delete_restore_points(
        scenario.repo_path(),
        &deleted_stack_operation_ids,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();

    let remaining_refs = restore_points(scenario.repo());
    for branch_name in LINEAR_BRANCHES {
        assert!(
            !remaining_refs.contains(&restore_name(branch_name)),
            "the deleted stack's restore ref must not survive: {branch_name}"
        );
    }
    assert!(remaining_refs.contains(&foreign), "a foreign stack's restore point must survive");

    let after = list_stack_restore_point_refs(scenario.repo_path())
        .map(|refs| refs.into_iter().map(|refs| refs.operation_id).collect::<BTreeSet<_>>())
        .unwrap();
    assert_eq!(after.len(), ONE_RESTORE_SCOPE);
    assert!(after.contains(DELETED_STACK_FOREIGN_OPERATION_ID));
    assert!(!after.contains(operation.id.as_str()));
}

// A restack preview must carry both topologies so the frontend
// can draw a before/after mini-DAG without re-deriving stack shape itself.
fn carry_site_tip(scenario: &Scenario) -> Option<Oid> {
    site_tip(scenario, STACK_RESTACK_CARRY_REF_PREFIX)
}

fn assert_carried(
    scenario: &Scenario,
    operation: &StackOperation,
    branch_name: &str,
    carry: Oid,
) -> Oid {
    let repo = scenario.repo();
    assert_eq!(tip(repo, branch_name), scenario.original(branch_name));
    let step = operation.steps.iter().rev().find(|step| step.branch_name == branch_name).unwrap();
    let carried = match &step.action {
        StackStepAction::RefUpdate { new_oid, .. } => Oid::from_str(new_oid).unwrap(),
        other => panic!("expected a ref update: {other:?}"),
    };
    assert_ne!(carried, scenario.original(branch_name));
    assert_eq!(parent_of(repo, carried), carry);
    assert!(file_at(repo, carried, TRACKED_FILE).contains(CONFLICT_MARKER));
    carried
}

fn repaused_with_carry(
    scenario: &Scenario,
    journal: &mut RecordingJournal,
) -> (StackOperation, RepauseSites, Oid) {
    let (repaused, sites) = repaused_multi_commit(scenario, journal);
    assert_eq!(paused(&repaused)[0].blocked_descendants, vec![BRANCH_D.to_string()]);
    let carry = carry_site_tip(scenario).unwrap();
    assert_carried(scenario, &repaused, BRANCH_D, carry);
    (repaused, sites, carry)
}

fn assert_carried_multi_commit_completed(scenario: &Scenario, completed: &StackOperation) {
    let repo = scenario.repo();
    let d = tip(repo, BRANCH_D);
    assert_eq!(file_at(repo, d, TRACKED_FILE), SECOND_CONTENT);
    assert_eq!(file_at(repo, d, &own_file(BRANCH_D)), BRANCH_D);
    assert_multi_commit_completed(scenario, completed);
}

#[test]
fn a_repause_moves_the_carried_descendant_onto_the_new_carry_and_completes() {
    let scenario = multi_commit_scenario("restack-carry-repause");
    let mut journal = RecordingJournal::default();
    let (repaused, _, _) = repaused_with_carry(&scenario, &mut journal);
    resolve_pause(&repaused, BRANCH_B, SECOND_CONTENT);

    let completed = run_continue(&scenario, &repaused, BRANCH_B, &mut journal).unwrap();

    assert_carried_multi_commit_completed(&scenario, &completed);
}

#[test]
fn restore_after_a_carried_restack_returns_every_branch_to_its_original() {
    let scenario = conflicted_fanout_scenario("restack-carry-restore");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    let repaired: Vec<(&str, Oid)> = [BRANCH_C, BRANCH_D]
        .iter()
        .map(|branch_name| (*branch_name, tip(scenario.repo(), branch_name)))
        .collect();

    let restored = restore(&scenario, &scenario.validated, &completed).unwrap();

    assert_eq!(restored.restored_refs.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(repaired.len(), paused(&operation)[0].blocked_descendants.len());
    for (branch_name, repaired_tip) in &repaired {
        let entry =
            restored.restored_refs.iter().find(|entry| entry.branch_name == *branch_name).unwrap();
        assert_eq!(entry.reverted_oid, repaired_tip.to_string());
        assert_eq!(entry.restored_oid, scenario.original(branch_name).to_string());
    }
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

fn commit_on_carried(scenario: &Scenario) -> (StackOperation, RecordingJournal, Oid) {
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(scenario, &mut journal);
    let carried = assert_carried(scenario, &operation, BRANCH_D, carry_site_tip(scenario).unwrap());
    let user = branch_file_commit(scenario.repo(), BRANCH_D, carried, USER_FILE, USER_CONTENT);
    (operation, journal, user)
}

fn assert_adopted(scenario: &Scenario, parent: Oid, user: Oid) {
    let repo = scenario.repo();
    let d = tip(repo, BRANCH_D);
    assert_ne!(d, user);
    assert_eq!(file_at(repo, d, USER_FILE), USER_CONTENT);
    let replayed = parent_of(repo, d);
    assert_eq!(parent_of(repo, replayed), parent);
    assert_eq!(file_at(repo, replayed, &own_file(BRANCH_D)), BRANCH_D);
    assert!(!file_at(repo, d, TRACKED_FILE).contains(CONFLICT_MARKER));
}

#[test]
fn continue_adopts_a_commit_made_on_a_carried_branch() {
    let scenario = conflicted_tree_scenario("restack-carry-adopt-continue");
    let (operation, mut journal, user) = commit_on_carried(&scenario);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);

    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    assert_adopted(&scenario, tip(repo, BRANCH_B), user);
    assert_eq!(file_at(repo, tip(repo, BRANCH_D), TRACKED_FILE), RESOLVED_CONTENT);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

fn assert_carried_refusal(error: Error, carried: Oid, user: Oid) {
    match stack_rejection(error) {
        StackRejection::RestackCarriedBranchAdvanced { branch_name, expected_oid, new_commits } => {
            assert_eq!(branch_name, BRANCH_D);
            assert_eq!(expected_oid, carried.to_string());
            assert_eq!(new_commits, vec![user.to_string()]);
        }
        other => panic!("expected a carried branch refusal: {other:?}"),
    }
}

fn assert_nothing_reset(
    scenario: &Scenario,
    journal: &mut RecordingJournal,
    before: &StackOperation,
    user: Oid,
) {
    assert_eq!(tip(scenario.repo(), BRANCH_D), user);
    let recorded = journal.recorded();
    assert_eq!(recorded.state, before.state);
    assert_eq!(recorded.steps.len(), before.steps.len());
}

#[test]
fn abort_refuses_to_discard_a_commit_made_on_a_carried_branch() {
    let scenario = conflicted_tree_scenario("restack-carry-adopt-abort");
    let (operation, mut journal, user) = commit_on_carried(&scenario);
    let carried = parent_of(scenario.repo(), user);

    let refused = run_abort(&scenario, &operation, &mut journal).unwrap_err();

    assert_carried_refusal(refused, carried, user);
    assert_nothing_reset(&scenario, &mut journal, &operation, user);
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_adopted(&scenario, tip(scenario.repo(), BRANCH_B), user);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

struct CarriedOwner {
    scenario: Scenario,
    journal: RecordingJournal,
    owner: StackOperation,
    carried: Oid,
    user: Oid,
}

fn carried_owner_paused(name: &str) -> CarriedOwner {
    let scenario = conflicted_tree_scenario(name);
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let carried =
        assert_carried(&scenario, &operation, BRANCH_D, carry_site_tip(&scenario).unwrap());
    let user =
        branch_file_commit(scenario.repo(), BRANCH_D, carried, TRACKED_FILE, USER_TRACKED_CONTENT);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);

    let owner = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    let pauses = paused(&owner);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].branch_name, BRANCH_D);
    assert_eq!(pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(
        file_at(scenario.repo(), tip(scenario.repo(), BRANCH_B), TRACKED_FILE),
        RESOLVED_CONTENT
    );
    CarriedOwner { scenario, journal, owner, carried, user }
}

fn complete_carried_owner(fixture: &mut CarriedOwner) {
    let CarriedOwner { scenario, journal, owner, user, .. } = fixture;
    resolve_pause(owner, BRANCH_D, HAND_MERGED_CONTENT);

    let completed = run_continue(scenario, owner, BRANCH_D, journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    let d = tip(repo, BRANCH_D);
    assert_ne!(d, *user);
    assert_eq!(file_at(repo, d, TRACKED_FILE), HAND_MERGED_CONTENT);
    let replayed = parent_of(repo, d);
    assert_eq!(parent_of(repo, replayed), tip(repo, BRANCH_B));
    assert_eq!(file_at(repo, replayed, &own_file(BRANCH_D)), BRANCH_D);
    assert_no_restack_residue(scenario, &[OPERATION_ID]);
}

#[test]
fn abort_and_skip_refuse_to_discard_the_commit_of_a_carried_pause_owner() {
    for case in ["abort", "skip"] {
        println!("case {case}");
        let mut fixture = carried_owner_paused(&format!("restack-carried-owner-{case}"));
        let CarriedOwner { scenario, journal, owner, carried, user } = &mut fixture;

        let refused = match case {
            "abort" => run_abort(scenario, owner, journal).unwrap_err(),
            _ => run_skip(scenario, owner, BRANCH_D, journal).unwrap_err(),
        };

        assert_carried_refusal(refused, *carried, *user);
        assert_nothing_reset(scenario, journal, owner, *user);
        complete_carried_owner(&mut fixture);
    }
}

fn source_conflict_scenario(
    name: &str,
    source_file: &str,
    base: &str,
    ours: &str,
    theirs: &str,
) -> Scenario {
    source_conflict_scenario_with_policy(
        name,
        source_file,
        base,
        ours,
        Some(theirs),
        git_engine::StructuralPolicy::Disabled,
    )
}

fn source_conflict_scenario_with_policy(
    name: &str,
    source_file: &str,
    base: &str,
    ours: &str,
    theirs: Option<&str>,
    structural_policy: git_engine::StructuralPolicy,
) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let repo = &fixture.local;
    let initial = repo.refname_to_id(MAIN_REF).unwrap();
    let fork = commit_file(repo, initial, source_file, base, ROOT_MESSAGE);
    repo.reference(MAIN_REF, fork, true, REF_LOG).unwrap();
    let original = match theirs {
        Some(content) => branch_file_commit(repo, SOURCE_CORPUS_BRANCH, fork, source_file, content),
        None => {
            let parent = repo.find_commit(fork).unwrap();
            let mut builder = repo.treebuilder(Some(&parent.tree().unwrap())).unwrap();
            builder.remove(source_file).unwrap();
            let tree = repo.find_tree(builder.write().unwrap()).unwrap();
            let signature = test_signature();
            let oid = repo
                .commit(None, &signature, &signature, SOURCE_CORPUS_BRANCH, &tree, &[&parent])
                .unwrap();
            repo.reference(&format!("{REF_PREFIX}{SOURCE_CORPUS_BRANCH}"), oid, true, REF_LOG)
                .unwrap();
            oid
        }
    };
    let stack = Stack {
        id: StackId::new(SOURCE_CORPUS_STACK_ID.to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![StackNode {
            branch_name: SOURCE_CORPUS_BRANCH.to_string(),
            tip_oid: original.to_string(),
            provider_binding: None,
        }],
        edges: vec![stack_edge(SOURCE_CORPUS_BRANCH, MAIN_BRANCH, fork, true)],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let path = repo.workdir().unwrap().to_str().unwrap();
    let ancestry = StackRepository::open(path, STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    let trunk = commit_file(repo, fork, source_file, ours, TRUNK_MESSAGE);
    repo.reference(MAIN_REF, trunk, true, REF_LOG).unwrap();
    Scenario {
        fixture,
        validated,
        originals: vec![(SOURCE_CORPUS_BRANCH.to_string(), original)],
        trunk,
        structural_policy,
    }
}

#[test]
fn enabled_structural_policy_resolves_restack_and_carries_drop_records() {
    common::configure_real_structural_helper();
    const CASE_DIRECTORY: &str = "rs_adjacent_functions";
    const SOURCE_PATH: &str = "module.rs";
    let directory =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE_CORPUS_DIRECTORY).join(CASE_DIRECTORY);
    let base = fs::read_to_string(directory.join("base.rs")).unwrap();
    let ours = fs::read_to_string(directory.join("ours.rs")).unwrap();
    let theirs = fs::read_to_string(directory.join("theirs.rs")).unwrap();
    let scenario = source_conflict_scenario_with_policy(
        "structural-dropped-result",
        SOURCE_PATH,
        &base,
        &ours,
        Some(&theirs),
        git_engine::StructuralPolicy::Enabled,
    );
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();
    let root = scenario.pause_root();
    let result = apply_restack_with_drops(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    );
    let operation = result.operation.unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert_eq!(tier_of(&operation, SOURCE_CORPUS_BRANCH), Some(StackResolutionTier::Structural));
    assert!(result.dropped_entities.is_empty());
}

#[test]
fn continued_entity_winner_records_the_dropped_upstream_edit() {
    const SOURCE_PATH: &str = "module.rs";
    const BASE: &str = "fn value() { old(); }\n";
    const UPSTREAM: &str = "fn value() { upstream(); }\n";
    const BRANCH: &str = "fn value() { branch(); }\n";
    let scenario = source_conflict_scenario(
        "restack-dropped-upstream-entity",
        SOURCE_PATH,
        BASE,
        UPSTREAM,
        BRANCH,
    );
    let mut journal = RecordingJournal::default();
    let paused_operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused(&paused_operation).len(), 1);
    assert_eq!(journal.listed_drops().len(), 0);
    resolve_pause_file(&paused_operation, SOURCE_CORPUS_BRANCH, SOURCE_PATH, BRANCH);
    let root = scenario.pause_root();
    let result = continue_restack_with_drops(
        scenario.context(&root),
        &scenario.validated,
        &paused_operation,
        SOURCE_CORPUS_BRANCH,
        &mut journal,
    );
    let operation = result.operation.unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert_eq!(result.dropped_entities.len(), 1);
    let dropped = &result.dropped_entities[0];
    assert_eq!(dropped.branch_name, SOURCE_CORPUS_BRANCH);
    assert_eq!(dropped.trunk_commit_oid, scenario.trunk.to_string());
    assert_eq!(dropped.resolved_commit_oid, tip(scenario.repo(), SOURCE_CORPUS_BRANCH).to_string());
    assert_eq!(dropped.entity.file_path, SOURCE_PATH);
    assert_eq!(dropped.entity.qualified_name, "value");
    assert_eq!(dropped.entity.dropped_text, UPSTREAM.trim_end());
    assert_eq!(journal.dropped.len(), 1);
    assert_eq!(journal.listed_drops().len(), 1);
}

#[test]
fn partially_committed_apply_ref_move_restores_moved_branches() {
    const PARTIAL_MOVE_ATTEMPTS: usize = LINEAR_BRANCHES.len() * LINEAR_BRANCHES.len();
    let mut observed_partial_move = false;
    for (attempt, blocked_branch) in
        LINEAR_BRANCHES.iter().cycle().take(PARTIAL_MOVE_ATTEMPTS).enumerate()
    {
        let scenario = linear_scenario(&format!("restack-apply-partial-ref-commit-{attempt}"));
        let preview = scenario.preview();
        let blocked_ref = format!("{REF_PREFIX}{blocked_branch}");
        let blocked_reflog = scenario.repo().path().join("logs").join(&blocked_ref);
        fs::remove_file(&blocked_reflog).unwrap();
        fs::create_dir(&blocked_reflog).unwrap();
        fs::write(blocked_reflog.join(REFLOG_BLOCKER), b"").unwrap();
        let mut journal = RecordingJournal::default();
        let root = scenario.pause_root();
        let result = apply_restack_with_drops(
            scenario.context(&root),
            &scenario.operation_id(),
            &scenario.validated,
            &preview,
            &(),
            &mut journal,
        );
        assert!(result.operation.is_err());
        let moved_before_failure = scenario.originals.iter().any(|(branch_name, original)| {
            branch_name.as_str() != *blocked_branch
                && scenario
                    .repo()
                    .reflog(&format!("{REF_PREFIX}{branch_name}"))
                    .unwrap()
                    .iter()
                    .any(|entry| entry.id_old() == *original && entry.id_new() != *original)
        });
        assert!(matches!(journal.recorded().state, StackOperationState::Failed { .. }));
        scenario.assert_refs_at_originals();
        assert!(journal.dropped.is_empty());
        fs::remove_dir_all(&blocked_reflog).unwrap();
        assert_no_restack_residue(&scenario, &[]);
        if moved_before_failure {
            observed_partial_move = true;
            break;
        }
    }
    assert!(observed_partial_move, "no ref moved before the transaction failed");
}

fn seeded_drop(branch_name: &str) -> git_engine::RestackDroppedEntity {
    git_engine::RestackDroppedEntity {
        branch_name: branch_name.to_string(),
        trunk_commit_oid: Oid::ZERO_SHA1.to_string(),
        resolved_commit_oid: Oid::ZERO_SHA1.to_string(),
        entity: git_engine::structural_replay::DroppedEntity {
            entity_kind: "function_item".to_string(),
            qualified_name: "value".to_string(),
            file_path: "src/lib.rs".to_string(),
            content_sha256: String::new(),
            dropped_text: String::new(),
        },
    }
}

#[test]
fn aborting_a_paused_restack_discards_its_drops() {
    let scenario = conflicted_tree_scenario("restack-drop-abort");
    let mut journal = RecordingJournal::default();
    let paused_operation = apply_conflicted(&scenario, &mut journal);
    assert!(!paused(&paused_operation).is_empty());
    journal.dropped.push(seeded_drop(BRANCH_A));
    assert_eq!(journal.dropped.len(), 1);
    assert_eq!(journal.listed_drops().len(), 0);
    let aborted = run_abort(&scenario, &paused_operation, &mut journal).unwrap();
    assert_eq!(aborted.state, StackOperationState::Aborted);
    assert!(journal.dropped.is_empty());
    assert_eq!(journal.listed_drops().len(), 0);
}

#[test]
fn changed_structural_input_rejects_the_old_preview() {
    common::configure_real_structural_helper();
    const CASE_DIRECTORY: &str = "rs_adjacent_functions";
    let directory =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE_CORPUS_DIRECTORY).join(CASE_DIRECTORY);
    let base = fs::read_to_string(directory.join("base.rs")).unwrap();
    let ours = fs::read_to_string(directory.join("ours.rs")).unwrap();
    let theirs = fs::read_to_string(directory.join("theirs.rs")).unwrap();
    let scenario =
        source_conflict_scenario("structural-stale-preview", "module.rs", &base, &ours, &theirs);

    let scenario = scenario.with_policy(git_engine::StructuralPolicy::Enabled);
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, SOURCE_CORPUS_BRANCH), StackNodePreviewVerdict::AutoResolved);
    let changed = format!("{ours}\nfn changed_after_preview() -> i32 {{ 5 }}\n");
    let next = commit_file(scenario.repo(), scenario.trunk, "module.rs", &changed, TRUNK_MESSAGE);
    scenario.repo().reference(MAIN_REF, next, true, REF_LOG).unwrap();
    let mut journal = RecordingJournal::default();
    let error = apply_preview(&scenario, &preview, &(), &mut journal).unwrap_err();
    assert!(matches!(stack_rejection(error), StackRejection::RestackPreviewStale { .. }));
}

#[test]
fn subtree_restack_preserves_the_parent_and_sibling_and_replays_descendants() {
    let mut scenario = forked_scenario("subtree-restack");
    let parent = branch_commit(scenario.repo(), BRANCH_A, scenario.original(BRANCH_A));
    let mut stack = scenario.validated.stack().clone();
    stack.nodes.iter_mut().find(|node| node.branch_name == BRANCH_A).unwrap().tip_oid =
        parent.to_string();
    let repository =
        StackRepository::open(scenario.repo_path(), STACK_ANCESTRY_MAX_COMMITS).unwrap();
    scenario.validated = validate_stack(&stack, &repository).unwrap();
    let preview = git_engine::preview_subtree_restack(
        scenario.repo_path(),
        &scenario.validated,
        STACK_RESTACK_MAX_REPLAY_COMMITS,
        Some(BRANCH_B),
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(preview.root_branch.as_deref(), Some(BRANCH_B));
    assert_eq!(preview.affected_refs.len(), 2);
    assert!(
        preview
            .affected_refs
            .iter()
            .all(|entry| entry.ref_name == format!("{REF_PREFIX}{BRANCH_B}")
                || entry.ref_name == format!("{REF_PREFIX}{BRANCH_D}"))
    );
    let mut journal = RecordingJournal::default();
    let operation = apply_restack(
        scenario.context(&scenario.pause_root()),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    let exclusions: Vec<_> = operation
        .steps
        .iter()
        .filter(|step| git_engine::stack_step_excluded_from_restack(&operation.id, step))
        .collect();
    assert_eq!(exclusions.len(), 2);
    assert_eq!(
        exclusions.iter().map(|step| step.branch_name.as_str()).collect::<Vec<_>>(),
        vec![BRANCH_A, BRANCH_C]
    );
    let encoded = serde_json::to_string(&operation).unwrap();
    let decoded: StackOperation = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, operation);
    for step in exclusions {
        assert!(matches!(&step.action, StackStepAction::RefUpdate { backup_ref, .. }
            if backup_ref == &format!("{}{}/{}", git_engine::STACK_RESTACK_SCOPE_EXCLUDED_REF_PREFIX, operation.id.as_str(), step.branch_name)));
        assert!(!git_engine::stack_step_excluded_from_restack(
            &StackOperationId::new("other-operation".to_string()),
            step
        ));
    }
    assert_eq!(tip(scenario.repo(), BRANCH_A), parent);
    assert_eq!(tip(scenario.repo(), BRANCH_C), scenario.original(BRANCH_C));
    assert_ne!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    assert_ne!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));
}

const ADVANCED_PARENT_FILE: &str = "advanced-parent.txt";
const ADVANCED_PARENT_CONTENT: &str = "advanced parent\n";

// see NGG-4439
#[test]
fn a_restack_signs_every_rewritten_commit_and_stacks_on_the_signed_ids() {
    let scenario = linear_scenario("restack-signed");
    let repo = scenario.repo();
    let signer = repo.path().join("fake-gpg");
    fs::write(&signer, include_str!("fixtures/fake_signer.sh")).unwrap();
    fs::set_permissions(&signer, std::os::unix::fs::PermissionsExt::from_mode(0o700)).unwrap();
    let mut config = repo.config().unwrap();
    test_support::configure_identity(repo, "Signer", "signer@example.test");
    config.set_str("user.signingkey", "fixture-key").unwrap();
    config.set_str("gpg.program", signer.to_str().unwrap()).unwrap();
    config.set_bool("commit.gpgsign", true).unwrap();
    let preview = scenario.preview();

    apply_preview(&scenario, &preview, &(), &mut RecordingJournal::default()).unwrap();

    let mut parent = scenario.trunk;
    for branch_name in LINEAR_BRANCHES {
        let commit = repo.find_commit(tip(repo, branch_name)).unwrap();
        assert!(commit.header_field_bytes("gpgsig").is_ok(), "{branch_name}");
        assert_eq!(commit.parent_id(0).unwrap(), parent, "{branch_name}");
        parent = commit.id();
    }
}

fn scenario_with_parent_advanced_past_recorded_fork(name: &str) -> (Scenario, Oid) {
    let mut scenario = linear_scenario(name);
    let repo = scenario.repo();
    let recorded_fork = scenario.original(BRANCH_A);
    let advanced_parent = branch_file_commit(
        repo,
        BRANCH_A,
        recorded_fork,
        ADVANCED_PARENT_FILE,
        ADVANCED_PARENT_CONTENT,
    );
    let rebased_b = branch_commit(repo, BRANCH_B, advanced_parent);
    let mut stack = scenario.validated.stack().clone();
    for node in stack.nodes.iter_mut() {
        node.tip_oid = tip(repo, &node.branch_name).to_string();
    }
    let ancestry = StackRepository::open(scenario.repo_path(), STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    let originals = vec![
        (BRANCH_A.to_string(), advanced_parent),
        (BRANCH_B.to_string(), rebased_b),
        (BRANCH_C.to_string(), scenario.original(BRANCH_C)),
    ];
    scenario.validated = validated;
    scenario.originals = originals;
    (scenario, advanced_parent)
}

const ROOT_ADVANCE_CONTENT: &str = "trunk before root line\n";
const ROOT_ADVANCE_MESSAGE: &str = "trunk before root line";

fn scenario_with_root_line_forked_past_recorded_fork(name: &str) -> Scenario {
    let mut scenario = scenario(name, &LINEAR_BRANCHES, |repo, base| {
        let moved =
            commit_file(repo, base, TRACKED_FILE, ROOT_ADVANCE_CONTENT, ROOT_ADVANCE_MESSAGE);
        repo.reference(MAIN_REF, moved, true, REF_LOG).unwrap();
        let a = branch_commit(repo, BRANCH_A, moved);
        let b = branch_commit(repo, BRANCH_B, a);
        branch_commit(repo, BRANCH_C, b);
    });
    let repo = scenario.repo();
    let stale_fork = parent_of(repo, parent_of(repo, scenario.original(BRANCH_A)));
    let mut stack = scenario.validated.stack().clone();
    let stale_edges: Vec<_> =
        stack.edges.iter_mut().filter(|edge| edge.child_branch == BRANCH_A).collect();
    assert_eq!(stale_edges.len(), 1);
    for edge in stale_edges {
        edge.fork_oid = stale_fork.to_string();
    }
    let ancestry = StackRepository::open(scenario.repo_path(), STACK_ANCESTRY_MAX_COMMITS).unwrap();
    scenario.validated = validate_stack(&stack, &ancestry).unwrap();
    scenario
}

#[test]
fn restack_advances_a_stale_root_fork_to_the_merge_base_with_trunk() {
    let scenario = scenario_with_root_line_forked_past_recorded_fork("restack-stale-root-fork");
    let mut journal = RecordingJournal::default();

    let operation = apply_with(&scenario, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    let restacked_a = tip(scenario.repo(), BRANCH_A);
    assert_eq!(parent_of(scenario.repo(), restacked_a), scenario.trunk);
    assert_eq!(parent_of(scenario.repo(), tip(scenario.repo(), BRANCH_B)), restacked_a);
}

#[test]
fn reconcile_recomputes_a_stale_fork_through_the_restack_rule() {
    let (scenario, _) = scenario_with_parent_advanced_past_recorded_fork("reconcile-stale-fork");
    let stacks = StackRepository::open(scenario.repo_path(), STACK_ANCESTRY_MAX_COMMITS).unwrap();

    let outcomes = stacks.reconcile(&scenario.validated).unwrap();

    let b_outcome = outcomes.iter().find(|entry| entry.branch_name == BRANCH_B).unwrap();
    assert_eq!(b_outcome.outcome, shared_types::StackNodeOutcome::InSync);
    assert_eq!(outcomes.len(), scenario.validated.ordered_nodes().len());
}

#[test]
fn a_restack_runs_the_filter_program_and_a_failing_one_moves_nothing() {
    for (name, fails, fails_after_move) in [
        ("restack-filtered", false, false),
        ("restack-filter-broken", true, false),
        ("restack-filter-broken-late", true, true),
    ] {
        let scenario = linear_scenario(name);
        let linked = link_worktree(&scenario, BRANCH_C);
        let preview = scenario.preview();
        test_support::configure_upper_filter(scenario.repo(), TRACKED_FILE);
        if fails_after_move {
            let branch = scenario.repo().commondir().join(format!("{REF_PREFIX}{BRANCH_C}"));
            let smudge = format!(
                "test \"$(cat '{}')\" = {} && tr a-z A-Z",
                branch.display(),
                scenario.original(BRANCH_C)
            );
            let mut config = scenario.repo().config().unwrap();
            config.set_str("filter.upper.smudge", &smudge).unwrap();
        } else if fails {
            test_support::break_upper_filter(scenario.repo());
        }
        let mut journal = RecordingJournal::default();

        let applied = apply_preview(&scenario, &preview, &(), &mut journal);

        let file = linked.workdir().unwrap().join(TRACKED_FILE);
        let content = std::fs::read_to_string(file).unwrap();
        if fails {
            let failed = applied.unwrap_err();
            assert!(failed.to_string().contains("filter 'upper'"), "{failed}");
            scenario.assert_refs_at_originals();
            assert_eq!(content, INITIAL_CONTENT);
        } else {
            assert_eq!(applied.unwrap().state, StackOperationState::Completed);
            assert_eq!(content, TRUNK_CONTENT.to_ascii_uppercase());
        }
    }
}
