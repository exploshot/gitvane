import { toIpcError } from '@/utils/ipcError'
import { isRecord } from '@/composables/validation'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { visibleRecoveryText } from '@/utils/visibleRepositoryText'
import type { AgentLeaseStatus, AgentWorktreeLease, IpcError, IpcErrorCode, MergeCleanupRecoveryOutcome, RepositoryStatus, Worktree, WorktreePruneResult, WorktreeState } from '@/types/generated/bindings'

export const IPC_ERROR_CODES = [
  'multiplan_rejected',
  'flow_version', 'flow_identity', 'flow_limits', 'flow_size', 'flow_node_id',
  'flow_node_shape', 'flow_settings', 'flow_trigger', 'flow_worker',
  'flow_unknown_node', 'flow_unknown_outcome', 'flow_duplicate_outcome',
  'flow_unwired_outcome', 'flow_unreachable', 'flow_unbounded_cycle',
  'flow_yaml', 'flow_simulation_choice', 'flow_simulation_limit',
  'flow_not_found', 'flow_version_not_found', 'flow_duplicate_id',
  'flow_package', 'flow_execution_not_found', 'flow_checkpoint', 'flow_execution_changed', 'flow_execution_unavailable', 'flow_agent_run_failed',
  'flow_id_unavailable', 'flow_file_unreadable',
  'multiplan_not_found', 'multiplan_pr_not_found', 'multiplan_stale', 'multiplan_questions_open',
  'multiplan_approval_required', 'multiplan_build_blocked', 'multiplan_dependency_cycle',
  'multiplan_cross_repository_stack', 'multiplan_invalid_dependency', 'multiplan_already_merged',
  'multiplan_repository_unavailable', 'multiplan_build_unavailable', 'multiplan_timestamp_unavailable',
  'multiplan_pr_key_ambiguous', 'multiplan_question_not_found',
  'multiplan_stale_question_hash', 'multiplan_invalid_question', 'multiplan_invalid_option',
  'multiplan_invalid_state', 'multiplan_agent_suggestions_disabled', 'multiplan_duplicate_question',
  'multiplan_random_unavailable', 'multiplan_invalid_clock', 'multiplan_revision_stale',
  'preview_draft_stale', 'preview_proposal_stale',
  'agent_bus_unknown_principal', 'agent_bus_unknown_thread', 'agent_bus_grant_denied',
  'agent_bus_mailbox_refused', 'agent_bus_mailbox_held', 'agent_bus_queue_full',
  'agent_bus_subscription_capacity',
  'agent_bus_duplicate_key_conflict', 'agent_bus_body_too_large', 'agent_bus_invalid_body',
  'agent_bus_invalid_reference', 'agent_bus_rate_limited', 'agent_bus_hop_limit',
  'agent_bus_lease_lost', 'agent_bus_claim_expired', 'agent_bus_clock_regression', 'agent_bus_cursor_expired',
  'agent_bus_storage_unavailable', 'agent_bus_network_mount_refused', 'agent_bus_gui_owner_busy',
  'agent_tooling_denied', 'agent_tooling_stale_grant', 'agent_tooling_timed_out',
  'agent_tooling_cancelled', 'agent_tooling_rejected_result', 'agent_tooling_path_rejected',
  'agent_tooling_model_rejected', 'agent_tooling_model_unavailable', 'agent_tooling_limit_exceeded', 'agent_tooling_protocol_rejected',
  'agent_tooling_stream_rejected', 'agent_tooling_server_activation_rejected',
  'agent_tooling_server_launch_rejected',
  'microvm_refused', 'microvm_host_rejected', 'microvm_guest_layer_unavailable', 'microvm_guest_image_missing', 'microvm_user_layer_base_incompatible',
  'microvm_guest_layer_in_use', 'microvm_guest_base_view_in_use', 'microvm_egress_socket_stalled',
  'microvm_egress_dns_timed_out', 'microvm_failed', 'microvm_teardown',
  'feedback_attachment_invalid', 'feedback_attachment_limit', 'feedback_unsupported', 'feedback_log_unavailable', 'feedback_snapshot_failed',
  'repo', 'cli_output_closed', 'repository_not_found', 'git',
  'merge_cleanup_validation', 'merge_cleanup_recovery',
  'branch_removal_backup_ref_malformed', 'structural_helper_unavailable', 'structural_helper_cleanup', 'diff', 'staging', 'stale_hunk_selection', 'stage_pathspec_unmatched', 'rebase',
  'rebase_plan_empty', 'rebase_plan_commit_outside_range', 'rebase_plan_duplicate_commit', 'rebase_plan_missing_commit', 'rebase_plan_illegal_reorder', 'rebase_range_empty', 'rebase_range_contains_merge', 'rebase_conflict', 'conflict', 'worktree', 'worktree_rollback_failed',
  'repository_path_unavailable', 'repository_not_in_session', 'repository_scope_busy',
  'repository_checkout_coordination_busy',
  'advisory_corpus_sync_busy',
  'repository_lease_state_unavailable', 'repository_lease_closed', 'repository_lease_pending',
  'repository_lease_fenced', 'repository_lease_malformed_control_record', 'repository_lease_foreign_control_record', 'repository_lease_not_found',
  'repository_lease_foreign_owner', 'repository_lease_capacity', 'repository_lease_invalid_input',
  'repository_lease_invalid_clock', 'repository_lease_generation_exhausted',
  'repository_lease_random_unavailable',
  'repository_lease_handoff_refused',
  'store', 'store_busy', 'migration', 'provider', 'youtrack_rate_limited', 'agent', 'ipc', 'validation', 'revision_invalid', 'not_found', 'unknown',
  'provider_job_log_unavailable', 'repository_identity_changed', 'repository_metadata_changed',
  'repository_uri_invalid', 'repository_endpoint_unsupported', 'remote_protocol', 'remote_protocol_version_mismatch', 'remote_clone', 'worktree_locked_by_agent', 'worktree_occupied_by_agent',
  'refused', 'busy', 'internal',
  'agent_lease_not_found', 'agent_lease_advisory_busy', 'agent_lease_advisory_invalid_file',
  'agent_lease_owner_stale',
  'remote_grant_revoked', 'remote_connect', 'remote_daemon_artifact_unavailable', 'remote_daemon_artifact_incompatible', 'ssh_config', 'remote_directory', 'remote_host_specs',
  'file_inspection_refused', 'git_directory_access_refused', 'non_regular_file_access_refused', 'executable_file_access_refused',
  'workdir_file_replaced', 'repository_configuration', 'account_registry', 'review_anchor_rejected',
  'review_repository_rejected', 'review_capture_rejected', 'local_review_refused', 'saved_pr_view', 'stack', 'branch_hygiene', 'branch_removal', 'lease_settlement', 'history_purge_refused', 'history_purge_ref_moved', 'history_purge_plan_changed', 'history_purge_malformed_remote_ref',
  'submodule_url_unusable', 'submodule_removal_refused', 'subtree_trailer_malformed', 'subtree_mutation_refused', 'subtree_rollback_failed', 'git_ref_not_found', 'stash_mutation_refused',
  'credential', 'transport', 'remote_peer_closed', 'remote_session_unavailable', 'checkout', 'commit', 'push_non_fast_forward', 'push_rejected', 'push_hook_rejected',
  'graph_cursor', IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE, 'job_not_found', 'scheduler_saturated', 'job_queue_deadline_exceeded', 'job_run_deadline_exceeded', 'review_precompute_failed', 'history_pin_retirement_overflow', 'remote_request_capacity_busy', 'review_precompute_capacity_busy', 'review_precompute_runtime_unavailable', 'view_state_recovery',
  'working_file_stale', 'working_file_unsupported', 'working_file_published', 'working_file',
  'reset_refused', 'branch_rename_refused', 'branch_fast_forward_refused', 'branch_mutation_refused', 'branch_upstream_refused', 'remote_branch_delete_refused', 'tag_exists', 'tag_target_invalid',
  'patch_rejected', 'patch_path_refused', 'patch_conflict', 'worktree_lock_refused',
  'revert_refused', 'revert_mainline_required', 'revert_conflict', 'revert_mainline_invalid', 'history_edit_refused',
  'worktree_removal_partially_succeeded', 'review_order_rules_rejected',
  'dependency_insights_rejected', 'pull_request_start_refused', 'branch_integration', 'review_partially_submitted',
  'credential_file_refused',
  'worktree_remove_dirty', 'worktree_remove_ignored', 'worktree_not_a_working_tree', 'worktree_remove_locked',
  'worktree_remove_symlink', 'worktree_staged_deletion_failed', 'worktree_prune_requires_attention',
  'agent_environment_configuration_invalid', 'agent_environment_configuration_version',
  'agent_environment_repository_unavailable', 'agent_environment_setup_unsupported',
  'agent_environment_setup_failed', 'agent_environment_setup_timed_out', 'agent_environment_network_unavailable',
  'agent_environment_network_approval_mismatch',
  'agent_environment_layer_unavailable', 'agent_environment_restore_unavailable', 'agent_environment_overlay_unavailable',
  'agent_run_invalid_request', 'agent_run_invalid_request_field', 'agent_run_model_required', 'agent_run_not_found',
  'agent_run_invalid_transition', 'agent_run_revision_conflict',
  'agent_run_already_admitted',
  'agent_run_step_conflict', 'agent_run_capacity', 'agent_run_pool_cooling', 'agent_run_pool_no_accounts', 'agent_run_pool_binding_cap_exceeded', 'agent_run_limit_attempts_exhausted', 'agent_run_isolation_unavailable', 'agent_run_filtered_worktree_unavailable', 'agent_run_lease_occupied',
  'agent_run_lease_fenced', 'agent_run_worktree_changed', 'agent_run_runner_lost', 'agent_run_failed', 'agent_run_stop_unconfirmed',
  'agent_run_persistence', 'agent_run_random_unavailable', 'agent_run_session_unavailable',
  'agent_run_host_busy', 'agent_run_host_starting', 'agent_run_host_unavailable',
  'agent_run_account_credential_unavailable',
  'agent_run_subscription_refresh_failed',
  'agent_run_input_unavailable', 'agent_run_artifact_reference_required',
  'agent_run_no_output', 'agent_run_output_terminal_missing', 'agent_run_output_invalid', 'agent_run_output_unread',
  'agent_run_output_retention_capacity', 'conflict_agent_refused',
  'agent_history_invalid_request', 'agent_history_invalid_retention_settings', 'agent_history_artifact_missing',
  'agent_history_artifact_digest_mismatch', 'agent_history_artifact_capacity', 'agent_history_storage_unavailable',
  'credential_store_unavailable', 'credential_store_pending', 'credential_store_busy', 'credential_store_locked', 'credential_store_denied', 'credential_store_service_missing', 'credential_store_unrecognised', 'model_provider_login_busy', 'model_provider_login_failed',
  'model_provider_login_unavailable', 'review_analysis_stale', 'signing',
] as const satisfies readonly IpcErrorCode[]

