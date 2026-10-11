import { expect, it, vi } from 'vitest'

import { searchHistory } from '@/api/historySearch'

const commands = vi.hoisted(() => ({ searchHistory: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

it('passes the repository search and job through the typed IPC command', async () => {
  const request = { mode: 'changedLines' as const, pattern: 'needle', path: 'src/code.rs' }
  const job = { queryKey: 'history-search', sequence: 1 }
  const outcome = { status: 'ok', data: { hits: [], examined: 1, truncated: false } }
  commands.searchHistory.mockResolvedValue(outcome)
  expect(await searchHistory('/repo', request, job, {})).toEqual(outcome)
  expect(commands.searchHistory).toHaveBeenCalledWith('/repo', request, job)
})
