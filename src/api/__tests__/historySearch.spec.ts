import { beforeEach, expect, it, vi } from 'vitest'

import { searchHistory } from '@/api/historySearch'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'

const commands = vi.hoisted(() => ({ searchHistory: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
beforeEach(() => vi.resetAllMocks())

it('passes the repository search and job through the typed IPC command', async () => {
  const request = { mode: 'changedLines' as const, pattern: 'needle', path: 'src/code.rs' }
  const job = { queryKey: 'history-search', sequence: 1 }
  const outcome = { status: 'ok', data: { hits: [], examined: 1, truncated: false } }
  commands.searchHistory.mockResolvedValue(outcome)
  expect(await searchHistory('/repo', request, job, {})).toEqual(outcome)
  expect(commands.searchHistory).toHaveBeenCalledWith('/repo', request, job)
})

it.each(['returned', 'rejected'] as const)('retries a %s busy history search before returning its result', async outcome => {
  vi.useFakeTimers({ toFake: ['setTimeout'] })
  try {
    const request = { mode: 'occurrences' as const, pattern: 'needle', path: null }
    const job = { queryKey: 'history-search', sequence: 1 }
    const busy = { code: 'scheduler_saturated', message: 'Workers busy' }
    const ready = { status: 'ok', data: { hits: [], examined: 1, truncated: false } }
    if (outcome === 'returned') commands.searchHistory.mockResolvedValueOnce({ status: 'error', error: busy })
    else commands.searchHistory.mockRejectedValueOnce(busy)
    commands.searchHistory.mockResolvedValueOnce(ready)
    const read = searchHistory('/repo', request, job, {})
    const observed = read.then(value => value, reason => reason)
    await Promise.resolve()
    expect(commands.searchHistory).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
    await expect(observed).resolves.toEqual(ready)
    expect(commands.searchHistory).toHaveBeenCalledTimes(2)
  } finally { vi.useRealTimers() }
})

it('returns a busy history search failure after the retry bound', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout'] })
  try {
    const busy = { code: 'scheduler_saturated', message: 'Workers busy' }
    commands.searchHistory.mockResolvedValue({ status: 'error', error: busy })
    const read = searchHistory('/repo', { mode: 'occurrences', pattern: 'needle', path: null },
      { queryKey: 'history-search', sequence: 1 }, {})
    for (let attempt = 1; attempt < TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
        * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1))
    }
    await expect(read).resolves.toEqual({ status: 'error', error: busy })
    expect(commands.searchHistory).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts)
  } finally { vi.useRealTimers() }
})
