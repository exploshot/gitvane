use refs::RestackRepository;
#[cfg(target_os = "macos")]
mod checkout;
mod pause;
mod refs;
mod replay;
mod synthetic_anchor;

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use git2::{Oid, Repository};
use shared_errors::{Error, StackRejection};
use shared_types::{
    MAX_STACK_PREVIEW_CONFLICT_PATHS, StackAffectedRef, StackBackupRestore, StackCheckoutRefresh,
    StackId, StackMergeBaseCollapse, StackNodeMergeBaseCollapse, StackNodePreview,
    StackNodePreviewVerdict, StackOperation, StackOperationId, StackOperationKind,
    StackOperationState, StackOperationStep, StackPause, StackPauseReason, StackPreview,
    StackPreviewEdge, StackRefreshedCheckout, StackResolutionDetail, StackResolutionProvenance,
    StackResolutionTier, StackRestoredRef, StackStepAction, StackStepState,
};

use crate::StructuralPolicy;
use crate::checkout_reservations::lock_common;
use crate::open_change::OpenChange;
use crate::repository::{git_err, open_repository};
use crate::stack_graph::{ValidatedStack, rejected};
use crate::structural_replay::DroppedEntity;

use pause::{
    Resolution, cached_tree, materialize, pause_path, recover_site, resolution_key, resolve,
};
use refs::{
    BranchMove, abort_ref_residue_present, backup_ref, base_ref, branch_ref, branch_tip,
    cancelled_ref, carry_ref, checked_out_branches, delete_abort_refs, delete_backups,
    delete_provisional, delete_ref, delete_repause_intent, delete_restore_scope, move_and_refresh,
    move_branches, pick_ref, provisional_targets, ref_tip, refresh_checkouts,
    refresh_stale_checkouts, require_clean_checkouts, require_no_stale_checkouts,
    require_present_checkouts, require_tip, restore_point, restore_ref, secondary_ref,
    stage_provisional, stale_checkouts, tip_mismatch, write_backups, write_cancelled_pause,
    write_restore_point,
};
pub(crate) use refs::{stale_checkouts_refreshable, validate_operation_id};
pub(crate) use replay::advanced_fork;
use replay::{
    Carry, DriveOptions, Driven, Halt, HaltCause, LineOutcome, Outcome, RestackLine,
    SecondaryParent, Seed, Stop, adopted_commits, drive, drive_seeded, line_commits, restack_lines,
};
use synthetic_anchor::Anchors;

pub use refs::{
    STACK_OPERATION_ID_MAX_BYTES, STACK_RESTACK_BACKUP_REF_PREFIX, STACK_RESTACK_BASE_REF_PREFIX,
    STACK_RESTACK_CANCELLED_REF_PREFIX, STACK_RESTACK_CARRY_REF_PREFIX,
    STACK_RESTACK_PICK_REF_PREFIX, STACK_RESTACK_PROVISIONAL_REF_PREFIX,
    STACK_RESTACK_REPAUSE_BASE_REF_PREFIX, STACK_RESTACK_REPAUSE_CARRY_REF_PREFIX,
    STACK_RESTACK_REPAUSE_PICK_REF_PREFIX, STACK_RESTACK_REPAUSE_PICKED_REF_PREFIX,
    STACK_RESTACK_REPAUSE_SECONDARY_REF_PREFIX, STACK_RESTACK_RESTORE_REF_PREFIX,
    STACK_RESTACK_SECONDARY_REF_PREFIX,
};
pub use replay::STACK_RESTACK_MAX_REPLAY_COMMITS;
pub(crate) use replay::{commit_like, conflicted_paths};

pub const STACK_RESTACK_SCOPE_EXCLUDED_REF_PREFIX: &str = "refs/ngg/stack-scope-excluded/";

const OPERATION: &str = "stack_restack";
const OPERATION_STACK_MISMATCH: &str = "stack operation does not belong to this restack";
const PAUSE_PATH_MISMATCH: &str =
    "recorded pause worktree path does not match its derived location";
const FOREIGN_STEP_ACTION: &str = "restack operation carries a step that is not a ref update";
const ORDINAL_OVERFLOW: &str = "stack operation step ordinal exceeds its bound";
const PREVIEW_SCRATCH_ODB_PRIORITY: i32 = 1_000;
const PAUSE_WITHOUT_STOP: &str = "restack pause has no matching stop in the replayed outcomes";
const STOP_WITHOUT_PAUSE: &str = "restack outcomes stop at a node that no pause owns";
const COMPLETION_EMPTY_PLAN: &str = "restack completion has no stack nodes";
const PAUSE_UNRECOVERABLE: &str =
    "an interrupted restack owes a node that no durable pause site accounts for";
const CANCELLED_PAUSE_MISMATCH: &str = "cancelled restack pause points to a different branch tip";
const STEP_ORIGIN_MISSING: &str = "restack step has no original branch update";
const PROVISIONAL_REF_MISSING: &str = "a deferred restack branch has no matching provisional ref";
const DROPPED_CAPTURE_LOST: &str = "restack dropped entity capture was lost";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestackDroppedEntity {
    pub branch_name: String,
    pub trunk_commit_oid: String,
    pub resolved_commit_oid: String,
    pub entity: DroppedEntity,
}

pub struct RestackResult {
    pub operation: Result<StackOperation, Error>,
    pub dropped_entities: Vec<RestackDroppedEntity>,
}

thread_local! {
    static DROPPED_CAPTURE: RefCell<Option<Vec<RestackDroppedEntity>>> = const { RefCell::new(None) };
}

pub(super) fn record_dropped_entities(
    branch_name: &str,
    trunk_commit: Oid,
    resolved_commit: Oid,
    entities: Vec<DroppedEntity>,
) {
    DROPPED_CAPTURE.with_borrow_mut(|capture| {
        if let Some(capture) = capture {
            capture.extend(entities.into_iter().map(|entity| RestackDroppedEntity {
                branch_name: branch_name.to_string(),
                trunk_commit_oid: trunk_commit.to_string(),
                resolved_commit_oid: resolved_commit.to_string(),
                entity,
            }));
        }
    });
}

fn capture_dropped_entities<T>(
    action: impl FnOnce() -> Result<T, Error>,
) -> (Result<T, Error>, Vec<RestackDroppedEntity>) {
    DROPPED_CAPTURE.with_borrow_mut(|capture| *capture = Some(Vec::new()));
    let result = action();
    let dropped_entities = DROPPED_CAPTURE.with_borrow_mut(|capture| capture.take());
    match dropped_entities {
        Some(dropped_entities) => (result, dropped_entities),
        None => (Err(Error::Validation { reason: DROPPED_CAPTURE_LOST.to_string() }), Vec::new()),
    }
}

fn captured_dropped_entities() -> Result<Vec<RestackDroppedEntity>, Error> {
    DROPPED_CAPTURE.with_borrow_mut(|capture| match capture {
        Some(entities) => Ok(entities.clone()),
        None => Err(Error::Validation { reason: DROPPED_CAPTURE_LOST.to_string() }),
    })
}

fn with_dropped_entities(action: impl FnOnce() -> Result<StackOperation, Error>) -> RestackResult {
    let (operation, dropped_entities) = capture_dropped_entities(action);
    RestackResult { operation, dropped_entities }
}

pub fn apply_restack_with_drops<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    operation_id: &StackOperationId,
    validated: &ValidatedStack,
    preview: &StackPreview,
    cancellation: &dyn StackRestackCancellation,
    journal: &mut J,
) -> RestackResult {
    let change = match OpenChange::begin(OPERATION) {
        Ok(change) => change,
        Err(error) => return RestackResult { operation: Err(error), dropped_entities: Vec::new() },
    };
    let result = with_dropped_entities(|| {
        apply_restack_inner(context, operation_id, validated, preview, cancellation, journal)
    });
    if result.operation.is_ok() {
        change.complete();
    }
    result
}

pub fn continue_restack_with_drops<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    validated: &ValidatedStack,
    operation: &StackOperation,
    branch_name: &str,
    journal: &mut J,
) -> RestackResult {
    let change = match OpenChange::begin(OPERATION) {
        Ok(change) => change,
        Err(error) => return RestackResult { operation: Err(error), dropped_entities: Vec::new() },
    };
    let result = with_dropped_entities(|| {
        continue_restack_inner(context, validated, operation, branch_name, journal)
    });
    if result.operation.is_ok() {
        change.complete();
    }
    result
}

pub fn skip_restack_node_with_drops<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    validated: &ValidatedStack,
    operation: &StackOperation,
    branch_name: &str,
    journal: &mut J,
) -> RestackResult {
    with_dropped_entities(|| {
        skip_restack_node_inner(context, validated, operation, branch_name, journal)
    })
}

pub trait StackRestackCancellation {
    fn cancellation_requested(&self) -> Result<bool, Error>;
}

impl StackRestackCancellation for () {
    fn cancellation_requested(&self) -> Result<bool, Error> {
        Ok(false)
    }
}

pub trait StackOperationJournal {
    fn record_dropped_entities(
        &mut self,
        stack_id: &StackId,
        operation_id: &StackOperationId,
        recorded_at_unix_ms: i64,
        entities: &[RestackDroppedEntity],
    ) -> Result<(), Error>;

    fn commit_dropped_entities(&mut self, operation_id: &StackOperationId) -> Result<(), Error>;

    fn delete_dropped_entities(
        &mut self,
        operation_id: &StackOperationId,
        branch_name: Option<&str>,
    ) -> Result<(), Error>;

    fn load_resolution(&self, key: &StackResolutionKey) -> Result<Option<String>, Error>;

    fn record_resolution(&mut self, key: &StackResolutionKey, tree: String) -> Result<(), Error>;

    fn begin(&mut self, operation: &StackOperation) -> Result<(), Error>;

    fn append_steps(
        &mut self,
        operation_id: &StackOperationId,
        steps: &[StackOperationStep],
        updated_at_unix_ms: i64,
    ) -> Result<(), Error>;

    fn set_step_state(
        &mut self,
        operation_id: &StackOperationId,
        ordinal: u32,
        state: StackStepState,
        updated_at_unix_ms: i64,
    ) -> Result<(), Error>;

    fn transition(
        &mut self,
        operation_id: &StackOperationId,
        state: &StackOperationState,
        updated_at_unix_ms: i64,
    ) -> Result<(), Error>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct StackResolutionKey {
    pub ancestor_tree: Oid,
    pub ours_tree: Oid,
    pub theirs_tree: Oid,
}

const INVALID_RECORDED_TREE: &str = "recorded stack resolution has invalid tree oid";

fn validate_stack_resolution_oid(value: &str) -> Result<(), Error> {
    if !crate::validation::is_full_oid_hex(value) {
        return Err(Error::Validation { reason: INVALID_RECORDED_TREE.to_string() });
    }
    Ok(())
}

#[derive(Debug, Clone, Copy)]
pub struct StackRestackContext<'a> {
    pub environment: crate::GitEnvironmentPolicy,
    pub repo_path: &'a str,
    pub worktree_root: &'a Path,
    pub now_unix_ms: i64,
    pub synthetic_anchor_max_commits: usize,
    pub structural_policy: StructuralPolicy,
}

