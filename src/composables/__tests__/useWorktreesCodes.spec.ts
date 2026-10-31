import { describe, expect, it } from 'vitest'
import { isIpcErrorCode } from '@/composables/useWorktrees'

describe('worktree IPC error codes', () => {
  it.each([
    'agent_history_invalid_request',
    'agent_history_artifact_missing',
    'agent_history_artifact_digest_mismatch',
    'agent_history_storage_unavailable',
    'agent_lease_owner_stale',
    'advisory_corpus_sync_busy',
    'file_inspection_refused',
    'repository_lease_foreign_control_record',
    'repository_metadata_changed',
    'worktree_prune_requires_attention',
  ])('recognizes %s as a typed IPC error', code => {
    expect(isIpcErrorCode(code)).toBe(true)
  })
})