// NGG-221
type MissingIpcErrorCode = Exclude<IpcErrorCode, typeof IPC_ERROR_CODES[number]>
const ipcErrorCodesAreExhaustive: MissingIpcErrorCode extends never ? true : never = true
void ipcErrorCodesAreExhaustive

export function isIpcErrorCode(value: string): value is IpcErrorCode {
  return (IPC_ERROR_CODES as readonly string[]).includes(value)
}

export function isMergeCleanupError(error: IpcError): boolean {
  return error.code === 'merge_cleanup_validation' || error.code === 'merge_cleanup_recovery'
}

export interface WorktreeRow {
  worktree: Worktree
  state: WorktreeState | null
  error: IpcError | null
}

export type WorktreeConfirmation = {
  kind: 'remove' | 'removeRegistration' | 'prune'
  repoPath: string
  paths: string[]
  generation: number
} | {
  kind: 'breakLease'
  repoPath: string
  paths: string[]
  generation: number
  leaseId: string
  owner: string
  taskId: string
}

const AGENT_LEASE_STATUSES = ['active', 'expired', 'broken', 'ownerClosed', 'draining'] as const satisfies readonly AgentLeaseStatus[]

// NGG-243
type MissingAgentLeaseStatus = Exclude<AgentLeaseStatus, typeof AGENT_LEASE_STATUSES[number]>
const agentLeaseStatusesAreExhaustive: MissingAgentLeaseStatus extends never ? true : never = true
void agentLeaseStatusesAreExhaustive

