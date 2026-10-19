import { beforeEach, expect, it, vi } from 'vitest'

const issueJobSequence = vi.hoisted(() => vi.fn())
vi.mock('@/api/ipcCommands', () => ({ commands: { issueJobSequence } }))

beforeEach(() => {
  let sequence = 0
  issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence }))
})

it('uses the same query key for canonical arguments and a new sequence for each request', async () => {
  const { ephemeralJobId } = await vi.importActual<typeof import('@/utils/jobId')>('@/utils/jobId')
  const first = await ephemeralJobId('getRepositoryStatus', ['/repo', { b: 2, a: 1 }])
  const repeated = await ephemeralJobId('getRepositoryStatus', ['/repo', { a: 1, b: 2 }])
  const different = await ephemeralJobId('getRepositoryStatus', ['/other', { a: 1, b: 2 }])
  expect(first.queryKey).toBe(repeated.queryKey)
  expect(first.sequence).not.toBe(repeated.sequence)
  expect(different.queryKey).not.toBe(first.queryKey)
})

it('gives a new window its own key for the first read after the previous ledger mark', async () => {
  issueJobSequence.mockResolvedValue({ status: 'ok', data: 1 })
  const ledger = new Map<string, number>()
  const previousWindow = await vi.importActual<typeof import('@/utils/jobId')>('@/utils/jobId')
  const previous = await previousWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
  ledger.set(previous.queryKey, previous.sequence)
  vi.resetModules()
  const nextWindow = await vi.importActual<typeof import('@/utils/jobId')>('@/utils/jobId')
  const first = await nextWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
  expect(previous.sequence).toBe(1)
  expect(ledger.size).toBe(1)
  expect(first.sequence).toBe(1)
  const retained = ledger.get(first.queryKey)
  expect(retained === undefined || retained < first.sequence).toBe(true)
  ledger.set(first.queryKey, first.sequence)
  expect(ledger.size).toBe(2)
  expect(first.queryKey).not.toBe(previous.queryKey)
})
