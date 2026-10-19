import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import windowKeys from '@/stores/__tests__/jobWindowKeys.json'

const issueJobSequence = vi.hoisted(() => vi.fn())
vi.mock('@/api/ipcCommands', () => ({ commands: { issueJobSequence } }))

beforeEach(() => {
  let sequence = 0
  issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence }))
})

afterEach(() => vi.unstubAllGlobals())

it('uses the same query key for canonical arguments and a new sequence for each request', async () => {
  const { ephemeralJobId } = await vi.importActual<typeof import('@/utils/jobId')>('@/utils/jobId')
  const first = await ephemeralJobId('getRepositoryStatus', ['/repo', { b: 2, a: 1 }])
  const repeated = await ephemeralJobId('getRepositoryStatus', ['/repo', { a: 1, b: 2 }])
  const different = await ephemeralJobId('getRepositoryStatus', ['/other', { a: 1, b: 2 }])
  expect(first.queryKey).toBe(repeated.queryKey)
  expect(first.sequence).not.toBe(repeated.sequence)
  expect(different.queryKey).not.toBe(first.queryKey)
})

it('keys a reloaded window separately when its first sequence is below the old ledger mark', async () => {
  vi.resetModules()
  vi.stubGlobal('crypto', { randomUUID: vi.fn()
    .mockReturnValueOnce(windowKeys.previous_session)
    .mockReturnValueOnce(windowKeys.next_session) })
  const ledger = new Map<string, number>()
  const submitRead = (job: { queryKey: string; sequence: number }): boolean => {
    const previous = ledger.get(job.queryKey)
    if (previous !== undefined && previous >= job.sequence) return false
    ledger.set(job.queryKey, job.sequence)
    return true
  }
  const previousWindow = await vi.importActual<typeof import('@/utils/jobId')>('@/utils/jobId')
  const previous = await previousWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
  expect(previous.queryKey).toBe(windowKeys.previous_query_key)
  expect(submitRead(previous)).toBe(true)
  const marked = await previousWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
  expect(submitRead(marked)).toBe(true)
  vi.resetModules()
  issueJobSequence.mockResolvedValue({ status: 'ok', data: previous.sequence })
  const nextWindow = await vi.importActual<typeof import('@/utils/jobId')>('@/utils/jobId')
  const first = await nextWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
  expect(first.queryKey).toBe(windowKeys.next_query_key)
  expect(marked.queryKey).toBe(previous.queryKey)
  expect(first.sequence).toBeLessThan(marked.sequence)
  expect(submitRead(first)).toBe(true)
  expect(ledger.size).toBe(2)
  expect(ledger.get(marked.queryKey)).toBe(marked.sequence)
  expect(ledger.get(first.queryKey)).toBe(first.sequence)
  expect(submitRead(previous)).toBe(false)
})