enum Target {
    Resolved { tip: Oid, tier: StackResolutionTier },
    Repaused { conflicted_paths: Vec<String>, cause: HaltCause },
    Skipped,
    Replay,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Resumption {
    Advance,
    Abort,
}

struct PausedNode {
    line: RestackLine,
    reason: StackPauseReason,
}

struct Session<'a, J: StackOperationJournal + ?Sized> {
    context: StackRestackContext<'a>,
    repository: RestackRepository,
    validated: &'a ValidatedStack,
    lines: Vec<RestackLine>,
    operation: StackOperation,
    journal: &'a mut J,
    pauses: Vec<StackPause>,
    _reservation: std::fs::File,
}

struct CommitMoves {
    moves: Vec<BranchMove>,
    checkouts: Vec<refs::CheckedOutBranch>,
    halts: Vec<(RestackLine, Halt)>,
    tiers: BTreeMap<String, StackResolutionTier>,
    pauses: Vec<StackPause>,
    settled_site: Option<String>,
}

pub fn preview_restack(
    repo_path: &str,
    validated: &ValidatedStack,
    synthetic_anchor_max_commits: usize,
    policy: StructuralPolicy,
) -> Result<StackPreview, Error> {
    preview_subtree_restack(repo_path, validated, synthetic_anchor_max_commits, None, policy)
}

pub fn preview_subtree_restack(
    repo_path: &str,
    validated: &ValidatedStack,
    synthetic_anchor_max_commits: usize,
    root_branch: Option<&str>,
    policy: StructuralPolicy,
) -> Result<StackPreview, Error> {
    capture_dropped_entities(|| {
        preview_restack_inner(
            repo_path,
            validated,
            synthetic_anchor_max_commits,
            root_branch,
            policy,
        )
    })
    .0
}

fn preview_restack_inner(
    repo_path: &str,
    validated: &ValidatedStack,
    synthetic_anchor_max_commits: usize,
    root_branch: Option<&str>,
    policy: StructuralPolicy,
) -> Result<StackPreview, Error> {
    let repository = open_repository(repo_path)?;
    let odb = repository.odb().map_err(|err| git_err(OPERATION, err))?;
    let scratch = odb
        .add_new_mempack_backend(PREVIEW_SCRATCH_ODB_PRIORITY)
        .map_err(|err| git_err(OPERATION, err))?;
    let lines = restack_lines(&repository, validated, &verified_tips(&repository, validated)?)?;
    let (driven, collapses) = drive_from_trunk(
        &repository,
        repo_path,
        synthetic_anchor_max_commits,
        validated,
        &lines,
        TrunkDriveOptions { cancellation: &(), root_branch, policy },
    )?;
    let mut preview = build_preview(&repository, validated, &driven.outcomes, &collapses)?;
    preview.root_branch = root_branch.map(str::to_string);
    let mut replaced = Vec::new();
    for entry in &driven.outcomes {
        let kept = matches!(
            entry.outcome,
            Outcome::Unchanged(_) | Outcome::Skipped(_) | Outcome::Settled(_)
        );
        if !kept {
            replaced.extend(line_commits(&repository, &lines, entry.line)?);
        }
    }
    let replaced = replaced.into_iter().map(Ok);
    preview.signatures = crate::consequences::lost_signatures(&repository, replaced)?;
    scratch.reset().map_err(|err| git_err(OPERATION, err))?;
    Ok(preview)
}

pub fn apply_restack<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    operation_id: &StackOperationId,
    validated: &ValidatedStack,
    preview: &StackPreview,
    cancellation: &dyn StackRestackCancellation,
    journal: &mut J,
) -> Result<StackOperation, Error> {
    apply_restack_with_drops(context, operation_id, validated, preview, cancellation, journal)
        .operation
}

fn apply_restack_inner<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    operation_id: &StackOperationId,
    validated: &ValidatedStack,
    preview: &StackPreview,
    cancellation: &dyn StackRestackCancellation,
    journal: &mut J,
) -> Result<StackOperation, Error> {
    validate_operation_id(operation_id)?;
    let repository = RestackRepository::open(context.repo_path, context.environment)?;
    let lines = restack_lines(&repository, validated, &verified_tips(&repository, validated)?)?;
    let (Driven { mut outcomes, stops, suspended }, collapses) = drive_from_trunk(
        &repository,
        context.repo_path,
        context.synthetic_anchor_max_commits,
        validated,
        &lines,
        TrunkDriveOptions {
            cancellation,
            root_branch: preview.root_branch.as_deref(),
            policy: context.structural_policy,
        },
    )?;
    for entry in &outcomes {
        if !matches!(entry.outcome, Outcome::Unchanged(_)) {
            require_tip(&repository, &entry.line.branch_name, entry.line.original_tip)?;
        }
    }
    let mut observed = build_preview(&repository, validated, &outcomes, &collapses)?;
    observed.root_branch = preview.root_branch.clone();
    observed.signatures = preview.signatures;
    let suspension = match &suspended {
        Some(branch_name) => Some(stop_of(&stops, branch_name)?),
        None => None,
    };
    let agreed = match suspension {
        None => observed == *preview,
        Some(stop) => replayed_preview_matches(preview, &observed, stop),
    };
    if !agreed {
        return Err(rejected(StackRejection::RestackPreviewStale {
            stack_id: validated.stack().id.as_str().to_string(),
        }));
    }
    sign_outcomes(&repository, context.environment, &mut outcomes)?;
    let moves = rewritten_moves(&outcomes, |line| Ok(line.original_tip))?;
    let reservation = lock_common(repository.commondir())?;
    let checkouts = checked_out_branches(context.repo_path, &move_names(&moves))?;
    require_clean_checkouts(&checkouts, &moves)?;
    let backups: Vec<(String, Oid)> = outcomes
        .iter()
        .filter(|entry| !matches!(entry.outcome, Outcome::Unchanged(_)))
        .map(|entry| (entry.line.branch_name.clone(), entry.line.original_tip))
        .collect();
    let halts = halted_lines(&outcomes);

    let mut steps = ref_update_steps(
        operation_id,
        &moves,
        0,
        StackStepState::Pending,
        &resolution_tiers(&outcomes),
    )?;
    if preview.root_branch.is_some() {
        let selected = crate::stack_subtree_branches(validated, preview.root_branch.as_deref())?;
        let excluded: Vec<BranchMove> = lines
            .iter()
            .filter(|line| !selected.contains(&line.branch_name))
            .map(|line| BranchMove {
                branch_name: line.branch_name.clone(),
                expected: line.original_tip,
                target: line.original_tip,
            })
            .collect();
        let ordinal = u32::try_from(steps.len())
            .map_err(|_| Error::Validation { reason: ORDINAL_OVERFLOW.to_string() })?;
        let mut excluded_steps = ref_update_steps(
            operation_id,
            &excluded,
            ordinal,
            StackStepState::Skipped,
            &BTreeMap::new(),
        )?;
        for step in &mut excluded_steps {
            match &mut step.action {
                StackStepAction::RefUpdate { backup_ref, .. } => {
                    *backup_ref = scope_excluded_ref(operation_id, &step.branch_name);
                }
                _ => return Err(Error::Validation { reason: FOREIGN_STEP_ACTION.to_string() }),
            }
        }
        steps.extend(excluded_steps);
    }
    let operation = StackOperation {
        id: operation_id.clone(),
        stack_id: validated.stack().id.clone(),
        kind: StackOperationKind::Restack,
        state: StackOperationState::Planned,
        steps,
        merge_base_collapses: node_merge_base_collapses(&outcomes, &collapses),
        created_at_unix_ms: context.now_unix_ms,
        updated_at_unix_ms: context.now_unix_ms,
    };
    journal.begin(&operation)?;
    let mut session = Session {
        context,
        repository,
        validated,
        lines,
        operation,
        journal,
        pauses: Vec::new(),
        _reservation: reservation,
    };
    session.transition(StackOperationState::Running)?;
    if let Err(error) = write_backups(&session.repository, operation_id, &backups) {
        return session.fail(error);
    }
    let mut pauses = match session.materialize_pauses(&halts, &stops) {
        Ok(pauses) => pauses,
        Err(error) => return session.discard_and_fail(error, &[]),
    };
    if let Some(stop) = suspension {
        match session.suspension_pause(stop) {
            Ok(pause) => pauses.push(pause),
            Err(error) => return session.discard_and_fail(error, &pauses),
        }
    }
    let captured = match captured_dropped_entities() {
        Ok(captured) => captured,
        Err(error) => return session.discard_and_fail(error, &pauses),
    };
    if let Err(error) = session.journal.record_dropped_entities(
        &validated.stack().id,
        operation_id,
        context.now_unix_ms,
        &captured,
    ) {
        return session.discard_and_fail(error, &pauses);
    }
    let (publishable, provisional) = partition_moves(&moves, &stops, &BTreeMap::new());
    if let Err(error) = stage_provisional(&session.repository, operation_id, &provisional) {
        return session.discard_and_fail(error, &pauses);
    }
    if let Err(error) = session.move_refs(&publishable, &checkouts) {
        return session.recover_failed_apply_move(error, pauses, &publishable, &checkouts);
    }
    let operation =
        session.conclude(pauses, &stops, None, None, |session| session.mark_applied(&moves))?;
    match suspended {
        Some(_) if matches!(operation.state, StackOperationState::Paused { .. }) => {
            Err(rejected(StackRejection::RestackCancelled {
                operation_id: operation_id.as_str().to_string(),
            }))
        }
        _ => Ok(operation),
    }
}

pub fn continue_restack<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    validated: &ValidatedStack,
    operation: &StackOperation,
    branch_name: &str,
    journal: &mut J,
) -> Result<StackOperation, Error> {
    continue_restack_with_drops(context, validated, operation, branch_name, journal).operation
}

fn continue_restack_inner<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    validated: &ValidatedStack,
    operation: &StackOperation,
    branch_name: &str,
    journal: &mut J,
) -> Result<StackOperation, Error> {
    if let Some(completed) = recover_completion(context, validated, operation, journal)? {
        return Ok(completed);
    }
    let session = Session::resume(context, validated, operation, journal, Resumption::Advance)?;
    let PausedNode { line, reason } = session.paused_node(branch_name)?;
    if reason == StackPauseReason::Cancelled {
        return session.advance(&line, Target::Replay);
    }
    let trunk_branch = &validated.stack().trunk_branch;
    let trunk_tip = branch_tip(&session.repository, trunk_branch)?;
    let mut anchors = Anchors::open(
        context.repo_path,
        trunk_branch,
        trunk_tip,
        context.synthetic_anchor_max_commits,
    )?;
    let target = match resolve(
        &session.repository,
        &mut anchors,
        pause::PauseResolution {
            worktree_root: context.worktree_root,
            operation_id: &session.operation.id,
            lines: &session.lines,
            line: &line,
            reason,
            policy: context.structural_policy,
        },
        &mut *session.journal,
    )? {
        Resolution::Resolved { tip, tier } => Target::Resolved { tip, tier },
        Resolution::Paused { conflicted_paths, cause } => {
            Target::Repaused { conflicted_paths, cause }
        }
    };
    session.advance(&line, target)
}

