#[path = "stack_restack/canonical_order.rs"]
mod canonical_order;

#[path = "stack_restack/external_tips.rs"]
mod external_tips;

use crate::common;

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{
    bare_remote::{BareRemoteFixture, MAIN_BRANCH, MAIN_REF, TRACKED_FILE},
    test_signature,
};
use git_engine::structural_helper::{
    StructuralAttemptDecline, StructuralBlobs, StructuralResolution, resolve_structurally,
    resolve_structurally_with_program_for_tests,
};
use git_engine::{
    STACK_ANCESTRY_MAX_COMMITS, STACK_MERGE_DETECTION_MAX_COMMITS, STACK_RESTACK_BACKUP_REF_PREFIX,
    STACK_RESTACK_BASE_REF_PREFIX, STACK_RESTACK_CANCELLED_REF_PREFIX,
    STACK_RESTACK_CARRY_REF_PREFIX, STACK_RESTACK_MAX_REPLAY_COMMITS,
    STACK_RESTACK_PICK_REF_PREFIX, STACK_RESTACK_PROVISIONAL_REF_PREFIX,
    STACK_RESTACK_REPAUSE_BASE_REF_PREFIX, STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX,
    STACK_RESTACK_REPAUSE_PICK_REF_PREFIX, STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX,
    STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX, STACK_RESTACK_RESTORE_REF_PREFIX,
    STACK_RESTACK_SECONDARY_REF_PREFIX, StackMergeDetector, StackOperationJournal,
    StackOperationsInFlight, StackRepository, StackResolutionKey, StackRestackCancellation,
    StackRestackContext, ValidatedStack, abort_restack, apply_restack, apply_restack_with_drops,
    continue_restack, continue_restack_with_drops, delete_restore_points, evaluate_join_merge_gate,
    has_abort_residue, inspect_stack_restore_point, list_restore_point_operations,
    list_stack_restore_point_refs, list_stack_restore_point_refs_for_operations, list_worktrees,
    preview_restack, refresh_stack_restore_checkouts, reparent_onto_merged_upstream,
    restore_stack_backup, skip_restack_node, skip_restack_node_with_drops, validate_stack,
};
use git2::{Oid, Repository, RepositoryState, ResetType, WorktreeAddOptions};
use serde::Deserialize;
use shared_errors::{Error, StackRejection};
use shared_types::{
    STACK_SCHEMA_VERSION, Stack, StackBackupRestore, StackCheckoutRefresh, StackEdge, StackId,
    StackMergeBaseCollapse, StackMergeDetection, StackMergeKind, StackMergePatchPairing,
    StackMergeProviderHint, StackNode, StackNodePreview, StackNodePreviewVerdict, StackOperation,
    StackOperationId, StackOperationKind, StackOperationState, StackOperationStep,
    StackPauseReason, StackPreview, StackPreviewEdge, StackProvenance, StackResolutionTier,
    StackRestorePointRefusal, StackRestorePointStatus, StackStepAction, StackStepState,
    StackSyntheticAnchorVerdict,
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
const FOREIGN_RESTORE_REF_COUNT: usize = 1_000;
const MIN_FOREIGN_RESTORE_REF_COUNT: usize = 2;
const NOW_UNIX_MS: i64 = 1_700_000_000_000;
const PAUSE_ROOT: &str = "restack-pauses";
const LINKED_WORKTREE: &str = "linked-worktree";
const LINKED_WORKTREE_NAME: &str = "linked";
const FIRST_WORKTREE_NAME: &str = "refresh-first";
const SECOND_WORKTREE_NAME: &str = "refresh-second";
const THIRD_WORKTREE_NAME: &str = "refresh-third";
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
const EARLIER_OPERATION_ID: &str = "restack-op-0";
const FOREIGN_RESTORE_BRANCH: &str = "other/branch";
const EARLIER_RESTORE_POINTS: usize = 2;
const ONE_RESTORE_SCOPE: usize = 1;
const SIBLING_OPERATION_ID: &str = "restack-op-2";
const FIRST_RESTACK_OPERATION_ID: &str = "restack-op-first";
const SECOND_RESTACK_OPERATION_ID: &str = "restack-op-second";
const FOREIGN_OPERATION_ID: &str = "restack-op-3";
const MALFORMED_RESTORE_OPERATION_ID: &str = "restack-malformed";
const FOREIGN_STACK_ID: &str = "stack-two";
const IGNORED_OPERATIONS: usize = 2;
const RETENTION_ATTEMPTS: usize = 5;
const RETENTION_KEEP: usize = 2;
const PACKED_REFS_FILE: &str = "packed-refs";
const HOSTILE_LISTING_GROUPS: usize = 3;
const NON_UTF8_BYTES: &[u8] = b"\xe9\xff";
const NON_UTF8_TAG_PREFIX: &str = "refs/tags/caf";
const NON_UTF8_OPERATION_PREFIX: &str = "restack-";
const NON_UTF8_RESTORE_GROUPS: usize = 2;
const DELETED_STACK_FOREIGN_OPERATION_ID: &str = "restack-op-foreign-stack";
const DELETED_STACK_FOREIGN_BRANCH: &str = "other/kept-branch";
const FOREIGN_SCOPE_AND_DELETED_SCOPE: usize = 2;
const LINEAR_BRANCHES: [&str; 3] = [BRANCH_A, BRANCH_B, BRANCH_C];
const CANCEL_BEFORE_FIRST_NODE: usize = 0;
const CANCEL_AFTER_FIRST_NODE: usize = 1;
const ONE_BOUNDARY: usize = 1;
const BLOCKED_BY_SUSPENSION: usize = 1;
const CARRY_THEN_REPAIR_EXTRA_STEPS: usize = 1;
const ONE_UNRESOLVED_AFTER_EDGE: usize = 1;
const ONE_CARRIED_BRANCH: usize = 1;
const ONE_PENDING_CARRY_REPAIR: usize = 1;
const JOIN_PARENT_COUNT: usize = 2;
const FIRST_PARENT_INDEX: usize = 0;
const SECOND_PARENT_INDEX: usize = 1;
const USER_TRACKED_CONTENT: &str = "user edit on the carried branch\n";
const HAND_MERGED_CONTENT: &str = "merged by hand on the carried branch\n";
const RESOLUTION_CLAIMED_CONTENT: &str = "claimed by the resolution of b\n";
const USER_FILE: &str = "user-follow-up.txt";
const USER_CONTENT: &str = "committed on the carried branch\n";
const TREE_BRANCHES: [&str; 4] = [BRANCH_A, BRANCH_B, BRANCH_C, BRANCH_D];
const CARRY_BRANCHES: [&str; 5] = [BRANCH_A, BRANCH_B, BRANCH_C, BRANCH_D, BRANCH_E];
const CARRY_DIAMOND_STACK_ID: &str = "carry-diamond-fixture";
const SIBLING_SUBTREE_ROOTS: usize = 1;
const ONE_PAUSE: usize = 1;
const OWED_BY_THE_CONFLICT: usize = 1;
const NESTED_SIBLING_DEPTH: usize = 1;
const BRANCH_E: &str = "stack/e";
const BRANCH_F: &str = "stack/f";
const JOINED_SIBLING_STACK_ID: &str = "joined-sibling-fixture";
const JOINED_SIBLING_BRANCHES: [&str; 6] =
    [BRANCH_A, BRANCH_B, BRANCH_C, BRANCH_D, BRANCH_E, BRANCH_F];
const DIAMOND_STACK_ID: &str = "diamond-join-fixture";
const JOIN_FILE: &str = "join-target.txt";
const JOIN_MESSAGE: &str = "stack/d join";
const EXTERNAL_JOIN_STACK_ID: &str = "external-join-fixture";
const BRANCH_SIDE: &str = "stack/side";
const LEADING_MESSAGE: &str = "stack/d lead";
const SQUASH_MESSAGE: &str = "squash stack/c";

// NGG-372: squash/revert fixtures with separated and conflicting edits.
const PR2_BRANCH: &str = "pr2";
const PR3_BRANCH: &str = "pr3";
const PR4_BRANCH: &str = "pr4";
const SYNTHETIC_STACK_ID: &str = "synthetic-anchor-fixture";
const ROOT_CONTENT: &str = "a\nb\nc\nd\ne\n";
const PR1_EDIT_CONTENT: &str = "a\nb\nc\nd-pr1\ne\n";
const BRANCH_C_EDIT_CONTENT: &str = "a\nb\nc-branch\nd-pr1\ne\n";
const TRUNK_NEAR_EDIT_CONTENT: &str = "a-trunk\nb\nc-branch\nd-pr1\ne\n";
const TRUNK_ADJACENT_EDIT_CONTENT: &str = "a\nb-trunk\nc-branch\nd-pr1\ne\n";
const TRUNK_TOUCHING_EDIT_CONTENT: &str = "a\nb\nc-concurrent\nd-pr1\ne\n";
const SMALL_ANCHOR_WALK_BOUND: usize = 1;
const TRUNK_INSERTED_LINE_CONTENT: &str = "z\na\nb\nc-branch\nd-pr1\ne\n";
const PR3_REVERT_CONTENT: &str = "a\nb\nc\nd-pr1\ne\n";
const PR3_WHITESPACE_REVERT_CONTENT: &str = "a\nb\nc \nd-pr1\ne\n";
const PR4_EDIT_CONTENT: &str = "a\nb\nc\nd-pr1\ne-pr4\n";
const SYNTHETIC_ANCHOR_RESULT_CONTENT: &str = "a-trunk\nb\nc\nd-pr1\ne\n";
const SYNTHETIC_ANCHOR_PR4_RESULT_CONTENT: &str = "a-trunk\nb\nc\nd-pr1\ne-pr4\n";
const SYNTHETIC_ANCHOR_INSERTED_RESULT_CONTENT: &str = "z\na\nb\nc\nd-pr1\ne\n";
const SYNTHETIC_ANCHOR_WHITESPACE_RESULT_CONTENT: &str = "a-trunk\nb\nc \nd-pr1\ne\n";
const ANCHOR_BRANCHES: [&str; 2] = [PR3_BRANCH, PR4_BRANCH];
const PR3_PARTIAL_REVERT_CONTENT: &str = "a\nb\nc-fixed\nd-pr1\ne\n";
const REPAIRED_ANCHOR_RESULT_CONTENT: &str = "a-trunk\nb\nc-fixed\nd-pr1\ne\n";
const TRUNK_TAIL_EDIT_CONTENT: &str = "a\nb\nc-branch\nd-pr1\ne-trunk\n";
const ANCHOR_HAND_RESOLVED_CONTENT: &str = "a\nb\nc-resolved\nd-pr1\ne\n";
const ANCHOR_HAND_RESOLVED_PR4_CONTENT: &str = "a\nb\nc-resolved\nd-pr1\ne-pr4\n";
const SYNTHETIC_ANCHOR_TAIL_RESULT_CONTENT: &str = "a\nb\nc\nd-pr1\ne-trunk\n";
const SYNTHETIC_ANCHOR_TAIL_RESOLVED_CONTENT: &str = "a\nb\nc\nd-pr1\ne-merged\n";
const ANCHOR_LEAD_TRUNK_CONTENT: &str = "a-trunk\nb\nc\nd\ne\n";
const ANCHOR_LEAD_SQUASH_CONTENT: &str = "a-trunk\nb\nc-branch\nd-pr1\ne\n";
const ANCHOR_LEAD_TRUNK_REFINED_CONTENT: &str = "a-final\nb\nc-branch\nd-pr1\ne\n";
const ANCHOR_LEAD_PR3_CONTENT: &str = "a-trunk\nb\nc-branch\nd-pr1\ne-pr3\n";
const ANCHOR_LEAD_PR4_CONTENT: &str = "a-pr4\nb\nc-branch\nd-pr1\ne-pr3\n";
const ANCHOR_LEAD_PR3_RESULT_CONTENT: &str = "a-final\nb\nc-branch\nd-pr1\ne-pr3\n";
const ANCHOR_LEAD_PR4_RESOLVED_CONTENT: &str = "a-resolved\nb\nc-branch\nd-pr1\ne-pr3\n";
const ANCHOR_LEAD_MESSAGE: &str = "trunk edits a before the squash lands";
const REPEATED_ROOT_CONTENT: &str = "alpha\ndup\nbeta\ndup\ngamma\n";
const REPEATED_FIRST_EDIT_CONTENT: &str = "alpha\ndup\nbeta-pr1\ndup\ngamma\n";
const REPEATED_BRANCH_EDIT_CONTENT: &str = "alpha-branch\ndup\nbeta-pr1\ndup\ngamma\n";
const REPEATED_TRUNK_FIRST_OCCURRENCE_CONTENT: &str =
    "alpha-branch\ndup-trunk\nbeta-pr1\ndup\ngamma\n";
const REPEATED_SECOND_OCCURRENCE_EDIT_CONTENT: &str =
    "alpha-branch\ndup\nbeta-pr1\ndup-pr3\ngamma\n";
const REPEATED_DESCENDANT_EDIT_CONTENT: &str = "alpha-branch\ndup\nbeta-pr1\ndup-pr3\ngamma-pr4\n";
const REPEATED_RESTACKED_PR3_CONTENT: &str = "alpha-branch\ndup-trunk\nbeta-pr1\ndup-pr3\ngamma\n";
const REPEATED_RESTACKED_PR4_CONTENT: &str =
    "alpha-branch\ndup-trunk\nbeta-pr1\ndup-pr3\ngamma-pr4\n";

const PARTIAL_STACK_ID: &str = "partial-anchor-fixture";
const ROOT_MESSAGE: &str = "root";
const PR1_MESSAGE: &str = "pr1 edits d";
const PR2_MESSAGE: &str = "pr2 edits c";
const PR3_MESSAGE: &str = "pr3 edit";
const PR4_MESSAGE: &str = "pr4 edit";
const UPSTREAM_AMENDED_SQUASH_CONTENT: &str = "a\nb\nc-upstream\nd-pr1\ne\n";
const UPSTREAM_AMENDED_SQUASH_MESSAGE: &str = "squash: pr1 edits d + pr2 edits c";
const TRUNK_REFINED_SQUASH_CONTENT: &str = "a\nb\nc-final\nd-pr1\ne\n";
const TRUNK_REFINED_SQUASH_MESSAGE: &str = "trunk refines c";
const PARTIAL_SQUASH_PR4_CONTENT: &str = "a\nb\nc-upstream\nd-pr1\ne-pr4\n";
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
// NGG-404: a fully rebase-merged parent (both layers landed, patch-identical,
// nothing left unmatched) must still decline the synthetic anchor.
const REBASE_LANDING_MARKER_FILE: &str = "landing-marker.txt";
const REBASE_LANDING_MARKER_CONTENT: &str = "external landing marker\n";
const REBASE_LANDING_MARKER_MESSAGE: &str = "external merge commit marker";
const FULL_REBASE_PR3_REVERT_CONTENT: &str = "a-pr2\nb\nc\nd\ne\n";
const FULL_REBASE_TRUNK_TAIL_CONTENT: &str = "a-pr2\nb\nc\nd\ne-trunk\n";
const FULL_REBASE_TRUNK_TAIL_MESSAGE: &str = "trunk further edits e";
const FULL_REBASE_PR4_CONTENT: &str = "a-pr2\nb-pr4\nc\nd\ne\n";
const FULLY_REBASED_STACK_ID: &str = "fully-rebased-anchor-fixture";
const SOURCE_CORPUS_DIRECTORY: &str = "tests/fixtures/stack_restack_source";
const SOURCE_CORPUS_HELD_OUT_DIRECTORY: &str = "held_out";
const SOURCE_CORPUS_METADATA: &str = "case.json";
const SOURCE_CORPUS_STATES: [&str; 4] = ["base", "ours", "theirs", "expected"];
const STRUCTURAL_HELPER: &str = env!("CARGO_BIN_EXE_gitvane-structural-helper");
const STRUCTURAL_HELPER_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(8);
const MIN_SOURCE_CORPUS_POPULATION: usize = 1;
const HELD_OUT_CORPUS_CASES: usize = 4;
const EXPECTED_FALSE_POSITIVES: usize = 8;
const EXPECTED_TRUE_CONFLICTS: usize = 4;
const HELD_OUT_FALSE_POSITIVES: usize = 2;
const HELD_OUT_TRUE_CONFLICTS: usize = 2;
const STRUCTURAL_OUT_OF_SCOPE_FALSE_POSITIVES: [&str; 1] = ["vue_adjacent_elements"];
const HELD_OUT_OUT_OF_SCOPE_FALSE_POSITIVES: usize = 0;
const STRUCTURAL_CORPUS_REPEATS: usize = 2;
const SOURCE_CORPUS_BRANCH: &str = BRANCH_A;
const SOURCE_CORPUS_STACK_ID: &str = "source-language-conflict-corpus";
const SOURCE_CORPUS_REQUIRED_CASES: [&str; 12] = [
    "rs_adjacent_functions",
    "rs_use_growth",
    "rs_moved_edited_function",
    "rs_rename_vs_edit",
    "rs_same_body",
    "ts_import_growth",
    "ts_adjacent_exports",
    "ts_same_statement",
    "vue_adjacent_elements",
    "vue_same_expression",
    "json_adjacent_members",
    "json_same_value",
];

#[derive(Deserialize)]
struct SourceConflictCase {
    source_file: String,
    line_merge_conflicts: bool,
    false_positive_conflict: bool,
}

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

fn commit_file(repo: &Repository, parent: Oid, path: &str, content: &str, message: &str) -> Oid {
    let parent = repo.find_commit(parent).unwrap();
    let blob = repo.blob(content.as_bytes()).unwrap();
    let mut builder = repo.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    builder.insert(path, blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&parent]).unwrap()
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

fn conflicted_linear_scenario(name: &str) -> Scenario {
    scenario(name, &LINEAR_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        let b = branch_file_commit(repo, BRANCH_B, a, TRACKED_FILE, BRANCH_CONTENT);
        branch_commit(repo, BRANCH_C, b);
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

fn conflicted_diamond_carry_scenario(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let repo = &fixture.local;
    let base = repo.refname_to_id(MAIN_REF).unwrap();
    let a = branch_commit(repo, BRANCH_A, base);
    let b = branch_file_commit(repo, BRANCH_B, a, TRACKED_FILE, BRANCH_CONTENT);
    let c = branch_commit(repo, BRANCH_C, b);
    let d = branch_commit(repo, BRANCH_D, a);
    let e = join_commit(repo, c, d, JOIN_MESSAGE);
    repo.reference(&format!("{REF_PREFIX}{BRANCH_E}"), e, true, REF_LOG).unwrap();
    let tips = [(BRANCH_A, a), (BRANCH_B, b), (BRANCH_C, c), (BRANCH_D, d), (BRANCH_E, e)];
    let stack = Stack {
        id: StackId::new(CARRY_DIAMOND_STACK_ID.to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: tips
            .iter()
            .map(|(branch_name, oid)| StackNode {
                branch_name: branch_name.to_string(),
                tip_oid: oid.to_string(),
                provider_binding: None,
            })
            .collect(),
        edges: vec![
            stack_edge(BRANCH_A, MAIN_BRANCH, base, true),
            stack_edge(BRANCH_B, BRANCH_A, a, true),
            stack_edge(BRANCH_C, BRANCH_B, b, true),
            stack_edge(BRANCH_D, BRANCH_A, a, true),
            stack_edge(BRANCH_E, BRANCH_C, c, true),
            stack_edge(BRANCH_E, BRANCH_D, d, false),
        ],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let path = repo.workdir().unwrap().to_str().unwrap();
    let ancestry = StackRepository::open(path, STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    assert_eq!(validated.ordered_nodes().len(), CARRY_BRANCHES.len());
    let originals = tips.iter().map(|(branch_name, oid)| (branch_name.to_string(), *oid)).collect();
    let trunk = advance_trunk(repo);
    Scenario {
        fixture,
        validated,
        originals,
        trunk,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    }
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

fn collapse_of<'o>(
    operation: &'o StackOperation,
    branch_name: &str,
) -> Option<&'o StackMergeBaseCollapse> {
    operation
        .merge_base_collapses
        .iter()
        .find(|entry| entry.branch_name == branch_name)
        .map(|entry| &entry.collapse)
}

fn tier_for_verdict(verdict: StackNodePreviewVerdict) -> Option<StackResolutionTier> {
    match verdict {
        StackNodePreviewVerdict::Clean => Some(StackResolutionTier::CherryPick),
        StackNodePreviewVerdict::AutoResolved => Some(StackResolutionTier::SyntheticAnchor),
        StackNodePreviewVerdict::Unchanged
        | StackNodePreviewVerdict::NeedsResolution
        | StackNodePreviewVerdict::JoinTreeDiverged
        | StackNodePreviewVerdict::BlockedByUpstreamConflict => None,
    }
}

fn applied_steps(operation: &StackOperation) -> Vec<&StackOperationStep> {
    operation.steps.iter().filter(|step| step.state == StackStepState::Applied).collect()
}

fn node<'p>(preview: &'p StackPreview, branch_name: &str) -> &'p StackNodePreview {
    preview.nodes.iter().find(|node| node.branch_name == branch_name).unwrap()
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

// Preview proposes oids without persisting objects (NGG-372); this replays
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
    let preview = scenario.preview();
    let root = scenario.pause_root();
    apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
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

fn apply_under(
    scenario: &Scenario,
    operation_id: &StackOperationId,
    validated: &ValidatedStack,
    journal: &mut RecordingJournal,
) -> StackOperation {
    let preview = preview_restack(
        scenario.repo_path(),
        validated,
        STACK_RESTACK_MAX_REPLAY_COMMITS,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    let root = scenario.pause_root();
    apply_restack(scenario.context(&root), operation_id, validated, &preview, &(), journal).unwrap()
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
    let mut index = isolated.index().unwrap();
    index.add_path(Path::new(tracked_path)).unwrap();
    index.write().unwrap();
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

// see NGG-425: the expected set is derived from the nodes the stack holds and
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

fn stack_without_leaf(scenario: &Scenario, leaf_branch: &str) -> ValidatedStack {
    let mut stack = scenario.validated.stack().clone();
    stack.nodes.retain(|node| node.branch_name != leaf_branch);
    stack.edges.retain(|edge| edge.child_branch != leaf_branch);
    for node in stack.nodes.iter_mut() {
        node.tip_oid = tip(scenario.repo(), &node.branch_name).to_string();
    }
    for edge in stack.edges.iter_mut() {
        edge.fork_oid = tip(scenario.repo(), &edge.parent_branch).to_string();
    }
    let ancestry = StackRepository::open(scenario.repo_path(), STACK_ANCESTRY_MAX_COMMITS).unwrap();
    validate_stack(&stack, &ancestry).unwrap()
}

fn sibling_conflicts_scenario(name: &str) -> Scenario {
    scenario(name, &TREE_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        let b = branch_file_commit(repo, BRANCH_B, a, TRACKED_FILE, BRANCH_CONTENT);
        branch_file_commit(repo, BRANCH_C, a, TRACKED_FILE, SECOND_CONTENT);
        branch_commit(repo, BRANCH_D, b);
    })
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

fn repeated_line_anchor_fixture(name: &str) -> Scenario {
    anchor_fixture(
        name,
        AnchorLayers {
            root: REPEATED_ROOT_CONTENT,
            first_edit: REPEATED_FIRST_EDIT_CONTENT,
            branch_head: REPEATED_BRANCH_EDIT_CONTENT,
            trunk_lead: None,
            squash: REPEATED_BRANCH_EDIT_CONTENT,
            trunk_edit: REPEATED_TRUNK_FIRST_OCCURRENCE_CONTENT,
            revert: REPEATED_SECOND_OCCURRENCE_EDIT_CONTENT,
            descendant_edit: REPEATED_DESCENDANT_EDIT_CONTENT,
        },
    )
}

// NGG-452: the upstream squash lands on a trunk commit that already edited line
// one, so the anchor tree differs from the fork tree. pr3 repeats that same edit,
// which a plain cherry-pick cannot reconcile with trunk's later refinement.
fn resolvable_synthetic_anchor_fixture(name: &str) -> Scenario {
    anchor_fixture(
        name,
        AnchorLayers {
            root: ROOT_CONTENT,
            first_edit: PR1_EDIT_CONTENT,
            branch_head: BRANCH_C_EDIT_CONTENT,
            trunk_lead: Some(ANCHOR_LEAD_TRUNK_CONTENT),
            squash: ANCHOR_LEAD_SQUASH_CONTENT,
            trunk_edit: ANCHOR_LEAD_TRUNK_REFINED_CONTENT,
            revert: ANCHOR_LEAD_PR3_CONTENT,
            descendant_edit: ANCHOR_LEAD_PR4_CONTENT,
        },
    )
}

fn squash_anchor_paired_with_the_fork(scenario: &Scenario) -> Oid {
    let (fork, split, detection) = detection_synthetic_anchor_would_see(scenario);
    let matched = match &detection {
        StackMergeDetection::Merged { merge_kind: StackMergeKind::Squash, matched } => matched,
        other => panic!("the anchor is squash-only since NGG-404: {other:?}"),
    };
    assert!(!matched.is_empty(), "a squash detection must pair the fork with an upstream commit");
    let anchor = anchor_candidate_paired_with_fork(matched, fork);
    assert_ne!(anchor, split, "the anchor must differ from the collapsed graph merge base");
    let repo = scenario.repo();
    assert_ne!(
        tree_of(repo, anchor),
        tree_of(repo, fork),
        "an anchor tree equal to the fork tree would make tier two a renamed tier one"
    );
    anchor
}

// NGG-372 M3: detect the real PR1+PR2 squash and derive PR3's reparented edge.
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

fn upstream_squashes_both_layers_with_an_amendment(
    repo: &Repository,
    root: Oid,
    _branch_head: Oid,
) -> Oid {
    let squash = commit_file(
        repo,
        root,
        TRACKED_FILE,
        UPSTREAM_AMENDED_SQUASH_CONTENT,
        UPSTREAM_AMENDED_SQUASH_MESSAGE,
    );
    commit_file(
        repo,
        squash,
        TRACKED_FILE,
        TRUNK_REFINED_SQUASH_CONTENT,
        TRUNK_REFINED_SQUASH_MESSAGE,
    )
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

// NGG-404: rebase both layers onto an independent landing commit.
// NGG-460: the untouched landing base exercises NotMerged.
enum AnchorLanding {
    RebaseMerged,
    Untouched,
}

fn anchor_landing_fixture(name: &str, landing: AnchorLanding) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let start = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let root = commit_file(&fixture.local, start, TRACKED_FILE, ROOT_CONTENT, ROOT_MESSAGE);
    let first_layer = commit_file(
        &fixture.local,
        root,
        TRACKED_FILE,
        REBASE_FIRST_LAYER_CONTENT,
        REBASE_PR1_MESSAGE,
    );
    let branch_head = commit_file(
        &fixture.local,
        first_layer,
        TRACKED_FILE,
        REBASE_BRANCH_HEAD_CONTENT,
        REBASE_PR2_MESSAGE,
    );

    let landing_base = commit_file(
        &fixture.local,
        root,
        REBASE_LANDING_MARKER_FILE,
        REBASE_LANDING_MARKER_CONTENT,
        REBASE_LANDING_MARKER_MESSAGE,
    );
    let landing_branch_head = match landing {
        AnchorLanding::RebaseMerged => {
            let landing_first_layer = expected_rewrite(&fixture.local, landing_base, first_layer);
            expected_rewrite(&fixture.local, landing_first_layer, branch_head)
        }
        AnchorLanding::Untouched => landing_base,
    };
    let trunk_tip = commit_file(
        &fixture.local,
        landing_branch_head,
        TRACKED_FILE,
        FULL_REBASE_TRUNK_TAIL_CONTENT,
        FULL_REBASE_TRUNK_TAIL_MESSAGE,
    );
    fixture.local.reference(MAIN_REF, trunk_tip, true, REF_LOG).unwrap();

    let pr3_tip = commit_file(
        &fixture.local,
        branch_head,
        TRACKED_FILE,
        FULL_REBASE_PR3_REVERT_CONTENT,
        PR3_MESSAGE,
    );
    fixture.local.reference(&format!("{REF_PREFIX}{PR3_BRANCH}"), pr3_tip, true, REF_LOG).unwrap();
    let pr4_tip =
        commit_file(&fixture.local, pr3_tip, TRACKED_FILE, FULL_REBASE_PR4_CONTENT, PR4_MESSAGE);
    fixture.local.reference(&format!("{REF_PREFIX}{PR4_BRANCH}"), pr4_tip, true, REF_LOG).unwrap();

    let stack = Stack {
        id: StackId::new(FULLY_REBASED_STACK_ID.to_string()),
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

fn ancestor_fork_conflict_fixture(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let start = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let fork = commit_file(&fixture.local, start, TRACKED_FILE, ROOT_CONTENT, ROOT_MESSAGE);
    let branch_tip = commit_file(&fixture.local, fork, TRACKED_FILE, BRANCH_CONTENT, PR3_MESSAGE);
    let trunk_tip = commit_file(&fixture.local, fork, TRACKED_FILE, TRUNK_CONTENT, TRUNK_MESSAGE);
    fixture.local.reference(MAIN_REF, trunk_tip, true, REF_LOG).unwrap();
    fixture
        .local
        .reference(&format!("{REF_PREFIX}{PR3_BRANCH}"), branch_tip, true, REF_LOG)
        .unwrap();

    let stack = Stack {
        id: StackId::new(SYNTHETIC_STACK_ID.to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![StackNode {
            branch_name: PR3_BRANCH.to_string(),
            tip_oid: branch_tip.to_string(),
            provider_binding: None,
        }],
        edges: vec![StackEdge {
            child_branch: PR3_BRANCH.to_string(),
            parent_branch: MAIN_BRANCH.to_string(),
            fork_oid: fork.to_string(),
            primary: true,
        }],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    let ancestry = StackRepository::open(path, STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    let originals = vec![(PR3_BRANCH.to_string(), branch_tip)];
    Scenario {
        fixture,
        validated,
        originals,
        trunk: trunk_tip,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    }
}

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

fn expected_join_rewrite(
    repo: &Repository,
    primary: Oid,
    secondary: Oid,
    original_join: Oid,
) -> Oid {
    let original = repo.find_commit(original_join).unwrap();
    let primary_commit = repo.find_commit(primary).unwrap();
    let secondary_commit = repo.find_commit(secondary).unwrap();
    let mut index = repo.merge_commits(&primary_commit, &secondary_commit, None).unwrap();
    assert!(!index.has_conflicts());
    let tree_oid = index.write_tree_to(repo).unwrap();
    let tree = repo.find_tree(tree_oid).unwrap();
    let message = original.message_raw().unwrap();
    let author = original.author();
    let committer = original.committer();
    repo.commit(None, &author, &committer, message, &tree, &[&primary_commit, &secondary_commit])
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

fn external_join_scenario(name: &str, join: fn(&Repository, Oid, Oid, &str) -> Oid) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let a = branch_commit(&fixture.local, BRANCH_A, base);
    let side = branch_commit(&fixture.local, BRANCH_SIDE, base);
    let joined = join(&fixture.local, a, side, JOIN_MESSAGE);
    let b = branch_commit(&fixture.local, BRANCH_B, joined);
    let stack = Stack {
        id: StackId::new(EXTERNAL_JOIN_STACK_ID.to_string()),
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
        ],
        edges: vec![
            stack_edge(BRANCH_A, MAIN_BRANCH, base, true),
            stack_edge(BRANCH_B, BRANCH_A, a, true),
        ],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    let ancestry = StackRepository::open(path, STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    let originals = vec![(BRANCH_A.to_string(), a), (BRANCH_B.to_string(), b)];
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

fn blocked_join_scenario(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let a = branch_commit(&fixture.local, BRANCH_A, base);
    let b = branch_commit(&fixture.local, BRANCH_B, a);
    let c = branch_file_commit(&fixture.local, BRANCH_C, a, TRACKED_FILE, SECOND_CONTENT);
    let d = join_commit(&fixture.local, b, c, JOIN_MESSAGE);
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

fn stack_descendants(scenario: &Scenario, root: &str) -> Vec<String> {
    let ordered = ordered_branches(scenario);
    let edges = &scenario.validated.stack().edges;
    let mut reached = vec![root.to_string()];
    loop {
        let mut grown = Vec::new();
        for branch_name in &ordered {
            if reached.contains(branch_name) {
                continue;
            }
            let descends = edges.iter().any(|edge| {
                edge.child_branch == *branch_name && reached.contains(&edge.parent_branch)
            });
            if descends {
                grown.push(branch_name.clone());
            }
        }
        if grown.is_empty() {
            return reached;
        }
        reached.extend(grown);
    }
}

fn joined_sibling_conflict_scenario(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let a = branch_commit(&fixture.local, BRANCH_A, base);
    let b = branch_commit(&fixture.local, BRANCH_B, a);
    let c = branch_file_commit(&fixture.local, BRANCH_C, a, TRACKED_FILE, SECOND_CONTENT);
    let d = join_commit(&fixture.local, b, c, JOIN_MESSAGE);
    fixture.local.reference(&format!("{REF_PREFIX}{BRANCH_D}"), d, true, REF_LOG).unwrap();
    let e = branch_commit(&fixture.local, BRANCH_E, a);
    let f = branch_commit(&fixture.local, BRANCH_F, e);
    let tips =
        [(BRANCH_A, a), (BRANCH_B, b), (BRANCH_C, c), (BRANCH_D, d), (BRANCH_E, e), (BRANCH_F, f)];
    let stack = Stack {
        id: StackId::new(JOINED_SIBLING_STACK_ID.to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: tips
            .iter()
            .map(|(branch_name, oid)| StackNode {
                branch_name: branch_name.to_string(),
                tip_oid: oid.to_string(),
                provider_binding: None,
            })
            .collect(),
        edges: vec![
            stack_edge(BRANCH_A, MAIN_BRANCH, base, true),
            stack_edge(BRANCH_B, BRANCH_A, a, true),
            stack_edge(BRANCH_C, BRANCH_A, a, true),
            stack_edge(BRANCH_D, BRANCH_B, b, true),
            stack_edge(BRANCH_D, BRANCH_C, c, false),
            stack_edge(BRANCH_E, BRANCH_A, a, true),
            stack_edge(BRANCH_F, BRANCH_E, e, true),
        ],
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    };
    let path = fixture.local.workdir().unwrap().to_str().unwrap();
    let ancestry = StackRepository::open(path, STACK_ANCESTRY_MAX_COMMITS).unwrap();
    let validated = validate_stack(&stack, &ancestry).unwrap();
    assert_eq!(validated.ordered_nodes().len(), JOINED_SIBLING_BRANCHES.len());
    let originals = tips.iter().map(|(branch_name, oid)| (branch_name.to_string(), *oid)).collect();
    let trunk = advance_trunk(&fixture.local);
    Scenario {
        fixture,
        validated,
        originals,
        trunk,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    }
}

fn join_merge_gate_scenario(name: &str) -> Scenario {
    let fixture = BareRemoteFixture::new(name);
    let base = fixture.local.refname_to_id(MAIN_REF).unwrap();
    let b = branch_commit(&fixture.local, BRANCH_B, base);
    let c = branch_commit(&fixture.local, BRANCH_C, base);
    let trunk_after_merge = join_commit(&fixture.local, base, b, "merge stack/b");
    fixture.local.reference(MAIN_REF, trunk_after_merge, true, REF_LOG).unwrap();
    let d = join_commit(&fixture.local, trunk_after_merge, c, JOIN_MESSAGE);
    fixture.local.reference(&format!("{REF_PREFIX}{BRANCH_D}"), d, true, REF_LOG).unwrap();

    let stack = Stack {
        id: StackId::new(DIAMOND_STACK_ID.to_string()),
        repository_identity: REPOSITORY_IDENTITY.to_string(),
        trunk_branch: MAIN_BRANCH.to_string(),
        display_name: None,
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes: vec![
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
                child_branch: BRANCH_B.to_string(),
                parent_branch: MAIN_BRANCH.to_string(),
                fork_oid: base.to_string(),
                primary: true,
            },
            StackEdge {
                child_branch: BRANCH_C.to_string(),
                parent_branch: MAIN_BRANCH.to_string(),
                fork_oid: base.to_string(),
                primary: true,
            },
            StackEdge {
                child_branch: BRANCH_D.to_string(),
                parent_branch: MAIN_BRANCH.to_string(),
                fork_oid: trunk_after_merge.to_string(),
                primary: true,
            },
            StackEdge {
                child_branch: BRANCH_D.to_string(),
                parent_branch: BRANCH_B.to_string(),
                fork_oid: b.to_string(),
                primary: false,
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
    let originals =
        vec![(BRANCH_B.to_string(), b), (BRANCH_C.to_string(), c), (BRANCH_D.to_string(), d)];
    Scenario {
        fixture,
        validated,
        originals,
        trunk: trunk_after_merge,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    }
}

fn lca_of_fork_and_trunk(scenario: &Scenario) -> Oid {
    let repo = scenario.repo();
    let fork = parent_of(repo, scenario.original(PR3_BRANCH));
    repo.merge_base(fork, scenario.trunk).unwrap()
}

fn lca_merge_conflicts(scenario: &Scenario) -> bool {
    let repo = scenario.repo();
    let pr3_original = repo.find_commit(scenario.original(PR3_BRANCH)).unwrap();
    let split = repo.find_commit(lca_of_fork_and_trunk(scenario)).unwrap();
    let ancestor = split.tree().unwrap();
    let ours = repo.find_commit(scenario.trunk).unwrap().tree().unwrap();
    let theirs = pr3_original.tree().unwrap();
    let index = repo.merge_trees(&ancestor, &ours, &theirs, None).unwrap();
    index.has_conflicts()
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
fn tree_preview_rewrites_both_siblings_onto_the_restacked_parent() {
    let scenario = scenario("restack-tree-preview", &LINEAR_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        branch_commit(repo, BRANCH_B, a);
        branch_commit(repo, BRANCH_C, a);
    });

    let preview = scenario.preview();

    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    assert!(preview.nodes.iter().all(|node| node.verdict == StackNodePreviewVerdict::Clean));
    let a_expected = expected_rewrite(scenario.repo(), scenario.trunk, scenario.original(BRANCH_A));
    let b_expected = expected_rewrite(scenario.repo(), a_expected, scenario.original(BRANCH_B));
    let c_expected = expected_rewrite(scenario.repo(), a_expected, scenario.original(BRANCH_C));
    assert_eq!(proposed(&preview, BRANCH_A), a_expected);
    assert_eq!(proposed(&preview, BRANCH_B), b_expected);
    assert_eq!(proposed(&preview, BRANCH_C), c_expected);
    scenario.assert_refs_at_originals();
}

#[test]
pub(super) fn apply_moves_every_linear_ref_and_refreshes_a_clean_checkout() {
    let scenario = linear_scenario("restack-linear-apply");
    let linked = link_worktree(&scenario, BRANCH_C);
    let preview = scenario.preview();
    let root = scenario.pause_root();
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
    let root = scenario.pause_root();
    let mut journal = RecordingJournal::default();

    let error = apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap_err();

    external_tips::assert_refresh_required(error, BRANCH_B);
    assert!(journal.operation.is_none());
    assert_eq!(tip(scenario.repo(), BRANCH_A), scenario.original(BRANCH_A));
    assert_eq!(tip(scenario.repo(), BRANCH_C), scenario.original(BRANCH_C));
    assert_eq!(tip(scenario.repo(), BRANCH_B), moved);
    assert_no_restack_residue(&scenario, &[]);
}

#[test]
fn apply_refuses_a_dirty_checked_out_branch() {
    let scenario = linear_scenario("restack-dirty");
    let linked = link_worktree(&scenario, BRANCH_A);
    std::fs::write(linked.workdir().unwrap().join(UNTRACKED_FILE), BRANCH_CONTENT).unwrap();
    let preview = scenario.preview();
    let root = scenario.pause_root();
    let mut journal = RecordingJournal::default();

    let error = apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap_err();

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
fn conflict_pauses_only_its_subtree_while_the_sibling_completes() {
    let scenario = conflicted_tree_scenario("restack-pause");
    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(verdict(&preview, BRANCH_A), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_B), StackNodePreviewVerdict::NeedsResolution);
    assert_eq!(verdict(&preview, BRANCH_C), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_D), StackNodePreviewVerdict::BlockedByUpstreamConflict);
    let mut journal = RecordingJournal::default();

    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), 1);
    let pause = &pauses[0];
    assert_eq!(pause.branch_name, BRANCH_B);
    assert_eq!(pause.conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(pause.blocked_descendants, vec![BRANCH_D.to_string()]);
    assert!(Path::new(&pause.worktree_path).starts_with(scenario.pause_root()));
    let conflicted = std::fs::read_to_string(Path::new(&pause.worktree_path).join(TRACKED_FILE));
    assert!(conflicted.unwrap().contains(CONFLICT_MARKER));
    assert_eq!(journal.operation.as_ref(), Some(&operation));
    assert_eq!(tip(scenario.repo(), BRANCH_A), proposed(&preview, BRANCH_A));
    assert_eq!(tip(scenario.repo(), BRANCH_C), proposed(&preview, BRANCH_C));
    assert_eq!(
        parent_of(scenario.repo(), tip(scenario.repo(), BRANCH_C)),
        tip(scenario.repo(), BRANCH_A)
    );
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    assert_eq!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));
    let backups: Vec<String> = all_ref_names(scenario.repo())
        .into_iter()
        .filter(|name| name.starts_with(STACK_RESTACK_BACKUP_REF_PREFIX))
        .collect();
    assert_eq!(backups.len(), scenario.validated.ordered_nodes().len());
    let rewritten =
        preview.affected_refs.iter().filter(|entry| entry.proposed_oid.is_some()).count();
    assert_eq!(operation.steps.len(), rewritten);
    assert!(operation.steps.iter().all(|step| step.state == StackStepState::Applied));
    assert_eq!(preview.affected_refs.len(), scenario.validated.ordered_nodes().len());
    for held in [BRANCH_B, BRANCH_D] {
        let ref_name = format!("{REF_PREFIX}{held}");
        let entry = preview.affected_refs.iter().find(|entry| entry.ref_name == ref_name);
        let entry = entry.expect("a held branch must be listed as affected");
        assert_eq!(entry.current_oid, scenario.original(held).to_string());
        if held == BRANCH_B {
            assert_eq!(entry.proposed_oid, None);
        } else {
            assert_eq!(entry.proposed_oid, Some(proposed(&preview, held).to_string()));
        }
    }
}

#[test]
fn paused_linear_descendant_ref_stays_at_its_original_tip_until_completion() {
    let scenario = conflicted_linear_scenario("restack-linear-provisional-ref");
    let preview = scenario.preview();
    assert_eq!(scenario.validated.ordered_nodes().len(), LINEAR_BRANCHES.len());
    let mut journal = RecordingJournal::default();

    let operation = apply_conflicted(&scenario, &mut journal);

    assert_eq!(paused(&operation).len(), ONE_PAUSE);
    assert_eq!(paused(&operation)[0].blocked_descendants, vec![BRANCH_C.to_string()]);
    assert_eq!(tip(scenario.repo(), BRANCH_C), scenario.original(BRANCH_C));
    let provisional_ref =
        format!("{STACK_RESTACK_PROVISIONAL_REF_PREFIX}{OPERATION_ID}/{BRANCH_C}");
    assert_eq!(
        scenario.repo().refname_to_id(&provisional_ref).unwrap(),
        proposed(&preview, BRANCH_C)
    );
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(
        parent_of(scenario.repo(), tip(scenario.repo(), BRANCH_C)),
        tip(scenario.repo(), BRANCH_B)
    );
    assert_eq!(
        file_at(scenario.repo(), tip(scenario.repo(), BRANCH_C), TRACKED_FILE),
        RESOLVED_CONTENT
    );
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn paused_tree_descendant_ref_stays_at_its_original_tip_and_abort_preserves_it() {
    let scenario = conflicted_tree_scenario("restack-tree-provisional-ref");
    let preview = scenario.preview();
    assert_eq!(scenario.validated.ordered_nodes().len(), TREE_BRANCHES.len());
    let mut journal = RecordingJournal::default();

    let operation = apply_conflicted(&scenario, &mut journal);

    assert_eq!(paused(&operation).len(), ONE_PAUSE);
    assert_eq!(paused(&operation)[0].blocked_descendants, vec![BRANCH_D.to_string()]);
    assert_eq!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));
    let provisional_ref =
        format!("{STACK_RESTACK_PROVISIONAL_REF_PREFIX}{OPERATION_ID}/{BRANCH_D}");
    assert_eq!(
        scenario.repo().refname_to_id(&provisional_ref).unwrap(),
        proposed(&preview, BRANCH_D)
    );
    let aborted = run_abort(&scenario, &operation, &mut journal).unwrap();
    assert_eq!(aborted.state, StackOperationState::Aborted);
    scenario.assert_refs_at_originals();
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
fn conflicted_diamond_carries_its_independent_arm_and_waits_to_rebuild_the_join() {
    let scenario = conflicted_diamond_carry_scenario("restack-carry-diamond");
    let population = scenario.validated.ordered_nodes().len();
    assert_eq!(population, CARRY_BRANCHES.len());
    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), population);
    assert_eq!(verdict(&preview, BRANCH_B), StackNodePreviewVerdict::NeedsResolution);
    assert_eq!(verdict(&preview, BRANCH_C), StackNodePreviewVerdict::BlockedByUpstreamConflict);
    assert_eq!(verdict(&preview, BRANCH_D), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_E), StackNodePreviewVerdict::BlockedByUpstreamConflict);
    let c_ref = format!("{REF_PREFIX}{BRANCH_C}");
    let c_affected = preview.affected_refs.iter().find(|entry| entry.ref_name == c_ref).unwrap();
    assert!(c_affected.proposed_oid.is_some());
    let mut journal = RecordingJournal::default();

    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].branch_name, BRANCH_B);
    assert_eq!(pauses[0].blocked_descendants, vec![BRANCH_C.to_string(), BRANCH_E.to_string()]);
    let repo = scenario.repo();
    assert_eq!(tip(repo, BRANCH_C), scenario.original(BRANCH_C));
    assert!(file_at(repo, proposed(&preview, BRANCH_C), TRACKED_FILE).contains(CONFLICT_MARKER));
    assert_eq!(tip(repo, BRANCH_D), proposed(&preview, BRANCH_D));
    assert_eq!(tip(repo, BRANCH_E), scenario.original(BRANCH_E));

    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(file_at(repo, tip(repo, BRANCH_C), TRACKED_FILE), RESOLVED_CONTENT);
    let join = repo.find_commit(tip(repo, BRANCH_E)).unwrap();
    assert_eq!(join.parent_count(), JOIN_PARENT_COUNT);
    assert_eq!(join.parent_id(FIRST_PARENT_INDEX).unwrap(), tip(repo, BRANCH_C));
    assert_eq!(join.parent_id(SECOND_PARENT_INDEX).unwrap(), tip(repo, BRANCH_D));
    assert_eq!(file_at(repo, join.id(), TRACKED_FILE), RESOLVED_CONTENT);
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
    let root = scenario.pause_root();

    let unfinished = continue_restack(
        scenario.context(&root),
        &scenario.validated,
        &operation,
        BRANCH_B,
        &mut journal,
    )
    .unwrap_err();
    assert_eq!(
        stack_rejection(unfinished),
        StackRejection::RestackResolutionUnfinished {
            branch_name: BRANCH_B.to_string(),
            conflicted_paths: vec![TRACKED_FILE.to_string()],
        }
    );
    let not_paused = continue_restack(
        scenario.context(&root),
        &scenario.validated,
        &operation,
        BRANCH_C,
        &mut journal,
    )
    .unwrap_err();
    assert_eq!(
        stack_rejection(not_paused),
        StackRejection::RestackNodeNotPaused { branch_name: BRANCH_C.to_string() }
    );

    assert_eq!(resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT), pause_path);

    let completed = continue_restack(
        scenario.context(&root),
        &scenario.validated,
        &operation,
        BRANCH_B,
        &mut journal,
    )
    .unwrap();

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
fn a_pruned_recorded_tree_returns_to_normal_conflict_handling() {
    let scenario = conflicted_tree_scenario("restack-pruned-resolution");
    let mut journal = RecordingJournal::default();
    let first = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&first, BRANCH_B, RESOLVED_CONTENT);
    run_continue(&scenario, &first, BRANCH_B, &mut journal).unwrap();
    assert_eq!(journal.resolutions.len(), 1);
    let recorded_tree = *journal.resolutions.values().next().unwrap();
    assert!(!scenario.originals.is_empty());
    for (branch_name, original) in &scenario.originals {
        scenario
            .repo()
            .reference(&format!("{REF_PREFIX}{branch_name}"), *original, true, REF_LOG)
            .unwrap();
    }
    let expire = Command::new("git")
        .args([
            "-C",
            scenario.repo_path(),
            "reflog",
            "expire",
            "--expire=now",
            "--expire-unreachable=now",
            "--all",
        ])
        .status()
        .unwrap();
    assert!(expire.success());
    let gc = Command::new("git")
        .args(["-C", scenario.repo_path(), "gc", "--prune=now"])
        .status()
        .unwrap();
    assert!(gc.success());
    assert!(Repository::open(scenario.repo_path()).unwrap().find_tree(recorded_tree).is_err());
    journal.operation = None;
    let second = apply_restack(
        scenario.context(&scenario.pause_root()),
        &StackOperationId::new(SECOND_RESTACK_OPERATION_ID.to_string()),
        &scenario.validated,
        &scenario.preview(),
        &(),
        &mut journal,
    )
    .unwrap();
    let pause = paused(&second).iter().find(|pause| pause.branch_name == BRANCH_B).unwrap();
    assert_eq!(pause.conflicted_paths, vec![TRACKED_FILE.to_string()]);
    resolve_pause(&second, BRANCH_B, RESOLVED_CONTENT);
    assert_eq!(
        run_continue(&scenario, &second, BRANCH_B, &mut journal).unwrap().state,
        StackOperationState::Completed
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
fn later_conflicts_on_a_branch_reuse_their_recorded_resolutions() {
    let scenario = multi_commit_scenario("restack-recorded-repause");
    let mut journal = RecordingJournal::default();
    let first = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&first, BRANCH_B, RESOLVED_CONTENT);
    let repaused = run_continue(&scenario, &first, BRANCH_B, &mut journal).unwrap();
    resolve_pause(&repaused, BRANCH_B, SECOND_CONTENT);
    assert_eq!(
        run_continue(&scenario, &repaused, BRANCH_B, &mut journal).unwrap().state,
        StackOperationState::Completed
    );
    assert_eq!(journal.resolutions.len(), 2);
    let second = repeat_original_restack(&scenario, &mut journal);
    let first_pause = paused(&second).iter().find(|pause| pause.branch_name == BRANCH_B).unwrap();
    assert!(first_pause.conflicted_paths.is_empty());
    let next = run_continue(&scenario, &second, BRANCH_B, &mut journal).unwrap();
    let next_pause = paused(&next).iter().find(|pause| pause.branch_name == BRANCH_B).unwrap();
    assert!(next_pause.conflicted_paths.is_empty());
    assert_eq!(
        std::fs::read_to_string(Path::new(&next_pause.worktree_path).join(TRACKED_FILE)).unwrap(),
        SECOND_CONTENT
    );
    assert_eq!(
        run_continue(&scenario, &next, BRANCH_B, &mut journal).unwrap().state,
        StackOperationState::Completed
    );
}

#[test]
fn malformed_recorded_tree_id_is_rejected_before_materializing_a_pause() {
    let scenario = conflicted_tree_scenario("restack-malformed-resolution");
    let mut journal = RecordingJournal {
        malformed_resolution: Some("abcd".to_string()),
        ..RecordingJournal::default()
    };
    assert!(matches!(apply_with(&scenario, &(), &mut journal), Err(Error::Validation { .. })));
}

#[test]
fn a_recorded_join_resolution_prefills_the_same_merge_on_a_later_restack() {
    let scenario = diamond_join_conflict_scenario("restack-recorded-join-resolution");
    let mut journal = RecordingJournal::default();
    let first = apply_conflicted(&scenario, &mut journal);
    assert!(!paused(&first).is_empty());
    assert_eq!(paused(&first)[0].branch_name, BRANCH_D);
    resolve_pause_file(&first, BRANCH_D, JOIN_FILE, RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &first, BRANCH_D, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert!(!journal.resolutions.is_empty(), "the join resolution must be recorded");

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
    let cached_pause = paused(&second).iter().find(|pause| pause.branch_name == BRANCH_D).unwrap();
    assert!(cached_pause.conflicted_paths.is_empty());
    let isolated = Repository::open(&cached_pause.worktree_path).unwrap();
    assert!(!isolated.index().unwrap().has_conflicts());
    assert_eq!(
        std::fs::read_to_string(Path::new(&cached_pause.worktree_path).join(JOIN_FILE)).unwrap(),
        RESOLVED_CONTENT
    );

    let resumed = run_continue(&scenario, &second, BRANCH_D, &mut journal).unwrap();
    assert_eq!(resumed.state, StackOperationState::Completed);
    assert_eq!(
        file_at(scenario.repo(), tip(scenario.repo(), BRANCH_D), JOIN_FILE),
        RESOLVED_CONTENT
    );
}

#[test]
fn skip_leaves_the_conflicted_subtree_in_place_and_completes() {
    let scenario = conflicted_tree_scenario("restack-skip");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let root = scenario.pause_root();

    let completed = skip_restack_node(
        scenario.context(&root),
        &scenario.validated,
        &operation,
        BRANCH_B,
        &mut journal,
    )
    .unwrap();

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
    let root = scenario.pause_root();

    let aborted =
        abort_restack(scenario.context(&root), &scenario.validated, &operation, &mut journal)
            .unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    assert_eq!(journal.operation.as_ref(), Some(&aborted));
    assert_eq!(aborted.steps.len(), applied);
    assert!(aborted.steps.iter().all(|step| step.state == StackStepState::RolledBack));
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);

    let finished = continue_restack(
        scenario.context(&root),
        &scenario.validated,
        &aborted,
        BRANCH_B,
        &mut journal,
    )
    .unwrap_err();
    assert_eq!(
        stack_rejection(finished),
        StackRejection::RestackOperationFinished { operation_id: OPERATION_ID.to_string() }
    );
}

// see NGG-500: abort journals Aborted before cleanup, so a cleanup that cannot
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

// see NGG-500: a crash before the abort journal write leaves the operation
// paused with its backups, so the retry rolls back from the recorded state.
#[test]
fn an_abort_interrupted_before_its_journal_write_retries_to_a_clean_abort() {
    let scenario = conflicted_tree_scenario("restack-abort-journal-fault");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert!(!applied_steps(&operation).is_empty());
    let pauses = paused(&operation);
    assert!(!pauses.is_empty());
    let backups = restack_backups(scenario.repo());
    assert!(!backups.is_empty());
    journal.fault = Some(Fault::StepState);

    assert_injected(run_abort(&scenario, &operation, &mut journal).unwrap_err());

    let recorded = journal.recorded().clone();
    assert!(matches!(recorded.state, StackOperationState::Paused { .. }));
    assert_eq!(recorded.steps, operation.steps);
    scenario.assert_refs_at_originals();
    assert_eq!(restack_backups(scenario.repo()), backups);
    assert!(pauses.iter().all(|pause| Path::new(&pause.worktree_path).exists()));

    let aborted = run_abort(&scenario, &recorded, &mut journal).unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    assert_eq!(journal.operation.as_ref(), Some(&aborted));
    assert!(aborted.steps.iter().all(|step| step.state == StackStepState::RolledBack));
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
}

// see NGG-500: an abort already journaled only clears what cleanup left.
#[test]
fn aborting_an_aborted_operation_clears_residue_without_journal_writes() {
    let scenario = conflicted_tree_scenario("restack-abort-residue");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    for (branch_name, _) in &scenario.originals {
        revert_ref(&scenario, branch_name);
    }
    let mut aborted = operation.clone();
    aborted.state = StackOperationState::Aborted;
    for step in &mut aborted.steps {
        step.state = StackStepState::RolledBack;
    }
    assert!(!aborted.steps.is_empty());
    assert!(!restack_backups(scenario.repo()).is_empty());
    let pauses = paused(&operation);
    assert!(!pauses.is_empty());
    assert!(pauses.iter().all(|pause| Path::new(&pause.worktree_path).exists()));
    let journaled = journal.transitions.len();

    let cleared = run_abort(&scenario, &aborted, &mut journal).unwrap();

    assert_eq!(cleared, aborted);
    assert_eq!(journal.transitions.len(), journaled);
    assert!(matches!(journal.recorded().state, StackOperationState::Paused { .. }));
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
}

// see NGG-500: an older abort deleted backups before journaling; with every
// branch already restored the retry must still reach Aborted.
#[test]
fn abort_completes_when_an_earlier_abort_restored_refs_and_deleted_backups() {
    let scenario = conflicted_tree_scenario("restack-abort-legacy-wedge");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert!(!applied_steps(&operation).is_empty());
    for (branch_name, _) in &scenario.originals {
        revert_ref(&scenario, branch_name);
    }
    let backups = restack_backups(scenario.repo());
    assert!(!backups.is_empty());
    for backup in &backups {
        scenario.repo().find_reference(backup).unwrap().delete().unwrap();
    }
    assert!(restack_backups(scenario.repo()).is_empty());

    let aborted = run_abort(&scenario, &operation, &mut journal).unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    assert_eq!(journal.operation.as_ref(), Some(&aborted));
    assert!(aborted.steps.iter().all(|step| step.state == StackStepState::RolledBack));
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
}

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
    let root = scenario.pause_root();
    let mut journal = RecordingJournal { fault: Some(Fault::StepState), ..Default::default() };

    let error = apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap_err();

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
fn a_failed_completion_write_can_complete_through_the_recovery_action() {
    let scenario = conflicted_tree_scenario("restack-completion-fault");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    journal.fault = Some(Fault::Completion);

    let error = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap_err();

    assert_injected(error);
    assert!(matches!(journal.recorded().state, StackOperationState::Failed { .. }));
    assert_eq!(journal.transitions.len(), 4);
    assert_eq!(journal.transitions[2], StackOperationState::Running);
    let repo = scenario.repo();
    assert_eq!(parent_of(repo, tip(repo, BRANCH_B)), tip(repo, BRANCH_A));
    assert_eq!(parent_of(repo, tip(repo, BRANCH_D)), tip(repo, BRANCH_B));
    let recorded = restore_points(repo);
    assert!(
        recorded.contains(&restore_name(BRANCH_B)),
        "a failed completion keeps the restore point: {recorded:?}"
    );
    assert!(
        recorded.contains(&restore_name(BRANCH_D)),
        "a failed completion keeps the restore point: {recorded:?}"
    );
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);

    let failed = journal.recorded().clone();
    let completed = run_abort(&scenario, &failed, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.recorded().state, StackOperationState::Completed);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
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
fn a_crash_after_ref_cleanup_can_write_the_missing_completion() {
    let scenario = conflicted_tree_scenario("restack-completion-crash");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    journal.fault = Some(Fault::CompletionCrash);

    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_continue(&scenario, &operation, BRANCH_B, &mut journal)
    }));
    assert!(crash.is_err());
    let unjournaled = journal.recorded().clone();
    assert_eq!(unjournaled.state, StackOperationState::Running);
    let restore_refs = restore_points(scenario.repo());
    assert!(!restore_refs.is_empty());
    assert_eq!(restore_refs.len(), scenario.validated.ordered_nodes().len());
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);

    let completed = run_continue(&scenario, &unjournaled, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.recorded().state, StackOperationState::Completed);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_crash_after_drop_flip_recovers_without_duplicate_rows() {
    let scenario = conflicted_tree_scenario("restack-drop-flip-crash");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    journal.dropped.push(seeded_drop(BRANCH_A));
    assert_eq!(journal.dropped.len(), 1);
    assert!(journal.listed_drops().is_empty());
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    journal.fault = Some(Fault::CompletionCrash);

    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_continue(&scenario, &operation, BRANCH_B, &mut journal)
    }));
    assert!(crash.is_err());
    assert_eq!(journal.recorded().state, StackOperationState::Running);
    assert_eq!(journal.drop_commit_calls, 1);
    assert_eq!(journal.dropped.len(), 1);
    assert!(journal.listed_drops().is_empty());

    let interrupted = journal.recorded().clone();
    let completed = run_continue(&scenario, &interrupted, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.drop_commit_calls, 2);
    assert_eq!(journal.dropped.len(), 1);
    assert_eq!(journal.listed_drops().len(), 1);
}

#[test]
fn completed_write_failure_preserves_committed_drops_for_recovery() {
    let scenario = conflicted_tree_scenario("restack-drop-completion-write-failure");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    journal.dropped.push(seeded_drop(BRANCH_A));
    assert_eq!(journal.dropped.len(), 1);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    journal.fault = Some(Fault::Completion);

    assert_injected(run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap_err());
    assert_eq!(journal.drop_commit_calls, 1);
    assert_eq!(journal.dropped.len(), 1);
    assert!(journal.listed_drops().is_empty());
    assert!(matches!(journal.recorded().state, StackOperationState::Failed { .. }));

    let failed = journal.recorded().clone();
    let completed = run_continue(&scenario, &failed, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.dropped.len(), 1);
    assert_eq!(journal.listed_drops().len(), 1);
}

#[test]
fn completed_restack_repairs_pending_drop_rows() {
    let scenario = conflicted_tree_scenario("restack-completed-pending-drops");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    journal.dropped.push(seeded_drop(BRANCH_A));
    assert_eq!(journal.dropped.len(), 1);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);

    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.listed_drops().len(), 1);
    journal.committed_drop_count = 0;
    assert!(journal.listed_drops().is_empty());

    let repaired = run_continue(&scenario, &completed, BRANCH_B, &mut journal).unwrap();
    assert_eq!(repaired.state, StackOperationState::Completed);
    assert_eq!(journal.recorded().state, StackOperationState::Completed);
    assert_eq!(journal.dropped.len(), 1);
    assert_eq!(journal.listed_drops().len(), 1);
}