function isAgentLeaseStatus(value: unknown): value is AgentLeaseStatus {
  return typeof value === 'string' && (AGENT_LEASE_STATUSES as readonly string[]).includes(value)
}

function isNullableString(value: unknown): value is string | null {
  return value === null || typeof value === 'string'
}

export function isWorktree(value: unknown): value is Worktree {
  return isRecord(value) && typeof value.path === 'string' && value.path.trim().length > 0
    && isNullableString(value.branchName) && isNullableString(value.headOid)
    && typeof value.locked === 'boolean' && typeof value.prunable === 'boolean'
    && typeof value.isCurrent === 'boolean'
    && (value.unavailableReason === undefined || value.unavailableReason === null
      || value.unavailableReason === 'permissionDenied' || value.unavailableReason === 'missing'
      || value.unavailableReason === 'invalidRepository')
}

export function isWorktreeList(value: unknown): value is Worktree[] {
  return Array.isArray(value) && value.every(isWorktree)
    && new Set(value.map((worktree) => worktree.path)).size === value.length
}

function isCleanupRecoveryOutcome(value: unknown): value is MergeCleanupRecoveryOutcome {
  if (!isRecord(value) || typeof value.path !== 'string' || value.path.trim().length === 0
    || !Array.isArray(value.recoveryCommand)
    || !value.recoveryCommand.every(argument => typeof argument === 'string' && argument.length > 0)
    || !isNullableString(value.errorCode) || !isNullableString(value.detail)) return false
  if (value.status === 'completed') {
    return value.errorCode === null && value.detail === null && value.recoveryCommand.length === 0
  }
  return value.status === 'requiresAttention' && typeof value.errorCode === 'string'
    && isIpcErrorCode(value.errorCode) && typeof value.detail === 'string'
    && value.detail.length > 0 && value.recoveryCommand.length > 0
}