pub fn skip_restack_node<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    validated: &ValidatedStack,
    operation: &StackOperation,
    branch_name: &str,
    journal: &mut J,
) -> Result<StackOperation, Error> {
    skip_restack_node_with_drops(context, validated, operation, branch_name, journal).operation
}

fn skip_restack_node_inner<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    validated: &ValidatedStack,
    operation: &StackOperation,
    branch_name: &str,
    journal: &mut J,
) -> Result<StackOperation, Error> {
    if let Some(completed) = recover_completion(context, validated, operation, journal)? {
        return Ok(completed);
    }
    let session = Session::resume(context, validated, operation, journal, Resumption::Advance)?;
    let PausedNode { line, .. } = session.paused_node(branch_name)?;
    session.advance(&line, Target::Skipped)
}

pub fn abort_restack<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    validated: &ValidatedStack,
    operation: &StackOperation,
    journal: &mut J,
) -> Result<StackOperation, Error> {
    if matches!(operation.state, StackOperationState::Aborted) {
        let cleared = clear_abort_residue(context, validated, operation)?;
        journal.delete_dropped_entities(&operation.id, None)?;
        return Ok(cleared);
    }
    if let Some(completed) = recover_completion(context, validated, operation, journal)? {
        return Ok(completed);
    }
    let mut session = Session::resume(context, validated, operation, journal, Resumption::Abort)?;
    let mut restores = Vec::new();
    let mut originals = Vec::new();
    for line in &session.lines {
        let Some(original) = ref_tip(&session.repository, &session.backup_of(line))? else {
            continue;
        };
        let live = branch_tip(&session.repository, &line.branch_name)?;
        if live != original {
            session.refuse_carried_advance(line)?;
            if !session.recorded_new_tip(&line.branch_name, live)? {
                return Err(tip_mismatch(&line.branch_name, original, live));
            }
            restores.push(BranchMove {
                branch_name: line.branch_name.clone(),
                expected: live,
                target: original,
            });
        }
        originals.push((line.branch_name.clone(), original));
    }
    let checkouts = checked_out_branches(context.repo_path, &move_names(&restores))?;
    session.move_refs(&restores, &checkouts)?;
    for (branch_name, original) in &originals {
        require_tip(&session.repository, branch_name, *original)?;
    }
    // Journal-before-delete ordering: crash-safe cleanup, NGG-4248.
    let applied: Vec<u32> = session
        .operation
        .steps
        .iter()
        .filter(|step| step.state == StackStepState::Applied)
        .map(|step| step.ordinal)
        .collect();
    for ordinal in applied {
        session.set_step_state(ordinal, StackStepState::RolledBack)?;
    }
    session.journal.delete_dropped_entities(&session.operation.id, None)?;
    session.transition(StackOperationState::Aborted)?;
    session.remove_pause_sites()?;
    delete_abort_refs(&session.repository, &session.operation.id)?;
    Ok(session.operation)
}

fn clear_abort_residue(
    context: StackRestackContext<'_>,
    validated: &ValidatedStack,
    operation: &StackOperation,
) -> Result<StackOperation, Error> {
    validate_operation_id(&operation.id)?;
    if operation.stack_id != validated.stack().id || operation.kind != StackOperationKind::Restack {
        return Err(Error::Validation { reason: OPERATION_STACK_MISMATCH.to_string() });
    }
    let repository = RestackRepository::open(context.repo_path, context.environment)?;
    let _reservation = lock_common(repository.commondir())?;
    let branch_names: BTreeSet<String> = validated
        .ordered_nodes()
        .iter()
        .map(|node| node.branch_name.clone())
        .chain(operation.steps.iter().map(|step| step.branch_name.clone()))
        .collect();
    for branch_name in &branch_names {
        pause::remove(&repository, context.worktree_root, &operation.id, branch_name)?;
    }
    delete_abort_refs(&repository, &operation.id)?;
    Ok(operation.clone())
}

