import { describe, expect, it } from 'vitest'

import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { IPC_CONTRACT_COPY } from '@/constants/ipcContract'
import { isBindingsOutOfDate, toIpcError } from '@/utils/ipcError'
import type { IpcError } from '@/types/generated/bindings'

class FeatureApiError extends IpcApiError {}

describe('unwrapIpc', () => {
  it('returns data from a successful result', () => {
    expect(unwrapIpc({ status: 'ok', data: 'ready' })).toBe('ready')
  })

  it('preserves a caller-specific error subclass and payload', () => {
    const ipcError: IpcError = { code: 'ipc', message: 'unavailable' }
    expect(() => unwrapIpc({ status: 'error', error: ipcError }, FeatureApiError))
      .toThrow(FeatureApiError)
    try {
      unwrapIpc({ status: 'error', error: ipcError }, FeatureApiError)
    } catch (reason) {
      expect(reason).toBeInstanceOf(FeatureApiError)
      expect((reason as FeatureApiError).ipcError).toBe(ipcError)
    }
  })
})

describe('IPC contract failures', () => {
  it.each([
    'unknown command get_commit_graph',
    'Command get_commit_graph not found',
    'invalid args `repoPath` for command `get_commit_graph`: missing field `repoPath`',
    'Failed to deserialize argument repoPath',
  ])('classifies transport rejection %s as bindings out of date', message => {
    const error = toIpcError(new Error(message), 'IPC failed')
    expect(isBindingsOutOfDate(error)).toBe(true)
    expect(error.message).toBe(IPC_CONTRACT_COPY.recovery)
  })

  it('keeps ordinary repository failures distinct from contract mismatches', () => {
    const error = toIpcError(new Error('Repository path is unavailable'), 'IPC failed')
    expect(isBindingsOutOfDate(error)).toBe(false)
    expect(error.message).toBe('Repository path is unavailable')
  })
})
