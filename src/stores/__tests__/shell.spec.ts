import { graphData } from '@/tests/support/graphData'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'

import { openRepositorySurface, registerRepositoryCommandAvailability, registerRepositorySurface, RepositorySurfaceFailure, subscribeRepositoryPalette } from '@/composables/repositoryPaletteEvents'
const { loadRecentRepositories, replaceRecentRepositories, listRepositoryGrants, issueJobSequence } = vi.hoisted(() => ({
  loadRecentRepositories: vi.fn(),
  replaceRecentRepositories: vi.fn(),
  listRepositoryGrants: vi.fn(),
  issueJobSequence: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async (importOriginal) => {
  const original = await importOriginal<typeof import('@/types/generated/bindings')>()
  return { ...original, commands: { ...original.commands, loadRecentRepositories, replaceRecentRepositories, listRepositoryGrants, issueJobSequence } }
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
const { useMessagesStore } = await import('@/stores/messages')

const TEST_TAB_ID = 'repository-test-tab'
const TEST_REPOSITORY_PATH = '/repo'
let jobSequence = 0

function prepareStashFromRepository() {
  const repository = useRepositoryStore()
  repository.$patch({ repoPath: TEST_REPOSITORY_PATH, loadState: 'ready' })
  const shell = useShellStore()
  shell.registerTab(TEST_TAB_ID)
  shell.navigate({ view: 'repository', surface: shell.repositorySurface })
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
  listRepositoryGrants.mockReset().mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
  jobSequence = 0
  issueJobSequence.mockReset().mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
})

afterEach(() => {
  vi.unstubAllGlobals()
  vi.restoreAllMocks()
})

describe('useShellStore', () => {
  it('emits Stash once after the mounted surface is ready and does not retain it', async () => {
    const shell = prepareStashFromRepository()
    const stopSurface = registerRepositorySurface(shell, () => true)
    let requests = 0
    const stop = subscribeRepositoryPalette((owner, kind) => { if (owner === shell && kind === 'stash') requests += 1 })
    expect(await shell.openStashSave()).toBe(true)
    expect(requests).toBe(1)
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    expect(requests).toBe(1)
    stop()
    stopSurface()
  })

  it('drops a repository action when navigation supersedes its mount', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: TEST_REPOSITORY_PATH, loadState: 'ready' })
    const shell = useShellStore()
    const stopSurface = registerRepositorySurface(shell, () => true)
    let requests = 0
    const stop = subscribeRepositoryPalette((owner, kind) => { if (owner === shell && kind === 'branch') requests += 1 })
    const pending = shell.requestRepositoryAction('branch')
    shell.navigate({ view: 'settings', surface: shell.repositorySurface })
    expect(await pending).toBe(false)
    expect(requests).toBe(0)
    expect(useMessagesStore().items).toHaveLength(0)
    stop()
    stopSurface()
  })

  it('drops a repository action when no mounted view registers controls', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: TEST_REPOSITORY_PATH, loadState: 'ready' })
    const shell = useShellStore()
    let requests = 0
    const stop = subscribeRepositoryPalette((owner, kind) => { if (owner === shell && kind === 'branch') requests += 1 })
    expect(await shell.requestRepositoryAction('branch')).toBe(false)
    expect(requests).toBe(0)
    expect(useMessagesStore().items.filter(item => item.key.includes('repository-surface'))).toHaveLength(1)
    stop()
  })

  it('rejects a missing destination with a typed unavailable reason', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: TEST_REPOSITORY_PATH, loadState: 'ready' })
    const shell = useShellStore()
    await expect(openRepositorySurface(shell, 'fetch', shell.repositorySurface))
      .rejects.toMatchObject({ code: 'unavailable' })
    await expect(openRepositorySurface(shell, 'fetch', shell.repositorySurface))
      .rejects.toBeInstanceOf(RepositorySurfaceFailure)
  })

  it('drops a repository action when its generation changes before mount', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: TEST_REPOSITORY_PATH, loadState: 'ready' })
    const shell = useShellStore()
    const stopSurface = registerRepositorySurface(shell, () => true)
    let requests = 0
    const stop = subscribeRepositoryPalette((owner, kind) => { if (owner === shell && kind === 'fetch') requests += 1 })
    const pending = shell.requestRepositoryAction('fetch')
    repository.loadGeneration += 1
    expect(await pending).toBe(false)
    expect(requests).toBe(0)
    stop()
    stopSurface()
  })

  it('refuses a command that becomes busy before its mounted controls receive it', async () => {
    useRepositoryStore().$patch({ repoPath: TEST_REPOSITORY_PATH, loadState: 'ready' })
    const shell = useShellStore()
    const busy = ref(false)
    const stopAvailability = registerRepositoryCommandAvailability(shell, () => busy.value ? 'busy' : null)
    const stopSurface = registerRepositorySurface(shell, () => true)
    let requests = 0
    const stop = subscribeRepositoryPalette((owner, kind) => { if (owner === shell && kind === 'fetch') requests += 1 })
    const pending = shell.requestRepositoryAction('fetch')
    busy.value = true
    expect(await pending).toBe(false)
    expect(requests).toBe(0)
    stop()
    stopSurface()
    stopAvailability()
  })

  it('drops a repository action when access is lost before controls mount', async () => {
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: TEST_REPOSITORY_PATH, loadState: 'ready' })
    const shell = useShellStore()
    const stopSurface = registerRepositorySurface(shell, () => true)
    let requests = 0
    const stop = subscribeRepositoryPalette((owner, kind) => { if (owner === shell && kind === 'fetch') requests += 1 })
    const pending = shell.requestRepositoryAction('fetch')
    repository.$patch({ refreshState: 'error', refreshError: { code: 'repository_not_in_session', message: 'Session lost' } })
    expect(await pending).toBe(false)
    expect(requests).toBe(0)
    stop()
    stopSurface()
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

  it('starts on the pull requests view', () => {
    const shell = useShellStore()
    expect(shell.activeView).toBe('pullRequests')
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
    let resolveGraph!: (value: unknown) => void
    fetchCommitGraph.mockReturnValueOnce(new Promise(resolve => { resolveGraph = resolve }))
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: null, detached: false, entries: [] } })
    const loading = repository.loadRepository(path)
    await vi.waitFor(() => expect(repository.loadState).toBe('loading'))
    expect(localStorage.setItem).not.toHaveBeenCalled()
    resolveGraph({ status: 'ok', data: graphData([]) })
    await loading
    expect(repository.loadState).toBe('ready')
    const recent = (await import('@/stores/recentRepositories')).useRecentRepositories()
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