pub fn has_abort_residue(
    repo_path: &str,
    worktree_root: &Path,
    operation_id: &StackOperationId,
    branch_names: &[String],
) -> Result<bool, Error> {
    validate_operation_id(operation_id)?;
    let repository = open_repository(repo_path)?;
    if abort_ref_residue_present(&repository, operation_id)? {
        return Ok(true);
    }
    for branch_name in branch_names {
        if pause::residue_present(&repository, worktree_root, operation_id, branch_name)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub trait StackOperationsInFlight {
    fn in_flight_operation(&self, stack_id: &StackId) -> Result<Option<StackOperationId>, Error>;
}

pub fn require_consumable_restore_point(
    validated: &ValidatedStack,
    operation: &StackOperation,
    in_flight: &dyn StackOperationsInFlight,
) -> Result<(), Error> {
    validate_operation_id(&operation.id)?;
    if operation.stack_id != validated.stack().id || operation.kind != StackOperationKind::Restack {
        return Err(rejected(StackRejection::RestackRestoreOperationMismatch {
            operation_id: operation.id.as_str().to_string(),
        }));
    }
    // Failed has a settled, consumable restore point too; see NGG-4248.
    if !matches!(
        operation.state,
        StackOperationState::Completed | StackOperationState::Failed { .. }
    ) {
        return Err(rejected(StackRejection::RestackRestoreOperationUnfinished {
            operation_id: operation.id.as_str().to_string(),
        }));
    }
    if let Some(blocking) = in_flight.in_flight_operation(&validated.stack().id)? {
        return Err(rejected(StackRejection::RestackRestoreOperationInFlight {
            stack_id: validated.stack().id.as_str().to_string(),
            operation_id: blocking.as_str().to_string(),
        }));
    }
    Ok(())
}

pub fn restore_stack_backup(
    repo_path: &str,
    validated: &ValidatedStack,
    operation: &StackOperation,
    in_flight: &dyn StackOperationsInFlight,
    environment: crate::GitEnvironmentPolicy,
) -> Result<StackBackupRestore, Error> {
    require_consumable_restore_point(validated, operation, in_flight)?;
    let repository = RestackRepository::open(repo_path, environment)?;
    let plan = restore_plan(&repository, validated, operation)?;
    let moves = restore_moves(&plan);
    let moving = checked_out_branches(repo_path, &move_names(&moves))?;
    require_clean_checkouts(&moving, &moves)?;
    let stale_tips = stale_restore_tips(&plan);
    let settled = checked_out_branches(repo_path, &stale_tips.keys().copied().collect())?;
    require_no_stale_checkouts(&settled, &stale_tips)?;
    move_and_refresh(&repository, &moves, &moving)?;
    Ok(StackBackupRestore {
        operation_id: operation.id.clone(),
        stack_id: validated.stack().id.clone(),
        restored_refs: plan
            .into_iter()
            .map(|entry| StackRestoredRef {
                ref_name: branch_ref(&entry.branch_name),
                branch_name: entry.branch_name,
                restored_oid: entry.restored.to_string(),
                reverted_oid: entry.reverted.to_string(),
            })
            .collect(),
    })
}

// Discards a worktree's stale tree after path validation; see NGG-4248.
pub fn refresh_stack_restore_checkouts(
    repo_path: &str,
    validated: &ValidatedStack,
    operation: &StackOperation,
    in_flight: &dyn StackOperationsInFlight,
) -> Result<StackCheckoutRefresh, Error> {
    require_consumable_restore_point(validated, operation, in_flight)?;
    let repository = open_repository(repo_path)?;
    let plan = restore_plan(&repository, validated, operation)?;
    let stale = stale_restore_checkouts(repo_path, &plan)?;
    if stale.is_empty() {
        return Err(rejected(StackRejection::StackCheckoutRefreshNothingStale {
            operation_id: operation.id.as_str().to_string(),
        }));
    }
    refresh_stale_checkouts(&repository, &stale)?;
    Ok(StackCheckoutRefresh {
        operation_id: operation.id.clone(),
        stack_id: validated.stack().id.clone(),
        refreshed_checkouts: stale,
    })
}

// Refuses on a point that fails to delete, never skips it; NGG-4248.
pub fn delete_restore_points(
    repo_path: &str,
    operation_ids: &BTreeSet<String>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    let repository = RestackRepository::open(repo_path, environment)?;
    for raw_id in operation_ids {
        let operation_id = StackOperationId::new(raw_id.clone());
        validate_operation_id(&operation_id)?;
        delete_restore_scope(&repository, &operation_id)?;
    }
    Ok(())
}

fn recover_completion<J: StackOperationJournal + ?Sized>(
    context: StackRestackContext<'_>,
    validated: &ValidatedStack,
    operation: &StackOperation,
    journal: &mut J,
) -> Result<Option<StackOperation>, Error> {
    if !matches!(
        operation.state,
        StackOperationState::Running
            | StackOperationState::Paused { .. }
            | StackOperationState::Failed { .. }
            | StackOperationState::Completed
    ) {
        return Ok(None);
    }
    validate_operation_id(&operation.id)?;
    if operation.stack_id != validated.stack().id || operation.kind != StackOperationKind::Restack {
        return Err(Error::Validation { reason: OPERATION_STACK_MISMATCH.to_string() });
    }
    if validated.ordered_nodes().is_empty() && !operation.steps.is_empty() {
        return Err(Error::Validation { reason: COMPLETION_EMPTY_PLAN.to_string() });
    }
    if operation
        .steps
        .iter()
        .any(|step| !matches!(step.state, StackStepState::Applied | StackStepState::Skipped))
    {
        return Ok(None);
    }
    let repository = RestackRepository::open(context.repo_path, context.environment)?;
    let recorded = restore_point(&repository, &operation.id)?;
    if recorded.len() != validated.ordered_nodes().len() {
        return Ok(None);
    }
    for node in validated.ordered_nodes() {
        if !recorded.contains_key(&node.branch_name)
            || ref_tip(&repository, &pick_ref(&operation.id, &node.branch_name))?.is_some()
            || ref_tip(&repository, &base_ref(&operation.id, &node.branch_name))?.is_some()
            || ref_tip(&repository, &secondary_ref(&operation.id, &node.branch_name))?.is_some()
            || ref_tip(&repository, &carry_ref(&operation.id, &node.branch_name))?.is_some()
            || pause::path_occupied(Path::new(&pause_path(
                context.worktree_root,
                &operation.id,
                &node.branch_name,
            )?))?
        {
            return Ok(None);
        }
        if let Some(backup) = ref_tip(&repository, &backup_ref(&operation.id, &node.branch_name))?
            && recorded.get(&node.branch_name) != Some(&backup)
        {
            return Ok(None);
        }
    }
    let plan = restore_plan(&repository, validated, operation)?;
    if plan.iter().any(|entry| entry.reverted != entry.restacked) {
        return Ok(None);
    }
    let branches: Vec<String> =
        validated.ordered_nodes().iter().map(|node| node.branch_name.clone()).collect();
    delete_backups(&repository, &operation.id, &branches)?;
    delete_provisional(&repository, &operation.id)?;
    if matches!(operation.state, StackOperationState::Paused { .. }) {
        journal.transition(&operation.id, &StackOperationState::Running, context.now_unix_ms)?;
    }
    journal.commit_dropped_entities(&operation.id)?;
    if matches!(operation.state, StackOperationState::Completed) {
        return Ok(Some(operation.clone()));
    }
    journal.transition(&operation.id, &StackOperationState::Completed, context.now_unix_ms)?;
    let mut completed = operation.clone();
    completed.state = StackOperationState::Completed;
    completed.updated_at_unix_ms = context.now_unix_ms;
    Ok(Some(completed))
}

impl<'a, J: StackOperationJournal + ?Sized> Session<'a, J> {
    fn resume(
        context: StackRestackContext<'a>,
        validated: &'a ValidatedStack,
        operation: &StackOperation,
        journal: &'a mut J,
        resumption: Resumption,
    ) -> Result<Self, Error> {
        validate_operation_id(&operation.id)?;
        if operation.stack_id != validated.stack().id
            || operation.kind != StackOperationKind::Restack
        {
            return Err(Error::Validation { reason: OPERATION_STACK_MISMATCH.to_string() });
        }
        if matches!(operation.state, StackOperationState::Completed | StackOperationState::Aborted)
            || (resumption == Resumption::Advance
                && matches!(operation.state, StackOperationState::Failed { .. }))
        {
            return Err(rejected(StackRejection::RestackOperationFinished {
                operation_id: operation.id.as_str().to_string(),
            }));
        }
        let repository = RestackRepository::open(context.repo_path, context.environment)?;
        let reservation = lock_common(repository.commondir())?;
        require_backups(&repository, operation, resumption)?;
        let mut originals = recorded_tips(validated)?;
        for (branch_name, tip) in originals.iter_mut() {
            if let Some(backup) = ref_tip(&repository, &backup_ref(&operation.id, branch_name))? {
                *tip = backup;
            }
        }
        let lines = restack_lines(&repository, validated, &originals)?;
        let mut session = Self {
            context,
            repository,
            validated,
            lines,
            operation: operation.clone(),
            journal,
            pauses: Vec::new(),
            _reservation: reservation,
        };
        session.pauses = match (&operation.state, resumption) {
            (StackOperationState::Paused { pauses }, _) => pauses.clone(),
            (StackOperationState::Running, Resumption::Advance) => session.recovered_pauses()?,
            _ => Vec::new(),
        };
        if resumption != Resumption::Abort {
            session.adopt_carried_commits()?;
        }
        Ok(session)
    }

    fn adopt_carried_commits(&mut self) -> Result<(), Error> {
        let mut adoptions = Vec::with_capacity(self.lines.len());
        for line in &self.lines {
            adoptions.push(match self.carried_advance(line)? {
                Some((live, settled)) => adopted_commits(&self.repository, line, live, settled)?,
                None => Vec::new(),
            });
        }
        for (line, adopted) in self.lines.iter_mut().zip(adoptions) {
            line.adopted = adopted;
        }
        Ok(())
    }

    fn carried_advance(&self, line: &RestackLine) -> Result<Option<(Oid, Oid)>, Error> {
        let carried = self.pauses().iter().any(|pause| {
            pause.branch_name == line.branch_name
                || pause.blocked_descendants.contains(&line.branch_name)
        });
        if !carried {
            return Ok(None);
        }
        let Some(settled) = self.settled_tip(line)? else {
            return Ok(None);
        };
        let live = branch_tip(&self.repository, &line.branch_name)?;
        if settled == line.original_tip || live == settled {
            return Ok(None);
        }
        let descends = self
            .repository
            .graph_descendant_of(live, settled)
            .map_err(|err| git_err(OPERATION, err))?;
        Ok(descends.then_some((live, settled)))
    }

    fn refuse_carried_advance(&self, line: &RestackLine) -> Result<(), Error> {
        match self.carried_advance(line)? {
            Some((live, settled)) => {
                let new_commits = adopted_commits(&self.repository, line, live, settled)?;
                Err(rejected(StackRejection::RestackCarriedBranchAdvanced {
                    branch_name: line.branch_name.clone(),
                    expected_oid: settled.to_string(),
                    new_commits: new_commits.iter().map(Oid::to_string).collect(),
                }))
            }
            None => Ok(()),
        }
    }

    fn refuse_resetting_carried_advances(&self, moves: &[BranchMove]) -> Result<(), Error> {
        let resets = self.lines.iter().filter(|line| {
            moves.iter().any(|branch_move| {
                branch_move.branch_name == line.branch_name
                    && branch_move.target == line.original_tip
            })
        });
        for line in resets {
            self.refuse_carried_advance(line)?;
        }
        Ok(())
    }

    fn pauses(&self) -> &[StackPause] {
        self.pauses.as_slice()
    }

    // Rebuilds a pause list lost between Running and Paused; NGG-4248.
    fn recovered_pauses(&self) -> Result<Vec<StackPause>, Error> {
        let mut pauses = Vec::new();
        let mut owed = BTreeSet::new();
        let excluded: BTreeSet<&str> = self
            .operation
            .steps
            .iter()
            .filter(|step| stack_step_excluded_from_restack(&self.operation.id, step))
            .map(|step| step.branch_name.as_str())
            .collect();
        for (index, line) in self.lines.iter().enumerate() {
            let site = recover_site(
                &self.repository,
                self.context.worktree_root,
                &self.operation.id,
                line,
            )?;
            let cancelled =
                ref_tip(&self.repository, &cancelled_ref(&self.operation.id, &line.branch_name))?;
            if let Some(original) = cancelled
                && original != line.original_tip
            {
                return Err(Error::Validation { reason: CANCELLED_PAUSE_MISMATCH.to_string() });
            }
            if site.is_none() && (cancelled.is_none() || self.settled_tip(line)?.is_some()) {
                continue;
            }
            let blocked_descendants = if site.is_some() {
                descendants(&self.lines, &line.branch_name)
                    .into_iter()
                    .filter(|branch| !excluded.contains(branch.as_str()))
                    .collect()
            } else {
                let mut blocked = Vec::new();
                for later in &self.lines[index + 1..] {
                    if self.settled_tip(later)?.is_none() {
                        blocked.push(later.branch_name.clone());
                    }
                }
                blocked
            };
            owed.insert(line.branch_name.clone());
            owed.extend(blocked_descendants.iter().cloned());
            let (conflicted_paths, diverged_paths, reason) = match site {
                Some(site) => {
                    (site.conflicted_paths, site.cause.diverged_paths(), site.cause.pause_reason())
                }
                None => (Vec::new(), Vec::new(), StackPauseReason::Cancelled),
            };
            pauses.push(StackPause {
                branch_name: line.branch_name.clone(),
                worktree_path: pause_path(
                    self.context.worktree_root,
                    &self.operation.id,
                    &line.branch_name,
                )?,
                conflicted_paths,
                diverged_paths,
                blocked_descendants,
                reason,
            });
        }
        if pauses.is_empty() {
            return Ok(pauses);
        }
        for line in &self.lines {
            if owed.contains(&line.branch_name) || self.settled_tip(line)?.is_some() {
                continue;
            }
            if ref_tip(&self.repository, &self.backup_of(line))?.is_some() {
                return Err(Error::Validation { reason: PAUSE_UNRECOVERABLE.to_string() });
            }
        }
        Ok(pauses)
    }

    fn paused_node(&self, branch_name: &str) -> Result<PausedNode, Error> {
        let not_paused = || {
            rejected(StackRejection::RestackNodeNotPaused { branch_name: branch_name.to_string() })
        };
        let pause = self
            .pauses()
            .iter()
            .find(|pause| pause.branch_name == branch_name)
            .ok_or_else(not_paused)?;
        if pause.worktree_path
            != pause_path(self.context.worktree_root, &self.operation.id, branch_name)?
        {
            return Err(Error::Validation { reason: PAUSE_PATH_MISMATCH.to_string() });
        }
        let line = self
            .lines
            .iter()
            .find(|line| line.branch_name == branch_name)
            .cloned()
            .ok_or_else(not_paused)?;
        Ok(PausedNode { line, reason: pause.reason })
    }

    fn suspension_pause(&self, stop: &Stop) -> Result<StackPause, Error> {
        let original = branch_tip(&self.repository, &stop.branch_name)?;
        let worktree_path =
            pause_path(self.context.worktree_root, &self.operation.id, &stop.branch_name)?;
        write_cancelled_pause(&self.repository, &self.operation.id, &stop.branch_name, original)?;
        Ok(StackPause {
            branch_name: stop.branch_name.clone(),
            worktree_path,
            conflicted_paths: Vec::new(),
            diverged_paths: Vec::new(),
            blocked_descendants: stop.blocked.clone(),
            reason: StackPauseReason::Cancelled,
        })
    }

    fn backup_of(&self, line: &RestackLine) -> String {
        backup_ref(&self.operation.id, &line.branch_name)
    }

    fn recorded_new_tip(&self, branch_name: &str, tip: Oid) -> Result<bool, Error> {
        let tip = tip.to_string();
        for step in self.operation.steps.iter().filter(|step| step.branch_name == branch_name) {
            if ref_update(step)?.new_oid == tip {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn settled_tip(&self, line: &RestackLine) -> Result<Option<Oid>, Error> {
        settled_tip(&self.repository, &self.operation.steps, &line.branch_name)
    }

    fn expected_tip(&self, line: &RestackLine) -> Result<Oid, Error> {
        if let Some(adopted) = line.adopted.last() {
            return Ok(*adopted);
        }
        let live = branch_tip(&self.repository, &line.branch_name)?;
        match self.settled_tip(line)? {
            Some(settled) if live == settled => Ok(settled),
            Some(_) | None => Ok(line.original_tip),
        }
    }

    fn advance(
        mut self,
        target_line: &RestackLine,
        target: Target,
    ) -> Result<StackOperation, Error> {
        let previous_pauses: Vec<StackPause> = self.pauses().to_vec();
        let cancelled_branch = previous_pauses
            .iter()
            .any(|pause| {
                pause.branch_name == target_line.branch_name
                    && pause.reason == StackPauseReason::Cancelled
            })
            .then_some(target_line.branch_name.as_str());
        let blocked: BTreeSet<String> = previous_pauses
            .iter()
            .flat_map(|pause| pause.blocked_descendants.iter().cloned())
            .collect();
        let seeds = self.seed_lines(target_line, &target, &previous_pauses, &blocked)?;
        let Driven { mut outcomes, stops, .. } = drive_seeded_from_trunk(
            &self.repository,
            self.context.repo_path,
            self.context.synthetic_anchor_max_commits,
            self.validated,
            &self.lines,
            seeds,
            self.context.structural_policy,
        )?;
        sign_outcomes(&self.repository, self.context.environment, &mut outcomes)?;
        let mut moves = self.branch_moves(&outcomes, target_line, &target, &blocked)?;
        let staged = provisional_targets(&self.repository, &self.operation.id)?;
        if stops.is_empty() {
            for entry in &outcomes {
                let target = match &entry.outcome {
                    Outcome::Settled(target) => {
                        let live = branch_tip(&self.repository, &entry.line.branch_name)?;
                        if live == *target {
                            None
                        } else if staged.get(&entry.line.branch_name) == Some(target) {
                            Some(*target)
                        } else {
                            return Err(Error::Validation {
                                reason: PROVISIONAL_REF_MISSING.to_string(),
                            });
                        }
                    }
                    Outcome::Unchanged(target) | Outcome::Skipped(target)
                        if staged.contains_key(&entry.line.branch_name) =>
                    {
                        Some(*target)
                    }
                    _ => None,
                };
                if let Some(target) = target
                    && !moves
                        .iter()
                        .any(|branch_move| branch_move.branch_name == entry.line.branch_name)
                {
                    moves.push(BranchMove {
                        branch_name: entry.line.branch_name.clone(),
                        expected: self.expected_tip(entry.line)?,
                        target,
                    });
                }
            }
        }
        for branch_move in &moves {
            require_tip(&self.repository, &branch_move.branch_name, branch_move.expected)?;
        }
        let checkouts = checked_out_branches(self.context.repo_path, &move_names(&moves))?;
        require_clean_checkouts(&checkouts, &moves)?;
        let halts = halted_lines(&outcomes);
        let tiers = resolution_tiers(&outcomes);

        let is_repaused = matches!(target, Target::Repaused { .. });
        let skipped = matches!(target, Target::Skipped);
        let (pauses, settled_site) =
            self.rebuilt_pauses(previous_pauses, target_line, target, &stops)?;
        self.commit_moves(
            CommitMoves { moves, checkouts, halts, tiers, pauses, settled_site },
            &stops,
            is_repaused.then_some(target_line.branch_name.as_str()),
            cancelled_branch,
            skipped.then_some(target_line.branch_name.as_str()),
        )
    }

    fn seed_lines(
        &self,
        target_line: &RestackLine,
        target: &Target,
        previous_pauses: &[StackPause],
        blocked: &BTreeSet<String>,
    ) -> Result<BTreeMap<String, Seed>, Error> {
        let mut seeds = BTreeMap::new();
        for line in &self.lines {
            let seed = if line.branch_name == target_line.branch_name {
                match target {
                    Target::Resolved { tip, tier } => {
                        Seed::Fixed(Box::new(Outcome::Rewritten { tip: *tip, tier: *tier }))
                    }
                    Target::Repaused { conflicted_paths, .. } => Seed::Fixed(Box::new(
                        self.held_with_paths(&line.branch_name, conflicted_paths)?,
                    )),
                    Target::Skipped => Seed::Fixed(Box::new(Outcome::Skipped(line.original_tip))),
                    Target::Replay => Seed::Replay,
                }
            } else if let Some(pause) =
                previous_pauses.iter().find(|pause| pause.branch_name == line.branch_name)
            {
                Seed::Fixed(Box::new(self.held_outcome(pause)?))
            } else if blocked.contains(&line.branch_name) {
                Seed::Replay
            } else if let Some(tip) = self.settled_tip(line)? {
                Seed::Fixed(Box::new(Outcome::Settled(tip)))
            } else {
                Seed::Fixed(Box::new(Outcome::Unchanged(line.original_tip)))
            };
            seeds.insert(line.branch_name.clone(), seed);
        }
        Ok(seeds)
    }

    fn branch_moves(
        &self,
        outcomes: &[LineOutcome<'_>],
        target_line: &RestackLine,
        target: &Target,
        blocked: &BTreeSet<String>,
    ) -> Result<Vec<BranchMove>, Error> {
        let mut moves = rewritten_moves(outcomes, |line| self.expected_tip(line))?;
        for entry in outcomes {
            if blocked.contains(&entry.line.branch_name)
                && matches!(entry.outcome, Outcome::Unchanged(_))
            {
                let expected = self.expected_tip(entry.line)?;
                if expected != entry.line.original_tip {
                    moves.push(BranchMove {
                        branch_name: entry.line.branch_name.clone(),
                        expected,
                        target: entry.line.original_tip,
                    });
                }
            }
        }
        let skip_restore = if matches!(target, Target::Skipped) {
            Some(self.expected_tip(target_line)?)
                .filter(|expected| *expected != target_line.original_tip)
        } else {
            None
        };
        if let Some(expected) = skip_restore {
            moves.push(BranchMove {
                branch_name: target_line.branch_name.clone(),
                expected,
                target: target_line.original_tip,
            });
        }
        if matches!(target, Target::Skipped) {
            self.refuse_resetting_carried_advances(&moves)?;
        }
        Ok(moves)
    }

    fn rebuilt_pauses(
        &mut self,
        previous_pauses: Vec<StackPause>,
        target_line: &RestackLine,
        target: Target,
        stops: &[Stop],
    ) -> Result<(Vec<StackPause>, Option<String>), Error> {
        let mut pauses: Vec<StackPause> = Vec::with_capacity(previous_pauses.len());
        for mut pause in previous_pauses {
            if pause.branch_name == target_line.branch_name {
                continue;
            }
            pause.blocked_descendants = stop_of(stops, &pause.branch_name)?.blocked.clone();
            pauses.push(pause);
        }
        let settled_site = match target {
            Target::Repaused { conflicted_paths, cause } => {
                pauses.push(StackPause {
                    branch_name: target_line.branch_name.clone(),
                    worktree_path: pause_path(
                        self.context.worktree_root,
                        &self.operation.id,
                        &target_line.branch_name,
                    )?,
                    conflicted_paths,
                    diverged_paths: cause.diverged_paths(),
                    blocked_descendants: stop_of(stops, &target_line.branch_name)?.blocked.clone(),
                    reason: cause.pause_reason(),
                });
                None
            }
            Target::Replay => None,
            Target::Resolved { .. } => Some(target_line.branch_name.clone()),
            Target::Skipped => {
                let skipped = BranchMove {
                    branch_name: target_line.branch_name.clone(),
                    expected: target_line.original_tip,
                    target: target_line.original_tip,
                };
                let steps = ref_update_steps(
                    &self.operation.id,
                    std::slice::from_ref(&skipped),
                    self.next_ordinal()?,
                    StackStepState::Skipped,
                    &BTreeMap::new(),
                )?;
                self.append_steps(steps)?;
                Some(target_line.branch_name.clone())
            }
        };
        Ok((pauses, settled_site))
    }

    fn commit_moves(
        mut self,
        plan: CommitMoves,
        stops: &[Stop],
        repaused_branch: Option<&str>,
        cancelled_branch: Option<&str>,
        skipped_branch: Option<&str>,
    ) -> Result<StackOperation, Error> {
        let CommitMoves { moves, checkouts, halts, tiers, mut pauses, settled_site } = plan;
        let steps = ref_update_steps(
            &self.operation.id,
            &moves,
            self.next_ordinal()?,
            StackStepState::Pending,
            &tiers,
        )?;
        self.append_steps(steps)?;
        let captured = captured_dropped_entities()?;
        let replaced: BTreeSet<&str> =
            moves.iter().map(|branch_move| branch_move.branch_name.as_str()).collect();
        for branch_name in replaced {
            self.journal.delete_dropped_entities(&self.operation.id, Some(branch_name))?;
        }
        self.journal.record_dropped_entities(
            &self.validated.stack().id,
            &self.operation.id,
            self.context.now_unix_ms,
            &captured,
        )?;
        let fresh = self.materialize_pauses(&halts, stops)?;
        let staged = provisional_targets(&self.repository, &self.operation.id)?;
        let (publishable, provisional) = partition_moves(&moves, stops, &staged);
        if let Err(error) = stage_provisional(&self.repository, &self.operation.id, &provisional) {
            self.remove_sites(&fresh)?;
            return Err(error);
        }
        if let Err(error) = self.move_refs(&publishable, &checkouts) {
            self.remove_sites(&fresh)?;
            return Err(error);
        }
        if let Some(branch_name) = skipped_branch {
            let mut discarded = BTreeSet::from([branch_name.to_string()]);
            for branch_move in &moves {
                if self.lines.iter().any(|line| {
                    line.branch_name == branch_move.branch_name
                        && line.original_tip == branch_move.target
                }) {
                    discarded.insert(branch_move.branch_name.clone());
                }
            }
            for branch_name in discarded {
                if let Err(error) =
                    self.journal.delete_dropped_entities(&self.operation.id, Some(&branch_name))
                {
                    return self.fail(error);
                }
            }
        }
        pauses.extend(fresh);
        self.conclude(pauses, stops, repaused_branch, cancelled_branch, |session| {
            session.mark_applied(&moves)?;
            match &settled_site {
                Some(branch_name) => pause::remove(
                    &session.repository,
                    session.context.worktree_root,
                    &session.operation.id,
                    branch_name,
                ),
                None => Ok(()),
            }
        })
    }

    fn held_outcome(&self, pause: &StackPause) -> Result<Outcome, Error> {
        self.held_with_paths(&pause.branch_name, &pause.conflicted_paths)
    }

    fn held_with_paths(
        &self,
        branch_name: &str,
        conflicted_paths: &[String],
    ) -> Result<Outcome, Error> {
        let carry = ref_tip(&self.repository, &carry_ref(&self.operation.id, branch_name))?;
        match carry {
            Some(tip) => Ok(Outcome::HeldCarry(Carry {
                tip,
                paths: conflicted_paths.iter().cloned().collect(),
                owner: branch_name.to_string(),
            })),
            None => Ok(Outcome::Held),
        }
    }

    fn move_refs(
        &self,
        moves: &[BranchMove],
        checkouts: &[refs::CheckedOutBranch],
    ) -> Result<(), Error> {
        require_clean_checkouts(checkouts, moves)?;
        move_and_refresh(&self.repository, moves, checkouts)
    }

    fn recover_failed_apply_move(
        mut self,
        error: Error,
        pauses: Vec<StackPause>,
        moves: &[BranchMove],
        checkouts: &[refs::CheckedOutBranch],
    ) -> Result<StackOperation, Error> {
        let mut restores = Vec::new();
        for branch_move in moves {
            let live = match branch_tip(&self.repository, &branch_move.branch_name) {
                Ok(live) => live,
                Err(observed_error) => {
                    self.transition(StackOperationState::Paused { pauses })?;
                    return Err(observed_error);
                }
            };
            if live == branch_move.target && live != branch_move.expected {
                restores.push(BranchMove {
                    branch_name: branch_move.branch_name.clone(),
                    expected: live,
                    target: branch_move.expected,
                });
            } else if live != branch_move.expected {
                self.transition(StackOperationState::Paused { pauses })?;
                return Err(tip_mismatch(&branch_move.branch_name, branch_move.expected, live));
            }
        }
        let rollback = move_branches(&self.repository, &restores).and_then(|()| {
            for checkout in checkouts {
                if restores
                    .iter()
                    .any(|branch_move| branch_move.branch_name == checkout.branch_name)
                {
                    refresh_checkouts(std::slice::from_ref(checkout))?;
                }
            }
            Ok(())
        });
        if let Err(restore_error) = rollback {
            self.transition(StackOperationState::Paused { pauses })?;
            return Err(restore_error);
        }
        self.discard_and_fail(error, &pauses)
    }

    fn mark_applied(&mut self, moves: &[BranchMove]) -> Result<(), Error> {
        let ordinals: Vec<u32> = moves
            .iter()
            .filter_map(|branch_move| {
                self.operation
                    .steps
                    .iter()
                    .rev()
                    .find(|step| {
                        step.branch_name == branch_move.branch_name
                            && step.state == StackStepState::Pending
                    })
                    .map(|step| step.ordinal)
            })
            .collect();
        for ordinal in ordinals {
            self.set_step_state(ordinal, StackStepState::Applied)?;
        }
        Ok(())
    }

    fn materialize_pauses(
        &self,
        halts: &[(RestackLine, Halt)],
        stops: &[Stop],
    ) -> Result<Vec<StackPause>, Error> {
        let mut pauses = Vec::with_capacity(halts.len());
        for (line, halt) in halts {
            let blocked = match stop_of(stops, &line.branch_name) {
                Ok(stop) => stop.blocked.clone(),
                Err(error) => {
                    self.remove_sites(&pauses)?;
                    return Err(error);
                }
            };
            let materialized = match &halt.cause {
                HaltCause::Conflict => resolution_key(
                    &self.repository,
                    line,
                    halt.picked,
                    halt.base,
                    halt.secondary_tip,
                ),
                HaltCause::JoinTreeDiverged { .. } => Ok(None),
            }
            .and_then(|key| match key {
                Some(key) => cached_tree(self.journal, &key),
                None => Ok(None),
            })
            .and_then(|cached| {
                materialize(
                    &self.repository,
                    self.context.worktree_root,
                    &self.operation.id,
                    line,
                    halt,
                    cached,
                )
            });
            match materialized {
                Ok(materialized) => pauses.push(StackPause {
                    branch_name: line.branch_name.clone(),
                    worktree_path: materialized.worktree_path,
                    conflicted_paths: materialized.conflicted_paths,
                    diverged_paths: halt.cause.diverged_paths(),
                    blocked_descendants: blocked,
                    reason: halt.cause.pause_reason(),
                }),
                Err(error) => {
                    self.remove_sites(&pauses)?;
                    return Err(error);
                }
            }
        }
        Ok(pauses)
    }

    fn conclude(
        mut self,
        pauses: Vec<StackPause>,
        stops: &[Stop],
        repaused_branch: Option<&str>,
        cancelled_branch: Option<&str>,
        settle: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<StackOperation, Error> {
        let outcome = settle(&mut self).and_then(|()| self.finish(pauses, stops)).and_then(|()| {
            if let Some(branch_name) = repaused_branch {
                delete_repause_intent(&self.repository, &self.operation.id, branch_name)?;
            }
            if let Some(branch_name) = cancelled_branch {
                delete_ref(&self.repository, &cancelled_ref(&self.operation.id, branch_name))?;
            }
            Ok(())
        });
        match outcome {
            Ok(()) => Ok(self.operation),
            Err(error) if matches!(self.operation.state, StackOperationState::Completed) => {
                Err(error)
            }
            Err(error) => self.fail(error),
        }
    }

    fn finish(&mut self, pauses: Vec<StackPause>, stops: &[Stop]) -> Result<(), Error> {
        require_pause_per_stop(&pauses, stops)?;
        if pauses.is_empty() {
            self.remove_pause_sites()?;
            self.record_restore_point()?;
            self.delete_backups()?;
            delete_provisional(&self.repository, &self.operation.id)?;
            self.leave_pause()?;
            self.journal.commit_dropped_entities(&self.operation.id)?;
            return self.transition(StackOperationState::Completed);
        }
        self.leave_pause()?;
        self.transition(StackOperationState::Paused { pauses })
    }

    fn leave_pause(&mut self) -> Result<(), Error> {
        if matches!(self.operation.state, StackOperationState::Paused { .. }) {
            self.transition(StackOperationState::Running)?;
        }
        Ok(())
    }

    fn fail(mut self, error: Error) -> Result<StackOperation, Error> {
        self.journal.delete_dropped_entities(&self.operation.id, None)?;
        self.transition(StackOperationState::Failed { detail: error.to_string() })?;
        Err(error)
    }

    fn discard_and_fail(
        self,
        error: Error,
        pauses: &[StackPause],
    ) -> Result<StackOperation, Error> {
        let cleanup = self
            .remove_sites(pauses)
            .and_then(|()| delete_provisional(&self.repository, &self.operation.id))
            .and_then(|()| self.delete_backups());
        let failed = self.fail(error);
        cleanup.and(failed)
    }

    fn record_restore_point(&self) -> Result<(), Error> {
        let originals: Vec<(String, Oid)> =
            self.lines.iter().map(|line| (line.branch_name.clone(), line.original_tip)).collect();
        write_restore_point(&self.repository, &self.operation.id, &originals)
    }

    fn branch_names(&self) -> Vec<String> {
        self.lines.iter().map(|line| line.branch_name.clone()).collect()
    }

    fn delete_backups(&self) -> Result<(), Error> {
        delete_backups(&self.repository, &self.operation.id, &self.branch_names())
    }

    fn remove_sites(&self, pauses: &[StackPause]) -> Result<(), Error> {
        for pause in pauses {
            pause::remove(
                &self.repository,
                self.context.worktree_root,
                &self.operation.id,
                &pause.branch_name,
            )?;
        }
        Ok(())
    }

    fn remove_pause_sites(&self) -> Result<(), Error> {
        for line in &self.lines {
            pause::remove(
                &self.repository,
                self.context.worktree_root,
                &self.operation.id,
                &line.branch_name,
            )?;
        }
        Ok(())
    }

    fn next_ordinal(&self) -> Result<u32, Error> {
        u32::try_from(self.operation.steps.len())
            .map_err(|_| Error::Validation { reason: ORDINAL_OVERFLOW.to_string() })
    }

    fn transition(&mut self, state: StackOperationState) -> Result<(), Error> {
        self.journal.transition(&self.operation.id, &state, self.context.now_unix_ms)?;
        self.operation.state = state;
        self.operation.updated_at_unix_ms = self.context.now_unix_ms;
        Ok(())
    }

    fn append_steps(&mut self, steps: Vec<StackOperationStep>) -> Result<(), Error> {
        if steps.is_empty() {
            return Ok(());
        }
        self.journal.append_steps(&self.operation.id, &steps, self.context.now_unix_ms)?;
        self.operation.steps.extend(steps);
        self.operation.updated_at_unix_ms = self.context.now_unix_ms;
        Ok(())
    }

    fn set_step_state(&mut self, ordinal: u32, state: StackStepState) -> Result<(), Error> {
        self.journal.set_step_state(
            &self.operation.id,
            ordinal,
            state,
            self.context.now_unix_ms,
        )?;
        for step in self.operation.steps.iter_mut().filter(|step| step.ordinal == ordinal) {
            step.state = state;
        }
        self.operation.updated_at_unix_ms = self.context.now_unix_ms;
        Ok(())
    }
}

pub(crate) struct RestoreEntry {
    branch_name: String,
    pub(crate) restored: Oid,
    pub(crate) reverted: Oid,
    restacked: Oid,
}

// Refs already restored whose worktree may still hold the old tree; NGG-4248.
fn stale_restore_tips(plan: &[RestoreEntry]) -> BTreeMap<&str, Oid> {
    plan.iter()
        .filter(|entry| entry.reverted == entry.restored && entry.restacked != entry.restored)
        .map(|entry| (entry.branch_name.as_str(), entry.restacked))
        .collect()
}

pub(crate) fn stale_restore_checkouts(
    repo_path: &str,
    plan: &[RestoreEntry],
) -> Result<Vec<StackRefreshedCheckout>, Error> {
    let stale_tips = stale_restore_tips(plan);
    let checkouts = checked_out_branches(repo_path, &stale_tips.keys().copied().collect())?;
    stale_checkouts(&checkouts, &stale_tips)
}

fn restore_moves(plan: &[RestoreEntry]) -> Vec<BranchMove> {
    plan.iter()
        .filter(|entry| entry.reverted != entry.restored)
        .map(|entry| BranchMove {
            branch_name: entry.branch_name.clone(),
            expected: entry.reverted,
            target: entry.restored,
        })
        .collect()
}

// Mirrors restore's own locked-missing-checkout refusal; see NGG-4248.
pub(crate) fn require_restore_checkouts_present(
    repo_path: &str,
    plan: &[RestoreEntry],
) -> Result<(), Error> {
    let moves = restore_moves(plan);
    let moving = checked_out_branches(repo_path, &move_names(&moves))?;
    require_present_checkouts(&moving)
}

pub(crate) fn restore_plan(
    repository: &Repository,
    validated: &ValidatedStack,
    operation: &StackOperation,
) -> Result<Vec<RestoreEntry>, Error> {
    let recorded = restore_point(repository, &operation.id)?;
    let members: BTreeSet<&str> =
        validated.ordered_nodes().iter().map(|node| node.branch_name.as_str()).collect();
    let departed: Vec<String> = recorded
        .keys()
        .filter(|branch_name| !members.contains(branch_name.as_str()))
        .cloned()
        .collect();
    if !departed.is_empty() {
        return Err(rejected(StackRejection::RestackRestoreStackChanged {
            stack_id: validated.stack().id.as_str().to_string(),
            changed_branches: departed,
        }));
    }
    let restacked = restacked_tips(operation)?;
    let mut plan = Vec::with_capacity(validated.ordered_nodes().len());
    for node in validated.ordered_nodes() {
        let restored = *recorded.get(&node.branch_name).ok_or_else(|| {
            rejected(StackRejection::RestackRestorePointMissing {
                branch_name: node.branch_name.clone(),
                restore_ref: restore_ref(&operation.id, &node.branch_name),
            })
        })?;
        let expected = match restacked.get(&node.branch_name) {
            Some(tip) => *tip,
            None => restored,
        };
        let observed = ref_tip(repository, &branch_ref(&node.branch_name))?.ok_or_else(|| {
            rejected(StackRejection::RestackRestoreBranchMissing {
                branch_name: node.branch_name.clone(),
                ref_name: branch_ref(&node.branch_name),
            })
        })?;
        if observed != expected && observed != restored {
            return Err(rejected(StackRejection::RestackRestoreTipDiverged {
                branch_name: node.branch_name.clone(),
                restacked_oid: expected.to_string(),
                observed_oid: observed.to_string(),
            }));
        }
        plan.push(RestoreEntry {
            branch_name: node.branch_name.clone(),
            restored,
            reverted: observed,
            restacked: expected,
        });
    }
    Ok(plan)
}

fn restacked_tips(operation: &StackOperation) -> Result<BTreeMap<String, Oid>, Error> {
    let mut latest: BTreeMap<String, (u32, Oid)> = BTreeMap::new();
    for step in &operation.steps {
        let update = ref_update(step)?;
        let new_oid =
            crate::validation::parse_oid(update.new_oid).map_err(|err| git_err(OPERATION, err))?;
        let slot = latest.entry(step.branch_name.clone()).or_insert((step.ordinal, new_oid));
        if slot.0 <= step.ordinal {
            *slot = (step.ordinal, new_oid);
        }
    }
    Ok(latest.into_iter().map(|(branch_name, (_, oid))| (branch_name, oid)).collect())
}

struct RefUpdate<'s> {
    expected_oid: &'s str,
    new_oid: &'s str,
}

fn ref_update(step: &StackOperationStep) -> Result<RefUpdate<'_>, Error> {
    match &step.action {
        StackStepAction::RefUpdate { expected_oid, new_oid, .. } => {
            Ok(RefUpdate { expected_oid, new_oid })
        }
        StackStepAction::Push { .. }
        | StackStepAction::RetargetBase { .. }
        | StackStepAction::RecordImport { .. }
        | StackStepAction::LeasePush { .. }
        | StackStepAction::CreateChangeRequest { .. }
        | StackStepAction::SubmissionRetargetBase { .. }
        | StackStepAction::UnstackPullRequest { .. }
        | StackStepAction::AddToNativeStack { .. }
        | StackStepAction::CreateNativeStack { .. } => {
            Err(Error::Validation { reason: FOREIGN_STEP_ACTION.to_string() })
        }
    }
}

fn settled_tip(
    repository: &Repository,
    steps: &[StackOperationStep],
    branch_name: &str,
) -> Result<Option<Oid>, Error> {
    let live = branch_tip(repository, branch_name)?;
    for step in steps.iter().rev().filter(|step| step.branch_name == branch_name) {
        let new_tip =
            crate::validation::parse_repository_oid(repository, ref_update(step)?.new_oid)
                .map_err(|err| git_err(OPERATION, err))?;
        match step.state {
            StackStepState::Applied | StackStepState::Skipped => return Ok(Some(new_tip)),
            StackStepState::Pending if live == new_tip => return Ok(Some(new_tip)),
            StackStepState::Pending => continue,
            StackStepState::Failed
            | StackStepState::NotApplied
            | StackStepState::Diverged
            | StackStepState::RolledBack
            | StackStepState::Dispatching
            | StackStepState::Uncertain => return Ok(None),
        }
    }
    Ok(None)
}

fn first_expected_oid<'o>(
    operation: &'o StackOperation,
    branch_name: &str,
) -> Result<&'o str, Error> {
    let first = operation
        .steps
        .iter()
        .find(|step| step.branch_name == branch_name)
        .ok_or_else(|| Error::Validation { reason: STEP_ORIGIN_MISSING.to_string() })?;
    Ok(ref_update(first)?.expected_oid)
}

fn require_backups(
    repository: &Repository,
    operation: &StackOperation,
    resumption: Resumption,
) -> Result<(), Error> {
    for step in &operation.steps {
        let update = ref_update(step)?;
        let moved = match step.state {
            StackStepState::Applied => true,
            StackStepState::Pending => {
                branch_tip(repository, &step.branch_name)?.to_string() == update.new_oid
            }
            StackStepState::Skipped
            | StackStepState::Failed
            | StackStepState::NotApplied
            | StackStepState::Diverged
            | StackStepState::RolledBack
            | StackStepState::Dispatching
            | StackStepState::Uncertain => false,
        };
        if !moved {
            continue;
        }
        let original_expected = first_expected_oid(operation, &step.branch_name)?;
        let backup = backup_ref(&operation.id, &step.branch_name);
        let Some(observed) = ref_tip(repository, &backup)? else {
            // Backups gone, Aborted unjournaled: already restored; NGG-4248.
            if resumption == Resumption::Abort
                && branch_tip(repository, &step.branch_name)?.to_string() == original_expected
            {
                continue;
            }
            return Err(rejected(StackRejection::RestackBackupMissing {
                branch_name: step.branch_name.clone(),
                backup_ref: backup,
            }));
        };
        if observed.to_string() != original_expected {
            return Err(rejected(StackRejection::RestackBackupDiverged {
                backup_ref: backup,
                expected_oid: original_expected.to_string(),
                observed_oid: observed.to_string(),
            }));
        }
    }
    Ok(())
}

fn verified_tips(
    repository: &Repository,
    validated: &ValidatedStack,
) -> Result<BTreeMap<String, Oid>, Error> {
    let tips = recorded_tips(validated)?;
    for (branch_name, recorded) in &tips {
        require_tip(repository, branch_name, *recorded)?;
    }
    Ok(tips)
}

fn recorded_tips(validated: &ValidatedStack) -> Result<BTreeMap<String, Oid>, Error> {
    validated
        .ordered_nodes()
        .iter()
        .map(|node| {
            let tip = crate::validation::parse_oid(&node.tip_oid)
                .map_err(|err| git_err(OPERATION, err))?;
            Ok((node.branch_name.clone(), tip))
        })
        .collect()
}

struct TrunkDriveOptions<'a> {
    cancellation: &'a dyn StackRestackCancellation,
    root_branch: Option<&'a str>,
    policy: StructuralPolicy,
}

fn drive_from_trunk<'l>(
    repository: &Repository,
    repo_path: &str,
    synthetic_anchor_max_commits: usize,
    validated: &ValidatedStack,
    lines: &'l [RestackLine],
    options: TrunkDriveOptions<'_>,
) -> Result<(replay::Driven<'l>, BTreeMap<String, StackMergeBaseCollapse>), Error> {
    let trunk_branch = &validated.stack().trunk_branch;
    let trunk_tip = branch_tip(repository, trunk_branch)?;
    let mut anchors =
        Anchors::open(repo_path, trunk_branch, trunk_tip, synthetic_anchor_max_commits)?;
    let selected = crate::stack_subtree_branches(validated, options.root_branch)?;
    let driven = drive(
        repository,
        &mut anchors,
        trunk_branch,
        trunk_tip,
        lines,
        DriveOptions {
            cancellation: options.cancellation,
            selected: &selected,
            policy: options.policy,
        },
    )?;
    Ok((driven, anchors.take_collapses()))
}

fn drive_seeded_from_trunk<'l>(
    repository: &Repository,
    repo_path: &str,
    synthetic_anchor_max_commits: usize,
    validated: &ValidatedStack,
    lines: &'l [RestackLine],
    seeds: BTreeMap<String, Seed>,
    policy: StructuralPolicy,
) -> Result<Driven<'l>, Error> {
    let trunk_branch = &validated.stack().trunk_branch;
    let trunk_tip = branch_tip(repository, trunk_branch)?;
    let mut anchors =
        Anchors::open(repo_path, trunk_branch, trunk_tip, synthetic_anchor_max_commits)?;
    drive_seeded(repository, &mut anchors, trunk_branch, trunk_tip, lines, seeds, policy)
}

