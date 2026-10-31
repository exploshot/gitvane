import { beforeEach, expect, it, vi } from 'vitest'
import { graphDateBounds, graphDateWindow, graphInsightsIpc } from '@/composables/graphInsights'
import { GRAPH_MINIMAP_MAX_BINS } from '@/constants/graphInsights'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { transientRetryDelayMs } from '@/utils/ipcError'
import { IpcApiError } from '@/api/ipcResult'
import { issueJobId } from '@/utils/jobId'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import type { JobId } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getGraphDateMap: vi.fn(), getGraphDateSelection: vi.fn(), getGraphHeatRange: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
beforeEach(() => vi.resetAllMocks())

const graphReadStages = ['dateMap', 'dateSelection', 'heatRange'] as const

async function graphRead(stage: typeof graphReadStages[number], wait: () => boolean = () => true, onJob?: (job: JobId) => void) {
  const job = await issueJobId('graph-insight-test')
  if (stage === 'dateMap') return graphInsightsIpc.dateMap('/repo', 'snapshot', job, {}, wait, onJob)
  if (stage === 'dateSelection') return graphInsightsIpc.dateSelection('/repo', 'snapshot', 1, 2, job, {}, wait, onJob)
  return graphInsightsIpc.heatRange('/repo', 'snapshot', 0, 1, 'churn', job, {}, wait, onJob)
}

function graphCommand(stage: typeof graphReadStages[number]) {
  if (stage === 'dateMap') return commands.getGraphDateMap
  if (stage === 'dateSelection') return commands.getGraphDateSelection
  return commands.getGraphHeatRange
}

it.each(graphReadStages.flatMap(stage => (['returned', 'rejected'] as const).map(outcome => ({ stage, outcome }))))(
  'retries a $outcome busy $stage read before exposing an error', async ({ stage, outcome }) => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const command = graphCommand(stage)
      const busy = { code: 'scheduler_saturated', message: 'Workers busy' }
      const ready = { status: 'ready', data: { snapshot: 'snapshot' } }
      const seen = new Set<number>()
      command.mockImplementation(async (...args: unknown[]) => {
        const job = args.at(-1) as { sequence: number }
        if (seen.has(job.sequence)) return { status: 'error', error: { code: 'validation', message: 'duplicate job' } }
        seen.add(job.sequence)
        if (seen.size === 1) {
          if (outcome === 'returned') return { status: 'error', error: busy }
          throw busy
        }
        return { status: 'ok', data: ready }
      })
      const submittedJobs: JobId[] = []
      const read = graphRead(stage, () => true, job => submittedJobs.push(job))
      await Promise.resolve()
      expect(command).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
      await expect(read).resolves.toEqual(ready)
      expect(command).toHaveBeenCalledTimes(2)
      expect(seen.size).toBe(2)
      expect(submittedJobs).toHaveLength(2)
      expect(submittedJobs[1]).toEqual(command.mock.calls[1]?.at(-1))
    } finally { vi.useRealTimers() }
  })

it.each(graphReadStages)('keeps a busy %s read queued past the retry bound until recovery', async stage => {
  vi.useFakeTimers({ toFake: ['setTimeout'] })
  try {
    const command = graphCommand(stage)
    const busy = { code: 'scheduler_saturated', message: 'Workers busy' }
    const ready = { status: 'ready', data: { snapshot: 'snapshot' } }
    const seen = new Set<number>()
    command.mockImplementation(async (...args: unknown[]) => {
      const job = args.at(-1) as { sequence: number }
      if (seen.has(job.sequence)) return { status: 'error', error: { code: 'validation', message: 'duplicate job' } }
      seen.add(job.sequence)
      return seen.size <= TRANSIENT_READ_RETRY.attempts + 1
        ? { status: 'error', error: busy } : { status: 'ok', data: ready }
    })
    const read = graphRead(stage)
    let resolved = false
    void read.then(() => { resolved = true })
    for (let attempt = 1; attempt < TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
    }
    expect(resolved).toBe(false)
    expect(command).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(TRANSIENT_READ_RETRY.attempts)
      + transientRetryDelayMs(TRANSIENT_READ_RETRY.attempts + 1))
    await expect(read).resolves.toEqual(ready)
    expect(command).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 2)
    expect(seen.size).toBe(TRANSIENT_READ_RETRY.attempts + 2)
  } finally { vi.useRealTimers() }
})

it.each(graphReadStages.flatMap(stage => (['returned', 'rejected'] as const).map(outcome => ({ stage, outcome }))))(
  'returns a $outcome reference race from $stage for snapshot recapture', async ({ stage, outcome }) => {
    const command = graphCommand(stage)
    const changed = { code: TRANSIENT_ERROR_CODE.repositoryMetadataChanged, message: 'references changed' }
    if (outcome === 'returned') command.mockResolvedValueOnce({ status: 'error', error: changed })
    else command.mockRejectedValueOnce(new IpcApiError(changed))
    await expect(graphRead(stage)).rejects.toMatchObject({ ipcError: changed })
    expect(command).toHaveBeenCalledTimes(1)
  })