function isCleanupRecovery(value: unknown): value is MergeCleanupRecoveryOutcome[] | undefined {
  return value === undefined || Array.isArray(value) && value.every(isCleanupRecoveryOutcome)
}

function shellQuote(argument: string): string {
  if (visibleRecoveryText(argument) !== argument) {
    const escaped = visibleRecoveryText(argument.replaceAll('\\', '\\\\')).replaceAll("'", "\\'")
    return `$'${escaped}'`
  }
  return `'${argument.replaceAll("'", "'\"'\"'")}'`
}

export function worktreeCleanupAttention(outcomes: MergeCleanupRecoveryOutcome[] | undefined): IpcError | null {
  const pending = outcomes?.filter(outcome => outcome.status === 'requiresAttention') ?? []
  if (pending.length === 0) return null
  return {
    code: 'merge_cleanup_recovery',
    message: pending.map(outcome => WORKTREE_COPY.cleanupAttention(visibleRecoveryText(outcome.path),
      outcome.detail === null ? null : visibleRecoveryText(outcome.detail),
      outcome.recoveryCommand.map(shellQuote).join(' '))).join(WORKTREE_COPY.attentionSeparator),
  }
}

export function isWorktreePruneResult(value: unknown): value is WorktreePruneResult {
  if (!isRecord(value) || !isWorktreeList(value.prunedRegistrations)
    || !Array.isArray(value.recoveredStagedPaths) || !Array.isArray(value.unrecoveredStagedPaths)
    || !Array.isArray(value.stagedPathOutcomes) || !isCleanupRecovery(value.cleanupRecovery)) return false
  const paths = [...value.recoveredStagedPaths, ...value.unrecoveredStagedPaths]
  if (!paths.every(path => typeof path === 'string' && path.trim().length > 0)) return false
  if (!value.stagedPathOutcomes.every(outcome => isRecord(outcome)
    && typeof outcome.path === 'string' && outcome.path.trim().length > 0
    && (outcome.status === 'completed' || outcome.status === 'requiresAttention')
    && (outcome.reason === undefined
      || typeof outcome.reason === 'string' && Object.hasOwn(WORKTREE_COPY.stagedPathReasons, outcome.reason)))) return false
  const outcomes = new Map(value.stagedPathOutcomes.map(outcome => [outcome.path, outcome.status]))
  return outcomes.size === value.stagedPathOutcomes.length
    && value.unrecoveredStagedPaths.every(path => outcomes.get(path) === 'requiresAttention')
    && value.recoveredStagedPaths.every(path => outcomes.get(path) === 'completed')
}

