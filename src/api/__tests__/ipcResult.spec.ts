import { describe, expect, it } from 'vitest'

import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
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
