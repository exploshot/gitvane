import { describe, expect, it } from 'vitest'
import { isIpcErrorCode } from '@/composables/useWorktrees'

const IPC_ERROR_CODE_CASES = [
  'programme_invalid_dependency',
  'programme_dependency_cycle',
  'programme_revision_stale',
  'agent_lease_owner_stale',
  'agent_run_failed',
  'flow_agent_run_failed',
  'agent_history_invalid_request',
  'agent_history_artifact_missing',
  'agent_history_artifact_digest_mismatch',
  'agent_history_storage_unavailable',
  'advisory_corpus_sync_busy',
  'file_inspection_refused',
  'repository_lease_foreign_control_record',
  'repository_metadata_changed',
  'worktree_prune_requires_attention',
] as const

describe('worktree IPC error codes', () => {
  it('has cases to check', () => {
    expect(IPC_ERROR_CODE_CASES.length).toBeGreaterThan(0)
  })

  it.each(IPC_ERROR_CODE_CASES)('recognizes %s as a typed IPC error', code => {
    expect(isIpcErrorCode(code)).toBe(true)
  })
})