#[test]
fn a_partial_backup_cleanup_can_finish_from_restore_points() {
    let scenario = conflicted_tree_scenario("restack-partial-backup-cleanup");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    journal.fault = Some(Fault::CompletionCrash);

    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_continue(&scenario, &operation, BRANCH_B, &mut journal)
    }));
    assert!(crash.is_err());
    let unjournaled = journal.recorded().clone();
    assert_eq!(unjournaled.state, StackOperationState::Running);
    assert!(scenario.validated.ordered_nodes().len() > 1);
    scenario
        .repo()
        .reference(&backup_name(BRANCH_B), scenario.original(BRANCH_B), false, REF_LOG)
        .unwrap();
    assert_eq!(restack_backups(scenario.repo()).len(), 1);

    let completed = run_continue(&scenario, &unjournaled, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_crash_after_cleanup_while_paused_recovers_through_running() {
    let scenario = conflicted_tree_scenario("restack-paused-completion-crash");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    journal.fault = Some(Fault::LeavePauseCrash);

    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_continue(&scenario, &operation, BRANCH_B, &mut journal)
    }));
    assert!(crash.is_err());
    let unjournaled = journal.recorded().clone();
    assert!(matches!(unjournaled.state, StackOperationState::Paused { .. }));
    assert!(!scenario.validated.ordered_nodes().is_empty());
    assert_eq!(restore_points(scenario.repo()).len(), scenario.validated.ordered_nodes().len());
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);

    let completed = run_continue(&scenario, &unjournaled, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.transitions[journal.transitions.len() - 2], StackOperationState::Running);
    assert_eq!(journal.recorded().state, StackOperationState::Completed);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_repause_journal_crash_leaves_the_intent_armed_for_a_refreshed_retry() {
    let scenario = multi_commit_scenario("restack-repause-journal-crash");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    journal.fault = Some(Fault::RepauseCrash);

    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_continue(&scenario, &operation, BRANCH_B, &mut journal)
    }));
    assert!(crash.is_err());

    // see NGG-500: the journal write for this repause never committed, so
    // the intent the halt armed must still be sitting there, untouched.
    let unjournaled = journal.recorded().clone();
    assert_eq!(unjournaled.state, StackOperationState::Running);
    assert!(site_tip(&scenario, STACK_RESTACK_REPAUSE_BASE_REF_PREFIX).is_some());
    assert!(site_tip(&scenario, STACK_RESTACK_REPAUSE_PICK_REF_PREFIX).is_some());
    assert!(site_tip(&scenario, STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX).is_some());

    let recovered = run_continue(&scenario, &unjournaled, BRANCH_B, &mut journal).unwrap();
    assert_eq!(paused(&recovered).len(), ONE_PAUSE);
    assert_eq!(
        paused(&recovered)[0].conflicted_paths,
        vec![TRACKED_FILE.to_string()],
        "the retry must re-read fresh conflict details, not stale ones"
    );
    assert_eq!(journal.recorded().state, recovered.state);
    assert_no_repause_intent(&scenario);
}

