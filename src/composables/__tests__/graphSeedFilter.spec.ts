import { beforeEach, expect, it, vi } from 'vitest'

import { clearGraphSeedFilters, graphSeedFilterFor, seedGraphFilter, toggleHiddenGraphRef, toggleSoloGraphRef } from '@/composables/graphSeedFilter'
import { GRAPH_SEED_FILTER } from '@/constants/graphSeedFilter'
import { READ_LANE } from '@/constants/repositoryRefresh'
import { fetchCommitGraph, fetchRepositoryChangeTokenSeed } from '@/composables/useRepository'

const { getCommitGraph, getRepositoryChangeToken } = vi.hoisted(() => ({ getCommitGraph: vi.fn(), getRepositoryChangeToken: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getCommitGraph, getRepositoryChangeToken } }))
beforeEach(() => { clearGraphSeedFilters(); vi.resetAllMocks() })

it('retains hidden refs while solo is active and restores them when solo is cleared', () => {
  toggleHiddenGraphRef('/repo', 'refs/heads/topic')
  toggleSoloGraphRef('/repo', 'refs/heads/main')
  expect(graphSeedFilterFor('/repo')).toEqual({ hiddenRefs: ['refs/heads/topic'], soloRef: 'refs/heads/main' })
  toggleSoloGraphRef('/repo', 'refs/heads/main')
  expect(graphSeedFilterFor('/repo')).toEqual({ hiddenRefs: ['refs/heads/topic'], soloRef: null })
  toggleHiddenGraphRef('/repo', 'refs/heads/topic')
  expect(graphSeedFilterFor('/repo')).toBeNull()
  expect(graphSeedFilterFor('/other')).toBeNull()
})

it('does not return an unfiltered refresh result after a filter changes while it is in flight', async () => {
  let finish!: (value: unknown) => void
  getCommitGraph.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  const request = fetchCommitGraph('/repo', null, READ_LANE.background)
  const filtered = { status: 'ok', data: { nodes: [], layout: [] } }
  getCommitGraph.mockResolvedValueOnce(filtered)
  const filter = { hiddenRefs: ['refs/heads/topic'], soloRef: null }
  seedGraphFilter('/repo', filter)
  finish({ status: 'error', error: { code: 'git', message: 'stale unfiltered error' } })
  expect(await request).toEqual(filtered)
  expect(getCommitGraph).toHaveBeenCalledTimes(2)
  expect(getCommitGraph).toHaveBeenNthCalledWith(1, '/repo', { seedFilter: null, pinnedSha: null, lane: READ_LANE.background })
  expect(getCommitGraph).toHaveBeenNthCalledWith(2, '/repo', { seedFilter: filter, pinnedSha: null, lane: READ_LANE.background })
})

it('returns a typed error when the seed filter changes during every graph request', async () => {
  getCommitGraph.mockImplementation(async () => {
    const call = getCommitGraph.mock.calls.length
    seedGraphFilter('/repo', { hiddenRefs: [`refs/heads/topic-${call}`], soloRef: null })
    return { status: 'ok', data: { nodes: [], layout: [] } }
  })

  await expect(fetchCommitGraph('/repo', null)).resolves.toEqual({
    status: 'error',
    error: { code: 'ipc', message: GRAPH_SEED_FILTER.refreshChanged },
  })
  expect(getCommitGraph.mock.calls.length).toBeGreaterThan(1)
  expect(getCommitGraph).toHaveBeenCalledTimes(GRAPH_SEED_FILTER.maxFetchAttempts)
})

it('passes the selected pin to the graph request', async () => {
  const pinnedSha = 'a'.repeat(40)
  getCommitGraph.mockResolvedValue({ status: 'ok', data: { nodes: [], layout: [] } })
  await fetchCommitGraph('/repo', pinnedSha)
  expect(getCommitGraph).toHaveBeenCalledWith('/repo', { seedFilter: null, pinnedSha: pinnedSha, lane: READ_LANE.interactive })
})

it('propagates a rejected change token request', async () => {
  const failure = new Error('Change token IPC failed')
  getRepositoryChangeToken.mockRejectedValueOnce(failure)

  await expect(fetchRepositoryChangeTokenSeed('/repo')).rejects.toBe(failure)
})

it('propagates a typed change token error result', async () => {
  const failure = { code: 'git', message: 'Change token unavailable' }
  getRepositoryChangeToken.mockResolvedValueOnce({ status: 'error', error: failure })

  await expect(fetchRepositoryChangeTokenSeed('/repo')).rejects.toBe(failure)
})