it.each(graphReadStages)('abandons a busy %s read when its view expires', async stage => {
  vi.useFakeTimers({ toFake: ['setTimeout'] })
  try {
    const command = graphCommand(stage)
    command.mockResolvedValue({ status: 'error', error: { code: 'scheduler_saturated', message: 'Workers busy' } })
    let current = true
    const read = graphRead(stage, () => current)
    await Promise.resolve()
    expect(command).toHaveBeenCalledTimes(1)
    current = false
    const failure = expect(read).rejects.toMatchObject({ ipcError: { code: 'job_superseded' } })
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(1))
    await failure
    expect(command).toHaveBeenCalledTimes(1)
  } finally { vi.useRealTimers() }
})

it('routes graph insight reads through typed IPC requests and propagates unavailability', async () => {
  const job = { queryKey: 'graph-insight-test', sequence: 1 }
  const map = { snapshot: 'snapshot', indexedCount: 0, earliestTimestamp: 0, latestTimestamp: 0, bins: [] }
  commands.getGraphDateMap.mockResolvedValueOnce({ status: 'ok', data: { status: 'ready', data: map } })
  commands.getGraphDateSelection.mockResolvedValueOnce({ status: 'ok', data: { status: 'ready', data: { snapshot: 'snapshot' } } })
  commands.getGraphHeatRange.mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'unavailable' } })
  expect(await graphInsightsIpc.dateMap('/repo', 'snapshot', job, {}, () => true)).toEqual({ status: 'ready', data: map })
  expect(await graphInsightsIpc.dateSelection('/repo', 'snapshot', 1, 2, job, {}, () => true)).toEqual({ status: 'ready', data: { snapshot: 'snapshot' } })
  await expect(graphInsightsIpc.heatRange('/repo', 'snapshot', 0, 1, 'churn', job, {}, () => true)).rejects.toMatchObject({
    ipcError: { code: 'ipc', message: 'unavailable' },
  })
  expect(commands.getGraphDateMap).toHaveBeenCalledWith('/repo', 'snapshot', job)
  expect(commands.getGraphDateSelection).toHaveBeenCalledWith('/repo', { snapshot: 'snapshot', fromTimestamp: 1, toTimestamp: 2 }, job)
  expect(commands.getGraphHeatRange).toHaveBeenCalledWith('/repo', { snapshot: 'snapshot', start: 0, count: 1, metric: 'churn' }, job)
})

it('maps minimap bins to an inclusive date interval and handles an empty brush', () => {
  const bins = Array.from({ length: GRAPH_MINIMAP_MAX_BINS }, (_, index) => ({
    startTimestamp: Math.ceil(101 * index / GRAPH_MINIMAP_MAX_BINS), count: 1,
  }))
  expect(bins.length).toBeGreaterThan(0)
  const map = { snapshot: 'snapshot', indexedCount: bins.length, earliestTimestamp: 0, latestTimestamp: 100, bins }
  expect(graphDateBounds(map, 0, 0)).toEqual([0, 1])
  expect(graphDateBounds(map, 1, 1)).toEqual([2, 3])
  expect(graphDateBounds(map, bins.length - 1, bins.length - 1)).toEqual([100, 100])
  expect(graphDateBounds(map, 1, 0)).toBeNull()
  expect(graphDateWindow({ snapshot: 'snapshot', indexedCount: 3, fromTimestamp: 200, toTimestamp: 300, firstPosition: 1, lastPosition: 2 }))
    .toEqual({ first: 1, count: 2 })
  expect(graphDateWindow({ snapshot: 'snapshot', indexedCount: 3, fromTimestamp: 200, toTimestamp: 300, firstPosition: null, lastPosition: null }))
    .toEqual({ first: 0, count: 0 })
  expect(graphDateWindow({ snapshot: 'snapshot', indexedCount: 3, fromTimestamp: 200, toTimestamp: 300, firstPosition: 1, lastPosition: 3 }))
    .toEqual({ first: 0, count: 0 })
})

it('keeps every timestamp inside its computed minimap bin and ignores supplied starts', () => {
  const earliestTimestamp = 0
  const latestTimestamp = 100
  const bins = Array.from({ length: GRAPH_MINIMAP_MAX_BINS }, () => ({ startTimestamp: -1, count: 0 }))
  expect(bins.length).toBeGreaterThan(0)
  const map = { snapshot: 'snapshot', indexedCount: 0, earliestTimestamp, latestTimestamp, bins }
  for (let timestamp = earliestTimestamp; timestamp <= latestTimestamp; timestamp += 1) {
    const index = Math.floor((timestamp - earliestTimestamp) * bins.length / (latestTimestamp - earliestTimestamp + 1))
    const bounds = graphDateBounds(map, index, index)
    expect(bounds).not.toBeNull()
    expect(bounds?.[0]).toBeLessThanOrEqual(timestamp)
    expect(bounds?.[1]).toBeGreaterThanOrEqual(timestamp)
  }
})