#[test]
fn a_cancelled_pause_survives_a_lost_pause_journal_write() {
    let scenario = scenario("restack-cancelled-journal-crash", &CARRY_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        branch_file_commit(repo, BRANCH_B, a, TRACKED_FILE, BRANCH_CONTENT);
        let c = branch_commit(repo, BRANCH_C, a);
        branch_commit(repo, BRANCH_D, c);
        branch_commit(repo, BRANCH_E, a);
    });
    let ordered = ordered_branches(&scenario);
    let cancelled_index = ordered.iter().position(|branch| branch == BRANCH_C).unwrap();
    let conflict_index = ordered.iter().position(|branch| branch == BRANCH_B).unwrap();
    assert!(cancelled_index > conflict_index);
    let owed = ordered[cancelled_index + 1..].to_vec();
    assert!(!owed.is_empty());
    let mut journal = RecordingJournal::default();
    let operation = cancelled_operation(&scenario, cancelled_index, &mut journal);
    let pauses = paused(&operation);
    assert_eq!(pauses.len(), 2);
    assert!(pauses.iter().any(|pause| pause.branch_name == BRANCH_B));
    assert!(pauses.iter().any(|pause| {
        pause.branch_name == BRANCH_C
            && pause.reason == StackPauseReason::Cancelled
            && pause.blocked_descendants == owed
    }));
    let marker = format!("{STACK_RESTACK_CANCELLED_REF_PREFIX}{OPERATION_ID}/{BRANCH_C}");
    assert_eq!(scenario.repo().refname_to_id(&marker).unwrap(), scenario.original(BRANCH_C));
    journal.fault = Some(Fault::RepauseCrash);

    let crash = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        run_skip(&scenario, &operation, BRANCH_B, &mut journal)
    }));

    assert!(crash.is_err());
    let unjournaled = journal.recorded().clone();
    assert_eq!(unjournaled.state, StackOperationState::Running);
    assert_eq!(scenario.repo().refname_to_id(&marker).unwrap(), scenario.original(BRANCH_C));
    let settled_e_steps =
        unjournaled.steps.iter().filter(|step| step.branch_name == BRANCH_E).count();
    assert!(settled_e_steps > 0);
    let completed = run_continue(&scenario, &unjournaled, BRANCH_C, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(
        completed.steps.iter().filter(|step| step.branch_name == BRANCH_E).count(),
        settled_e_steps
    );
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
fn abort_after_continue_preserves_a_descendant_while_a_sibling_stays_paused() {
    let scenario = sibling_conflicts_scenario("restack-abort-after-continue");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let paused_branches: Vec<&str> =
        paused(&operation).iter().map(|pause| pause.branch_name.as_str()).collect();
    assert_eq!(paused_branches, vec![BRANCH_B, BRANCH_C]);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);

    let partial = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    let remaining: Vec<&str> =
        paused(&partial).iter().map(|pause| pause.branch_name.as_str()).collect();
    assert_eq!(remaining, vec![BRANCH_C]);
    let repo = scenario.repo();
    assert_eq!(tip(repo, BRANCH_D), scenario.original(BRANCH_D));
    let provisional_ref =
        format!("{STACK_RESTACK_PROVISIONAL_REF_PREFIX}{OPERATION_ID}/{BRANCH_D}");
    let staged = repo.refname_to_id(&provisional_ref).unwrap();
    assert_eq!(parent_of(repo, staged), tip(repo, BRANCH_B));

    let aborted = run_abort(&scenario, &partial, &mut journal).unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    assert!(aborted.steps.len() >= TREE_BRANCHES.len() - 1);
    assert!(aborted.steps.iter().all(|step| step.state == StackStepState::RolledBack));
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
}

