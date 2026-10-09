import { graphData } from '@/tests/support/graphData'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const { loadRecentRepositories, replaceRecentRepositories } = vi.hoisted(() => ({
  loadRecentRepositories: vi.fn(),
  replaceRecentRepositories: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async (importOriginal) => {
  const original = await importOriginal<typeof import('@/types/generated/bindings')>()
  return { ...original, commands: { ...original.commands, loadRecentRepositories, replaceRecentRepositories } }
})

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

const TEST_TAB_ID = 'repository-test-tab'
const OTHER_TAB_ID = 'other-test-tab'
const TEST_REPOSITORY_PATH = '/repo'

function requestStashFromRepository() {
  const repository = useRepositoryStore()
  repository.$patch({ repoPath: TEST_REPOSITORY_PATH, loadState: 'ready' })
  const shell = useShellStore()
  shell.registerTab(TEST_TAB_ID)
  shell.navigate({ view: 'repository', surface: shell.repositorySurface })
  expect(shell.openStashSave()).toBe(true)
  return shell
}

beforeEach(() => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  fetchCommitGraph.mockReset()
  fetchBranches.mockReset()
  fetchRepositoryStatus.mockReset()
  fetchRepositoryChangeTokenSeed.mockReset().mockResolvedValue(null)
  vi.stubGlobal('localStorage', { getItem: vi.fn(() => null), setItem: vi.fn() })
  loadRecentRepositories.mockReset().mockResolvedValue({ status: 'ok', data: [] })
  replaceRecentRepositories.mockReset().mockResolvedValue({ status: 'ok', data: null })
})

afterEach(() => {
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('useShellStore', () => {
  it('keeps an open stash dialog on redundant navigation', () => {
    const shell = requestStashFromRepository()
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    expect(shell.stashSaveDialogVisible).toBe(true)
    expect(shell.repositoryActionRequest).toBeNull()
  })

  it('closes a stash dialog when history returns Home', () => {
    const shell = requestStashFromRepository()
    shell.goBack()
    expect(shell.activeView).toBe('home')
    expect(shell.repositoryActionRequest).toBeNull()
    expect(shell.stashSaveDialog).toBeNull()
  })

  it('closes a stash dialog when history advances to Home', () => {
    const shell = requestStashFromRepository()
    shell.navigate({ view: 'home', surface: shell.repositorySurface })
    shell.goBack()
    expect(shell.openStashSave()).toBe(true)
    shell.goForward()
    expect(shell.activeView).toBe('home')
    expect(shell.repositoryActionRequest).toBeNull()
    expect(shell.stashSaveDialog).toBeNull()
  })

  it('closes a stash dialog when switching tabs', () => {
    const shell = requestStashFromRepository()
    shell.registerTab(OTHER_TAB_ID)
    expect(shell.activateTab(OTHER_TAB_ID)).toBe(true)
    expect(shell.repositoryActionRequest).toBeNull()
    expect(shell.stashSaveDialog).toBeNull()
  })

  it('closes a stash dialog when closing its tab', () => {
    const shell = requestStashFromRepository()
    shell.discardTab(TEST_TAB_ID)
    expect(shell.repositoryActionRequest).toBeNull()
    expect(shell.stashSaveDialog).toBeNull()
  })

  it('closes a stash dialog when the repository surface changes', () => {
    const shell = requestStashFromRepository()
    expect(shell.setRepositorySurface(TEST_TAB_ID, 'conflicts')).toBe(true)
    expect(shell.repositoryActionRequest).toBeNull()
    expect(shell.stashSaveDialog).toBeNull()
  })

  it('hides the stash dialog when its repository grant becomes unavailable', () => {
    const shell = requestStashFromRepository()
    const repository = useRepositoryStore()
    repository.$patch({ refreshState: 'error', refreshError: { code: 'repository_not_in_session', message: 'Session lost' } })
    expect(shell.stashSaveDialogVisible).toBe(false)
    repository.$patch({ refreshState: 'idle', refreshError: null })
    repository.$patch({ loadState: 'error', error: { code: 'repository_path_unavailable', message: 'Path missing' } })
    expect(shell.stashSaveDialogVisible).toBe(false)
    repository.$patch({ loadState: 'ready', error: null, loadGeneration: repository.loadGeneration + 1 })
    expect(shell.stashSaveDialogVisible).toBe(false)
  })

  it('opens the exact agent run and keeps repository return navigation', () => {
    const shell = useShellStore()
    shell.registerTab('repository-tab')
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    const runId = '00000000000000000000000000000001'
    shell.openAgentRun(runId)
    expect(shell.activeView).toBe('agents')
    expect(shell.agentRunTarget).toBe(runId)
    shell.goBack()
    expect(shell.activeView).toBe('repository')
  })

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
    const recent = (await import('@/composables/useRecentRepositories')).useRecentRepositories()
    await recent.flush()
    expect(replaceRecentRepositories).toHaveBeenCalledWith('development', [{ path, openedAt }])
    expect(localStorage.setItem).not.toHaveBeenCalled()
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
    expect(replaceRecentRepositories).not.toHaveBeenCalled()
    expect(localStorage.setItem).not.toHaveBeenCalled()
  })
})