fn descendants(lines: &[RestackLine], branch_name: &str) -> Vec<String> {
    let mut reached = BTreeSet::from([branch_name.to_string()]);
    let mut found = Vec::new();
    for line in lines {
        let secondary = match &line.secondary_parent {
            Some(SecondaryParent::StackNode { parent_branch, .. }) => Some(parent_branch.as_str()),
            Some(SecondaryParent::External { .. }) | None => None,
        };
        let descends = std::iter::once(line.parent_branch.as_str())
            .chain(secondary)
            .any(|parent| reached.contains(parent));
        if descends && reached.insert(line.branch_name.clone()) {
            found.push(line.branch_name.clone());
        }
    }
    found
}

fn stop_of<'s>(stops: &'s [Stop], branch_name: &str) -> Result<&'s Stop, Error> {
    stops
        .iter()
        .find(|stop| stop.branch_name == branch_name)
        .ok_or_else(|| Error::Validation { reason: PAUSE_WITHOUT_STOP.to_string() })
}

fn require_pause_per_stop(pauses: &[StackPause], stops: &[Stop]) -> Result<(), Error> {
    let paused: BTreeSet<&str> = pauses.iter().map(|pause| pause.branch_name.as_str()).collect();
    if stops.iter().all(|stop| paused.contains(stop.branch_name.as_str())) {
        return Ok(());
    }
    Err(Error::Validation { reason: STOP_WITHOUT_PAUSE.to_string() })
}