#[test]
fn a_resolved_descendant_waits_for_the_final_sibling_pause() {
    let scenario = sibling_conflicts_scenario("restack-sibling-provisional-ref");
    assert_eq!(scenario.validated.ordered_nodes().len(), TREE_BRANCHES.len());
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused(&operation).len(), [BRANCH_B, BRANCH_C].len());
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);

    let partial = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    assert_eq!(paused(&partial).len(), ONE_PAUSE);
    assert_eq!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));
    let provisional_ref =
        format!("{STACK_RESTACK_PROVISIONAL_REF_PREFIX}{OPERATION_ID}/{BRANCH_D}");
    let staged = scenario.repo().refname_to_id(&provisional_ref).unwrap();
    assert_eq!(parent_of(scenario.repo(), staged), tip(scenario.repo(), BRANCH_B));
    resolve_pause(&partial, BRANCH_C, SECOND_CONTENT);
    let completed = run_continue(&scenario, &partial, BRANCH_C, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(tip(scenario.repo(), BRANCH_D), staged);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn continue_re_pauses_on_a_later_commit_of_a_multi_commit_branch() {
    let scenario = scenario("restack-multi-commit", &TREE_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        let first = branch_file_commit(repo, BRANCH_B, a, TRACKED_FILE, BRANCH_CONTENT);
        let b = branch_file_commit(repo, BRANCH_B, first, TRACKED_FILE, SECOND_CONTENT);
        branch_commit(repo, BRANCH_C, a);
        branch_commit(repo, BRANCH_D, b);
    });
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

// see NGG-500: a crash after the re-pick but before the pause site refs move
// recovers into the new pause instead of committing against the old pick.
#[test]
fn continue_recovers_a_repause_after_head_moves_before_pause_refs_change() {
    picked_repause_recovers("restack-repause-head-interruption", |sites| {
        (sites.old_base, sites.old_pick)
    });
}

// see NGG-500: a pause site write torn between base and pick must not replay
// the second commit twice.
#[test]
fn a_torn_pause_site_write_recovers_without_replaying_a_commit_twice() {
    picked_repause_recovers("restack-repause-torn-site", |sites| (sites.new_base, sites.old_pick));
}

// see NGG-500: a crash after CHERRY_PICK_HEAD but before the index write must
// re-pick rather than commit the parent tree and drop the change.
#[test]
fn a_repause_interrupted_after_cherry_pick_head_re_picks_the_conflict() {
    interrupted_repick_recovers_the_conflict(
        "restack-repause-cherry-pick-head",
        PickCrash::AfterCherryPickHead,
    );
}

#[test]
fn a_repause_interrupted_before_the_pick_re_picks_from_a_clean_state() {
    interrupted_repick_recovers_the_conflict(
        "restack-repause-clean-state",
        PickCrash::BeforeCherryPickHead,
    );
}

// see NGG-500: the armed intent lets a retry finish the interrupted re-pause,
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

#[test]
fn a_descendant_conflict_after_continue_pauses_the_descendant() {
    let scenario = scenario("restack-descendant-conflict", &TREE_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        let b = branch_file_commit(repo, BRANCH_B, a, TRACKED_FILE, BRANCH_CONTENT);
        branch_commit(repo, BRANCH_C, a);
        branch_file_commit(repo, BRANCH_D, b, TRACKED_FILE, SECOND_CONTENT);
    });
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);

    let descendant = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    let pauses = paused(&descendant);
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0].branch_name, BRANCH_D);
    assert_eq!(pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert!(Path::new(&pauses[0].worktree_path).join(TRACKED_FILE).exists());
    let repo = scenario.repo();
    assert_eq!(parent_of(repo, tip(repo, BRANCH_B)), tip(repo, BRANCH_A));
    assert_eq!(tip(repo, BRANCH_D), scenario.original(BRANCH_D));

    let completed = run_skip(&scenario, &descendant, BRANCH_D, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(tip(repo, BRANCH_D), scenario.original(BRANCH_D));
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

// NGG-372: keep one unchanged line between the trunk edit and the revert.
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
    let root = scenario.pause_root();
    let operation = apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap();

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

// see NGG-403: the journal carries the tier each node resolved at, so a resumed
// operation can tell a synthetic-anchor replay from a plain cherry-pick.
#[test]
fn a_restack_journals_the_resolution_tier_every_preview_verdict_reported() {
    let scenario = synthetic_anchor_fixture(
        "restack-resolution-tier",
        TRUNK_NEAR_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    let preview = scenario.preview();
    let expected: Vec<(&str, StackResolutionTier)> = preview
        .nodes
        .iter()
        .filter_map(|node| {
            tier_for_verdict(node.verdict).map(|tier| (node.branch_name.as_str(), tier))
        })
        .collect();
    assert_eq!(
        expected.len(),
        ANCHOR_BRANCHES.len(),
        "the fixture must replay every node so the journal has a tier to record"
    );

    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    assert_eq!(applied_steps(&operation).len(), expected.len());
    for (branch_name, tier) in expected {
        assert_eq!(
            tier_of(&operation, branch_name),
            Some(tier),
            "the journalled tier must match the verdict the preview reported for {branch_name}"
        );
    }
    assert_eq!(journal.operation.as_ref(), Some(&operation));
}

// NGG-452: no fixture reached a successful tier-2 resolution, so the mapping from
// Replay's synthetic-anchor tier into the journal was only covered indirectly.
#[test]
fn a_node_a_cherry_pick_cannot_replay_resolves_through_the_synthetic_anchor() {
    let scenario = resolvable_synthetic_anchor_fixture("restack-anchor-resolves");
    let repo = scenario.repo();
    assert_eq!(scenario.validated.ordered_nodes().len(), ANCHOR_BRANCHES.len());
    assert!(tier1_direct_merge_conflicts(&scenario));
    let anchor = squash_anchor_paired_with_the_fork(&scenario);
    assert_eq!(file_at(repo, anchor, TRACKED_FILE), ANCHOR_LEAD_SQUASH_CONTENT);

    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::AutoResolved);
    assert_eq!(verdict(&preview, PR4_BRANCH), StackNodePreviewVerdict::NeedsResolution);

    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);

    assert_eq!(paused_branches(&operation), vec![PR4_BRANCH]);
    let pr3_tip = tip(repo, PR3_BRANCH);
    assert_ne!(pr3_tip, scenario.original(PR3_BRANCH));
    assert_eq!(parent_of(repo, pr3_tip), scenario.trunk);
    assert_eq!(file_at(repo, pr3_tip, TRACKED_FILE), ANCHOR_LEAD_PR3_RESULT_CONTENT);
    assert_eq!(tip(repo, PR4_BRANCH), scenario.original(PR4_BRANCH));
    assert_eq!(tier_of(&operation, PR3_BRANCH), Some(StackResolutionTier::SyntheticAnchor));
    assert_eq!(tier_of(&operation, PR3_BRANCH), tier_for_verdict(verdict(&preview, PR3_BRANCH)));
}

// NGG-452: the durable tier only earns its keep if a resumed operation still tells a
// synthetic-anchor replay from a plain cherry-pick on a node it never revisited.
#[test]
fn a_synthetic_anchor_tier_survives_a_continue_on_a_different_node() {
    let scenario = resolvable_synthetic_anchor_fixture("restack-anchor-tier-survives-continue");
    let repo = scenario.repo();
    assert_eq!(scenario.validated.ordered_nodes().len(), ANCHOR_BRANCHES.len());
    assert!(tier1_direct_merge_conflicts(&scenario));
    squash_anchor_paired_with_the_fork(&scenario);
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused_branches(&operation), vec![PR4_BRANCH]);
    assert_eq!(paused(&operation)[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(tier_of(&operation, PR3_BRANCH), Some(StackResolutionTier::SyntheticAnchor));

    resolve_pause(&operation, PR4_BRANCH, ANCHOR_LEAD_PR4_RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, PR4_BRANCH, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.operation.as_ref(), Some(&completed));
    let applied: Vec<&str> =
        applied_steps(&completed).into_iter().map(|step| step.branch_name.as_str()).collect();
    assert!(!applied.is_empty(), "the resumed operation must journal applied steps");
    assert_eq!(applied, ANCHOR_BRANCHES.to_vec());
    assert_eq!(tier_of(&completed, PR3_BRANCH), Some(StackResolutionTier::SyntheticAnchor));
    assert_eq!(tier_of(&completed, PR4_BRANCH), Some(StackResolutionTier::CherryPick));
    let pr3_tip = tip(repo, PR3_BRANCH);
    let pr4_tip = tip(repo, PR4_BRANCH);
    assert_eq!(file_at(repo, pr3_tip, TRACKED_FILE), ANCHOR_LEAD_PR3_RESULT_CONTENT);
    assert_eq!(file_at(repo, pr4_tip, TRACKED_FILE), ANCHOR_LEAD_PR4_RESOLVED_CONTENT);
    assert_eq!(parent_of(repo, pr4_tip), pr3_tip);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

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

// see NGG-409: a tier two anchor that runs past its walk bound must decline by
// name instead of disappearing into an unexplained tier three pause.
#[test]
fn a_synthetic_anchor_walk_past_its_bound_declines_and_names_the_bound() {
    let scenario = synthetic_anchor_fixture(
        "restack-anchor-bound-exceeded",
        TRUNK_TOUCHING_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    let within_bound = preview_restack(
        scenario.repo_path(),
        &scenario.validated,
        STACK_RESTACK_MAX_REPLAY_COMMITS,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap();
    assert_eq!(verdict(&within_bound, PR3_BRANCH), StackNodePreviewVerdict::NeedsResolution);

    let error = preview_restack(
        scenario.repo_path(),
        &scenario.validated,
        SMALL_ANCHOR_WALK_BOUND,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    let rendered = error.to_string();
    match stack_rejection(error) {
        StackRejection::RestackSyntheticAnchorBoundExceeded {
            branch_name,
            descendant_oid,
            max_commits,
        } => {
            assert_eq!(branch_name, PR3_BRANCH);
            assert_eq!(max_commits, SMALL_ANCHOR_WALK_BOUND);
            assert!(!descendant_oid.is_empty(), "the decline must name where the walk stopped");
        }
        other => panic!("expected a synthetic anchor bound decline: {other:?}"),
    }
    assert!(
        rendered.contains(&SMALL_ANCHOR_WALK_BOUND.to_string()),
        "'{rendered}' must state the bound it stopped at"
    );
}

// NGG-401: the graph merge base collapses to `root` once pr1+pr2 are squashed onto
// trunk, while the content-equivalent point is the squash commit itself. The preview
// must carry that collapse as a typed diagnostic rather than silently replaying against
// the stale ancestor.
#[test]
fn preview_surfaces_a_collapsed_merge_base_diagnostic_when_the_parent_was_squashed() {
    let scenario = synthetic_anchor_fixture(
        "restack-anchor-collapse-diagnostic",
        TRUNK_TOUCHING_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    let (fork, split, detection) = detection_synthetic_anchor_would_see(&scenario);
    let matched = match &detection {
        StackMergeDetection::Merged { merge_kind: StackMergeKind::Squash, matched } => matched,
        other => panic!("expected a squash merge detection: {other:?}"),
    };
    let recovered = anchor_candidate_paired_with_fork(matched, fork);
    assert_ne!(
        recovered, split,
        "the recovered anchor must differ from the collapsed graph merge base"
    );

    let preview = scenario.preview();
    assert!(!preview.nodes.is_empty(), "the preview must contain the stack's nodes");
    let pr3_collapse = node(&preview, PR3_BRANCH)
        .merge_base_collapse
        .as_ref()
        .expect("pr3's collapsed merge base must be reported");
    assert_eq!(pr3_collapse.fork_oid, fork.to_string());
    assert_eq!(pr3_collapse.graph_merge_base_oid, split.to_string());
    assert_eq!(pr3_collapse.recovered_anchor_oid, Some(recovered.to_string()));
    assert_eq!(pr3_collapse.anchor_verdict, StackSyntheticAnchorVerdict::Recovered);

    // pr4 is blocked by pr3's unresolved pause and never reaches the anchor machinery
    // itself, so it must not carry a fabricated collapse diagnostic.
    assert_eq!(verdict(&preview, PR4_BRANCH), StackNodePreviewVerdict::BlockedByUpstreamConflict);
    assert!(node(&preview, PR4_BRANCH).merge_base_collapse.is_none());
}

// NGG-401: an ordinary linear stack with no rewritten parent must never report a
// collapsed merge base for any of its nodes.
#[test]
fn preview_reports_no_merge_base_collapse_when_the_parent_was_never_rewritten() {
    let scenario = linear_scenario("restack-no-merge-base-collapse");
    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), LINEAR_BRANCHES.len());
    assert!(!preview.nodes.is_empty(), "the preview must contain the stack's nodes");
    assert!(preview.nodes.iter().all(|node| node.merge_base_collapse.is_none()));
}

// NGG-449: the collapse diagnostic is only computable while the restack replays, so
// the operation journal has to carry it across a continue on the node that paused.
#[test]
fn a_journalled_merge_base_collapse_survives_a_continue_on_the_node_that_carried_it() {
    let scenario = synthetic_anchor_fixture(
        "restack-collapse-survives-continue",
        TRUNK_TOUCHING_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused_branches(&operation), vec![PR3_BRANCH]);
    assert!(
        !operation.merge_base_collapses.is_empty(),
        "the paused operation must journal the collapse its replay computed"
    );
    let before = collapse_of(&operation, PR3_BRANCH)
        .expect("pr3 must journal its collapsed merge base")
        .clone();

    resolve_pause(&operation, PR3_BRANCH, ANCHOR_HAND_RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, PR3_BRANCH, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert!(
        !completed.merge_base_collapses.is_empty(),
        "the resumed operation must still journal the collapse"
    );
    assert_eq!(collapse_of(&completed, PR3_BRANCH), Some(&before));
    assert_eq!(journal.operation.as_ref(), Some(&completed));
}

// NGG-449: skipping the paused node must not erase the diagnostic that explains why
// its merge base was unusable in the first place.
#[test]
fn a_journalled_merge_base_collapse_survives_a_skip_on_the_node_that_carried_it() {
    let scenario = synthetic_anchor_fixture(
        "restack-collapse-survives-skip",
        TRUNK_TOUCHING_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused_branches(&operation), vec![PR3_BRANCH]);
    let before = collapse_of(&operation, PR3_BRANCH)
        .expect("pr3 must journal its collapsed merge base")
        .clone();

    let completed = run_skip(&scenario, &operation, PR3_BRANCH, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert!(
        !completed.merge_base_collapses.is_empty(),
        "a skipped node keeps the collapse the replay recorded for it"
    );
    assert_eq!(collapse_of(&completed, PR3_BRANCH), Some(&before));
}

// NGG-449: aborting appends no step, so a per-step journal could not carry the
// diagnostic; the operation-level record must still describe the collapse.
#[test]
fn a_journalled_merge_base_collapse_survives_an_abort() {
    let scenario = synthetic_anchor_fixture(
        "restack-collapse-survives-abort",
        TRUNK_TOUCHING_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused_branches(&operation), vec![PR3_BRANCH]);
    let before = collapse_of(&operation, PR3_BRANCH)
        .expect("pr3 must journal its collapsed merge base")
        .clone();

    let aborted = run_abort(&scenario, &operation, &mut journal).unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    assert!(
        !aborted.merge_base_collapses.is_empty(),
        "an aborted operation keeps the collapse the replay recorded"
    );
    assert_eq!(collapse_of(&aborted, PR3_BRANCH), Some(&before));
}

// NGG-449: the other direction. pr4 never reached the anchor machinery, and a linear
// stack never collapses at all, so neither may acquire a diagnostic on a resume.
#[test]
fn a_node_without_a_collapsed_merge_base_never_acquires_one_on_a_continue() {
    let scenario = synthetic_anchor_fixture(
        "restack-collapse-not-fabricated",
        TRUNK_TOUCHING_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert!(collapse_of(&operation, PR4_BRANCH).is_none());

    resolve_pause(&operation, PR3_BRANCH, ANCHOR_HAND_RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, PR3_BRANCH, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert!(
        !completed.merge_base_collapses.is_empty(),
        "the journal must stay populated so the absence below is a real absence"
    );
    assert!(collapse_of(&completed, PR4_BRANCH).is_none());
}

// NGG-449: a stack whose parent was never rewritten journals no collapse at all.
#[test]
fn a_linear_restack_journals_no_merge_base_collapse() {
    let scenario = linear_scenario("restack-collapse-absent-on-linear");
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    assert!(!operation.steps.is_empty(), "the linear restack must journal its ref updates");
    assert!(operation.merge_base_collapses.is_empty());
}

// NGG-372 M2: preserve clean replay across a trunk line insertion.
#[test]
fn squash_and_revert_layers_restack_cleanly_across_a_trunk_line_insertion() {
    let scenario = synthetic_anchor_fixture(
        "restack-synthetic-anchor-insertion",
        TRUNK_INSERTED_LINE_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(!tier1_direct_merge_conflicts(&scenario));
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::Clean);

    let mut journal = RecordingJournal::default();
    let root = scenario.pause_root();
    let operation = apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    let repo = scenario.repo();
    let pr3_tip = tip(repo, PR3_BRANCH);
    assert_eq!(file_at(repo, pr3_tip, TRACKED_FILE), SYNTHETIC_ANCHOR_INSERTED_RESULT_CONTENT);
    assert_eq!(parent_of(repo, pr3_tip), scenario.trunk);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

// NGG-372 B1: retain the picked revert's trailing whitespace byte-for-byte.
#[test]
fn squash_and_revert_layers_preserve_picked_commit_whitespace_through_restack() {
    let scenario = synthetic_anchor_fixture(
        "restack-synthetic-anchor-whitespace",
        TRUNK_NEAR_EDIT_CONTENT,
        PR3_WHITESPACE_REVERT_CONTENT,
    );
    assert!(!tier1_direct_merge_conflicts(&scenario));
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::Clean);

    let mut journal = RecordingJournal::default();
    let root = scenario.pause_root();
    let operation = apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    let repo = scenario.repo();
    let pr3_tip = tip(repo, PR3_BRANCH);
    assert_eq!(file_at(repo, pr3_tip, TRACKED_FILE), SYNTHETIC_ANCHOR_WHITESPACE_RESULT_CONTENT);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn adjacent_trunk_edit_and_whitespace_revert_pause_without_losing_the_picked_change() {
    let scenario = synthetic_anchor_fixture(
        "restack-synthetic-anchor-adjacent-whitespace",
        TRUNK_ADJACENT_EDIT_CONTENT,
        PR3_WHITESPACE_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::NeedsResolution);
    assert_eq!(verdict(&preview, PR4_BRANCH), StackNodePreviewVerdict::BlockedByUpstreamConflict);

    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let pauses = paused(&operation);
    assert_eq!(pauses.len(), 1);
    let pr3_pause = pauses.iter().find(|pause| pause.branch_name == PR3_BRANCH).unwrap();
    assert_eq!(pr3_pause.conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(tip(scenario.repo(), PR3_BRANCH), scenario.original(PR3_BRANCH));
    assert_eq!(tip(scenario.repo(), PR4_BRANCH), scenario.original(PR4_BRANCH));
    assert_eq!(
        file_at(scenario.repo(), scenario.original(PR3_BRANCH), TRACKED_FILE),
        PR3_WHITESPACE_REVERT_CONTENT
    );
}

#[test]
fn a_cancelled_restack_suspends_at_the_next_node_without_a_pause_worktree() {
    let twin = linear_scenario("restack-cancel-linear-twin");
    let mut twin_journal = RecordingJournal::default();
    assert_eq!(
        apply_with(&twin, &(), &mut twin_journal).unwrap().state,
        StackOperationState::Completed
    );
    let expected = trees_of(&twin, &LINEAR_BRANCHES);

    let scenario = linear_scenario("restack-cancel-linear");
    let population = scenario.validated.ordered_nodes().len();
    assert_eq!(population, twin.validated.ordered_nodes().len());
    assert!(
        population > CANCEL_AFTER_FIRST_NODE + BLOCKED_BY_SUSPENSION,
        "the fixture must carry a descendant behind the suspended node"
    );
    let mut journal = RecordingJournal::default();

    let operation = cancelled_operation(&scenario, CANCEL_AFTER_FIRST_NODE, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0].branch_name, BRANCH_B);
    assert_eq!(pauses[0].reason, StackPauseReason::Cancelled);
    assert!(pauses[0].conflicted_paths.is_empty());
    assert_eq!(pauses[0].blocked_descendants, vec![BRANCH_C.to_string()]);
    assert!(!Path::new(&pauses[0].worktree_path).exists());
    assert!(scenario.repo().worktrees().unwrap().is_empty());
    assert_ne!(tip(scenario.repo(), BRANCH_A), scenario.original(BRANCH_A));
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    assert_eq!(tip(scenario.repo(), BRANCH_C), scenario.original(BRANCH_C));

    let resumed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    assert_eq!(resumed.state, StackOperationState::Completed);
    assert_eq!(trees_of(&scenario, &LINEAR_BRANCHES), expected);
    assert_eq!(parent_of(scenario.repo(), tip(scenario.repo(), BRANCH_A)), scenario.trunk);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn an_lca_anchored_merge_conflicts_where_the_repaired_fork_anchor_replays_the_edit_cleanly() {
    let scenario = synthetic_anchor_fixture(
        "restack-lca-anchor-baseline",
        TRUNK_NEAR_EDIT_CONTENT,
        PR3_PARTIAL_REVERT_CONTENT,
    );
    let repo = scenario.repo();
    let fork = parent_of(repo, scenario.original(PR3_BRANCH));
    let split = lca_of_fork_and_trunk(&scenario);
    assert_ne!(split, fork);
    assert!(repo.graph_descendant_of(fork, split).unwrap());
    assert!(lca_merge_conflicts(&scenario));
    assert!(!tier1_direct_merge_conflicts(&scenario));

    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::Clean);
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    let pr3_tip = tip(repo, PR3_BRANCH);
    assert_eq!(file_at(repo, pr3_tip, TRACKED_FILE), REPAIRED_ANCHOR_RESULT_CONTENT);
    assert_eq!(parent_of(repo, pr3_tip), scenario.trunk);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn continue_after_a_hand_resolution_on_a_synthetic_anchor_node_restacks_its_descendant() {
    let scenario = synthetic_anchor_fixture(
        "restack-anchor-continue",
        TRUNK_TOUCHING_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    assert_eq!(scenario.validated.ordered_nodes().len(), ANCHOR_BRANCHES.len());
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused_branches(&operation), vec![PR3_BRANCH]);
    assert_eq!(paused(&operation)[0].blocked_descendants, vec![PR4_BRANCH.to_string()]);

    resolve_pause(&operation, PR3_BRANCH, ANCHOR_HAND_RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, PR3_BRANCH, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.operation.as_ref(), Some(&completed));
    let repo = scenario.repo();
    let pr3_tip = tip(repo, PR3_BRANCH);
    let pr4_tip = tip(repo, PR4_BRANCH);
    assert_eq!(file_at(repo, pr3_tip, TRACKED_FILE), ANCHOR_HAND_RESOLVED_CONTENT);
    assert_eq!(file_at(repo, pr4_tip, TRACKED_FILE), ANCHOR_HAND_RESOLVED_PR4_CONTENT);
    assert_eq!(parent_of(repo, pr3_tip), scenario.trunk);
    assert_eq!(parent_of(repo, pr4_tip), pr3_tip);
    let applied: Vec<&str> = completed
        .steps
        .iter()
        .filter(|step| step.state == StackStepState::Applied)
        .map(|step| step.branch_name.as_str())
        .collect();
    assert_eq!(applied, ANCHOR_BRANCHES.to_vec());
    assert!(!applied.is_empty(), "the resumed operation must journal applied steps");
    for branch_name in ANCHOR_BRANCHES {
        assert!(
            tier_of(&completed, branch_name).is_some(),
            "a resumed node must journal the tier it resolved at: {branch_name}"
        );
    }
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn skip_on_a_synthetic_anchor_node_leaves_it_and_its_descendant_at_their_original_tips() {
    let scenario = synthetic_anchor_fixture(
        "restack-anchor-skip",
        TRUNK_TOUCHING_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    assert_eq!(scenario.validated.ordered_nodes().len(), ANCHOR_BRANCHES.len());
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused_branches(&operation), vec![PR3_BRANCH]);

    let completed = run_skip(&scenario, &operation, PR3_BRANCH, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(journal.operation.as_ref(), Some(&completed));
    let repo = scenario.repo();
    assert_eq!(tip(repo, PR3_BRANCH), scenario.original(PR3_BRANCH));
    assert_eq!(tip(repo, PR4_BRANCH), scenario.original(PR4_BRANCH));
    let skipped: Vec<&StackOperationStep> =
        completed.steps.iter().filter(|step| step.state == StackStepState::Skipped).collect();
    let skipped_branches: Vec<&str> =
        skipped.iter().map(|step| step.branch_name.as_str()).collect();
    assert_eq!(skipped_branches, vec![PR3_BRANCH]);
    match &skipped[0].action {
        StackStepAction::RefUpdate { expected_oid, new_oid, .. } => {
            assert_eq!(expected_oid, new_oid)
        }
        other => panic!("expected a ref update step: {other:?}"),
    }
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn abort_on_a_synthetic_anchor_node_restores_every_ref_and_removes_its_backups() {
    let scenario = synthetic_anchor_fixture(
        "restack-anchor-abort",
        TRUNK_TOUCHING_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(tier1_direct_merge_conflicts(&scenario));
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused_branches(&operation), vec![PR3_BRANCH]);
    assert_eq!(restack_backups(scenario.repo()).len(), ANCHOR_BRANCHES.len());
    let pause_path = PathBuf::from(&paused(&operation)[0].worktree_path);
    assert!(pause_path.exists());

    let aborted = run_abort(&scenario, &operation, &mut journal).unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    assert_eq!(journal.operation.as_ref(), Some(&aborted));
    scenario.assert_refs_at_originals();
    assert!(restack_backups(scenario.repo()).is_empty());
    assert!(!pause_path.exists());
    assert_no_restack_residue(&scenario, &[]);

    let finished = run_continue(&scenario, &aborted, PR3_BRANCH, &mut journal).unwrap_err();
    assert_eq!(
        stack_rejection(finished),
        StackRejection::RestackOperationFinished { operation_id: OPERATION_ID.to_string() }
    );
}

#[test]
fn a_descendant_asks_for_its_own_synthetic_anchor_and_pauses_because_it_repeats_its_fork_tree() {
    let scenario = synthetic_anchor_fixture(
        "restack-anchor-descendant",
        TRUNK_TAIL_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    let repo = scenario.repo();
    assert_eq!(parent_branch(&scenario, PR4_BRANCH), PR3_BRANCH);
    assert_eq!(fork_of(&scenario, PR4_BRANCH), scenario.original(PR3_BRANCH));
    let squash = parent_of(repo, scenario.trunk);
    let branch_head = parent_of(repo, scenario.original(PR3_BRANCH));
    assert_eq!(tree_of(repo, squash), tree_of(repo, branch_head));
    assert!(!tier1_direct_merge_conflicts(&scenario));

    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, PR4_BRANCH), StackNodePreviewVerdict::NeedsResolution);
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);

    assert_eq!(paused_branches(&operation), vec![PR4_BRANCH]);
    assert_eq!(paused(&operation)[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    let pr3_tip = tip(repo, PR3_BRANCH);
    assert_ne!(pr3_tip, scenario.original(PR3_BRANCH));
    assert_eq!(parent_of(repo, pr3_tip), scenario.trunk);
    assert_eq!(file_at(repo, pr3_tip, TRACKED_FILE), SYNTHETIC_ANCHOR_TAIL_RESULT_CONTENT);
    assert_eq!(tip(repo, PR4_BRANCH), scenario.original(PR4_BRANCH));

    resolve_pause(&operation, PR4_BRANCH, SYNTHETIC_ANCHOR_TAIL_RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, PR4_BRANCH, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let pr4_tip = tip(repo, PR4_BRANCH);
    assert_eq!(file_at(repo, pr4_tip, TRACKED_FILE), SYNTHETIC_ANCHOR_TAIL_RESOLVED_CONTENT);
    assert_eq!(parent_of(repo, pr4_tip), pr3_tip);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_restack_edits_the_repeated_line_the_picked_commit_touched_and_keeps_the_trunk_edit_above_it() {
    let scenario = repeated_line_anchor_fixture("restack-anchor-repeated-line");
    let repo = scenario.repo();
    assert_eq!(scenario.validated.ordered_nodes().len(), ANCHOR_BRANCHES.len());
    assert!(!tier1_direct_merge_conflicts(&scenario));
    assert_eq!(
        file_at(repo, scenario.trunk, TRACKED_FILE),
        REPEATED_TRUNK_FIRST_OCCURRENCE_CONTENT
    );
    assert_eq!(
        file_at(repo, scenario.original(PR3_BRANCH), TRACKED_FILE),
        REPEATED_SECOND_OCCURRENCE_EDIT_CONTENT
    );

    let preview = scenario.preview();
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, PR4_BRANCH), StackNodePreviewVerdict::Clean);
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    let pr3_tip = tip(repo, PR3_BRANCH);
    let pr4_tip = tip(repo, PR4_BRANCH);
    assert_eq!(file_at(repo, pr3_tip, TRACKED_FILE), REPEATED_RESTACKED_PR3_CONTENT);
    assert_eq!(file_at(repo, pr4_tip, TRACKED_FILE), REPEATED_RESTACKED_PR4_CONTENT);
    assert_eq!(parent_of(repo, pr3_tip), scenario.trunk);
    assert_eq!(parent_of(repo, pr4_tip), pr3_tip);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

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

#[test]
fn a_fully_rebased_upstream_is_not_accepted_as_a_synthetic_anchor() {
    let scenario =
        anchor_landing_fixture("restack-anchor-full-rebase", AnchorLanding::RebaseMerged);
    let repo = scenario.repo();
    let (fork, split, detection) = detection_synthetic_anchor_would_see(&scenario);
    let population = branch_range_len(repo, fork, split, scenario.trunk);
    assert!(population >= MERGED_AND_UNMERGED_LAYERS);
    match &detection {
        StackMergeDetection::Merged { merge_kind: StackMergeKind::Rebase, matched } => {
            assert_eq!(matched.len(), population);
            let candidate = anchor_candidate_paired_with_fork(matched, fork);
            assert_eq!(file_at(repo, candidate, TRACKED_FILE), REBASE_BRANCH_HEAD_CONTENT);
        }
        other => panic!("expected a fully rebased upstream: {other:?}"),
    }

    assert!(tier1_direct_merge_conflicts(&scenario));
    let preview = scenario.preview();
    assert_eq!(scenario.validated.ordered_nodes().len(), ANCHOR_BRANCHES.len());
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::NeedsResolution);
    assert_eq!(verdict(&preview, PR4_BRANCH), StackNodePreviewVerdict::BlockedByUpstreamConflict);
    let preview_collapse = node(&preview, PR3_BRANCH)
        .merge_base_collapse
        .as_ref()
        .expect("the rebase decline must reach the preview");
    assert_eq!(
        preview_collapse.anchor_verdict,
        StackSyntheticAnchorVerdict::DeclinedUpstreamRebaseMerged
    );
    assert_eq!(preview_collapse.fork_oid, fork.to_string());
    assert_eq!(preview_collapse.graph_merge_base_oid, split.to_string());
    assert_eq!(preview_collapse.recovered_anchor_oid, None);

    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(paused_branches(&operation), vec![PR3_BRANCH]);
    assert_eq!(pauses[0].reason, StackPauseReason::Conflict);
    assert_eq!(pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(pauses[0].blocked_descendants, vec![PR4_BRANCH.to_string()]);
    assert_eq!(operation.merge_base_collapses.len(), ONE_PAUSE);
    assert_eq!(
        collapse_of(&operation, PR3_BRANCH).map(|collapse| collapse.anchor_verdict),
        Some(StackSyntheticAnchorVerdict::DeclinedUpstreamRebaseMerged)
    );
    scenario.assert_refs_at_originals();
}

#[test]
fn a_plain_conflict_after_a_non_root_trunk_fork_has_no_anchor_decline() {
    let scenario = ancestor_fork_conflict_fixture("restack-ancestor-fork-conflict");
    let repo = scenario.repo();
    let fork = fork_of(&scenario, PR3_BRANCH);
    assert_eq!(repo.merge_base(fork, scenario.trunk).unwrap(), fork);
    assert!(repo.find_commit(fork).unwrap().parent_count() > 0);
    assert!(repo.graph_descendant_of(scenario.trunk, fork).unwrap());
    assert!(tier1_direct_merge_conflicts(&scenario));

    let preview = scenario.preview();
    assert_eq!(scenario.validated.ordered_nodes().len(), ONE_PAUSE);
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::NeedsResolution);
    assert_eq!(node(&preview, PR3_BRANCH).merge_base_collapse, None);
}

#[test]
fn an_untouched_upstream_has_no_synthetic_anchor_decline() {
    let scenario = anchor_landing_fixture("restack-anchor-not-merged", AnchorLanding::Untouched);
    let (fork, split, detection) = detection_synthetic_anchor_would_see(&scenario);
    let population = branch_range_len(scenario.repo(), fork, split, scenario.trunk);
    assert!(population >= ONE_PAUSE);
    assert_eq!(detection, StackMergeDetection::NotMerged);

    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::NeedsResolution);
    assert_eq!(node(&preview, PR3_BRANCH).merge_base_collapse, None);

    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(paused(&operation).len(), ONE_PAUSE);
    assert_eq!(collapse_of(&operation, PR3_BRANCH), None);
    assert!(operation.merge_base_collapses.is_empty());
}

#[test]
fn a_partially_squashed_upstream_declines_the_anchor_that_would_discard_the_replayed_commit() {
    assert!(UPSTREAM_AMENDED_SQUASH_MESSAGE.contains(PR1_MESSAGE));
    assert!(UPSTREAM_AMENDED_SQUASH_MESSAGE.contains(PR2_MESSAGE));
    let scenario = partially_merged_anchor_fixture(
        "restack-anchor-partial-squash",
        PartialAnchorLayers {
            first_layer: PR1_EDIT_CONTENT,
            first_message: PR1_MESSAGE,
            branch_head: BRANCH_C_EDIT_CONTENT,
            branch_message: PR2_MESSAGE,
            pr3_equal_to_upstream_image: UPSTREAM_AMENDED_SQUASH_CONTENT,
            pr4_beyond_upstream_image: PARTIAL_SQUASH_PR4_CONTENT,
        },
        upstream_squashes_both_layers_with_an_amendment,
    );
    let repo = scenario.repo();
    let (fork, split, detection) = detection_synthetic_anchor_would_see(&scenario);
    let population = branch_range_len(repo, fork, split, scenario.trunk);
    assert!(population >= MERGED_AND_UNMERGED_LAYERS);
    let candidate = match &detection {
        StackMergeDetection::PartiallyMerged {
            merge_kind: StackMergeKind::Squash,
            matched,
            unmatched_branch_commits,
        } => {
            assert_eq!(matched.len() + unmatched_branch_commits.len(), population);
            anchor_candidate_paired_with_fork(matched, fork)
        }
        other => panic!("expected a partially squashed upstream: {other:?}"),
    };
    assert_eq!(file_at(repo, candidate, TRACKED_FILE), UPSTREAM_AMENDED_SQUASH_CONTENT);
    assert_anchor_would_discard_the_replayed_commit(&scenario, candidate);

    let pr3_edge = scenario
        .validated
        .stack()
        .edges
        .iter()
        .find(|edge| edge.child_branch == PR3_BRANCH && edge.primary)
        .unwrap();
    let refused = reparent_onto_merged_upstream(pr3_edge, MAIN_BRANCH, &detection).unwrap_err();
    match stack_rejection(refused) {
        StackRejection::ReparentRequiresMergedDetection { child_branch } => {
            assert_eq!(child_branch, PR3_BRANCH);
        }
        other => panic!("expected a merged-detection requirement: {other:?}"),
    }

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

// NGG-427: the decline is correct (NGG-405) but was invisible: both pauses carry
// reason=Conflict over the same paths, so only the journalled anchor verdict can
// tell an upstream rewrite from a tier-1 content conflict.
#[test]
fn a_declined_partially_merged_anchor_is_distinguishable_from_a_plain_content_conflict() {
    let declined = partially_merged_anchor_fixture(
        "restack-anchor-decline-visible",
        PartialAnchorLayers {
            first_layer: PR1_EDIT_CONTENT,
            first_message: PR1_MESSAGE,
            branch_head: BRANCH_C_EDIT_CONTENT,
            branch_message: PR2_MESSAGE,
            pr3_equal_to_upstream_image: UPSTREAM_AMENDED_SQUASH_CONTENT,
            pr4_beyond_upstream_image: PARTIAL_SQUASH_PR4_CONTENT,
        },
        upstream_squashes_both_layers_with_an_amendment,
    );
    let (fork, split, detection) = detection_synthetic_anchor_would_see(&declined);
    let population = branch_range_len(declined.repo(), fork, split, declined.trunk);
    assert!(population >= MERGED_AND_UNMERGED_LAYERS);
    match &detection {
        StackMergeDetection::PartiallyMerged { merge_kind: StackMergeKind::Squash, .. } => {}
        other => panic!("expected a partially squashed upstream: {other:?}"),
    }

    let declined_preview = declined.preview();
    assert_eq!(declined_preview.nodes.len(), declined.validated.ordered_nodes().len());
    let declined_node_collapse = node(&declined_preview, PR3_BRANCH)
        .merge_base_collapse
        .as_ref()
        .expect("the declined anchor must reach the preview as a typed diagnostic");
    assert_eq!(
        declined_node_collapse.anchor_verdict,
        StackSyntheticAnchorVerdict::DeclinedUpstreamPartiallyMerged
    );
    assert_eq!(declined_node_collapse.recovered_anchor_oid, None);
    assert_eq!(declined_node_collapse.fork_oid, fork.to_string());
    assert_eq!(declined_node_collapse.graph_merge_base_oid, split.to_string());

    let mut declined_journal = RecordingJournal::default();
    let declined_operation = apply_conflicted(&declined, &mut declined_journal);
    let declined_pauses = paused(&declined_operation);
    assert_eq!(declined_pauses.len(), ONE_PAUSE);
    assert_eq!(declined_pauses[0].branch_name, PR3_BRANCH);
    let journalled = collapse_of(&declined_operation, PR3_BRANCH)
        .expect("the paused branch must journal the verdict that produced the pause");
    assert_eq!(
        journalled.anchor_verdict,
        StackSyntheticAnchorVerdict::DeclinedUpstreamPartiallyMerged
    );
    assert_eq!(journalled.recovered_anchor_oid, None);

    let plain = conflicted_tree_scenario("restack-anchor-decline-control");
    let plain_preview = plain.preview();
    assert_eq!(plain_preview.nodes.len(), plain.validated.ordered_nodes().len());
    assert!(!plain_preview.nodes.is_empty());
    assert!(plain_preview.nodes.iter().all(|entry| entry.merge_base_collapse.is_none()));
    let mut plain_journal = RecordingJournal::default();
    let plain_operation = apply_conflicted(&plain, &mut plain_journal);
    let plain_pauses = paused(&plain_operation);
    assert_eq!(plain_pauses.len(), ONE_PAUSE);
    assert_eq!(plain_pauses[0].branch_name, BRANCH_B);
    assert_eq!(collapse_of(&plain_operation, BRANCH_B), None);
    assert!(plain_operation.merge_base_collapses.is_empty());

    assert_eq!(declined_pauses[0].reason, plain_pauses[0].reason);
    assert_eq!(declined_pauses[0].reason, StackPauseReason::Conflict);
    assert_eq!(declined_pauses[0].conflicted_paths, plain_pauses[0].conflicted_paths);
    assert_eq!(declined_pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_ne!(
        collapse_of(&declined_operation, PR3_BRANCH),
        collapse_of(&plain_operation, BRANCH_B),
        "the anchor verdict is the only thing separating the two pauses"
    );
}

#[test]
fn a_cancelled_synthetic_anchor_node_resumes_through_the_tier_two_transport() {
    let twin = synthetic_anchor_fixture(
        "restack-cancel-anchor-twin",
        TRUNK_NEAR_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    let mut twin_journal = RecordingJournal::default();
    assert_eq!(
        apply_with(&twin, &(), &mut twin_journal).unwrap().state,
        StackOperationState::Completed
    );
    let anchored = [PR3_BRANCH, PR4_BRANCH];
    let expected = trees_of(&twin, &anchored);

    let scenario = synthetic_anchor_fixture(
        "restack-cancel-anchor",
        TRUNK_NEAR_EDIT_CONTENT,
        PR3_REVERT_CONTENT,
    );
    assert!(!tier1_direct_merge_conflicts(&scenario));
    let population = scenario.validated.ordered_nodes().len();
    assert_eq!(population, twin.validated.ordered_nodes().len());
    assert!(
        population > BLOCKED_BY_SUSPENSION,
        "the fixture must carry a descendant behind the suspended node"
    );
    let preview = scenario.preview();
    let expected_tiers: Vec<(&str, StackResolutionTier)> = preview
        .nodes
        .iter()
        .filter_map(|node| {
            tier_for_verdict(node.verdict).map(|tier| (node.branch_name.as_str(), tier))
        })
        .collect();
    assert_eq!(
        expected_tiers.len(),
        anchored.len(),
        "the resumed nodes must each carry a tier the journal can record"
    );
    let mut journal = RecordingJournal::default();

    let operation = cancelled_operation(&scenario, CANCEL_BEFORE_FIRST_NODE, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0].branch_name, PR3_BRANCH);
    assert_eq!(pauses[0].reason, StackPauseReason::Cancelled);
    assert!(pauses[0].conflicted_paths.is_empty());
    assert_eq!(pauses[0].blocked_descendants, vec![PR4_BRANCH.to_string()]);
    assert!(!Path::new(&pauses[0].worktree_path).exists());
    assert_eq!(tip(scenario.repo(), PR3_BRANCH), scenario.original(PR3_BRANCH));
    assert_eq!(tip(scenario.repo(), PR4_BRANCH), scenario.original(PR4_BRANCH));

    let resumed = run_continue(&scenario, &operation, PR3_BRANCH, &mut journal).unwrap();

    assert_eq!(resumed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    assert_eq!(file_at(repo, tip(repo, PR3_BRANCH), TRACKED_FILE), SYNTHETIC_ANCHOR_RESULT_CONTENT);
    assert_eq!(
        file_at(repo, tip(repo, PR4_BRANCH), TRACKED_FILE),
        SYNTHETIC_ANCHOR_PR4_RESULT_CONTENT
    );
    assert_eq!(trees_of(&scenario, &anchored), expected);
    assert_eq!(parent_of(repo, tip(repo, PR3_BRANCH)), scenario.trunk);
    for (branch_name, tier) in expected_tiers {
        assert_eq!(
            tier_of(&resumed, branch_name),
            Some(tier),
            "resuming must journal the tier the preview reported for {branch_name}"
        );
    }
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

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
fn a_cancelled_restack_with_no_suspendable_node_completes_every_node_unchanged() {
    let scenario = up_to_date_linear_scenario("restack-cancel-up-to-date");
    let population = scenario.validated.ordered_nodes().len();
    assert!(
        population > CANCEL_BEFORE_FIRST_NODE + BLOCKED_BY_SUSPENSION,
        "the fixture must offer a node the cancellation could have suspended"
    );
    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), population);
    for node in &preview.nodes {
        assert_eq!(node.verdict, StackNodePreviewVerdict::Unchanged);
    }
    let mut journal = RecordingJournal::default();

    let operation =
        apply_with(&scenario, &CancelAfter::new(CANCEL_BEFORE_FIRST_NODE), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn diamond_preview_rebuilds_the_join_merge_over_restacked_parents() {
    let scenario = diamond_join_scenario("restack-diamond-preview");
    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), scenario.validated.ordered_nodes().len());
    for branch_name in TREE_BRANCHES {
        assert_eq!(verdict(&preview, branch_name), StackNodePreviewVerdict::Clean);
    }

    let repo = scenario.repo();
    let a_expected = expected_rewrite(repo, scenario.trunk, scenario.original(BRANCH_A));
    let b_expected = expected_rewrite(repo, a_expected, scenario.original(BRANCH_B));
    let c_expected = expected_rewrite(repo, a_expected, scenario.original(BRANCH_C));
    let original_join = parent_of(repo, scenario.original(BRANCH_D));
    let join_expected = expected_join_rewrite(repo, b_expected, c_expected, original_join);
    let d_expected = expected_rewrite(repo, join_expected, scenario.original(BRANCH_D));

    assert_eq!(proposed(&preview, BRANCH_A), a_expected);
    assert_eq!(proposed(&preview, BRANCH_B), b_expected);
    assert_eq!(proposed(&preview, BRANCH_C), c_expected);
    assert_eq!(proposed(&preview, BRANCH_D), d_expected);

    let rebuilt_join = parent_of(repo, d_expected);
    let rebuilt_join_commit = repo.find_commit(rebuilt_join).unwrap();
    assert_eq!(rebuilt_join_commit.parent_count(), 2);
    assert_eq!(rebuilt_join_commit.parent_id(0).unwrap(), b_expected);
    assert_eq!(rebuilt_join_commit.parent_id(1).unwrap(), c_expected);

    assert_eq!(file_at(repo, b_expected, &own_file(BRANCH_B)), BRANCH_B);
    assert_eq!(file_at(repo, c_expected, &own_file(BRANCH_C)), BRANCH_C);
    assert_eq!(file_at(repo, d_expected, &own_file(BRANCH_D)), BRANCH_D);
    scenario.assert_refs_at_originals();
}

#[test]
fn diamond_apply_moves_every_ref_including_the_rebuilt_join() {
    let scenario = diamond_join_scenario("restack-diamond-apply");
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();
    let root = scenario.pause_root();

    let operation = apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap();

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
fn join_merge_conflict_pauses_only_the_join_while_siblings_complete() {
    let scenario = diamond_join_conflict_scenario("restack-join-conflict-pause");
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, BRANCH_A), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_B), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_C), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_D), StackNodePreviewVerdict::NeedsResolution);

    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), 1);
    let pause = &pauses[0];
    assert_eq!(pause.branch_name, BRANCH_D);
    assert_eq!(pause.conflicted_paths, vec![JOIN_FILE.to_string()]);
    assert!(pause.blocked_descendants.is_empty());
    assert!(Path::new(&pause.worktree_path).starts_with(scenario.pause_root()));
    let conflicted = std::fs::read_to_string(Path::new(&pause.worktree_path).join(JOIN_FILE));
    assert!(conflicted.unwrap().contains(CONFLICT_MARKER));

    assert_eq!(tip(scenario.repo(), BRANCH_A), proposed(&preview, BRANCH_A));
    assert_eq!(tip(scenario.repo(), BRANCH_B), proposed(&preview, BRANCH_B));
    assert_eq!(tip(scenario.repo(), BRANCH_C), proposed(&preview, BRANCH_C));
    assert_eq!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));

    let backups = restack_backups(scenario.repo());
    assert_eq!(backups.len(), scenario.validated.ordered_nodes().len());
    let rewritten =
        preview.affected_refs.iter().filter(|entry| entry.proposed_oid.is_some()).count();
    assert_eq!(operation.steps.len(), rewritten);
    assert!(operation.steps.iter().all(|step| step.state == StackStepState::Applied));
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
fn a_join_from_a_non_stack_branch_that_excluded_its_content_pauses_instead_of_rebuilding_it_two_way()
 {
    let scenario = external_join_scenario("restack-external-join-ours-diverged", ours_join_commit);
    let repo = scenario.repo();
    let excluded = own_file(BRANCH_SIDE);
    assert_eq!(file_at(repo, tip(repo, BRANCH_SIDE), &excluded), BRANCH_SIDE);
    assert!(path_absent(repo, scenario.original(BRANCH_B), &excluded));

    let preview = scenario.preview();
    assert_eq!(verdict(&preview, BRANCH_A), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_B), StackNodePreviewVerdict::JoinTreeDiverged);

    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    let pause = &pauses[0];
    assert_eq!(pause.branch_name, BRANCH_B);
    assert_eq!(pause.reason, StackPauseReason::JoinTreeDiverged);
    assert_eq!(pause.diverged_paths, vec![excluded.clone()]);
    assert!(pause.conflicted_paths.is_empty());
    assert!(Path::new(&pause.worktree_path).starts_with(scenario.pause_root()));
    assert!(Path::new(&pause.worktree_path).join(&excluded).exists());

    assert_eq!(tip(repo, BRANCH_A), proposed(&preview, BRANCH_A));
    assert_eq!(tip(repo, BRANCH_B), scenario.original(BRANCH_B));
    assert!(path_absent(repo, tip(repo, BRANCH_B), &excluded));
}

#[test]
fn a_join_from_a_non_stack_branch_that_included_its_content_replays_cleanly_without_a_pause() {
    let scenario = external_join_scenario("restack-external-join-honest", join_commit);
    let repo = scenario.repo();
    let included = own_file(BRANCH_SIDE);
    assert_eq!(file_at(repo, scenario.original(BRANCH_B), &included), BRANCH_SIDE);

    let preview = scenario.preview();
    assert_eq!(verdict(&preview, BRANCH_A), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_B), StackNodePreviewVerdict::Clean);

    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(operation.state, StackOperationState::Completed);
    assert_eq!(
        journal.transitions,
        vec![StackOperationState::Running, StackOperationState::Completed]
    );
    let replayed: Vec<&str> = operation
        .steps
        .iter()
        .filter(|step| step.state == StackStepState::Applied)
        .map(|step| step.branch_name.as_str())
        .collect();
    assert_eq!(ordered_branches(&scenario), vec![BRANCH_A, BRANCH_B]);
    assert_eq!(replayed, ordered_branches(&scenario));

    let new_b = tip(repo, BRANCH_B);
    assert_eq!(file_at(repo, new_b, &included), BRANCH_SIDE);
    let rebuilt_join = parent_of(repo, new_b);
    let rebuilt_join_commit = repo.find_commit(rebuilt_join).unwrap();
    assert_eq!(rebuilt_join_commit.parent_count(), 2);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_join_whose_external_secondary_branch_was_deleted_refuses_by_name() {
    let scenario = external_join_scenario("restack-external-join-ref-deleted", join_commit);
    let repo = scenario.repo();
    let side_tip = tip(repo, BRANCH_SIDE);
    let join_oid = parent_of(repo, scenario.original(BRANCH_B));
    repo.find_reference(&format!("{REF_PREFIX}{BRANCH_SIDE}")).unwrap().delete().unwrap();

    let error = preview_restack(
        scenario.repo_path(),
        &scenario.validated,
        STACK_RESTACK_MAX_REPLAY_COMMITS,
        git_engine::StructuralPolicy::Enabled,
    )
    .unwrap_err();
    match stack_rejection(error) {
        StackRejection::RestackExternalSecondaryUnresolved {
            branch_name,
            commit_oid,
            secondary_oid,
        } => {
            assert_eq!(branch_name, BRANCH_B);
            assert_eq!(commit_oid, join_oid.to_string());
            assert_eq!(secondary_oid, side_tip.to_string());
        }
        other => panic!("expected RestackExternalSecondaryUnresolved, got {other:?}"),
    }
}

#[test]
fn abort_after_join_conflict_restores_every_ref_exactly() {
    let scenario = diamond_join_conflict_scenario("restack-join-conflict-abort");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let applied =
        operation.steps.iter().filter(|step| step.state == StackStepState::Applied).count();

    let aborted = run_abort(&scenario, &operation, &mut journal).unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    assert_eq!(journal.operation.as_ref(), Some(&aborted));
    assert_eq!(aborted.steps.len(), applied);
    assert!(aborted.steps.iter().all(|step| step.state == StackStepState::RolledBack));
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
}

#[test]
fn join_merge_gate_names_the_unmerged_secondary_parent_and_opens_once_it_is_merged() {
    let scenario = join_merge_gate_scenario("restack-join-merge-gate");
    let path = scenario.repo_path();

    let closed = evaluate_join_merge_gate(path, &scenario.validated, BRANCH_D).unwrap_err();
    assert_eq!(
        stack_rejection(closed),
        StackRejection::JoinMergeGateClosed {
            branch_name: BRANCH_D.to_string(),
            unmerged_secondary_parents: vec![BRANCH_C.to_string()],
        }
    );

    let merged_trunk =
        join_commit(scenario.repo(), scenario.trunk, scenario.original(BRANCH_C), "merge stack/c");
    scenario.repo().reference(MAIN_REF, merged_trunk, true, REF_LOG).unwrap();

    evaluate_join_merge_gate(path, &scenario.validated, BRANCH_D).unwrap();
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
    let root = scenario.pause_root();

    let operation = apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap();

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
fn a_conflicted_secondary_parent_blocks_the_join_until_continue_rebuilds_it() {
    let scenario = blocked_join_scenario("restack-join-blocked-secondary");
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, BRANCH_A), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_B), StackNodePreviewVerdict::Clean);
    assert_eq!(verdict(&preview, BRANCH_C), StackNodePreviewVerdict::NeedsResolution);
    assert_eq!(verdict(&preview, BRANCH_D), StackNodePreviewVerdict::BlockedByUpstreamConflict);
    let mut journal = RecordingJournal::default();

    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), 1);
    assert_eq!(pauses[0].branch_name, BRANCH_C);
    assert_eq!(pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(pauses[0].blocked_descendants, vec![BRANCH_D.to_string()]);
    assert_eq!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));

    resolve_pause(&operation, BRANCH_C, RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, BRANCH_C, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    let new_b = tip(repo, BRANCH_B);
    let new_c = tip(repo, BRANCH_C);
    let new_d = tip(repo, BRANCH_D);
    assert_eq!(file_at(repo, new_c, TRACKED_FILE), RESOLVED_CONTENT);
    let rebuilt_join = repo.find_commit(new_d).unwrap();
    assert_eq!(rebuilt_join.parent_count(), 2);
    assert_eq!(rebuilt_join.parent_id(0).unwrap(), new_b);
    assert_eq!(rebuilt_join.parent_id(1).unwrap(), new_c);
    assert_eq!(file_at(repo, new_d, TRACKED_FILE), RESOLVED_CONTENT);
    assert_eq!(file_at(repo, new_d, &own_file(BRANCH_B)), BRANCH_B);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_conflicted_join_parent_owes_only_its_join_and_leaves_the_sibling_subtree_restacked() {
    let scenario = joined_sibling_conflict_scenario("restack-join-sibling-conflict");
    let population = scenario.validated.ordered_nodes().len();
    assert_eq!(population, JOINED_SIBLING_BRANCHES.len());
    let ordered = ordered_branches(&scenario);
    assert_eq!(ordered.len(), population);
    let downstream = stack_descendants(&scenario, BRANCH_C);
    let owed: Vec<String> = downstream[ONE_BOUNDARY..].to_vec();
    assert_eq!(owed.len(), downstream.len() - ONE_BOUNDARY);
    assert!(
        owed.len() >= OWED_BY_THE_CONFLICT,
        "the conflicted node must owe the join that names it as a secondary parent"
    );
    let untouched: Vec<String> =
        ordered.iter().filter(|branch_name| !downstream.contains(branch_name)).cloned().collect();
    assert_eq!(untouched.len(), population - downstream.len());
    let conflicted_parent = parent_branch(&scenario, BRANCH_C);
    let sibling_roots: Vec<&String> = untouched
        .iter()
        .filter(|branch_name| parent_branch(&scenario, branch_name) == conflicted_parent)
        .collect();
    assert!(
        sibling_roots.len() >= SIBLING_SUBTREE_ROOTS,
        "the conflicted node needs a sibling subtree that does not descend from it"
    );
    let nested: Vec<&String> = untouched
        .iter()
        .filter(|branch_name| untouched.contains(&parent_branch(&scenario, branch_name)))
        .collect();
    assert!(
        nested.len() >= NESTED_SIBLING_DEPTH,
        "the untouched sibling subtree must be deeper than a single node"
    );
    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), population);
    assert_eq!(verdict(&preview, BRANCH_C), StackNodePreviewVerdict::NeedsResolution);
    for branch_name in &owed {
        assert_eq!(
            verdict(&preview, branch_name),
            StackNodePreviewVerdict::BlockedByUpstreamConflict,
            "{branch_name} descends from the conflict and cannot be previewed clean"
        );
    }
    for branch_name in &untouched {
        assert_eq!(verdict(&preview, branch_name), StackNodePreviewVerdict::Clean);
    }
    let mut journal = RecordingJournal::default();

    let operation = apply_conflicted(&scenario, &mut journal);

    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].branch_name, BRANCH_C);
    assert_eq!(pauses[0].reason, StackPauseReason::Conflict);
    assert_eq!(pauses[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_eq!(pauses[0].blocked_descendants, owed);
    assert_eq!(restack_backups(scenario.repo()).len(), population);
    for branch_name in &downstream {
        assert_eq!(
            tip(scenario.repo(), branch_name),
            scenario.original(branch_name),
            "{branch_name} must not move while the conflict is unresolved"
        );
    }
    for branch_name in &untouched {
        assert_eq!(
            tip(scenario.repo(), branch_name),
            proposed(&preview, branch_name),
            "{branch_name} does not descend from the conflict and must already be restacked"
        );
    }

    resolve_pause(&operation, BRANCH_C, RESOLVED_CONTENT);
    let completed = run_continue(&scenario, &operation, BRANCH_C, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    let rebuilt_join = repo.find_commit(tip(repo, BRANCH_D)).unwrap();
    assert_eq!(rebuilt_join.parent_count(), 2);
    assert_eq!(rebuilt_join.parent_id(0).unwrap(), tip(repo, BRANCH_B));
    assert_eq!(rebuilt_join.parent_id(1).unwrap(), tip(repo, BRANCH_C));
    assert_eq!(file_at(repo, tip(repo, BRANCH_C), TRACKED_FILE), RESOLVED_CONTENT);
    assert_eq!(file_at(repo, tip(repo, BRANCH_D), TRACKED_FILE), RESOLVED_CONTENT);
    for branch_name in &untouched {
        assert_eq!(
            tip(repo, branch_name),
            proposed(&preview, branch_name),
            "{branch_name} must not be replayed a second time by the resume"
        );
    }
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

#[test]
fn skip_after_a_join_conflict_leaves_the_join_at_its_original_tip() {
    let scenario = diamond_join_conflict_scenario("restack-join-conflict-skip");
    let preview = scenario.preview();
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);

    let completed = run_skip(&scenario, &operation, BRANCH_D, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    assert_eq!(tip(repo, BRANCH_D), scenario.original(BRANCH_D));
    assert_eq!(tip(repo, BRANCH_B), proposed(&preview, BRANCH_B));
    assert_eq!(tip(repo, BRANCH_C), proposed(&preview, BRANCH_C));
    let skipped: Vec<&StackOperationStep> =
        completed.steps.iter().filter(|step| step.state == StackStepState::Skipped).collect();
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].branch_name, BRANCH_D);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn a_discovered_diamond_restacks_the_join_over_its_discovered_parents() {
    let discovered = scenario("restack-discovered-diamond", &TREE_BRANCHES, |repo, base| {
        let a = branch_commit(repo, BRANCH_A, base);
        let b = branch_commit(repo, BRANCH_B, a);
        let c = branch_commit(repo, BRANCH_C, a);
        let d_join = join_commit(repo, b, c, JOIN_MESSAGE);
        branch_commit(repo, BRANCH_D, d_join);
    });
    let edges: Vec<(&str, &str, bool)> = discovered
        .validated
        .stack()
        .edges
        .iter()
        .map(|edge| (edge.child_branch.as_str(), edge.parent_branch.as_str(), edge.primary))
        .collect();
    assert!(edges.len() >= TREE_BRANCHES.len());
    assert!(edges.contains(&(BRANCH_D, BRANCH_B, true)));
    assert!(edges.contains(&(BRANCH_D, BRANCH_C, false)));

    let preview = discovered.preview();
    for branch_name in TREE_BRANCHES {
        assert_eq!(verdict(&preview, branch_name), StackNodePreviewVerdict::Clean);
    }
    let mut journal = RecordingJournal::default();
    let root = discovered.pause_root();

    let operation = apply_restack(
        discovered.context(&root),
        &discovered.operation_id(),
        &discovered.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    let repo = discovered.repo();
    let rebuilt_join = repo.find_commit(parent_of(repo, tip(repo, BRANCH_D))).unwrap();
    assert_eq!(rebuilt_join.parent_count(), 2);
    assert_eq!(rebuilt_join.parent_id(0).unwrap(), tip(repo, BRANCH_B));
    assert_eq!(rebuilt_join.parent_id(1).unwrap(), tip(repo, BRANCH_C));
    assert_no_restack_residue(&discovered, &[OPERATION_ID]);
}

#[test]
fn the_join_merge_gate_refuses_a_branch_that_is_not_a_stack_node() {
    let scenario = join_merge_gate_scenario("restack-join-gate-unknown");
    let path = scenario.repo_path();

    evaluate_join_merge_gate(path, &scenario.validated, BRANCH_B).unwrap();

    let unknown = evaluate_join_merge_gate(path, &scenario.validated, BRANCH_A).unwrap_err();
    assert_eq!(
        stack_rejection(unknown),
        StackRejection::JoinGateBranchUnknown { branch_name: BRANCH_A.to_string() }
    );
}

#[test]
fn the_join_merge_gate_opens_when_the_secondary_parent_was_squashed_into_the_trunk() {
    let scenario = join_merge_gate_scenario("restack-join-gate-squash");
    let path = scenario.repo_path();
    let repo = scenario.repo();

    let closed = evaluate_join_merge_gate(path, &scenario.validated, BRANCH_D).unwrap_err();
    assert_eq!(
        stack_rejection(closed),
        StackRejection::JoinMergeGateClosed {
            branch_name: BRANCH_D.to_string(),
            unmerged_secondary_parents: vec![BRANCH_C.to_string()],
        }
    );

    let squashed = commit_file(repo, scenario.trunk, &own_file(BRANCH_C), BRANCH_C, SQUASH_MESSAGE);
    repo.reference(MAIN_REF, squashed, true, REF_LOG).unwrap();

    let secondary = scenario.original(BRANCH_C);
    let fork = repo.merge_base(secondary, squashed).unwrap();
    let detector = StackMergeDetector::open(path, STACK_MERGE_DETECTION_MAX_COMMITS).unwrap();
    let detection = detector
        .detect(
            &secondary.to_string(),
            &fork.to_string(),
            &squashed.to_string(),
            StackMergeProviderHint::Unknown,
        )
        .unwrap();
    assert!(matches!(
        detection,
        StackMergeDetection::Merged { merge_kind: StackMergeKind::Squash, .. }
    ));

    evaluate_join_merge_gate(path, &scenario.validated, BRANCH_D).unwrap();
}

#[test]
fn listing_restore_points_reads_ref_targets_without_moving_branches() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-list");
    let refs_before = restore_points(scenario.repo());
    assert!(refs_before.len() >= LINEAR_BRANCHES.len());
    let git_dir_before = git_directory_snapshot(scenario.repo().path());
    assert!(git_dir_before.contains_key(Path::new("HEAD")));

    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert_eq!(points.len(), refs_before.len() / LINEAR_BRANCHES.len());
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    assert_eq!(point.branches.len(), scenario.validated.ordered_nodes().len());
    for branch_name in LINEAR_BRANCHES {
        let branch =
            point.branches.iter().find(|branch| branch.branch_name == branch_name).unwrap();
        assert_eq!(branch.target_oid, scenario.original(branch_name).to_string());
        assert_eq!(tip(scenario.repo(), branch_name), proposed(&preview, branch_name));
    }
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &scenario.validated,
            &InFlight(Vec::new())
        )
        .unwrap(),
        StackRestorePointStatus::Restorable,
    );
    assert_eq!(restore_points(scenario.repo()), refs_before);
    assert_eq!(git_directory_snapshot(scenario.repo().path()), git_dir_before);
}

#[test]
fn listing_restore_points_scopes_ref_reads_to_requested_operations() {
    let (scenario, _, _) = completed_linear_restack("restack-restore-scoped-list");
    let foreign_refs: Vec<_> = (0..FOREIGN_RESTORE_REF_COUNT)
        .map(|index| {
            let name = format!("{STACK_RESTACK_RESTORE_REF_PREFIX}foreign-{index:04}/stack/a");
            scenario
                .repo()
                .reference(&name, scenario.original(BRANCH_A), false, "foreign restore ref")
                .unwrap();
            name
        })
        .collect();
    assert!(foreign_refs.len() >= MIN_FOREIGN_RESTORE_REF_COUNT);

    let points = list_stack_restore_point_refs_for_operations(
        scenario.repo_path(),
        &[OPERATION_ID.to_string()],
    )
    .unwrap();

    let point = points
        .iter()
        .find(|point| point.operation_id == OPERATION_ID)
        .expect("requested restore point is present");
    assert_eq!(point.operation_id, OPERATION_ID);
    assert!(points.iter().all(|point| point.operation_id == OPERATION_ID));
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

// see NGG-430: a non-UTF-8 name, inside the restore namespace or anywhere
// else in packed-refs, must not fail the whole listing.
#[test]
fn listing_restore_points_tolerates_non_utf8_ref_names() {
    let (scenario, _, _) = completed_linear_restack("restack-restore-non-utf8");
    let baseline = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!baseline.is_empty());
    let prefix = STACK_RESTACK_RESTORE_REF_PREFIX.as_bytes();
    let foreign_tag = [NON_UTF8_TAG_PREFIX.as_bytes(), NON_UTF8_BYTES].concat();
    let non_utf8_branch =
        [prefix, FOREIGN_OPERATION_ID.as_bytes(), b"/stack/", NON_UTF8_BYTES].concat();
    let non_utf8_operation =
        [prefix, NON_UTF8_OPERATION_PREFIX.as_bytes(), NON_UTF8_BYTES, b"/", BRANCH_A.as_bytes()]
            .concat();
    let oid = scenario.original(BRANCH_A).to_string();
    append_packed_refs(&scenario, &[&foreign_tag, &non_utf8_branch, &non_utf8_operation], &oid);

    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();

    assert_eq!(points.len(), baseline.len() + NON_UTF8_RESTORE_GROUPS);
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    assert!(!point.invalid_ref);
    assert_eq!(point.branches.len(), LINEAR_BRANCHES.len());
    let foreign = points.iter().find(|point| point.operation_id == FOREIGN_OPERATION_ID).unwrap();
    assert!(foreign.invalid_ref);
    assert!(foreign.branches.is_empty());
    let escaped = format!("{NON_UTF8_OPERATION_PREFIX}{}", NON_UTF8_BYTES.escape_ascii());
    let unreadable = points.iter().find(|point| point.operation_id == escaped).unwrap();
    assert!(unreadable.invalid_ref);
    assert!(unreadable.branches.is_empty());
}

#[test]
fn listing_restore_points_classifies_in_flight_and_already_applied() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-list-in-flight");
    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!points.is_empty());
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    let mut running = operation.clone();
    running.state = StackOperationState::Running;
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &scenario.validated,
            &InFlight(vec![running])
        )
        .unwrap(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::OperationInFlight },
    );
    restore(&scenario, &scenario.validated, &operation).unwrap();
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &scenario.validated,
            &InFlight(Vec::new())
        )
        .unwrap(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::AlreadyApplied },
    );
}

