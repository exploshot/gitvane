import { describe, expect, it } from 'vitest'
import { isIpcErrorCode } from '@/composables/useWorktrees'

describe('worktree IPC error codes', () => {
  it.each([
    'agent_history_invalid_request',
    'agent_history_artifact_missing',
    'agent_history_artifact_digest_mismatch',
    'agent_history_storage_unavailable',
  ])('recognizes %s as a typed IPC error', code => {
    expect(isIpcErrorCode(code)).toBe(true)
  })
})
