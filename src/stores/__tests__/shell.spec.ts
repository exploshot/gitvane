import { graphData } from '@/tests/support/graphData'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { currentRecentRepositoriesKey } from '@/constants/shell'

const { fetchCommitGraph, fetchBranches, fetchRepositoryStatus, fetchRepositoryChangeTokenSeed } = vi.hoisted(() => ({
  fetchCommitGraph: vi.fn(),
  fetchBranches: vi.fn(),
  fetchRepositoryStatus: vi.fn(),
  fetchRepositoryChangeTokenSeed: vi.fn(),
}))

vi.mock('@/composables/useRepository', () => ({
  fetchCommitGraph,
  fetchBranches,
  fetchRepositoryStatus,
  fetchRepositoryChangeTokenSeed,
}))

const { useRepositoryStore } = await import('@/stores/repository')
const { useShellStore } = await import('@/stores/shell')

beforeEach(() => {
  setActivePinia(createPinia())
  fetchCommitGraph.mockReset()
  fetchBranches.mockReset()
  fetchRepositoryStatus.mockReset()
  fetchRepositoryChangeTokenSeed.mockReset().mockResolvedValue(null)
  vi.stubGlobal('localStorage', { getItem: vi.fn(() => null), setItem: vi.fn() })
})

afterEach(() => {
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('useShellStore', () => {
  it('starts at home', () => {
    const shell = useShellStore()
    expect(shell.activeView).toBe('home')
  })

  it('derives repositoryOpen from the repository store', () => {
    const repository = useRepositoryStore()
    const shell = useShellStore()
    expect(shell.repositoryOpen).toBe(false)
    repository.repoPath = '/repo'
    expect(shell.repositoryOpen).toBe(true)
    repository.repoPath = null
    expect(shell.repositoryOpen).toBe(false)
  })

  it('persists a repository only after its IPC load reaches ready', async () => {
    const repository = useRepositoryStore()
    const path = '/ready-repo'
    const openedAt = Date.now()
    vi.spyOn(Date, 'now').mockReturnValue(openedAt)
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([]) })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: null, detached: false, entries: [] } })
    const loading = repository.loadRepository(path)
    expect(repository.loadState).toBe('loading')
    expect(localStorage.setItem).not.toHaveBeenCalled()
    await loading
    expect(repository.loadState).toBe('ready')
    expect(localStorage.setItem).toHaveBeenCalledTimes(1)
    expect(localStorage.setItem).toHaveBeenCalledWith(currentRecentRepositoriesKey(), JSON.stringify([{ path, openedAt }]))
  })

  it('does not record failed loads', async () => {
    fetchCommitGraph.mockResolvedValue({ status: 'error', error: { code: 'repo', message: 'Not a repository' } })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: null, headSha: null, detached: false, entries: [] } })
    const repository = useRepositoryStore()
    await repository.loadRepository('/missing')
    expect(repository.loadState).toBe('ready')
    expect(repository.graphLoadError).toEqual({ code: 'repo', message: 'Not a repository' })
    expect(fetchCommitGraph).toHaveBeenCalledTimes(1)
    expect(localStorage.setItem).not.toHaveBeenCalled()
  })
})