#[test]
fn listing_restore_points_classifies_mismatch_unfinished_and_missing_branch() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-list-refusals");
    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!points.is_empty());
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    let mut mismatched = operation.clone();
    mismatched.id = StackOperationId::new(FOREIGN_OPERATION_ID.to_string());
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &mismatched,
            &scenario.validated,
            &InFlight(Vec::new())
        )
        .unwrap(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::OperationMismatch },
    );
    let mut foreign_stack = operation.clone();
    foreign_stack.stack_id = StackId::new(FOREIGN_STACK_ID.to_string());
    let mut foreign_kind = operation.clone();
    foreign_kind.kind = StackOperationKind::Submit;
    for past_the_id_check in [&foreign_stack, &foreign_kind] {
        assert_eq!(past_the_id_check.id.as_str(), point.operation_id);
        assert_eq!(
            inspect_stack_restore_point(
                scenario.repo_path(),
                point,
                past_the_id_check,
                &scenario.validated,
                &InFlight(Vec::new())
            )
            .unwrap(),
            StackRestorePointStatus::Refused {
                reason: StackRestorePointRefusal::OperationMismatch
            },
        );
    }
    let mut unfinished = operation.clone();
    unfinished.state = StackOperationState::Running;
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &unfinished,
            &scenario.validated,
            &InFlight(Vec::new())
        )
        .unwrap(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::OperationUnfinished },
    );
    scenario.repo().find_reference(&format!("{REF_PREFIX}{BRANCH_B}")).unwrap().delete().unwrap();
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &scenario.validated,
            &InFlight(Vec::new())
        )
        .unwrap(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::BranchMissing },
    );
}

// see NGG-430: a half-applied restore whose worktree still holds the
// restacked tree lists as checkout stale, so the refresh stays reachable.
#[test]
fn listing_restore_points_reports_a_stale_checkout_until_it_is_refreshed() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-list-stale");
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!points.is_empty());
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    let inspect = || {
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &scenario.validated,
            &InFlight(Vec::new()),
        )
        .unwrap()
    };

    assert_eq!(
        inspect(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::CheckoutStale },
    );
    let refreshed = refresh(&scenario, &scenario.validated, &operation).unwrap();
    assert_eq!(refreshed.refreshed_checkouts.len(), ONE_RESTORE_SCOPE);
    assert_eq!(inspect(), StackRestorePointStatus::Restorable);
    drop(linked);
    unlink_worktree(&scenario);
}

// see NGG-430: a linked worktree whose directory was deleted without a prune
// holds no tree, so it neither breaks the listing nor reads as stale.
#[test]
fn listing_restore_points_skips_a_prunable_worktree_whose_directory_is_gone() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-list-prunable");
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    drop(linked);
    std::fs::remove_dir_all(scenario.fixture.root().join(LINKED_WORKTREE)).unwrap();
    let listed = list_worktrees(scenario.repo_path()).unwrap();
    assert!(listed.iter().any(|worktree| !worktree.prunable), "the main worktree must be listed");
    let prunable: Vec<_> = listed.iter().filter(|worktree| worktree.prunable).collect();
    assert_eq!(prunable.len(), ONE_RESTORE_SCOPE);
    assert_eq!(prunable[0].branch_name.as_deref(), Some(BRANCH_C));
    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!points.is_empty());
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();

    let status = inspect_stack_restore_point(
        scenario.repo_path(),
        point,
        &operation,
        &scenario.validated,
        &InFlight(Vec::new()),
    )
    .unwrap();

    assert_eq!(status, StackRestorePointStatus::Restorable);
    let refused = refresh(&scenario, &scenario.validated, &operation).unwrap_err();
    match stack_rejection(refused) {
        StackRejection::StackCheckoutRefreshNothingStale { operation_id } => {
            assert_eq!(operation_id, OPERATION_ID);
        }
        other => panic!("expected a nothing-stale rejection: {other:?}"),
    }
    let worktree = scenario.repo().find_worktree(LINKED_WORKTREE_NAME).unwrap();
    worktree.prune(Some(&mut git2::WorktreePruneOptions::new())).unwrap();
}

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

// see NGG-501: a locked worktree whose directory is gone still binds its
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

#[test]
fn restore_moves_a_branch_with_a_deleted_unpruned_checkout() {
    let (scenario, operation, _) = completed_linear_restack("restore-deleted-checkout");
    let linked = link_worktree(&scenario, BRANCH_C);
    drop(linked);
    std::fs::remove_dir_all(scenario.fixture.root().join(LINKED_WORKTREE)).unwrap();

    let restored = restore(&scenario, &scenario.validated, &operation).unwrap();

    assert!(!restored.restored_refs.is_empty());
    assert_eq!(tip(scenario.repo(), BRANCH_C), scenario.original(BRANCH_C));
    let worktree = scenario.repo().find_worktree(LINKED_WORKTREE_NAME).unwrap();
    worktree.prune(Some(&mut git2::WorktreePruneOptions::new())).unwrap();
}

// see NGG-501: listing and restoring must agree on a locked worktree whose
// directory is gone; both refuse the same typed missing-checkout rejection.
#[test]
fn restore_points_agree_a_locked_worktree_with_a_deleted_directory_is_refused() {
    let (scenario, operation, _) = completed_linear_restack("restore-locked-deleted-checkout");
    let linked = link_worktree(&scenario, BRANCH_C);
    drop(linked);
    let worktree = scenario.repo().find_worktree(LINKED_WORKTREE_NAME).unwrap();
    worktree.lock(Some(WORKTREE_LOCK_REASON)).unwrap();
    std::fs::remove_dir_all(scenario.fixture.root().join(LINKED_WORKTREE)).unwrap();
    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();

    let status = inspect_stack_restore_point(
        scenario.repo_path(),
        point,
        &operation,
        &scenario.validated,
        &InFlight(Vec::new()),
    )
    .unwrap();

    assert_eq!(
        status,
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::CheckoutMissing },
    );
    let refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();
    match stack_rejection(refused) {
        StackRejection::CheckedOutBranchMissing { branch_name, worktree_path } => {
            assert_eq!(branch_name, BRANCH_C);
            assert!(worktree_path.contains(LINKED_WORKTREE), "{worktree_path}");
        }
        other => panic!("expected a missing locked checkout refusal: {other:?}"),
    }
    let mut options = git2::WorktreePruneOptions::new();
    options.locked(true);
    worktree.prune(Some(&mut options)).unwrap();
}

// see NGG-430: a restore that moved every branch back still leaves a stale
// checkout to refresh, so the listing must not call it already applied.
#[test]
fn listing_restore_points_prefers_a_stale_checkout_over_already_applied() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-list-stale-applied");
    let linked = link_worktree(&scenario, BRANCH_C);
    for branch_name in LINEAR_BRANCHES {
        revert_ref(&scenario, branch_name);
    }
    scenario.assert_refs_at_originals();
    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!points.is_empty());
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    let inspect = || {
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &scenario.validated,
            &InFlight(Vec::new()),
        )
        .unwrap()
    };

    assert_eq!(
        inspect(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::CheckoutStale },
    );
    let refreshed = refresh(&scenario, &scenario.validated, &operation).unwrap();
    assert_eq!(refreshed.refreshed_checkouts.len(), ONE_RESTORE_SCOPE);
    assert_eq!(
        inspect(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::AlreadyApplied },
    );
    drop(linked);
    unlink_worktree(&scenario);
}

// see NGG-430: the caller's own checkout cannot be refreshed, so the listing
// names it apart and the panel shows a hint instead of the refresh action.
#[test]
fn listing_restore_points_marks_a_stale_main_checkout_as_unrefreshable() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-list-stale-main");
    let repo = scenario.repo();
    repo.set_head(&format!("{REF_PREFIX}{BRANCH_C}")).unwrap();
    let mut builder = git2::build::CheckoutBuilder::new();
    builder.force();
    repo.checkout_head(Some(&mut builder)).unwrap();
    revert_ref(&scenario, BRANCH_C);
    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!points.is_empty());
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();

    let status = inspect_stack_restore_point(
        scenario.repo_path(),
        point,
        &operation,
        &scenario.validated,
        &InFlight(Vec::new()),
    )
    .unwrap();

    assert_eq!(
        status,
        StackRestorePointStatus::Refused {
            reason: StackRestorePointRefusal::CheckoutStaleUnrefreshable
        },
    );
    let refused = refresh(&scenario, &scenario.validated, &operation).unwrap_err();
    match stack_rejection(refused) {
        StackRejection::StackCheckoutRefreshMainWorktree { branch_name, .. } => {
            assert_eq!(branch_name, BRANCH_C);
        }
        other => panic!("expected a main checkout rejection: {other:?}"),
    }
}

#[test]
fn listing_restore_points_marks_lost_stack_membership_as_refused() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-list-changed");
    let trimmed = stack_without_leaf(&scenario, BRANCH_C);
    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!points.is_empty());
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &trimmed,
            &InFlight(Vec::new())
        )
        .unwrap(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::StackChanged },
    );
    for branch_name in LINEAR_BRANCHES {
        assert_eq!(tip(scenario.repo(), branch_name), proposed(&preview, branch_name));
    }
}

#[test]
fn listing_restore_points_refuses_missing_ref_and_diverged_tip() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-list-missing");
    let points = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!points.is_empty());
    let point = points.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    branch_commit(scenario.repo(), BRANCH_B, tip(scenario.repo(), BRANCH_B));
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &scenario.validated,
            &InFlight(Vec::new())
        )
        .unwrap(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::TipDiverged },
    );
    scenario.repo().find_reference(&restore_name(BRANCH_A)).unwrap().delete().unwrap();
    let incomplete = list_stack_restore_point_refs(scenario.repo_path()).unwrap();
    assert!(!incomplete.is_empty());
    let point = incomplete.iter().find(|point| point.operation_id == OPERATION_ID).unwrap();
    assert_eq!(
        inspect_stack_restore_point(
            scenario.repo_path(),
            point,
            &operation,
            &scenario.validated,
            &InFlight(Vec::new())
        )
        .unwrap(),
        StackRestorePointStatus::Refused { reason: StackRestorePointRefusal::PointMissing },
    );
}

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
fn restore_refuses_a_stack_whose_membership_changed_since_the_restore_point() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-membership");
    let trimmed = stack_without_leaf(&scenario, BRANCH_C);
    assert_eq!(trimmed.ordered_nodes().len(), LINEAR_BRANCHES.len() - 1);

    let refused = restore(&scenario, &trimmed, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::RestackRestoreStackChanged { stack_id, changed_branches } => {
            assert_eq!(stack_id, scenario.validated.stack().id.as_str());
            assert_eq!(changed_branches, vec![BRANCH_C.to_string()]);
        }
        other => panic!("expected a changed stack: {other:?}"),
    }
    for branch_name in LINEAR_BRANCHES {
        assert_eq!(tip(scenario.repo(), branch_name), proposed(&preview, branch_name));
    }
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

