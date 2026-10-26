export const IPC_CONTRACT_COPY = {
  heading: 'Bindings out of date',
  recovery: 'The app and generated IPC bindings disagree. Run make generate-types, then restart the dev app.',
} as const

export const IPC_JOB_CANCELLED_ERROR_CODE = 'job_cancelled'
export const IPC_JOB_SUPERSEDED_ERROR_CODE = 'job_superseded'
export const IPC_CANCELLED_ERROR_CODE = 'cancelled'
export const IPC_SUPERSEDED_ERROR_CODE = 'superseded'
export const IPC_SCHEDULER_SATURATED_ERROR_CODE = 'scheduler_saturated'
export const REPOSITORY_SCOPE_BUSY_ERROR_CODE = 'repository_scope_busy'

export const IPC_BUSY_ERROR_CODES: ReadonlySet<string> = new Set([
  'busy',
  'model_provider_login_busy',
  'microvm_guest_layer_in_use',
  'microvm_guest_base_view_in_use',
  'agent_run_capacity',
  'agent_run_lease_occupied',
  'agent_bus_queue_full',
  'agent_bus_subscription_capacity',
  'agent_bus_rate_limited',
  'agent_bus_gui_owner_busy',
  'history_index_retry',
  'worktree_occupied_by_agent',
  REPOSITORY_SCOPE_BUSY_ERROR_CODE,
  'repository_checkout_coordination_busy',
  'repository_lease_busy',
  'agent_lease_advisory_busy',
  'advisory_corpus_sync_busy',
  'repository_lease_capacity',
  'worktree_locked_by_agent',
  'provider_account_in_use',
  IPC_SCHEDULER_SATURATED_ERROR_CODE,
  'review_precompute_capacity_busy',
  'remote_request_capacity_busy',
  'remote_worktree_occupied_by_agent',
])

export const IPC_GRAPH_CURSOR_ERROR_CODE = 'graph_cursor'

export const IPC_CONTRACT_MISMATCH_PATTERNS = [
  /^unknown command\b/i,
  /^command\s+[`'"]?\S+[`'"]?\s+not found\b/i,
  /^invalid args\b.*\bfor command\b/i,
  /^failed to deserialize\b/i,
] as const
