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

it('keys a reloaded window separately when its first sequence is below the old ledger mark', async () => {
  const previousWindow = await vi.importActual<typeof import('@/utils/jobId')>('@/utils/jobId')
  const previous = await previousWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
  await previousWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
  const marked = await previousWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
  const ledger = new Map([[marked.queryKey, marked.sequence]])
  vi.resetModules()
  issueJobSequence.mockResolvedValue({ status: 'ok', data: previous.sequence })
  const nextWindow = await vi.importActual<typeof import('@/utils/jobId')>('@/utils/jobId')
  const first = await nextWindow.ephemeralJobId('getRepositoryStatus', ['/repo'])
  expect(previous.sequence).toBe(1)
  expect(marked.sequence).toBe(3)
  expect(marked.queryKey).toBe(previous.queryKey)
  expect(first.sequence).toBeLessThan(marked.sequence)
  expect(first.queryKey).not.toBe(previous.queryKey)
  const watermark = ledger.get(first.queryKey)
  expect(watermark === undefined || watermark < first.sequence).toBe(true)
})