// see NGG-418: finish() writes the restore point and deletes backups before
// the terminal transition; when that transition itself fails, conclude()
// routes into fail(), leaving a Failed operation with a consumable point.
#[test]
fn restore_succeeds_for_a_failed_operation_whose_restore_point_survived_completion_failure() {
    let scenario = linear_scenario("restack-restore-failed-consumable");
    let preview = scenario.preview();
    let mut journal =
        RecordingJournal { fault: Some(Fault::Completion), ..RecordingJournal::default() };

    let error = apply_with(&scenario, &(), &mut journal).unwrap_err();

    assert_injected(error);
    let operation = journal.operation.clone().unwrap();
    assert!(matches!(operation.state, StackOperationState::Failed { .. }));
    assert!(restack_backups(scenario.repo()).is_empty());
    assert_restore_point_covers(&scenario, &LINEAR_BRANCHES);

    let restored = restore(&scenario, &scenario.validated, &operation).unwrap();

    assert_eq!(restored.restored_refs.len(), LINEAR_BRANCHES.len());
    for branch_name in LINEAR_BRANCHES {
        let entry =
            restored.restored_refs.iter().find(|entry| entry.branch_name == branch_name).unwrap();
        assert_eq!(entry.restored_oid, scenario.original(branch_name).to_string());
        assert_eq!(entry.reverted_oid, proposed(&preview, branch_name).to_string());
    }
    scenario.assert_refs_at_originals();
    assert_restore_point_covers(&scenario, &LINEAR_BRANCHES);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn completing_a_restack_keeps_the_restore_point_of_an_earlier_operation() {
    let scenario = linear_scenario("restack-restore-earlier");
    let member = format!("{STACK_RESTACK_RESTORE_REF_PREFIX}{EARLIER_OPERATION_ID}/{BRANCH_A}");
    let foreign = format!(
        "{STACK_RESTACK_RESTORE_REF_PREFIX}{EARLIER_OPERATION_ID}/{FOREIGN_RESTORE_BRANCH}"
    );
    scenario.repo().reference(&member, scenario.original(BRANCH_A), true, REF_LOG).unwrap();
    scenario.repo().reference(&foreign, scenario.trunk, true, REF_LOG).unwrap();
    let mut journal = RecordingJournal::default();

    let operation = apply_with(&scenario, &(), &mut journal).unwrap();

    assert_eq!(operation.state, StackOperationState::Completed);
    let recorded = restore_points(scenario.repo());
    assert!(recorded.len() > LINEAR_BRANCHES.len());
    assert_eq!(recorded.len(), LINEAR_BRANCHES.len() + EARLIER_RESTORE_POINTS);
    assert!(recorded.contains(&member), "an earlier restore point survives: {recorded:?}");
    assert!(recorded.contains(&foreign), "a foreign restore point survives: {recorded:?}");
    for branch_name in LINEAR_BRANCHES {
        assert!(recorded.contains(&restore_name(branch_name)));
    }
}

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
fn restore_refuses_an_operation_that_is_not_a_restack_of_this_stack() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-mismatch");
    let mut submitted = operation.clone();
    submitted.kind = StackOperationKind::Submit;

    let refused = restore(&scenario, &scenario.validated, &submitted).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::RestackRestoreOperationMismatch { operation_id } => {
            assert_eq!(operation_id, OPERATION_ID);
        }
        other => panic!("expected an operation mismatch: {other:?}"),
    }
    for branch_name in LINEAR_BRANCHES {
        assert_eq!(tip(scenario.repo(), branch_name), proposed(&preview, branch_name));
    }
    assert_eq!(restore_points(scenario.repo()).len(), LINEAR_BRANCHES.len());
}

#[test]
fn restore_refuses_a_node_whose_branch_was_deleted_after_the_restack() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-deleted");
    let deleted = format!("{REF_PREFIX}{BRANCH_C}");
    scenario.repo().find_reference(&deleted).unwrap().delete().unwrap();

    let refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::RestackRestoreBranchMissing { branch_name, ref_name } => {
            assert_eq!(branch_name, BRANCH_C);
            assert_eq!(ref_name, deleted);
        }
        other => panic!("expected a missing branch: {other:?}"),
    }
    assert_eq!(tip(scenario.repo(), BRANCH_A), proposed(&preview, BRANCH_A));
    assert_eq!(tip(scenario.repo(), BRANCH_B), proposed(&preview, BRANCH_B));
    assert_eq!(restore_points(scenario.repo()).len(), LINEAR_BRANCHES.len());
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

// see NGG-426: a half-applied restore is a stale worktree, not uncommitted
// work, and the refusal must say so or the retry never resolves.
#[test]
fn restore_refuses_a_retry_whose_checked_out_node_was_already_reverted_as_stale() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-retry");
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    assert_eq!(tip(scenario.repo(), BRANCH_C), scenario.original(BRANCH_C));

    let refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::CheckedOutBranchStale { branch_name, head_oid, stale_oid, .. } => {
            assert_eq!(branch_name, BRANCH_C);
            assert_eq!(head_oid, scenario.original(BRANCH_C).to_string());
            assert_eq!(stale_oid, proposed(&preview, BRANCH_C).to_string());
        }
        other => panic!("expected a stale checkout rejection: {other:?}"),
    }
    assert_eq!(tip(scenario.repo(), BRANCH_A), proposed(&preview, BRANCH_A));
    assert_eq!(tip(scenario.repo(), BRANCH_B), proposed(&preview, BRANCH_B));
    assert_restore_point_covers(&scenario, &LINEAR_BRANCHES);
    drop(linked);
    unlink_worktree(&scenario);
}

// see NGG-426: a node whose ref this restore does not move must not be able to
// refuse it, however dirty its worktree is.
#[test]
fn restore_ignores_a_dirty_checkout_whose_ref_does_not_move() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-sibling-dirty");
    revert_ref(&scenario, BRANCH_C);
    let linked = link_worktree(&scenario, BRANCH_C);
    let untracked = linked.workdir().unwrap().join(UNTRACKED_FILE);
    std::fs::write(&untracked, BRANCH_CONTENT).unwrap();
    assert!(!linked.statuses(None).unwrap().is_empty());

    let restored = restore(&scenario, &scenario.validated, &operation).unwrap();

    assert_eq!(restored.restored_refs.len(), LINEAR_BRANCHES.len());
    scenario.assert_refs_at_originals();
    assert!(untracked.exists());
    assert!(!linked.statuses(None).unwrap().is_empty());
    drop(linked);
    unlink_worktree(&scenario);
}

// see NGG-426: the stuck retry resolves through an explicit refresh, never by
// the restore silently discarding the worktree itself.
#[test]
fn refreshing_a_stale_checkout_lets_the_half_applied_restore_finish() {
    let (scenario, operation, preview) = completed_linear_restack("restack-restore-refresh");
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    restore(&scenario, &scenario.validated, &operation).unwrap_err();

    let refreshed = refresh(&scenario, &scenario.validated, &operation).unwrap();

    assert_eq!(refreshed.operation_id, operation.id);
    assert_eq!(refreshed.stack_id, scenario.validated.stack().id);
    assert_eq!(refreshed.refreshed_checkouts.len(), 1);
    let entry = &refreshed.refreshed_checkouts[0];
    assert_eq!(entry.branch_name, BRANCH_C);
    assert_eq!(entry.head_oid, scenario.original(BRANCH_C).to_string());
    assert_eq!(entry.stale_oid, proposed(&preview, BRANCH_C).to_string());
    assert!(linked.statuses(None).unwrap().is_empty());

    let restored = restore(&scenario, &scenario.validated, &operation).unwrap();

    assert_eq!(restored.restored_refs.len(), LINEAR_BRANCHES.len());
    scenario.assert_refs_at_originals();
    drop(linked);
    unlink_worktree(&scenario);
}

#[test]
fn refresh_rejects_replaced_worktree_directory() {
    run_refresh_directory_swap(false);
}

#[test]
fn refresh_rejects_replaced_admin_directory() {
    run_refresh_directory_swap(true);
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

// see NGG-426: refreshing discards a working tree, so the user's own checkout
// is never a target of the stack panel affordance.
#[test]
fn refresh_refuses_the_repository_own_checkout() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-refresh-main");
    let repo = scenario.repo();
    repo.set_head(&format!("{REF_PREFIX}{BRANCH_C}")).unwrap();
    let mut builder = git2::build::CheckoutBuilder::new();
    builder.force();
    repo.checkout_head(Some(&mut builder)).unwrap();
    revert_ref(&scenario, BRANCH_C);

    let refused = refresh(&scenario, &scenario.validated, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::StackCheckoutRefreshMainWorktree { branch_name, .. } => {
            assert_eq!(branch_name, BRANCH_C);
        }
        other => panic!("expected a main checkout rejection: {other:?}"),
    }
    assert!(!repo.statuses(None).unwrap().is_empty());
}

#[test]
fn refresh_refuses_when_no_checkout_is_stale() {
    let (scenario, operation, _) = completed_linear_restack("restack-restore-refresh-none");

    let refused = refresh(&scenario, &scenario.validated, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::StackCheckoutRefreshNothingStale { operation_id } => {
            assert_eq!(operation_id, OPERATION_ID);
        }
        other => panic!("expected a nothing-stale rejection: {other:?}"),
    }
}

#[test]
fn refresh_refuses_the_callers_linked_checkout_through_a_canonical_alias() {
    let (scenario, operation, _) = completed_linear_restack("refresh-caller-linked-alias");
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    let alias = linked.workdir().unwrap().join(".");
    let tracked = linked.workdir().unwrap().join(TRACKED_FILE);
    let content_before = std::fs::read(&tracked).unwrap();
    let index_path = linked.index().unwrap().path().unwrap().to_path_buf();
    let index_before = std::fs::read(&index_path).unwrap();

    let tip_before = tip(scenario.repo(), BRANCH_C);

    let refused = refresh_stack_restore_checkouts(
        alias.to_str().unwrap(),
        &scenario.validated,
        &operation,
        &InFlight(Vec::new()),
    )
    .unwrap_err();

    match stack_rejection(refused) {
        StackRejection::StackCheckoutRefreshMainWorktree { branch_name, worktree_path } => {
            assert_eq!(branch_name, BRANCH_C);
            assert_eq!(
                Path::new(&worktree_path).canonicalize().unwrap(),
                alias.canonicalize().unwrap()
            );
        }
        other => panic!("expected a caller checkout rejection: {other:?}"),
    }
    assert_eq!(std::fs::read(&tracked).unwrap(), content_before);
    assert_eq!(std::fs::read(&index_path).unwrap(), index_before);
    assert_eq!(tip(scenario.repo(), BRANCH_C), tip_before);
    drop(linked);
    unlink_worktree(&scenario);
}

#[test]
fn refresh_refuses_a_second_sorted_caller_before_touching_the_first_target() {
    let (scenario, operation, preview) = completed_linear_restack("refresh-second-caller");
    let first = link_named_worktree(&scenario, BRANCH_B, FIRST_WORKTREE_NAME, FIRST_WORKTREE_NAME);
    let second =
        link_named_worktree(&scenario, BRANCH_C, SECOND_WORKTREE_NAME, SECOND_WORKTREE_NAME);
    revert_ref(&scenario, BRANCH_B);
    revert_ref(&scenario, BRANCH_C);
    let first_file = first.workdir().unwrap().join(TRACKED_FILE);
    let first_before = std::fs::read(&first_file).unwrap();
    let first_index_path = first.index().unwrap().path().unwrap().to_path_buf();
    let first_index_before = std::fs::read(&first_index_path).unwrap();
    assert_eq!(
        first_before,
        file_at(scenario.repo(), proposed(&preview, BRANCH_B), TRACKED_FILE).as_bytes()
    );

    let refused = refresh_stack_restore_checkouts(
        second.workdir().unwrap().to_str().unwrap(),
        &scenario.validated,
        &operation,
        &InFlight(Vec::new()),
    )
    .unwrap_err();

    match stack_rejection(refused) {
        StackRejection::StackCheckoutRefreshMainWorktree { branch_name, .. } => {
            assert_eq!(branch_name, BRANCH_C);
        }
        other => panic!("expected caller checkout rejection: {other:?}"),
    }
    assert_eq!(std::fs::read(&first_file).unwrap(), first_before);
    assert_eq!(std::fs::read(&first_index_path).unwrap(), first_index_before);
    drop(first);
    drop(second);
    unlink_named_worktree(&scenario, FIRST_WORKTREE_NAME);
    unlink_named_worktree(&scenario, SECOND_WORKTREE_NAME);
}

#[test]
fn refresh_refuses_recreated_untracked_content_at_a_removed_restore_path() {
    let mut scenario = linear_scenario("refresh-recreated-untracked");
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
fn unrelated_untracked_file_does_not_hide_a_stale_checkout() {
    let (scenario, operation, _) = completed_linear_restack("refresh-unrelated-untracked");
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    let untracked = linked.workdir().unwrap().join(UNTRACKED_FILE);
    std::fs::write(&untracked, RECREATED_CONTENT).unwrap();

    let refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();
    match stack_rejection(refused) {
        StackRejection::CheckedOutBranchStale { branch_name, .. } => {
            assert_eq!(branch_name, BRANCH_C);
        }
        other => panic!("expected stale checkout rejection: {other:?}"),
    }
    let refreshed = refresh(&scenario, &scenario.validated, &operation).unwrap();
    assert_eq!(refreshed.refreshed_checkouts.len(), 1);
    assert_eq!(std::fs::read_to_string(&untracked).unwrap(), RECREATED_CONTENT);
    drop(linked);
    unlink_worktree(&scenario);
}

#[test]
fn refresh_refuses_a_pruned_restacked_commit_without_blocking_restore() {
    let (scenario, operation, preview) = completed_linear_restack("refresh-pruned-commit");
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    let restacked = proposed(&preview, BRANCH_C);
    let oid = restacked.to_string();
    let loose_object = scenario.repo().path().join("objects").join(&oid[..2]).join(&oid[2..]);
    assert!(loose_object.is_file());
    std::fs::remove_file(&loose_object).unwrap();
    let reopened = Repository::open(scenario.repo_path()).unwrap();
    assert_eq!(reopened.find_commit(restacked).unwrap_err().code(), git2::ErrorCode::NotFound);

    let refused = refresh(&scenario, &scenario.validated, &operation).unwrap_err();

    match stack_rejection(refused) {
        StackRejection::StackCheckoutRefreshNothingStale { .. } => {}
        other => panic!("expected a missing-object refresh refusal: {other:?}"),
    }
    restore(&scenario, &scenario.validated, &operation).unwrap();
    scenario.assert_refs_at_originals();
    drop(linked);
    unlink_worktree(&scenario);
}

#[test]
fn refresh_propagates_a_restacked_oid_that_is_not_a_commit() {
    let (scenario, mut operation, _) = completed_linear_restack("refresh-noncommit-oid");
    let linked = link_worktree(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_C);
    let blob_oid = scenario.repo().blob(b"not a commit").unwrap();
    let changed = operation
        .steps
        .iter_mut()
        .filter(|step| step.branch_name == BRANCH_C)
        .map(|step| match &mut step.action {
            StackStepAction::RefUpdate { new_oid, .. } => {
                *new_oid = blob_oid.to_string();
                true
            }
            _ => false,
        })
        .filter(|changed| *changed)
        .count();
    assert!(changed > 0);

    let error = refresh(&scenario, &scenario.validated, &operation).unwrap_err();

    assert!(matches!(error, Error::Git { operation: "stack_restack_refs", .. }));
    drop(linked);
    unlink_worktree(&scenario);
}

#[test]
fn refresh_reports_completed_paths_when_a_later_checkout_index_is_locked() {
    let (scenario, operation, preview) = completed_linear_restack("refresh-partial-index-lock");
    let first = link_named_worktree(&scenario, BRANCH_B, FIRST_WORKTREE_NAME, FIRST_WORKTREE_NAME);
    let second =
        link_named_worktree(&scenario, BRANCH_C, SECOND_WORKTREE_NAME, SECOND_WORKTREE_NAME);
    let third = link_named_worktree(&scenario, BRANCH_A, THIRD_WORKTREE_NAME, THIRD_WORKTREE_NAME);
    revert_ref(&scenario, BRANCH_B);
    revert_ref(&scenario, BRANCH_C);
    revert_ref(&scenario, BRANCH_A);
    let first_path = canonical_workdir_path(&first);
    let second_path = canonical_workdir_path(&second);
    let third_path = canonical_workdir_path(&third);
    let second_before = std::fs::read(second.workdir().unwrap().join(TRACKED_FILE)).unwrap();
    let second_target = file_at(scenario.repo(), scenario.original(BRANCH_C), TRACKED_FILE);
    assert_ne!(second_before, second_target.as_bytes());
    let index_lock = second.index().unwrap().path().unwrap().with_extension("lock");
    std::fs::write(&index_lock, b"").unwrap();

    let failed = refresh(&scenario, &scenario.validated, &operation).unwrap_err();

    match failed {
        Error::StackCheckoutRefreshFailed {
            branch,
            path,
            completed_paths,
            untouched_paths,
            source,
        } => {
            assert_eq!(branch, BRANCH_C);
            assert_eq!(path, second_path);
            assert_eq!(completed_paths, vec![first_path.clone()]);
            assert_eq!(untouched_paths, vec![third_path.clone()]);
            assert!(completed_paths.iter().all(|path| !path.ends_with('/')));
            assert!(!path.ends_with('/'));
            assert!(untouched_paths.iter().all(|path| !path.ends_with('/')));
            assert!(source.to_string().contains("stack_restack_refs"));
            let message = Error::StackCheckoutRefreshFailed {
                branch,
                path,
                completed_paths,
                untouched_paths,
                source,
            }
            .to_string();
            assert!(message.contains(&first_path));
            assert!(message.contains(&second_path));
        }
        other => panic!("expected a partial refresh failure: {other:?}"),
    }
    assert_eq!(
        std::fs::read(first.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        file_at(scenario.repo(), scenario.original(BRANCH_B), TRACKED_FILE).as_bytes()
    );
    assert_eq!(
        std::fs::read(second.workdir().unwrap().join(TRACKED_FILE)).unwrap(),
        second_target.as_bytes()
    );
    std::fs::remove_file(index_lock).unwrap();
    let index_tree = second.index().unwrap().write_tree_to(scenario.repo()).unwrap();
    let stale_tree = scenario.repo().find_commit(proposed(&preview, BRANCH_C)).unwrap().tree_id();
    assert_eq!(index_tree, stale_tree);
    let restore_refused = restore(&scenario, &scenario.validated, &operation).unwrap_err();
    assert!(matches!(
        stack_rejection(restore_refused),
        StackRejection::CheckedOutBranchStale { .. }
    ));
    let retried = refresh(&scenario, &scenario.validated, &operation).unwrap();
    assert_eq!(retried.refreshed_checkouts.len(), 2);
    assert_eq!(
        retried
            .refreshed_checkouts
            .iter()
            .map(|checkout| checkout.worktree_path.as_str())
            .collect::<Vec<_>>(),
        vec![second_path.as_str(), third_path.as_str()]
    );
    let head_tree_id = second.head().unwrap().peel_to_tree().unwrap().id();
    let mut refreshed_index = second.index().unwrap();
    refreshed_index.read(true).unwrap();
    let index_tree = refreshed_index.write_tree_to(scenario.repo()).unwrap();
    assert_eq!(index_tree, head_tree_id);
    restore(&scenario, &scenario.validated, &operation).unwrap();
    drop(first);
    drop(second);
    drop(third);
    unlink_named_worktree(&scenario, FIRST_WORKTREE_NAME);
    unlink_named_worktree(&scenario, SECOND_WORKTREE_NAME);
    unlink_named_worktree(&scenario, THIRD_WORKTREE_NAME);
}

fn canonical_workdir_path(repository: &Repository) -> String {
    repository.workdir().unwrap().canonicalize().unwrap().to_str().unwrap().to_string()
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

// see NGG-417: repeated restacks each write their own operation-scoped restore
// point and nothing deletes the old ones; retention must bound the count.
#[test]
fn repeated_restacks_accumulate_restore_scopes_until_pruned_to_a_bounded_count() {
    let scenario = linear_scenario("restack-restore-retention");
    let mut operation_ids: Vec<StackOperationId> = Vec::with_capacity(RETENTION_ATTEMPTS);
    let mut validated = discover(&scenario.fixture);
    for index in 0..RETENTION_ATTEMPTS {
        let operation_id = StackOperationId::new(format!("retention-op-{index}"));
        let preview = preview_restack(
            scenario.repo_path(),
            &validated,
            STACK_RESTACK_MAX_REPLAY_COMMITS,
            git_engine::StructuralPolicy::Enabled,
        )
        .unwrap();
        let root = scenario.pause_root();
        let mut journal = RecordingJournal::default();
        let operation = apply_restack(
            scenario.context(&root),
            &operation_id,
            &validated,
            &preview,
            &(),
            &mut journal,
        )
        .unwrap();
        assert_eq!(operation.state, StackOperationState::Completed);
        operation_ids.push(operation_id);
        advance_trunk(scenario.repo());
        validated = discover(&scenario.fixture);
    }

    let before = list_restore_point_operations(scenario.repo_path()).unwrap();
    let population = before.len();
    assert!(
        population >= RETENTION_ATTEMPTS,
        "expected at least the {RETENTION_ATTEMPTS} scopes this test just created, saw {population}"
    );
    assert_eq!(population, RETENTION_ATTEMPTS);
    for operation_id in &operation_ids {
        assert!(before.contains(operation_id.as_str()));
    }

    let stale: BTreeSet<String> = operation_ids
        .iter()
        .take(RETENTION_ATTEMPTS - RETENTION_KEEP)
        .map(|operation_id| operation_id.as_str().to_string())
        .collect();
    assert_eq!(stale.len(), RETENTION_ATTEMPTS - RETENTION_KEEP);

    delete_restore_points(scenario.repo_path(), &stale).unwrap();

    let after = list_restore_point_operations(scenario.repo_path()).unwrap();
    assert_eq!(after.len(), RETENTION_KEEP, "pruning must leave exactly the retained window");
    for operation_id in operation_ids.iter().skip(RETENTION_ATTEMPTS - RETENTION_KEEP) {
        assert!(
            after.contains(operation_id.as_str()),
            "{} must survive retention",
            operation_id.as_str()
        );
    }
    for operation_id in operation_ids.iter().take(RETENTION_ATTEMPTS - RETENTION_KEEP) {
        assert!(!after.contains(operation_id.as_str()), "{} must be pruned", operation_id.as_str());
    }
    assert_eq!(restore_points(scenario.repo()).len(), RETENTION_KEEP * LINEAR_BRANCHES.len());
}

// see NGG-425: two operations over one stack each keep their own restore scope,
// and the standard residue guard must accept that steady state.
#[test]
fn a_second_restack_of_one_stack_keeps_both_restore_scopes_and_leaves_no_residue() {
    let scenario = linear_scenario("restack-restore-two-scopes");
    let first_id = StackOperationId::new(FIRST_RESTACK_OPERATION_ID.to_string());
    let second_id = StackOperationId::new(SECOND_RESTACK_OPERATION_ID.to_string());
    let mut first_journal = RecordingJournal::default();

    let first = apply_under(&scenario, &first_id, &scenario.validated, &mut first_journal);

    assert_eq!(first.state, StackOperationState::Completed);
    advance_trunk(scenario.repo());
    let rediscovered = discover(&scenario.fixture);
    assert_eq!(rediscovered.ordered_nodes().len(), scenario.validated.ordered_nodes().len());
    let mut second_journal = RecordingJournal::default();

    let second = apply_under(&scenario, &second_id, &rediscovered, &mut second_journal);

    assert_eq!(second.state, StackOperationState::Completed);
    let ran = [FIRST_RESTACK_OPERATION_ID, SECOND_RESTACK_OPERATION_ID];
    let scopes = list_restore_point_operations(scenario.repo_path()).unwrap();
    assert_eq!(scopes.len(), ran.len(), "each operation keeps its own scope: {scopes:?}");
    for operation_id in ran {
        assert!(scopes.contains(operation_id), "{operation_id} must survive: {scopes:?}");
    }
    assert_eq!(
        restore_points(scenario.repo()).len(),
        ran.len() * scenario.validated.ordered_nodes().len()
    );
    assert_no_restack_residue(&scenario, &ran);
}

// see NGG-417: stack_operation rows are never FK'd to stack, so deleting a
// stack needs an explicit, separate git-ref cleanup step; it must not touch
// another operation's restore scope.
#[test]
fn deleting_a_stack_removes_every_restore_ref_in_its_scope_and_spares_foreign_scopes() {
    let (scenario, operation, _preview) = completed_linear_restack("restack-restore-delete-stack");
    let foreign = format!(
        "{STACK_RESTACK_RESTORE_REF_PREFIX}{DELETED_STACK_FOREIGN_OPERATION_ID}/{DELETED_STACK_FOREIGN_BRANCH}"
    );
    scenario.repo().reference(&foreign, scenario.trunk, true, REF_LOG).unwrap();

    let before = list_restore_point_operations(scenario.repo_path()).unwrap();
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
    delete_restore_points(scenario.repo_path(), &deleted_stack_operation_ids).unwrap();

    let remaining_refs = restore_points(scenario.repo());
    for branch_name in LINEAR_BRANCHES {
        assert!(
            !remaining_refs.contains(&restore_name(branch_name)),
            "the deleted stack's restore ref must not survive: {branch_name}"
        );
    }
    assert!(remaining_refs.contains(&foreign), "a foreign stack's restore point must survive");

    let after = list_restore_point_operations(scenario.repo_path()).unwrap();
    assert_eq!(after.len(), ONE_RESTORE_SCOPE);
    assert!(after.contains(DELETED_STACK_FOREIGN_OPERATION_ID));
    assert!(!after.contains(operation.id.as_str()));
}

fn edge_for<'a>(edges: &'a [StackPreviewEdge], child_branch: &str) -> &'a StackPreviewEdge {
    edges.iter().find(|edge| edge.child_branch == child_branch).unwrap()
}

// see NGG-412: a restack preview must carry both topologies so the frontend
// can draw a before/after mini-DAG without re-deriving stack shape itself.
#[test]
fn restack_preview_edges_carry_distinct_before_and_after_resolution() {
    let scenario = conflicted_tree_scenario("restack-preview-edges");
    let preview = scenario.preview();
    let expected_edge_count = scenario.validated.ordered_nodes().len();
    assert_eq!(preview.before_edges.len(), expected_edge_count);
    assert_eq!(preview.after_edges.len(), expected_edge_count);

    assert!(
        preview.before_edges.iter().all(|edge| edge.child_oid.is_some()),
        "every branch's before position is known ahead of any replay"
    );

    assert_eq!(edge_for(&preview.before_edges, BRANCH_A).parent_branch, MAIN_BRANCH);
    assert_eq!(edge_for(&preview.before_edges, BRANCH_B).parent_branch, BRANCH_A);
    assert_eq!(edge_for(&preview.before_edges, BRANCH_C).parent_branch, BRANCH_A);
    assert_eq!(edge_for(&preview.before_edges, BRANCH_D).parent_branch, BRANCH_B);
    assert_eq!(edge_for(&preview.after_edges, BRANCH_A).parent_branch, MAIN_BRANCH);
    assert_eq!(edge_for(&preview.after_edges, BRANCH_B).parent_branch, BRANCH_A);
    assert_eq!(edge_for(&preview.after_edges, BRANCH_C).parent_branch, BRANCH_A);
    assert_eq!(edge_for(&preview.after_edges, BRANCH_D).parent_branch, BRANCH_B);

    assert_eq!(
        edge_for(&preview.before_edges, BRANCH_A).child_oid,
        Some(scenario.original(BRANCH_A).to_string())
    );
    assert_ne!(
        edge_for(&preview.after_edges, BRANCH_A).child_oid,
        edge_for(&preview.before_edges, BRANCH_A).child_oid,
        "A rebases onto the moved trunk, so its after position must differ from before"
    );

    let unresolved_after: BTreeSet<&str> = preview
        .after_edges
        .iter()
        .filter(|edge| edge.child_oid.is_none())
        .map(|edge| edge.child_branch.as_str())
        .collect();
    assert_eq!(unresolved_after.len(), ONE_UNRESOLVED_AFTER_EDGE);
    assert!(unresolved_after.contains(BRANCH_B), "B is conflicted, so its after edge is pending");
    assert!(
        edge_for(&preview.after_edges, BRANCH_D).child_oid.is_some(),
        "D carries B's conflict while its independent edit is replayed"
    );
    assert!(
        edge_for(&preview.after_edges, BRANCH_C).child_oid.is_some(),
        "C's sibling branch is unaffected by B's conflict"
    );
}

#[path = "common/restack_representative.rs"]
mod representative;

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
fn an_interrupted_repause_recovers_its_carry_from_the_intent() {
    let scenario = multi_commit_scenario("restack-carry-repause-crash");
    let mut journal = RecordingJournal::default();
    let (repaused, sites, carry) = repaused_with_carry(&scenario, &mut journal);
    let carried = tip(scenario.repo(), BRANCH_D);
    interrupt_repause(&scenario, (sites.old_base, sites.old_pick), &sites, PickMarker::Written);
    scenario
        .repo()
        .find_reference(&site_ref(STACK_RESTACK_CARRY_REF_PREFIX))
        .unwrap()
        .delete()
        .unwrap();
    assert_eq!(carry_site_tip(&scenario), None);
    set_site_ref(&scenario, STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX, carry);
    resolve_pause(&repaused, BRANCH_B, SECOND_CONTENT);

    let recovered = run_continue(&scenario, &repaused, BRANCH_B, &mut journal).unwrap();

    assert_eq!(paused(&recovered).len(), ONE_PAUSE);
    assert_eq!(paused(&recovered)[0].conflicted_paths, vec![TRACKED_FILE.to_string()]);
    assert_site_at(&scenario, &sites);
    assert_eq!(carry_site_tip(&scenario), Some(carry));
    assert_eq!(tip(scenario.repo(), BRANCH_D), carried);

    let completed = run_continue(&scenario, &recovered, BRANCH_B, &mut journal).unwrap();

    assert_carried_multi_commit_completed(&scenario, &completed);
}

#[test]
fn a_stale_repause_carry_ref_without_an_armed_intent_is_cleared_on_completion() {
    let scenario = conflicted_tree_scenario("restack-carry-stale-intent");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let carry = carry_site_tip(&scenario).unwrap();
    set_site_ref(&scenario, STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX, carry);
    assert_eq!(site_tip(&scenario, STACK_RESTACK_REPAUSE_BASE_REF_PREFIX), None);
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);

    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    assert_eq!(parent_of(repo, tip(repo, BRANCH_D)), tip(repo, BRANCH_B));
    assert_no_repause_intent(&scenario);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

fn failed_carry_repair(name: &str) -> (Scenario, RecordingJournal, StackOperation, Oid) {
    let scenario = conflicted_tree_scenario(name);
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let carried =
        assert_carried(&scenario, &operation, BRANCH_D, carry_site_tip(&scenario).unwrap());
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    let lock_path = scenario.repo().path().join(format!("{REF_PREFIX}{BRANCH_D}.lock"));
    std::fs::write(&lock_path, HELD_LOCK).unwrap();

    assert!(run_continue(&scenario, &operation, BRANCH_B, &mut journal).is_err());

    std::fs::remove_file(&lock_path).unwrap();
    let recorded = journal.recorded().clone();
    assert!(matches!(recorded.state, StackOperationState::Paused { .. }));
    let pending: Vec<&StackOperationStep> = recorded
        .steps
        .iter()
        .filter(|step| step.branch_name == BRANCH_D && step.state == StackStepState::Pending)
        .collect();
    assert_eq!(pending.len(), ONE_PENDING_CARRY_REPAIR);
    match &pending[0].action {
        StackStepAction::RefUpdate { expected_oid, .. } => {
            assert_eq!(*expected_oid, scenario.original(BRANCH_D).to_string())
        }
        other => panic!("expected a ref update: {other:?}"),
    }
    assert_eq!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    (scenario, journal, recorded, carried)
}

#[test]
fn continue_retries_after_a_journaled_carry_repair_whose_refs_never_moved() {
    let (scenario, mut journal, recorded, carried) =
        failed_carry_repair("restack-carry-repair-retry");

    let completed = run_continue(&scenario, &recorded, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    let repo = scenario.repo();
    let repaired = tip(repo, BRANCH_D);
    assert_ne!(repaired, carried);
    assert_eq!(parent_of(repo, repaired), tip(repo, BRANCH_B));
    assert_eq!(file_at(repo, repaired, TRACKED_FILE), RESOLVED_CONTENT);
    assert_no_restack_residue(&scenario, &[OPERATION_ID]);
}

#[test]
fn abort_restores_after_a_journaled_carry_repair_whose_refs_never_moved() {
    let (scenario, mut journal, recorded, _) = failed_carry_repair("restack-carry-repair-abort");

    let aborted = run_abort(&scenario, &recorded, &mut journal).unwrap();

    assert_eq!(aborted.state, StackOperationState::Aborted);
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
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

#[test]
fn skip_adopts_a_commit_made_on_a_carried_branch() {
    let scenario = conflicted_tree_scenario("restack-carry-adopt-skip");
    let (operation, mut journal, user) = commit_on_carried(&scenario);

    let completed = run_skip(&scenario, &operation, BRANCH_B, &mut journal).unwrap();

    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    assert_adopted(&scenario, scenario.original(BRANCH_B), user);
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
fn continue_keeps_the_adopted_commit_of_a_carried_branch_that_became_a_pause_owner() {
    let mut fixture = carried_owner_paused("restack-carried-owner-continue");

    complete_carried_owner(&mut fixture);
}

#[test]
fn abort_refuses_to_discard_the_commit_of_a_carried_branch_that_became_a_pause_owner() {
    let mut fixture = carried_owner_paused("restack-carried-owner-abort");
    let CarriedOwner { scenario, journal, owner, carried, user } = &mut fixture;

    let refused = run_abort(scenario, owner, journal).unwrap_err();

    assert_carried_refusal(refused, *carried, *user);
    assert_nothing_reset(scenario, journal, owner, *user);
    complete_carried_owner(&mut fixture);
}

fn assert_skipped_owner_restores(scenario: &Scenario, skipped: &StackOperation) {
    assert_eq!(skipped.state, StackOperationState::Completed);
    let repo = scenario.repo();
    assert_eq!(tip(repo, BRANCH_D), scenario.original(BRANCH_D));
    assert_eq!(file_at(repo, tip(repo, BRANCH_B), TRACKED_FILE), RESOLVED_CONTENT);

    restore(scenario, &scenario.validated, skipped).unwrap();

    scenario.assert_refs_at_originals();
    assert_no_restack_residue(scenario, &[OPERATION_ID]);
}

#[test]
fn skip_refuses_to_discard_the_commit_of_a_carried_pause_owner() {
    let mut fixture = carried_owner_paused("restack-carried-owner-skip");
    let CarriedOwner { scenario, journal, owner, carried, user } = &mut fixture;

    let refused = run_skip(scenario, owner, BRANCH_D, journal).unwrap_err();

    assert_carried_refusal(refused, *carried, *user);
    assert_nothing_reset(scenario, journal, owner, *user);
    complete_carried_owner(&mut fixture);
}

#[test]
fn skip_returns_a_carried_pause_owner_from_the_carry_tip_to_its_original() {
    let scenario = conflicted_tree_scenario("restack-carried-owner-skip-carry");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let carried =
        assert_carried(&scenario, &operation, BRANCH_D, carry_site_tip(&scenario).unwrap());
    scenario.repo().reference(&format!("{REF_PREFIX}{BRANCH_D}"), carried, true, REF_LOG).unwrap();
    resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
    resolve_pause_file(&operation, BRANCH_B, &own_file(BRANCH_D), RESOLUTION_CLAIMED_CONTENT);
    let owner = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();
    let pauses = paused(&owner);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].branch_name, BRANCH_D);
    assert_eq!(tip(scenario.repo(), BRANCH_D), carried);

    let skipped = run_skip(&scenario, &owner, BRANCH_D, &mut journal).unwrap();

    assert_skipped_owner_restores(&scenario, &skipped);
    assert!(!skipped.steps.is_empty());
    let skip_steps: Vec<_> = skipped
        .steps
        .iter()
        .filter(|step| step.branch_name == BRANCH_D && step.state == StackStepState::Skipped)
        .collect();
    assert_eq!(skip_steps.len(), 1);
    assert!(matches!(&skip_steps[0].action,
        StackStepAction::RefUpdate { expected_oid, new_oid, .. }
            if expected_oid == &scenario.original(BRANCH_D).to_string()
                && new_oid == expected_oid));
    let persisted = journal.recorded();
    assert_eq!(persisted.steps, skipped.steps);
    let restore = skipped
        .steps
        .iter()
        .find(|step| {
            step.branch_name == BRANCH_D
                && step.state == StackStepState::Applied
                && matches!(&step.action, StackStepAction::RefUpdate { expected_oid, new_oid, .. }
                if expected_oid == &carried.to_string() && expected_oid != new_oid)
        })
        .expect("carried owner has an applied restore as well as a skipped marker");
    assert!(restore.ordinal > skip_steps[0].ordinal);
}

#[test]
fn abort_interrupted_after_the_carry_ref_leaves_residue_that_a_retry_clears() {
    let scenario = conflicted_tree_scenario("restack-carry-abort-interrupted");
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    assert!(carry_site_tip(&scenario).is_some());
    let pick_ref = site_ref(STACK_RESTACK_PICK_REF_PREFIX);
    let lock_path = scenario.repo().path().join(format!("{pick_ref}.lock"));
    std::fs::write(&lock_path, HELD_LOCK).unwrap();

    assert!(run_abort(&scenario, &operation, &mut journal).is_err());

    std::fs::remove_file(&lock_path).unwrap();
    let recorded = journal.recorded().clone();
    assert_eq!(recorded.state, StackOperationState::Aborted);
    assert_eq!(carry_site_tip(&scenario), None);
    assert!(site_tip(&scenario, STACK_RESTACK_PICK_REF_PREFIX).is_some());
    scenario.assert_refs_at_originals();

    let cleared = run_abort(&scenario, &recorded, &mut journal).unwrap();

    assert_eq!(cleared.state, StackOperationState::Aborted);
    scenario.assert_refs_at_originals();
    assert_no_restack_residue(&scenario, &[]);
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
fn source_language_conflict_corpus_replays_through_restack() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE_CORPUS_DIRECTORY);
    let mut directories: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join(SOURCE_CORPUS_METADATA).is_file())
        .collect();
    assert!(!directories.is_empty(), "the source conflict fixture directory is empty");
    assert!(directories.iter().all(|path| path.is_dir()));
    let observed_cases: BTreeSet<&str> =
        directories.iter().map(|path| path.file_name().unwrap().to_str().unwrap()).collect();
    let required_cases: BTreeSet<&str> = SOURCE_CORPUS_REQUIRED_CASES.into_iter().collect();
    assert!(required_cases.is_subset(&observed_cases));
    directories.sort();

    let mut false_positive_conflicts = 0;
    let mut true_conflicts = 0;
    let mut clean_merges = 0;
    for directory in &directories {
        let name = directory.file_name().unwrap().to_str().unwrap();
        let metadata = fs::read(directory.join(SOURCE_CORPUS_METADATA)).unwrap();
        let case: SourceConflictCase = serde_json::from_slice(&metadata).unwrap();
        let source_path = Path::new(&case.source_file);
        assert_eq!(source_path.file_name(), Some(source_path.as_os_str()));
        let extension = source_path.extension().unwrap().to_str().unwrap();
        let [base, ours, theirs, expected] = SOURCE_CORPUS_STATES.map(|state| {
            fs::read_to_string(directory.join(format!("{state}.{extension}"))).unwrap()
        });
        assert!(!case.false_positive_conflict || case.line_merge_conflicts, "{name}");
        if case.line_merge_conflicts && !case.false_positive_conflict {
            let base_tokens: Vec<&str> = base.split_whitespace().collect();
            let ours_tokens: Vec<&str> = ours.split_whitespace().collect();
            let theirs_tokens: Vec<&str> = theirs.split_whitespace().collect();
            assert_eq!(ours_tokens.len(), base_tokens.len(), "{name}");
            assert_eq!(theirs_tokens.len(), base_tokens.len(), "{name}");
            assert!(
                base_tokens.iter().zip(&ours_tokens).zip(&theirs_tokens).any(
                    |((base_token, ours_token), theirs_token)| {
                        base_token != ours_token
                            && base_token != theirs_token
                            && ours_token != theirs_token
                    }
                ),
                "{name}"
            );
        }

        let scenario = source_conflict_scenario(name, &case.source_file, &base, &ours, &theirs);
        let original =
            scenario.repo().find_commit(scenario.original(SOURCE_CORPUS_BRANCH)).unwrap();
        let trunk = scenario.repo().find_commit(scenario.trunk).unwrap();
        let index = scenario.repo().cherrypick_commit(&original, &trunk, 0, None).unwrap();
        assert_eq!(index.has_conflicts(), case.line_merge_conflicts, "{name}");
        let preview = scenario.preview();
        let node_population = scenario.validated.ordered_nodes().len();
        assert!(node_population > 0, "{name}");
        assert_eq!(preview.nodes.len(), node_population, "{name}");
        let observed_conflict =
            verdict(&preview, SOURCE_CORPUS_BRANCH) == StackNodePreviewVerdict::NeedsResolution;
        assert_eq!(observed_conflict, case.line_merge_conflicts, "{name}");

        let mut journal = RecordingJournal::default();
        let operation = apply_with(&scenario, &(), &mut journal).unwrap();
        if observed_conflict {
            let pauses = paused(&operation);
            assert_eq!(pauses.len(), node_population, "{name}");
            assert_eq!(pauses[0].conflicted_paths, vec![case.source_file.clone()], "{name}");
            resolve_pause_file(&operation, SOURCE_CORPUS_BRANCH, &case.source_file, &expected);
            let completed =
                run_continue(&scenario, &operation, SOURCE_CORPUS_BRANCH, &mut journal).unwrap();
            assert_eq!(completed.state, StackOperationState::Completed, "{name}");
            if case.false_positive_conflict {
                false_positive_conflicts += 1;
            } else {
                true_conflicts += 1;
            }
        } else {
            assert_eq!(operation.state, StackOperationState::Completed, "{name}");
            clean_merges += 1;
        }
        assert_eq!(
            file_at(scenario.repo(), tip(scenario.repo(), SOURCE_CORPUS_BRANCH), &case.source_file),
            expected,
            "{name}"
        );
    }
    assert!(false_positive_conflicts > 0);
    assert!(true_conflicts > 0);
    assert_eq!(false_positive_conflicts + true_conflicts + clean_merges, directories.len());
}

