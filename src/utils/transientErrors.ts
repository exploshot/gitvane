export const TRANSIENT_ERROR_CODE = {
  repositoryIdentityChanged: 'repository_identity_changed',
  repositoryMetadataChanged: 'repository_metadata_changed',
  historyIndexReferencesChanged: 'history_index_references_changed',
  repositoryScopeBusy: 'repository_scope_busy',
  schedulerSaturated: 'scheduler_saturated',
  credentialStorePending: 'credential_store_pending',
  credentialStoreBusy: 'credential_store_busy',
  providerLeaseBusy: 'worktree_occupied_by_agent',
  jobCancelled: 'job_cancelled',
  jobSuperseded: 'job_superseded',
  cancelled: 'cancelled',
  superseded: 'superseded',
} as const

export const TRANSIENT_BUSY_CODES: ReadonlySet<string> = new Set([
  'busy',
  'model_provider_login_busy',
  'microvm_guest_layer_in_use',
  'microvm_guest_base_view_in_use',
  'agent_run_capacity',
  'agent_run_host_busy',
  'agent_history_artifact_capacity',
  'agent_run_lease_occupied',
  'agent_bus_queue_full',
  'agent_bus_subscription_capacity',
  'agent_bus_rate_limited',
  'agent_bus_gui_owner_busy',
  'history_index_retry',
  TRANSIENT_ERROR_CODE.historyIndexReferencesChanged,
  TRANSIENT_ERROR_CODE.providerLeaseBusy,
  TRANSIENT_ERROR_CODE.repositoryScopeBusy,
  'repository_checkout_coordination_busy',
  'repository_lease_busy',
  'agent_lease_advisory_busy',
  'advisory_corpus_sync_busy',
  'repository_lease_capacity',
  'worktree_locked_by_agent',
  'provider_account_in_use',
  TRANSIENT_ERROR_CODE.schedulerSaturated,
  TRANSIENT_ERROR_CODE.credentialStoreBusy,
  'review_precompute_capacity_busy',
  'store_busy',
  'remote_request_capacity_busy',
  'remote_worktree_occupied_by_agent',
])

const RETRYABLE_CODES: ReadonlySet<string> = new Set([
  ...TRANSIENT_BUSY_CODES,
  TRANSIENT_ERROR_CODE.repositoryIdentityChanged,
  TRANSIENT_ERROR_CODE.repositoryMetadataChanged,
  TRANSIENT_ERROR_CODE.credentialStorePending,
])

export function transientErrorCode(reason: unknown): string | undefined {
  if (typeof reason !== 'object' || reason === null) return undefined
  if ('code' in reason && typeof reason.code === 'string') return reason.code
  const nested = 'ipcError' in reason ? reason.ipcError : null
  return typeof nested === 'object' && nested !== null && 'code' in nested && typeof nested.code === 'string'
    ? nested.code : undefined
}

function codeOf(reason: unknown): string | undefined {
  return typeof reason === 'string' ? reason : transientErrorCode(reason)
}

export function isRepositoryChangeCode(code: string | undefined): boolean {
  return code === TRANSIENT_ERROR_CODE.repositoryIdentityChanged
    || code === TRANSIENT_ERROR_CODE.repositoryMetadataChanged
    || code === TRANSIENT_ERROR_CODE.historyIndexReferencesChanged
}

export function isTransientBusy(reason: unknown): boolean {
  const code = codeOf(reason)
  return code !== undefined && TRANSIENT_BUSY_CODES.has(code)
}

export function isRetryableTransient(reason: unknown): boolean {
  const code = codeOf(reason)
  return code !== undefined && RETRYABLE_CODES.has(code)
}

export function isCredentialPending(reason: unknown): boolean {
  return codeOf(reason) === TRANSIENT_ERROR_CODE.credentialStorePending
}

export function isCredentialBusy(reason: unknown): boolean {
  return codeOf(reason) === TRANSIENT_ERROR_CODE.credentialStoreBusy
}

export function isSchedulerSaturated(reason: unknown): boolean {
  return codeOf(reason) === TRANSIENT_ERROR_CODE.schedulerSaturated
}

export function isWorktreeLeaseBusy(reason: unknown): boolean {
  return codeOf(reason) === TRANSIENT_ERROR_CODE.providerLeaseBusy
}

export function isJobCancelledCode(reason: unknown): boolean {
  const code = codeOf(reason)
  return code === TRANSIENT_ERROR_CODE.jobCancelled || code === TRANSIENT_ERROR_CODE.cancelled
}

export function isJobSupersededCode(reason: unknown): boolean {
  const code = codeOf(reason)
  return code === TRANSIENT_ERROR_CODE.jobSuperseded || code === TRANSIENT_ERROR_CODE.superseded
}