fn replayed_preview_matches(expected: &StackPreview, observed: &StackPreview, stop: &Stop) -> bool {
    let owed: BTreeSet<&str> = stop.owed().collect();
    let owed_refs: BTreeSet<String> =
        owed.iter().map(|branch_name| branch_ref(branch_name)).collect();
    let retained_node = |node: &&StackNodePreview| !owed.contains(node.branch_name.as_str());
    let retained_ref = |affected: &&StackAffectedRef| !owed_refs.contains(&affected.ref_name);
    let retained_edge = |edge: &&StackPreviewEdge| !owed.contains(edge.child_branch.as_str());
    expected.root_branch == observed.root_branch
        && expected.stack_id == observed.stack_id
        && expected.operation_kind == observed.operation_kind
        && expected
            .nodes
            .iter()
            .filter(retained_node)
            .eq(observed.nodes.iter().filter(retained_node))
        && expected
            .affected_refs
            .iter()
            .filter(retained_ref)
            .eq(observed.affected_refs.iter().filter(retained_ref))
        && expected
            .before_edges
            .iter()
            .filter(retained_edge)
            .eq(observed.before_edges.iter().filter(retained_edge))
        && expected
            .after_edges
            .iter()
            .filter(retained_edge)
            .eq(observed.after_edges.iter().filter(retained_edge))
}