export function worktreePruneAttention(result: WorktreePruneResult): IpcError | null {
  const cleanup = worktreeCleanupAttention(result.cleanupRecovery)
  const paths = result.stagedPathOutcomes
    .filter(outcome => outcome.status === 'requiresAttention')
    .map(outcome => WORKTREE_COPY.stagedPathAttention(visibleRecoveryText(outcome.path),
      outcome.reason === undefined ? null : WORKTREE_COPY.stagedPathReasons[outcome.reason]))
  if (paths.length === 0) return cleanup
  return {
    code: 'worktree_prune_requires_attention',
    message: [WORKTREE_COPY.pruneAttention(paths), cleanup?.message].filter(Boolean).join(WORKTREE_COPY.attentionSeparator),
  }
}

function isRepositoryStatus(value: unknown): value is RepositoryStatus {
  return isRecord(value) && isNullableString(value.head) && isNullableString(value.headSha)
    && typeof value.detached === 'boolean' && Array.isArray(value.entries)
    && value.entries.every((entry: unknown) => isRecord(entry)
      && typeof entry.path === 'string' && isNullableString(entry.origPath)
      && typeof entry.indexStatus === 'string' && Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.indexStatus)
      && typeof entry.worktreeStatus === 'string' && Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.worktreeStatus))
}

export function isWorktreeState(value: unknown): value is WorktreeState {
  return isRecord(value) && isWorktree(value.worktree)
    && isRepositoryStatus(value.status)
    && isCleanupRecovery(value.cleanupRecovery)
}

export function isAgentWorktreeLease(value: unknown): value is AgentWorktreeLease {
  return isRecord(value) && typeof value.leaseId === 'string' && value.leaseId.trim().length > 0
    && typeof value.worktreePath === 'string' && value.worktreePath.trim().length > 0
    && typeof value.owner === 'string' && typeof value.taskId === 'string'
    && typeof value.remainingMs === 'number' && Number.isFinite(value.remainingMs) && value.remainingMs >= 0
    && isAgentLeaseStatus(value.status)
}

export function isAgentWorktreeLeaseList(value: unknown): value is AgentWorktreeLease[] {
  return Array.isArray(value) && value.every(isAgentWorktreeLease)
}

export function worktreeError(reason: unknown): IpcError {
  if (isRecord(reason) && typeof reason.code === 'string' && typeof reason.message === 'string') {
    return { code: isIpcErrorCode(reason.code) ? reason.code : 'ipc', message: reason.message }
  }
  return toIpcError(reason, WORKTREE_COPY.failed)
}
