import { beforeEach, expect, it, vi } from 'vitest'
import { graphDateBounds, graphDateWindow, graphInsightsIpc } from '@/composables/graphInsights'
import { GRAPH_MINIMAP_MAX_BINS } from '@/constants/graphInsights'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'

const commands = vi.hoisted(() => ({
  getGraphDateMap: vi.fn(), getGraphDateSelection: vi.fn(), getGraphHeatRange: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
beforeEach(() => vi.resetAllMocks())

const graphReadStages = ['dateMap', 'dateSelection', 'heatRange'] as const

function graphRead(stage: typeof graphReadStages[number]) {
  const job = { queryKey: 'graph-insight-test', sequence: 1 }
  if (stage === 'dateMap') return graphInsightsIpc.dateMap('/repo', 'snapshot', job, {})
  if (stage === 'dateSelection') return graphInsightsIpc.dateSelection('/repo', 'snapshot', 1, 2, job, {})
  return graphInsightsIpc.heatRange('/repo', 'snapshot', 0, 1, 'churn', job, {})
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
      if (outcome === 'returned') command.mockResolvedValueOnce({ status: 'error', error: busy })
      else command.mockRejectedValueOnce(busy)
      command.mockResolvedValueOnce({ status: 'ok', data: ready })
      const read = graphRead(stage)
      await Promise.resolve()
      expect(command).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
      await expect(read).resolves.toEqual(ready)
      expect(command).toHaveBeenCalledTimes(2)
    } finally { vi.useRealTimers() }
  })

it.each(graphReadStages)('exposes a busy %s failure only after the read retry bound', async stage => {
  vi.useFakeTimers({ toFake: ['setTimeout'] })
  try {
    const command = graphCommand(stage)
    const busy = { code: 'scheduler_saturated', message: 'Workers busy' }
    command.mockResolvedValue({ status: 'error', error: busy })
    const read = graphRead(stage)
    const failure = expect(read).rejects.toMatchObject({ ipcError: busy })
    for (let attempt = 1; attempt < TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
        * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1))
    }
    await failure
    expect(command).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
  } finally { vi.useRealTimers() }
})

it('routes graph insight reads through typed IPC requests and propagates unavailability', async () => {
  const job = { queryKey: 'graph-insight-test', sequence: 1 }
  const map = { snapshot: 'snapshot', indexedCount: 0, earliestTimestamp: 0, latestTimestamp: 0, bins: [] }
  commands.getGraphDateMap.mockResolvedValueOnce({ status: 'ok', data: { status: 'ready', data: map } })
  commands.getGraphDateSelection.mockResolvedValueOnce({ status: 'ok', data: { status: 'ready', data: { snapshot: 'snapshot' } } })
  commands.getGraphHeatRange.mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'unavailable' } })
  expect(await graphInsightsIpc.dateMap('/repo', 'snapshot', job, {})).toEqual({ status: 'ready', data: map })
  expect(await graphInsightsIpc.dateSelection('/repo', 'snapshot', 1, 2, job, {})).toEqual({ status: 'ready', data: { snapshot: 'snapshot' } })
  await expect(graphInsightsIpc.heatRange('/repo', 'snapshot', 0, 1, 'churn', job, {})).rejects.toMatchObject({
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