fn build_preview(
    repository: &Repository,
    validated: &ValidatedStack,
    outcomes: &[LineOutcome<'_>],
    collapses: &BTreeMap<String, StackMergeBaseCollapse>,
) -> Result<StackPreview, Error> {
    let mut affected_refs = Vec::new();
    let mut nodes = Vec::with_capacity(outcomes.len());
    let mut before_edges = Vec::new();
    let mut after_edges = Vec::new();
    for entry in outcomes {
        let verdict = match &entry.outcome {
            Outcome::Unchanged(_) | Outcome::Skipped(_) => StackNodePreviewVerdict::Unchanged,
            Outcome::Settled(_)
            | Outcome::Rewritten { tier: StackResolutionTier::CherryPick, .. } => {
                StackNodePreviewVerdict::Clean
            }
            Outcome::Rewritten { tier: StackResolutionTier::SyntheticAnchor, .. }
            // Structural outcomes use the auto-resolved verdict.
            | Outcome::Rewritten { tier: StackResolutionTier::Structural, .. } => {
                StackNodePreviewVerdict::AutoResolved
            }
            Outcome::Halted(halt) => match halt.cause {
                HaltCause::Conflict => StackNodePreviewVerdict::NeedsResolution,
                HaltCause::JoinTreeDiverged { .. } => StackNodePreviewVerdict::JoinTreeDiverged,
            },
            Outcome::Held | Outcome::HeldCarry(_) | Outcome::Suspended => {
                StackNodePreviewVerdict::NeedsResolution
            }
            Outcome::Blocked | Outcome::Carried(_) => {
                StackNodePreviewVerdict::BlockedByUpstreamConflict
            }
        };
        let affected = !matches!(
            entry.outcome,
            Outcome::Unchanged(_) | Outcome::Skipped(_) | Outcome::Settled(_)
        );
        if affected {
            let proposed_oid = match &entry.outcome {
                Outcome::Rewritten { tip, .. } => Some(tip.to_string()),
                Outcome::Carried(carry) => Some(carry.tip.to_string()),
                _ => None,
            };
            affected_refs.push(StackAffectedRef {
                ref_name: branch_ref(&entry.line.branch_name),
                current_oid: branch_tip(repository, &entry.line.branch_name)?.to_string(),
                proposed_oid,
            });
        }
        let before_oid = Some(entry.line.original_tip.to_string());
        let after_oid = entry.outcome.tip().map(|oid| oid.to_string());
        before_edges.push(StackPreviewEdge {
            child_branch: entry.line.branch_name.clone(),
            parent_branch: entry.line.parent_branch.clone(),
            primary: true,
            child_oid: before_oid.clone(),
        });
        after_edges.push(StackPreviewEdge {
            child_branch: entry.line.branch_name.clone(),
            parent_branch: entry.line.parent_branch.clone(),
            primary: true,
            child_oid: after_oid.clone(),
        });
        if let Some(secondary) = &entry.line.secondary_parent {
            before_edges.push(StackPreviewEdge {
                child_branch: entry.line.branch_name.clone(),
                parent_branch: secondary.ref_name().to_string(),
                primary: false,
                child_oid: before_oid.clone(),
            });
            after_edges.push(StackPreviewEdge {
                child_branch: entry.line.branch_name.clone(),
                parent_branch: secondary.ref_name().to_string(),
                primary: false,
                child_oid: after_oid.clone(),
            });
        }
        let (conflicted_paths, more_conflicted_paths) = preview_conflicts(&entry.outcome);
        nodes.push(StackNodePreview {
            branch_name: entry.line.branch_name.clone(),
            conflicted_paths,
            more_conflicted_paths,
            verdict,
            merge_base_collapse: collapses.get(&entry.line.branch_name).cloned(),
        });
    }
    Ok(StackPreview {
        root_branch: None,
        stack_id: validated.stack().id.clone(),
        operation_kind: StackOperationKind::Restack,
        affected_refs,
        nodes,
        before_edges,
        after_edges,
        leaving_branches: Vec::new(),
        signatures: Default::default(),
    })
}

fn preview_conflicts(outcome: &Outcome) -> (Vec<String>, usize) {
    let paths: BTreeSet<&String> = match outcome {
        Outcome::Halted(halt) => halt.paths.iter().collect(),
        Outcome::HeldCarry(carry) => carry.paths.iter().collect(),
        _ => BTreeSet::new(),
    };
    let more = paths.len().saturating_sub(MAX_STACK_PREVIEW_CONFLICT_PATHS);
    let shown = paths.into_iter().take(MAX_STACK_PREVIEW_CONFLICT_PATHS).cloned().collect();
    (shown, more)
}

fn rewritten_moves(
    outcomes: &[LineOutcome<'_>],
    expected: impl Fn(&RestackLine) -> Result<Oid, Error>,
) -> Result<Vec<BranchMove>, Error> {
    let mut moves = Vec::with_capacity(outcomes.len());
    for entry in outcomes {
        let target = match &entry.outcome {
            Outcome::Rewritten { tip, .. } => *tip,
            Outcome::Carried(carry) => carry.tip,
            _ => continue,
        };
        moves.push(BranchMove {
            branch_name: entry.line.branch_name.clone(),
            expected: expected(entry.line)?,
            target,
        });
    }
    Ok(moves)
}

fn sign_outcomes(
    repository: &Repository,
    environment: crate::GitEnvironmentPolicy,
    outcomes: &mut [LineOutcome<'_>],
) -> Result<(), Error> {
    let mut tips = Vec::new();
    for entry in outcomes {
        match &mut entry.outcome {
            Outcome::Rewritten { tip, .. } => tips.push(tip),
            Outcome::Carried(carry) => tips.push(&mut carry.tip),
            Outcome::Halted(halt) => {
                tips.push(&mut halt.base);
                tips.extend(halt.secondary_tip.as_mut());
                tips.extend(halt.carry.as_mut().map(|carry| &mut carry.tip));
            }
            _ => {}
        }
    }
    let moved = crate::commit_writer::sign_rewritten(repository, environment, &mut tips)?;
    DROPPED_CAPTURE.with_borrow_mut(|capture| {
        for entity in capture.iter_mut().flatten() {
            for id in [&mut entity.trunk_commit_oid, &mut entity.resolved_commit_oid] {
                if let Some((_, new)) = moved.iter().find(|(old, _)| old.to_string() == *id) {
                    *id = new.to_string();
                }
            }
        }
    });
    Ok(())
}

fn halted_lines(outcomes: &[LineOutcome<'_>]) -> Vec<(RestackLine, Halt)> {
    outcomes
        .iter()
        .filter_map(|entry| match &entry.outcome {
            Outcome::Halted(halt) => Some((entry.line.clone(), halt.clone())),
            _ => None,
        })
        .collect()
}

fn move_names(moves: &[BranchMove]) -> BTreeSet<&str> {
    moves.iter().map(|branch_move| branch_move.branch_name.as_str()).collect()
}

fn partition_moves(
    moves: &[BranchMove],
    stops: &[Stop],
    staged: &BTreeMap<String, Oid>,
) -> (Vec<BranchMove>, Vec<BranchMove>) {
    let blocked: BTreeSet<&str> =
        stops.iter().flat_map(|stop| stop.blocked.iter().map(String::as_str)).collect();
    let mut publishable = Vec::new();
    let mut provisional = Vec::new();
    for branch_move in moves {
        if blocked.contains(branch_move.branch_name.as_str())
            || (!stops.is_empty() && staged.contains_key(&branch_move.branch_name))
        {
            provisional.push(branch_move.clone());
        } else {
            publishable.push(branch_move.clone());
        }
    }
    (publishable, provisional)
}

fn node_merge_base_collapses(
    outcomes: &[LineOutcome<'_>],
    collapses: &BTreeMap<String, StackMergeBaseCollapse>,
) -> Vec<StackNodeMergeBaseCollapse> {
    outcomes
        .iter()
        .filter_map(|entry| {
            collapses.get(&entry.line.branch_name).map(|collapse| StackNodeMergeBaseCollapse {
                branch_name: entry.line.branch_name.clone(),
                collapse: collapse.clone(),
            })
        })
        .collect()
}

fn resolution_tiers(outcomes: &[LineOutcome<'_>]) -> BTreeMap<String, StackResolutionTier> {
    outcomes
        .iter()
        .filter_map(|entry| match entry.outcome {
            Outcome::Rewritten { tier, .. } => Some((entry.line.branch_name.clone(), tier)),
            _ => None,
        })
        .collect()
}

fn scope_excluded_ref(operation_id: &StackOperationId, branch_name: &str) -> String {
    format!("{STACK_RESTACK_SCOPE_EXCLUDED_REF_PREFIX}{}/{branch_name}", operation_id.as_str())
}

pub fn stack_step_excluded_from_restack(
    operation_id: &StackOperationId,
    step: &StackOperationStep,
) -> bool {
    match (&step.state, &step.action) {
        (
            StackStepState::Skipped,
            StackStepAction::RefUpdate { ref_name, expected_oid, new_oid, backup_ref },
        ) => {
            expected_oid == new_oid
                && *ref_name == branch_ref(&step.branch_name)
                && *backup_ref == scope_excluded_ref(operation_id, &step.branch_name)
        }
        _ => false,
    }
}

fn ref_update_steps(
    operation_id: &StackOperationId,
    moves: &[BranchMove],
    first_ordinal: u32,
    state: StackStepState,
    tiers: &BTreeMap<String, StackResolutionTier>,
) -> Result<Vec<StackOperationStep>, Error> {
    moves
        .iter()
        .enumerate()
        .map(|(offset, branch_move)| {
            let ordinal = u32::try_from(offset)
                .ok()
                .and_then(|offset| first_ordinal.checked_add(offset))
                .ok_or_else(|| Error::Validation { reason: ORDINAL_OVERFLOW.to_string() })?;
            Ok(StackOperationStep {
                ordinal,
                branch_name: branch_move.branch_name.clone(),
                action: StackStepAction::RefUpdate {
                    ref_name: branch_ref(&branch_move.branch_name),
                    expected_oid: branch_move.expected.to_string(),
                    new_oid: branch_move.target.to_string(),
                    backup_ref: backup_ref(operation_id, &branch_move.branch_name),
                },
                state,
                resolution: tiers.get(&branch_move.branch_name).copied(),
                // Detail is recorded only for accepted trees.
                resolution_detail: match tiers.get(&branch_move.branch_name) {
                    Some(StackResolutionTier::Structural) => Some(StackResolutionDetail {
                        engine_version: crate::structural_merge::STRUCTURAL_MERGE_VERSION,
                        provenance: StackResolutionProvenance::Automatic,
                    }),
                    _ => None,
                },
            })
        })
        .collect()
}