#[test]
fn structural_source_corpus_verdict_and_linear_replay() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE_CORPUS_DIRECTORY);
    let sets = [
        (
            "labelled",
            root.clone(),
            SOURCE_CORPUS_REQUIRED_CASES.len(),
            EXPECTED_FALSE_POSITIVES - STRUCTURAL_OUT_OF_SCOPE_FALSE_POSITIVES.len(),
            STRUCTURAL_OUT_OF_SCOPE_FALSE_POSITIVES.len(),
            EXPECTED_TRUE_CONFLICTS,
        ),
        (
            "held_out",
            root.join(SOURCE_CORPUS_HELD_OUT_DIRECTORY),
            HELD_OUT_CORPUS_CASES,
            HELD_OUT_FALSE_POSITIVES - HELD_OUT_OUT_OF_SCOPE_FALSE_POSITIVES,
            HELD_OUT_OUT_OF_SCOPE_FALSE_POSITIVES,
            HELD_OUT_TRUE_CONFLICTS,
        ),
    ];
    for (
        split,
        directory,
        expected_cases,
        expected_resolved,
        expected_out_of_scope,
        expected_unresolved,
    ) in sets
    {
        let mut cases: Vec<PathBuf> = fs::read_dir(&directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.join(SOURCE_CORPUS_METADATA).is_file())
            .collect();
        assert!(cases.len() >= MIN_SOURCE_CORPUS_POPULATION, "{split}");
        assert_eq!(cases.len(), expected_cases, "{split}");
        cases.sort();
        let (mut resolved, mut out_of_scope, mut unresolved) = (0, 0, 0);
        let (mut parser_declines, mut budget_declines) = (0, 0);
        let mut latency_micros = Vec::new();
        for case_directory in &cases {
            let name = case_directory.file_name().unwrap().to_str().unwrap();
            let metadata = fs::read(case_directory.join(SOURCE_CORPUS_METADATA)).unwrap();
            let case: SourceConflictCase = serde_json::from_slice(&metadata).unwrap();
            assert!(case.line_merge_conflicts, "{split}/{name}");
            let extension = Path::new(&case.source_file).extension().unwrap().to_str().unwrap();
            let [base, ours, theirs, expected] = SOURCE_CORPUS_STATES.map(|state| {
                fs::read(case_directory.join(format!("{state}.{extension}"))).unwrap()
            });
            let blobs = StructuralBlobs {
                path: &case.source_file,
                base: &base,
                ours: &ours,
                theirs: &theirs,
            };
            let mut first_outcome = None;
            let mut first_replay = None;
            for repeat in 0..STRUCTURAL_CORPUS_REPEATS {
                let started = std::time::Instant::now();
                let outcome = resolve_structurally_with_program_for_tests(
                    &blobs,
                    Path::new(STRUCTURAL_HELPER),
                    STRUCTURAL_HELPER_TIMEOUT,
                )
                .expect("structural helper cleanup");
                if let Some(first) = &first_outcome {
                    assert_eq!(&outcome, first, "{split}/{name}");
                } else {
                    latency_micros.push(started.elapsed().as_micros());
                    first_outcome = Some(outcome.clone());
                }
                let scenario_name = format!("structural-{split}-{name}-{repeat}");
                let scenario = source_conflict_scenario(
                    &scenario_name,
                    &case.source_file,
                    std::str::from_utf8(&base).unwrap(),
                    std::str::from_utf8(&ours).unwrap(),
                    std::str::from_utf8(&theirs).unwrap(),
                );
                let scenario = scenario.with_policy(git_engine::StructuralPolicy::Enabled);
                let preview = scenario.preview();
                let original =
                    scenario.repo().find_commit(scenario.original(SOURCE_CORPUS_BRANCH)).unwrap();
                let trunk = scenario.repo().find_commit(scenario.trunk).unwrap();
                let baseline =
                    scenario.repo().cherrypick_commit(&original, &trunk, 0, None).unwrap();
                assert!(baseline.has_conflicts(), "{split}/{name}");
                let mut journal = RecordingJournal::default();
                let operation = apply_with(&scenario, &(), &mut journal).unwrap();
                let replayed = if operation.state == StackOperationState::Completed {
                    let commit = scenario
                        .repo()
                        .find_commit(tip(scenario.repo(), SOURCE_CORPUS_BRANCH))
                        .unwrap();
                    Some((
                        file_at(scenario.repo(), commit.id(), &case.source_file).into_bytes(),
                        commit.tree_id(),
                    ))
                } else {
                    assert_eq!(paused(&operation).len(), 1, "{split}/{name}");
                    assert_eq!(
                        paused(&operation)[0].conflicted_paths,
                        vec![case.source_file.clone()],
                        "{split}/{name}"
                    );
                    None
                };
                let snapshot = (
                    verdict(&preview, SOURCE_CORPUS_BRANCH),
                    operation.state == StackOperationState::Completed,
                    tier_of(&operation, SOURCE_CORPUS_BRANCH),
                    replayed,
                );
                if let Some(first) = &first_replay {
                    assert_eq!(&snapshot, first, "{split}/{name}");
                } else {
                    first_replay = Some(snapshot);
                }
            }
            let outcome = first_outcome.unwrap();
            match &outcome {
                StructuralResolution::Declined(StructuralAttemptDecline::Parse) => {
                    parser_declines += 1
                }
                StructuralResolution::Declined(StructuralAttemptDecline::Budget) => {
                    budget_declines += 1
                }
                _ => {}
            }
            let (preview_verdict, completed, tier, replayed) = first_replay.unwrap();
            match (case.false_positive_conflict, outcome, replayed) {
                (true, StructuralResolution::Resolved(bytes), Some((replay_bytes, _)))
                    if bytes == expected && replay_bytes == expected =>
                {
                    assert_eq!(
                        preview_verdict,
                        StackNodePreviewVerdict::AutoResolved,
                        "{split}/{name}"
                    );
                    assert!(completed, "{split}/{name}");
                    assert_eq!(tier, Some(StackResolutionTier::Structural), "{split}/{name}");
                    resolved += 1;
                }
                (true, StructuralResolution::Declined(StructuralAttemptDecline::Parse), None)
                    if STRUCTURAL_OUT_OF_SCOPE_FALSE_POSITIVES.contains(&name) =>
                {
                    assert_eq!(
                        preview_verdict,
                        StackNodePreviewVerdict::NeedsResolution,
                        "{split}/{name}"
                    );
                    assert!(!completed, "{split}/{name}");
                    out_of_scope += 1;
                }
                (false, StructuralResolution::Declined(_), None) => {
                    assert_eq!(
                        preview_verdict,
                        StackNodePreviewVerdict::NeedsResolution,
                        "{split}/{name}"
                    );
                    assert!(!completed, "{split}/{name}");
                    unresolved += 1;
                }
                observed => panic!(
                    "{split}/{name}: expected false_positive={}, observed preview={preview_verdict:?}, completed={completed}, tier={tier:?}, outcome={observed:?}",
                    case.false_positive_conflict
                ),
            }
        }
        assert_eq!(resolved + out_of_scope + unresolved, cases.len(), "{split}");
        assert_eq!(
            (resolved, out_of_scope, unresolved),
            (expected_resolved, expected_out_of_scope, expected_unresolved),
            "{split}"
        );
        assert_eq!(latency_micros.len(), cases.len());
        latency_micros.sort_unstable();
        let median_micros = latency_micros[latency_micros.len() / 2];
        let max_micros = latency_micros[latency_micros.len() - 1];
        println!(
            "NGG-551 {split} cases={} resolved={resolved} out_of_scope={out_of_scope} unresolved={unresolved} parser_declines={parser_declines} budget_declines={budget_declines} median_us={median_micros} max_us={max_micros}",
            cases.len()
        );
    }
}

#[test]
fn enabled_structural_policy_resolves_restack_and_carries_drop_records() {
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

fn pending_ref_update(operation: &StackOperation, branch_name: &str, expected: Oid) -> Oid {
    let targets: Vec<Oid> = operation
        .steps
        .iter()
        .filter(|step| step.branch_name == branch_name && step.state == StackStepState::Pending)
        .filter_map(|step| match &step.action {
            StackStepAction::RefUpdate { expected_oid, new_oid, .. }
                if *expected_oid == expected.to_string() =>
            {
                Some(Oid::from_str(new_oid).unwrap())
            }
            _ => None,
        })
        .collect();
    assert_eq!(targets.len(), 1);
    assert_ne!(targets[0], expected);
    targets[0]
}

fn failed_partial_drop_move(name: &str) -> (Scenario, RecordingJournal, StackOperation, Oid, Oid) {
    const SOURCE_PATH: &str = "module.rs";
    const DESCENDANT_PATH: &str = "descendant.rs";
    const BASE: &str = "fn value() { old(); }\n";
    const UPSTREAM: &str = "fn value() { upstream(); }\n";
    const BRANCH: &str = "fn value() { branch(); }\n";
    const DESCENDANT: &str = "fn descendant() {}\n";
    let mut scenario = source_conflict_scenario(name, SOURCE_PATH, BASE, UPSTREAM, BRANCH);
    let original = scenario.original(SOURCE_CORPUS_BRANCH);
    let descendant =
        branch_file_commit(scenario.repo(), BRANCH_B, original, DESCENDANT_PATH, DESCENDANT);
    let mut stack = scenario.validated.stack().clone();
    stack.nodes.push(StackNode {
        branch_name: BRANCH_B.to_string(),
        tip_oid: descendant.to_string(),
        provider_binding: None,
    });
    stack.edges.push(stack_edge(BRANCH_B, SOURCE_CORPUS_BRANCH, original, true));
    let ancestry = StackRepository::open(scenario.repo_path(), STACK_ANCESTRY_MAX_COMMITS).unwrap();
    scenario.validated = validate_stack(&stack, &ancestry).unwrap();
    scenario.originals.push((BRANCH_B.to_string(), descendant));

    let mut journal = RecordingJournal::default();
    let paused_operation = apply_conflicted(&scenario, &mut journal);
    assert_eq!(tip(scenario.repo(), BRANCH_B), descendant);
    let carried = paused_operation
        .steps
        .iter()
        .find(|step| step.branch_name == BRANCH_B)
        .and_then(|step| match &step.action {
            StackStepAction::RefUpdate { new_oid, .. } => Some(Oid::from_str(new_oid).unwrap()),
            _ => None,
        })
        .unwrap();
    assert_ne!(carried, descendant);
    scenario.repo().reference(&format!("{REF_PREFIX}{BRANCH_B}"), carried, true, REF_LOG).unwrap();
    resolve_pause_file(&paused_operation, SOURCE_CORPUS_BRANCH, SOURCE_PATH, BRANCH);
    let blocked_reflog = scenario.repo().path().join("logs/refs/heads/stack/b");
    fs::remove_file(&blocked_reflog).unwrap();
    fs::create_dir(&blocked_reflog).unwrap();
    fs::write(blocked_reflog.join(REFLOG_BLOCKER), b"").unwrap();
    let root = scenario.pause_root();
    let failed = continue_restack_with_drops(
        scenario.context(&root),
        &scenario.validated,
        &paused_operation,
        SOURCE_CORPUS_BRANCH,
        &mut journal,
    );
    assert!(failed.operation.is_err());
    assert!(matches!(journal.recorded().state, StackOperationState::Paused { .. }));
    assert_eq!(tip(scenario.repo(), SOURCE_CORPUS_BRANCH), original);
    assert_eq!(tip(scenario.repo(), BRANCH_B), carried);
    // see NGG-402: libgit2 commits refs/heads/stack/a after stack/b, so the
    // corpus half of the partial move is replayed from its pending step
    let moved = pending_ref_update(journal.recorded(), SOURCE_CORPUS_BRANCH, original);
    scenario
        .repo()
        .reference_matching(
            &format!("{REF_PREFIX}{SOURCE_CORPUS_BRANCH}"),
            moved,
            true,
            original,
            REF_LOG,
        )
        .unwrap();
    assert_ne!(tip(scenario.repo(), SOURCE_CORPUS_BRANCH), original);
    assert_eq!(journal.dropped.len(), 1);
    assert_eq!(journal.dropped[0].entity.dropped_text, UPSTREAM.trim_end());
    fs::remove_dir_all(&blocked_reflog).unwrap();
    (scenario, journal, paused_operation, original, carried)
}

#[test]
fn partially_committed_ref_move_replaces_drops_after_changed_resolution() {
    const SOURCE_PATH: &str = "module.rs";
    const UPSTREAM: &str = "fn value() { upstream(); }\n";
    let (scenario, mut journal, _, original, carried) =
        failed_partial_drop_move("restack-partial-ref-commit-drops");
    let retry_operation = journal.recorded().clone();
    resolve_pause_file(&retry_operation, SOURCE_CORPUS_BRANCH, SOURCE_PATH, UPSTREAM);
    let root = scenario.pause_root();
    let retried = continue_restack_with_drops(
        scenario.context(&root),
        &scenario.validated,
        &retry_operation,
        SOURCE_CORPUS_BRANCH,
        &mut journal,
    );
    assert_eq!(retried.operation.unwrap().state, StackOperationState::Completed);
    assert_ne!(tip(scenario.repo(), SOURCE_CORPUS_BRANCH), original);
    assert_ne!(tip(scenario.repo(), BRANCH_B), carried);
    assert!(
        scenario
            .repo()
            .graph_descendant_of(
                tip(scenario.repo(), BRANCH_B),
                tip(scenario.repo(), SOURCE_CORPUS_BRANCH)
            )
            .unwrap()
    );
    assert!(journal.dropped.is_empty());
    assert!(journal.listed_drops().is_empty());
}

#[test]
fn partially_committed_ref_move_keeps_each_moved_ref_drop_once_on_retry() {
    let (scenario, mut journal, _, original, carried) =
        failed_partial_drop_move("restack-partial-ref-retained-drops");
    let retry_operation = journal.recorded().clone();
    let root = scenario.pause_root();
    let retried = continue_restack_with_drops(
        scenario.context(&root),
        &scenario.validated,
        &retry_operation,
        SOURCE_CORPUS_BRANCH,
        &mut journal,
    );
    assert_eq!(retried.operation.unwrap().state, StackOperationState::Completed);
    assert_ne!(tip(scenario.repo(), SOURCE_CORPUS_BRANCH), original);
    assert_ne!(tip(scenario.repo(), BRANCH_B), carried);
    assert!(
        scenario
            .repo()
            .graph_descendant_of(
                tip(scenario.repo(), BRANCH_B),
                tip(scenario.repo(), SOURCE_CORPUS_BRANCH)
            )
            .unwrap()
    );
    assert_eq!(journal.dropped.len(), 1);
    assert_eq!(journal.listed_drops().len(), 1);
    assert_eq!(
        journal.dropped[0].resolved_commit_oid,
        tip(scenario.repo(), SOURCE_CORPUS_BRANCH).to_string()
    );
}

#[test]
fn abort_after_partially_committed_ref_move_discards_provisional_drops() {
    let (scenario, mut journal, _, _, _) =
        failed_partial_drop_move("restack-partial-ref-abort-drops");
    let recorded = journal.recorded().clone();
    let aborted = run_abort(&scenario, &recorded, &mut journal).unwrap();
    assert_eq!(aborted.state, StackOperationState::Aborted);
    scenario.assert_refs_at_originals();
    assert!(journal.dropped.is_empty());
    assert!(journal.listed_drops().is_empty());
}

#[test]
fn continued_modify_delete_resolution_records_the_removed_upstream_entity() {
    const SOURCE_PATH: &str = "module.rs";
    const BASE: &str = "fn value() { old(); }\n";
    const UPSTREAM: &str = "fn value() { upstream(); }\n";
    let scenario = source_conflict_scenario_with_policy(
        "restack-dropped-modify-delete",
        SOURCE_PATH,
        BASE,
        UPSTREAM,
        None,
        git_engine::StructuralPolicy::Enabled,
    );
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].reason, StackPauseReason::Conflict);
    assert_eq!(pauses[0].conflicted_paths, vec![SOURCE_PATH]);
    let isolated = Repository::open(&pauses[0].worktree_path).unwrap();
    let mut index = isolated.index().unwrap();
    index.conflict_remove(Path::new(SOURCE_PATH)).unwrap();
    assert!(!index.has_conflicts());
    index.write().unwrap();
    let result = continue_restack_with_drops(
        scenario.context(&scenario.pause_root()),
        &scenario.validated,
        &operation,
        SOURCE_CORPUS_BRANCH,
        &mut journal,
    );
    assert_eq!(result.operation.unwrap().state, StackOperationState::Completed);
    assert_eq!(result.dropped_entities.len(), 1);
    assert_eq!(result.dropped_entities[0].entity.dropped_text, UPSTREAM.trim_end());
    assert_eq!(result.dropped_entities[0].entity.file_path, SOURCE_PATH);
    assert!(path_absent(scenario.repo(), tip(scenario.repo(), SOURCE_CORPUS_BRANCH), SOURCE_PATH));
    assert_eq!(journal.listed_drops().len(), 1);
}

