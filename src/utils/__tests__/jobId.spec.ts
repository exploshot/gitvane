import { afterEach, beforeEach, expect, it, vi } from 'vitest'

const issueJobSequence = vi.hoisted(() => vi.fn())
vi.mock('@/api/ipcCommands', () => ({ commands: { issueJobSequence } }))

const WINDOW_SESSIONS = ['00000000-0000-4000-8000-000000000001',
  '00000000-0000-4000-8000-000000000002'] as const
const PREVIOUS_WINDOW_READS = 3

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

it('admits the first read from a new window below the previous session ledger mark', async () => {
  vi.resetModules()
  vi.stubGlobal('crypto', { randomUUID: vi.fn()
    .mockReturnValueOnce(WINDOW_SESSIONS[0])
    .mockReturnValueOnce(WINDOW_SESSIONS[1]) })
  const ledger = new Map<string, number>()
  const submitRead = (job: { queryKey: string; sequence: number }): boolean => {
    const previous = ledger.get(job.queryKey)
    if (previous !== undefined && previous >= job.sequence) return false
    ledger.set(job.queryKey, job.sequence)
    return true
  }
  const previousWindow = await vi.importActual<typeof import('@/utils/jobId')>('@/utils/jobId')
  let marked: { queryKey: string; sequence: number } | undefined
  for (let index = 0; index < PREVIOUS_WINDOW_READS; index += 1) {
    marked = await previousWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
    expect(submitRead(marked)).toBe(true)
  }
  expect(marked).toBeDefined()
  expect(marked?.sequence).toBe(PREVIOUS_WINDOW_READS)
  vi.resetModules()
  let nextSequence = 0
  issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++nextSequence }))
  const nextWindow = await vi.importActual<typeof import('@/utils/jobId')>('@/utils/jobId')
  const first = await nextWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
  expect(first.sequence).toBe(1)
  expect(first.sequence).toBeLessThan(marked!.sequence)
  expect(first.queryKey).not.toBe(marked!.queryKey)
  expect(first.queryKey.endsWith(WINDOW_SESSIONS[1])).toBe(true)
  expect(submitRead(first)).toBe(true)
  expect(ledger.size).toBe(2)
  expect(ledger.get(marked!.queryKey)).toBe(marked!.sequence)
  expect(ledger.get(first.queryKey)).toBe(first.sequence)
  expect(submitRead(marked!)).toBe(false)
})
