import { afterEach, describe, expect, it, vi } from 'vitest'

import { errorMessage, toIpcError } from '@/utils/ipcError'
import { readStoredJson, writeStoredJson } from '@/utils/storedJson'

afterEach(() => vi.unstubAllGlobals())

describe('IPC rejection helpers', () => {
  it('keeps Error messages and the caller fallback', () => {
    expect(errorMessage(new Error('channel closed'), 'fallback')).toBe('channel closed')
    expect(errorMessage('rejected', 'fallback')).toBe('fallback')
    expect(errorMessage('rejected', null)).toBeNull()
    expect(toIpcError('rejected', 'fallback')).toEqual({ code: 'ipc', message: 'fallback' })
  })
})

describe('stored JSON helpers', () => {
  const guard = (value: unknown): value is { count: number } => typeof value === 'object' && value !== null
    && 'count' in value && typeof value.count === 'number'

  it('reads valid data and rejects malformed or invalid data', () => {
    const values = new Map([['valid', '{"count":2}'], ['invalid', '{"count":"two"}'], ['malformed', '{']])
    vi.stubGlobal('localStorage', { getItem: (key: string) => values.get(key) ?? null })
    expect(readStoredJson('valid', guard)).toEqual({ count: 2 })
    expect(readStoredJson('invalid', guard)).toBeNull()
    expect(readStoredJson('malformed', guard)).toBeNull()
    expect(readStoredJson('missing', guard)).toBeNull()
  })

  it('reports write failures', () => {
    const setItem = vi.fn()
    vi.stubGlobal('localStorage', { setItem })
    expect(writeStoredJson('key', { count: 2 })).toBe(true)
    expect(setItem).toHaveBeenCalledWith('key', '{"count":2}')
    vi.stubGlobal('localStorage', { setItem: () => { throw new Error('denied') } })
    expect(writeStoredJson('key', { count: 2 })).toBe(false)
  })
})