#[test]
fn continued_json_and_vue_deletions_record_upstream_entities() {
    const CASES: [(&str, &str, &str, &str); 2] = [
        ("config.json", "{\"value\": 1}\n", "{\"value\": 2}\n", "\"value\": 2"),
        (
            "Panel.vue",
            "<script lang=\"ts\">\nfunction value() { old(); }\n</script>\n",
            "<script lang=\"ts\">\nfunction value() { upstream(); }\n</script>\n",
            "function value() { upstream(); }",
        ),
    ];
    assert_eq!(CASES.len(), 2);
    for (path, base, upstream, dropped_text) in CASES {
        let scenario = source_conflict_scenario_with_policy(
            path,
            path,
            base,
            upstream,
            None,
            git_engine::StructuralPolicy::Enabled,
        );
        let mut journal = RecordingJournal::default();
        let operation = apply_conflicted(&scenario, &mut journal);
        let pauses = paused(&operation);
        assert_eq!(pauses.len(), ONE_PAUSE, "{path}");
        let isolated = Repository::open(&pauses[0].worktree_path).unwrap();
        let mut index = isolated.index().unwrap();
        index.conflict_remove(Path::new(path)).unwrap();
        index.write().unwrap();
        let result = continue_restack_with_drops(
            scenario.context(&scenario.pause_root()),
            &scenario.validated,
            &operation,
            SOURCE_CORPUS_BRANCH,
            &mut journal,
        );
        assert_eq!(result.operation.unwrap().state, StackOperationState::Completed, "{path}");
        assert_eq!(result.dropped_entities.len(), 1, "{path}");
        assert_eq!(result.dropped_entities[0].entity.dropped_text, dropped_text);
    }
}

#[test]
fn continued_pause_records_an_incomplete_inspection_when_file_budget_is_exceeded() {
    const EXTRA_JSON_FILES: usize = 33;
    const SOURCE_PATH: &str = "module.rs";
    const BASE: &str = "fn value() { old(); }\n";
    const UPSTREAM: &str = "fn value() { upstream(); }\n";
    let mut scenario = source_conflict_scenario_with_policy(
        "restack-drop-inspection-budget",
        SOURCE_PATH,
        BASE,
        UPSTREAM,
        None,
        git_engine::StructuralPolicy::Enabled,
    );
    let trunk = {
        let repo = scenario.repo();
        let parent = repo.find_commit(scenario.trunk).unwrap();
        let mut builder = repo.treebuilder(Some(&parent.tree().unwrap())).unwrap();
        for index in 0..EXTRA_JSON_FILES {
            let path = format!("extra-{index:02}.json");
            let blob = repo.blob(b"{\"value\": 1}\n").unwrap();
            builder.insert(&path, blob, FILE_MODE).unwrap();
        }
        let tree = repo.find_tree(builder.write().unwrap()).unwrap();
        let signature = test_signature();
        let trunk =
            repo.commit(None, &signature, &signature, TRUNK_MESSAGE, &tree, &[&parent]).unwrap();
        repo.reference(MAIN_REF, trunk, true, REF_LOG).unwrap();
        trunk
    };
    scenario.trunk = trunk;
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    let isolated = Repository::open(&pauses[0].worktree_path).unwrap();
    let mut index = isolated.index().unwrap();
    index.conflict_remove(Path::new(SOURCE_PATH)).unwrap();
    index.write().unwrap();
    let result = continue_restack_with_drops(
        scenario.context(&scenario.pause_root()),
        &scenario.validated,
        &operation,
        SOURCE_CORPUS_BRANCH,
        &mut journal,
    );
    assert_eq!(result.operation.unwrap().state, StackOperationState::Completed);
    assert!(
        result
            .dropped_entities
            .iter()
            .any(|record| { record.entity.entity_kind == "inspection_not_completed" })
    );
    assert_eq!(journal.listed_drops().len(), result.dropped_entities.len());
}

#[test]
fn continued_clean_join_divergence_records_the_removed_upstream_entity() {
    const SOURCE_PATH: &str = "module.rs";
    const BASE: &str = "fn value() { old(); }\n";
    const UPSTREAM: &str = "fn value() { upstream(); }\n";
    const ORIGINAL: &str = "fn value() { upstream(); }\nfn join_only() {}\n";
    let fixture = BareRemoteFixture::new("restack-dropped-clean-join");
    let repo = &fixture.local;
    let initial = repo.refname_to_id(MAIN_REF).unwrap();
    let fork = commit_file(repo, initial, SOURCE_PATH, BASE, ROOT_MESSAGE);
    repo.reference(MAIN_REF, fork, true, REF_LOG).unwrap();
    let a = branch_commit(repo, BRANCH_A, fork);
    let b = branch_file_commit(repo, BRANCH_B, a, SOURCE_PATH, UPSTREAM);
    let c = branch_commit(repo, BRANCH_C, a);
    let primary = repo.find_commit(b).unwrap();
    let secondary = repo.find_commit(c).unwrap();
    let mut builder = repo.treebuilder(Some(&primary.tree().unwrap())).unwrap();
    builder.insert(SOURCE_PATH, repo.blob(ORIGINAL.as_bytes()).unwrap(), FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    let d = repo
        .commit(None, &signature, &signature, JOIN_MESSAGE, &tree, &[&primary, &secondary])
        .unwrap();
    repo.reference(&format!("{REF_PREFIX}{BRANCH_D}"), d, true, REF_LOG).unwrap();
    drop(tree);
    drop(builder);
    drop(primary);
    drop(secondary);
    let scenario = diamond_scenario(fixture, fork, a, b, c, d);
    let mut journal = RecordingJournal::default();
    let operation = apply_conflicted(&scenario, &mut journal);
    let pauses = paused(&operation);
    assert_eq!(pauses.len(), ONE_PAUSE);
    assert_eq!(pauses[0].reason, StackPauseReason::JoinTreeDiverged);
    assert!(pauses[0].conflicted_paths.is_empty());
    resolve_pause_file(&operation, BRANCH_D, SOURCE_PATH, BASE);
    let result = continue_restack_with_drops(
        scenario.context(&scenario.pause_root()),
        &scenario.validated,
        &operation,
        BRANCH_D,
        &mut journal,
    );
    assert_eq!(result.operation.unwrap().state, StackOperationState::Completed);
    assert_eq!(result.dropped_entities.len(), 1);
    assert_eq!(result.dropped_entities[0].entity.dropped_text, UPSTREAM.trim_end());
    assert_eq!(result.dropped_entities[0].entity.file_path, SOURCE_PATH);
    assert_eq!(file_at(scenario.repo(), tip(scenario.repo(), BRANCH_D), SOURCE_PATH), BASE);
    assert_eq!(journal.listed_drops().len(), 1);
}

#[test]
fn a_failed_ref_move_does_not_persist_dropped_entities() {
    let scenario = conflicted_tree_scenario("restack-drop-ref-move-failure");
    let preview = scenario.preview();
    let mut transaction = scenario.repo().transaction().unwrap();
    transaction.lock_ref(&format!("{REF_PREFIX}{BRANCH_A}")).unwrap();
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
    assert_eq!(journal.drop_record_calls, 1);
    assert!(journal.dropped.is_empty());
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
fn skipping_a_paused_node_discards_its_drops() {
    let scenario = conflicted_tree_scenario("restack-drop-skip");
    let mut journal = RecordingJournal::default();
    let paused_operation = apply_conflicted(&scenario, &mut journal);
    assert!(!paused(&paused_operation).is_empty());
    journal.dropped.push(seeded_drop(BRANCH_B));
    assert_eq!(journal.dropped.len(), 1);
    let skipped = run_skip(&scenario, &paused_operation, BRANCH_B, &mut journal).unwrap();
    assert_eq!(skipped.state, StackOperationState::Completed);
    assert!(journal.dropped.is_empty());
}

#[test]
fn skipping_a_paused_node_commits_a_drop_from_replayed_descendants() {
    const CASE_DIRECTORY: &str = "rs_rename_vs_edit";
    const SOURCE_PATH: &str = "module.rs";
    let directory =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE_CORPUS_DIRECTORY).join(CASE_DIRECTORY);
    let base = fs::read_to_string(directory.join("base.rs")).unwrap();
    let ours = fs::read_to_string(directory.join("ours.rs")).unwrap();
    let theirs = fs::read_to_string(directory.join("theirs.rs")).unwrap();
    let expected = fs::read_to_string(directory.join("expected.rs")).unwrap();
    let fixture = BareRemoteFixture::new("restack-skip-descendant-drop");
    let repo = &fixture.local;
    let initial = repo.refname_to_id(MAIN_REF).unwrap();
    let fork = commit_file(repo, initial, SOURCE_PATH, &base, ROOT_MESSAGE);
    repo.reference(MAIN_REF, fork, true, REF_LOG).unwrap();
    let a = branch_commit(repo, BRANCH_A, fork);
    let b = branch_file_commit(repo, BRANCH_B, a, SOURCE_PATH, &ours);
    let c = branch_file_commit(repo, BRANCH_C, a, SOURCE_PATH, &theirs);
    let primary = repo.find_commit(b).unwrap();
    let secondary = repo.find_commit(c).unwrap();
    let mut builder = repo.treebuilder(Some(&primary.tree().unwrap())).unwrap();
    builder.insert(SOURCE_PATH, repo.blob(expected.as_bytes()).unwrap(), FILE_MODE).unwrap();
    builder.insert(TRACKED_FILE, repo.blob(TRUNK_CONTENT.as_bytes()).unwrap(), FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    let d = repo
        .commit(None, &signature, &signature, JOIN_MESSAGE, &tree, &[&primary, &secondary])
        .unwrap();
    repo.reference(&format!("{REF_PREFIX}{BRANCH_D}"), d, true, REF_LOG).unwrap();
    drop(tree);
    drop(builder);
    drop(primary);
    drop(secondary);
    let scenario = diamond_scenario(fixture, fork, a, b, c, d);

    let scenario = scenario.with_policy(git_engine::StructuralPolicy::Enabled);
    let mut journal = RecordingJournal::default();
    let paused_operation = cancelled_operation(&scenario, ONE_BOUNDARY, &mut journal);
    assert_eq!(paused_branches(&paused_operation), vec![BRANCH_B]);
    assert!(journal.dropped.is_empty());
    let root = scenario.pause_root();

    let result = skip_restack_node_with_drops(
        scenario.context(&root),
        &scenario.validated,
        &paused_operation,
        BRANCH_B,
        &mut journal,
    );
    let completed = result.operation.unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert!(!result.dropped_entities.is_empty());
    assert!(result.dropped_entities.iter().any(|drop| drop.branch_name == BRANCH_D));
    assert_eq!(journal.dropped.len(), result.dropped_entities.len());
    assert_eq!(journal.listed_drops().len(), result.dropped_entities.len());
}

fn structural_join_scenario(name: &str, original_join_content: &str) -> (Scenario, String) {
    const CASE_DIRECTORY: &str = "rs_adjacent_functions";
    let directory =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE_CORPUS_DIRECTORY).join(CASE_DIRECTORY);
    let metadata: SourceConflictCase =
        serde_json::from_slice(&fs::read(directory.join(SOURCE_CORPUS_METADATA)).unwrap()).unwrap();
    let path = metadata.source_file;
    let base = fs::read_to_string(directory.join("base.rs")).unwrap();
    let ours = fs::read_to_string(directory.join("ours.rs")).unwrap();
    let theirs = fs::read_to_string(directory.join("theirs.rs")).unwrap();
    let expected = fs::read(directory.join("expected.rs")).unwrap();
    let blobs = StructuralBlobs {
        path: &path,
        base: base.as_bytes(),
        ours: ours.as_bytes(),
        theirs: theirs.as_bytes(),
    };
    match resolve_structurally(&blobs).unwrap() {
        StructuralResolution::Resolved(bytes) => assert_eq!(bytes, expected),
        StructuralResolution::Declined(reason) => panic!("join fixture declined: {reason:?}"),
    }
    let fixture = BareRemoteFixture::new(name);
    let repo = &fixture.local;
    let initial = repo.refname_to_id(MAIN_REF).unwrap();
    let fork = commit_file(repo, initial, &path, &base, ROOT_MESSAGE);
    repo.reference(MAIN_REF, fork, true, REF_LOG).unwrap();
    let a = branch_commit(repo, BRANCH_A, fork);
    let b = branch_file_commit(repo, BRANCH_B, a, &path, &ours);
    let c = branch_file_commit(repo, BRANCH_C, a, &path, &theirs);
    let primary = repo.find_commit(b).unwrap();
    let secondary = repo.find_commit(c).unwrap();
    let mut builder = repo.treebuilder(Some(&primary.tree().unwrap())).unwrap();
    let blob = repo.blob(original_join_content.as_bytes()).unwrap();
    builder.insert(path.as_str(), blob, FILE_MODE).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    let d = repo
        .commit(None, &signature, &signature, JOIN_MESSAGE, &tree, &[&primary, &secondary])
        .unwrap();
    repo.reference(&format!("{REF_PREFIX}{BRANCH_D}"), d, true, REF_LOG).unwrap();
    drop(tree);
    drop(builder);
    drop(primary);
    drop(secondary);
    let scenario = diamond_scenario(fixture, fork, a, b, c, d);

    let scenario = scenario.with_policy(git_engine::StructuralPolicy::Enabled);
    (scenario, path)
}

#[test]
fn structural_join_checks_result_blob_even_when_changed_paths_match() {
    const CASE_DIRECTORY: &str = "rs_adjacent_functions";
    let directory =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE_CORPUS_DIRECTORY).join(CASE_DIRECTORY);
    let expected = fs::read_to_string(directory.join("expected.rs")).unwrap();
    let divergent = format!("{expected}\nfn manually_added() -> i32 {{ 4 }}\n");
    let (scenario, path) =
        structural_join_scenario("structural-join-same-path-different-bytes", &divergent);
    let original = scenario.repo().find_commit(scenario.original(BRANCH_D)).unwrap();
    let first_parent = original.parent(FIRST_PARENT_INDEX).unwrap();
    let original_tree = original.tree().unwrap();
    let first_parent_tree = first_parent.tree().unwrap();
    let changed = scenario
        .repo()
        .diff_tree_to_tree(Some(&first_parent_tree), Some(&original_tree), None)
        .unwrap();
    assert_eq!(changed.deltas().len(), 1);
    assert_eq!(changed.deltas().next().unwrap().new_file().path(), Some(Path::new(&path)));
    let original_blob = original_tree.get_path(Path::new(&path)).unwrap().id();
    let replayed_blob = Oid::hash_object(git2::ObjectType::Blob, expected.as_bytes()).unwrap();
    assert_ne!(original_blob, replayed_blob);
    assert_ne!(first_parent_tree.get_path(Path::new(&path)).unwrap().id(), replayed_blob);
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, BRANCH_D), StackNodePreviewVerdict::JoinTreeDiverged);
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();
    let pauses = paused(&operation);
    assert!(!pauses.is_empty());
    assert_eq!(pauses[0].reason, StackPauseReason::JoinTreeDiverged);
    assert_eq!(pauses[0].diverged_paths, vec![path]);
    assert_eq!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));
}

#[test]
fn structural_join_preserves_both_parents_after_matching_the_original_tree() {
    const CASE_DIRECTORY: &str = "rs_adjacent_functions";
    let directory =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE_CORPUS_DIRECTORY).join(CASE_DIRECTORY);
    let expected = fs::read_to_string(directory.join("expected.rs")).unwrap();
    let (scenario, path) = structural_join_scenario("structural-join-preserves-parents", &expected);
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, BRANCH_D), StackNodePreviewVerdict::AutoResolved);
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert_eq!(tier_of(&operation, BRANCH_D), Some(StackResolutionTier::Structural));
    let join = scenario.repo().find_commit(tip(scenario.repo(), BRANCH_D)).unwrap();
    assert_eq!(join.parent_count(), JOIN_PARENT_COUNT);
    assert_eq!(join.parent_id(FIRST_PARENT_INDEX).unwrap(), tip(scenario.repo(), BRANCH_B));
    assert_eq!(join.parent_id(SECOND_PARENT_INDEX).unwrap(), tip(scenario.repo(), BRANCH_C));
    assert_eq!(file_at(scenario.repo(), join.id(), &path), expected);
    let step = operation.steps.iter().find(|step| step.branch_name == BRANCH_D).unwrap();
    let detail = step.resolution_detail.unwrap();
    assert_eq!(detail.engine_version, git_engine::structural_merge::STRUCTURAL_MERGE_VERSION);
    assert_eq!(detail.provenance, shared_types::StackResolutionProvenance::Automatic);
}

#[test]
fn structural_enablement_keeps_clean_libgit2_picks_unchanged() {
    const SOURCE_PATH: &str = "module.rs";
    const BASE: &str =
        "fn first() -> i32 {\n    1\n}\n\n\n\n\n\n\n\n\n\nfn second() -> i32 {\n    2\n}\n";
    const OURS: &str =
        "fn first() -> i32 {\n    3\n}\n\n\n\n\n\n\n\n\n\nfn second() -> i32 {\n    2\n}\n";
    const THEIRS: &str =
        "fn first() -> i32 {\n    1\n}\n\n\n\n\n\n\n\n\n\nfn second() -> i32 {\n    4\n}\n";
    const EXPECTED: &str =
        "fn first() -> i32 {\n    3\n}\n\n\n\n\n\n\n\n\n\nfn second() -> i32 {\n    4\n}\n";
    let scenario =
        source_conflict_scenario("structural-clean-pick", SOURCE_PATH, BASE, OURS, THEIRS);

    let scenario = scenario.with_policy(git_engine::StructuralPolicy::Enabled);
    let original = scenario.repo().find_commit(scenario.original(SOURCE_CORPUS_BRANCH)).unwrap();
    let trunk = scenario.repo().find_commit(scenario.trunk).unwrap();
    let index = scenario.repo().cherrypick_commit(&original, &trunk, 0, None).unwrap();
    assert_ne!(original.tree_id(), original.parent(0).unwrap().tree_id());
    assert_ne!(trunk.tree_id(), trunk.parent(0).unwrap().tree_id());
    assert!(!index.has_conflicts());
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, SOURCE_CORPUS_BRANCH), StackNodePreviewVerdict::Clean);
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();
    assert_eq!(operation.state, StackOperationState::Completed);
    assert_eq!(tier_of(&operation, SOURCE_CORPUS_BRANCH), Some(StackResolutionTier::CherryPick));
    assert_eq!(
        file_at(scenario.repo(), tip(scenario.repo(), SOURCE_CORPUS_BRANCH), SOURCE_PATH),
        EXPECTED
    );
}

#[test]
fn changed_structural_input_rejects_the_old_preview() {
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
    let root = scenario.pause_root();
    let error = apply_restack(
        scenario.context(&root),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &(),
        &mut journal,
    )
    .unwrap_err();
    assert!(matches!(stack_rejection(error), StackRejection::RestackPreviewStale { .. }));
}

#[test]
fn structural_budget_decline_is_repeatable_under_concurrent_load() {
    const CONCURRENT_RUNS: usize = 4;
    const SOURCE_PATH: &str = "module.rs";
    const VALID_SOURCE: &[u8] = b"fn value() -> i32 { 1 }\n";
    let oversized = vec![b' '; git_engine::structural_parse::MAX_STRUCTURAL_BLOB_BYTES + 1];
    let mut runs = Vec::new();
    for _ in 0..CONCURRENT_RUNS {
        let base = oversized.clone();
        runs.push(std::thread::spawn(move || {
            let blobs = StructuralBlobs {
                path: SOURCE_PATH,
                base: &base,
                ours: VALID_SOURCE,
                theirs: VALID_SOURCE,
            };
            resolve_structurally(&blobs).unwrap()
        }));
    }
    assert_eq!(runs.len(), CONCURRENT_RUNS);
    for run in runs {
        assert!(matches!(
            run.join().unwrap(),
            StructuralResolution::Declined(StructuralAttemptDecline::Budget)
        ));
    }
}

#[test]
fn synthetic_anchor_keeps_precedence_when_structural_merge_is_enabled() {
    let scenario = resolvable_synthetic_anchor_fixture("structural-synthetic-precedence");

    let scenario = scenario.with_policy(git_engine::StructuralPolicy::Enabled);
    let branches = scenario.validated.ordered_nodes();
    assert!(!branches.is_empty());
    assert!(tier1_direct_merge_conflicts(&scenario));
    let preview = scenario.preview();
    assert_eq!(preview.nodes.len(), branches.len());
    assert_eq!(verdict(&preview, PR3_BRANCH), StackNodePreviewVerdict::AutoResolved);
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();
    assert_eq!(tier_of(&operation, PR3_BRANCH), Some(StackResolutionTier::SyntheticAnchor));
    let step = operation.steps.iter().find(|step| step.branch_name == PR3_BRANCH).unwrap();
    assert!(step.resolution_detail.is_none());
}

fn two_file_commit(
    repo: &Repository,
    parent: Oid,
    first: (&str, &str),
    second: (&str, &str),
    message: &str,
) -> Oid {
    let parent = repo.find_commit(parent).unwrap();
    let mut builder = repo.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    for (path, content) in [first, second] {
        let blob = repo.blob(content.as_bytes()).unwrap();
        builder.insert(path, blob, FILE_MODE).unwrap();
    }
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let signature = test_signature();
    repo.commit(None, &signature, &signature, message, &tree, &[&parent]).unwrap()
}

#[test]
fn a_declined_structural_path_leaves_every_index_conflict_for_the_pause() {
    const FIRST_PATH: &str = "first.rs";
    const SECOND_PATH: &str = "second.rs";
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(SOURCE_CORPUS_DIRECTORY);
    let first = root.join("rs_adjacent_functions");
    let second = root.join("rs_same_body");
    let [first_base, first_ours, first_theirs] = ["base", "ours", "theirs"]
        .map(|state| fs::read_to_string(first.join(format!("{state}.rs"))).unwrap());
    let [second_base, second_ours, second_theirs] = ["base", "ours", "theirs"]
        .map(|state| fs::read_to_string(second.join(format!("{state}.rs"))).unwrap());
    let candidate = StructuralBlobs {
        path: FIRST_PATH,
        base: first_base.as_bytes(),
        ours: first_ours.as_bytes(),
        theirs: first_theirs.as_bytes(),
    };
    assert!(matches!(resolve_structurally(&candidate).unwrap(), StructuralResolution::Resolved(_)));
    let unresolved = StructuralBlobs {
        path: SECOND_PATH,
        base: second_base.as_bytes(),
        ours: second_ours.as_bytes(),
        theirs: second_theirs.as_bytes(),
    };
    assert!(matches!(
        resolve_structurally(&unresolved).unwrap(),
        StructuralResolution::Declined(_)
    ));
    let fixture = BareRemoteFixture::new("structural-two-path-decline");
    let repo = &fixture.local;
    let initial = repo.refname_to_id(MAIN_REF).unwrap();
    let fork = two_file_commit(
        repo,
        initial,
        (FIRST_PATH, &first_base),
        (SECOND_PATH, &second_base),
        ROOT_MESSAGE,
    );
    repo.reference(MAIN_REF, fork, true, REF_LOG).unwrap();
    let original = two_file_commit(
        repo,
        fork,
        (FIRST_PATH, &first_theirs),
        (SECOND_PATH, &second_theirs),
        SOURCE_CORPUS_BRANCH,
    );
    repo.reference(&format!("{REF_PREFIX}{SOURCE_CORPUS_BRANCH}"), original, true, REF_LOG)
        .unwrap();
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
    let trunk = two_file_commit(
        repo,
        fork,
        (FIRST_PATH, &first_ours),
        (SECOND_PATH, &second_ours),
        TRUNK_MESSAGE,
    );
    repo.reference(MAIN_REF, trunk, true, REF_LOG).unwrap();
    let scenario = Scenario {
        fixture,
        validated,
        originals: vec![(SOURCE_CORPUS_BRANCH.to_string(), original)],
        trunk,
        structural_policy: git_engine::StructuralPolicy::Enabled,
    };

    let scenario = scenario.with_policy(git_engine::StructuralPolicy::Enabled);
    let preview = scenario.preview();
    assert_eq!(verdict(&preview, SOURCE_CORPUS_BRANCH), StackNodePreviewVerdict::NeedsResolution);
    let mut journal = RecordingJournal::default();
    let operation = apply_with(&scenario, &(), &mut journal).unwrap();
    let pauses = paused(&operation);
    assert_eq!(pauses.len(), scenario.validated.ordered_nodes().len());
    assert_eq!(pauses[0].conflicted_paths, vec![FIRST_PATH.to_string(), SECOND_PATH.to_string()]);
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

#[test]
fn subtree_restack_rejects_an_unknown_root() {
    let scenario = forked_scenario("unknown-subtree");
    assert!(
        git_engine::preview_subtree_restack(
            scenario.repo_path(),
            &scenario.validated,
            STACK_RESTACK_MAX_REPLAY_COMMITS,
            Some("missing"),
            git_engine::StructuralPolicy::Enabled
        )
        .is_err()
    );
    scenario.assert_refs_at_originals();
}

#[test]
fn subtree_restack_recovers_cancelled_scope_without_replaying_siblings() {
    let mut scenario = forked_scenario("subtree-cancel-recovery");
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
    let mut journal = RecordingJournal::default();
    let result = apply_restack(
        scenario.context(&scenario.pause_root()),
        &scenario.operation_id(),
        &scenario.validated,
        &preview,
        &CancelAfter::new(CANCEL_BEFORE_FIRST_NODE),
        &mut journal,
    );
    assert!(result.is_err());
    let mut operation = journal.operation.clone().unwrap();
    assert_eq!(paused(&operation).len(), 1);
    assert_eq!(paused(&operation)[0].blocked_descendants, vec![BRANCH_D.to_string()]);
    operation.state = StackOperationState::Running;
    journal.operation = Some(operation.clone());
    let completed = run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap();
    assert_eq!(completed.state, StackOperationState::Completed);
    assert_eq!(tip(scenario.repo(), BRANCH_A), parent);
    assert_eq!(tip(scenario.repo(), BRANCH_C), scenario.original(BRANCH_C));
    assert_ne!(tip(scenario.repo(), BRANCH_B), scenario.original(BRANCH_B));
    assert_ne!(tip(scenario.repo(), BRANCH_D), scenario.original(BRANCH_D));
}

#[test]
fn subtree_conflict_continue_and_skip_preserve_parent_and_sibling_refs() {
    let mut completed_paths = Vec::new();
    for skip in [false, true] {
        let mut scenario = conflicted_tree_scenario("subtree-conflict");
        let parent = branch_file_commit(
            scenario.repo(),
            BRANCH_A,
            scenario.original(BRANCH_A),
            TRACKED_FILE,
            TRUNK_CONTENT,
        );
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
        assert_eq!(verdict(&preview, BRANCH_B), StackNodePreviewVerdict::NeedsResolution);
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
        assert_eq!(paused(&operation).len(), 1);
        let completed = if skip {
            run_skip(&scenario, &operation, BRANCH_B, &mut journal).unwrap()
        } else {
            resolve_pause(&operation, BRANCH_B, RESOLVED_CONTENT);
            run_continue(&scenario, &operation, BRANCH_B, &mut journal).unwrap()
        };
        assert_eq!(completed.state, StackOperationState::Completed);
        let excluded: Vec<_> = completed
            .steps
            .iter()
            .filter(|step| git_engine::stack_step_excluded_from_restack(&completed.id, step))
            .collect();
        assert_eq!(excluded.len(), 2);
        assert!(excluded.iter().all(|step| step.branch_name != BRANCH_B));
        if skip {
            let user_skip = completed
                .steps
                .iter()
                .find(|step| step.branch_name == BRANCH_B && step.state == StackStepState::Skipped)
                .unwrap();
            assert!(
                matches!(&user_skip.action, StackStepAction::RefUpdate { expected_oid, new_oid, backup_ref, .. }
                if expected_oid == new_oid && backup_ref == &format!("{}{}/{}", STACK_RESTACK_BACKUP_REF_PREFIX, completed.id.as_str(), BRANCH_B))
            );
            assert!(!git_engine::stack_step_excluded_from_restack(&completed.id, user_skip));
        }
        assert_eq!(tip(scenario.repo(), BRANCH_A), parent);
        assert_eq!(tip(scenario.repo(), BRANCH_C), scenario.original(BRANCH_C));
        completed_paths.push(skip);
    }
    assert_eq!(completed_paths, vec![false, true]);
}

const ADVANCED_PARENT_FILE: &str = "advanced-parent.txt";
const ADVANCED_PARENT_CONTENT: &str = "advanced parent\n";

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
