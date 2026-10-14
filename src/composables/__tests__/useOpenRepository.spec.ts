import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { REPOSITORY_COPY } from '@/constants/copy'
import { DEFAULT_REPOSITORY_SURFACE } from '@/constants/repositoryView'
import type { RepositoryEndpoint, Result, IpcError } from '@/types/generated/bindings'

const { openRepository, canonicalizeRepositoryPath, listRepositoryGrants } = vi.hoisted(() => ({ openRepository: vi.fn(), canonicalizeRepositoryPath: vi.fn(), listRepositoryGrants: vi.fn() }))

vi.mock('@/types/generated/bindings', () => ({ commands: { openRepository, canonicalizeRepositoryPath, listRepositoryGrants } }))

const { useOpenRepositoryStore } = await import('@/stores/openRepository')
const { useRepositoryNavigation } = await import('@/composables/useRepositoryNavigation')
const { useRepositoryStore } = await import('@/stores/repository')
const { useMessagesStore } = await import('@/stores/messages')
const { useShellStore } = await import('@/stores/shell')
const { useWorkspaceStore } = await import('@/stores/workspace')

function ok(data: RepositoryEndpoint | null): Result<RepositoryEndpoint | null, IpcError> {
  return { status: 'ok', data }
}

beforeEach(() => {
  setActivePinia(createPinia())
  openRepository.mockReset()
  canonicalizeRepositoryPath.mockReset()
  listRepositoryGrants.mockReset().mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
})

afterEach(() => {
  vi.restoreAllMocks()
})

describe('useOpenRepositoryStore', () => {
  it('reloads a ready repository after the native picker renews its grant', async () => {
    const path = '/repositories/open'
    openRepository.mockResolvedValue(ok({ kind: 'local', path }))
    useWorkspaceStore().openRepositoryTab(path)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: path, loadState: 'ready' })
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })

    const picker = useOpenRepositoryStore().createSession()
    await picker.openRepository()

    expect(load).toHaveBeenCalledOnce()
    expect(load).toHaveBeenCalledWith(path, useWorkspaceStore().repositoryTabFor(path)?.id, true)
    expect(picker.openResult.value).toBe('opened')
  })

  it('reloads a renewed grant while the previous file selection is restoring', async () => {
    const path = '/repositories/restoring'
    const filePath = 'src/current.ts'
    openRepository.mockResolvedValue(ok({ kind: 'local', path }))
    useWorkspaceStore().openRepositoryTab(path)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: path, loadState: 'ready', workingDiffPath: filePath })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      repository.$patch({ repoPath, loadState: 'ready', loadGeneration: repository.loadGeneration + 1,
        workingDiffPath: null })
      return { status: 'ready' }
    })
    const pendingDiff: { resolve: (() => void) | null } = { resolve: null }
    const loadDiff = vi.spyOn(repository, 'loadDiff')
      .mockImplementationOnce(() => new Promise<void>(resolve => { pendingDiff.resolve = resolve }))
      .mockImplementationOnce(async (_preserve, _tabId, preferredPath) => {
        repository.workingDiffPath = preferredPath ?? null
      })

    expect(await useRepositoryNavigation().openPath(path, null, { reloadGranted: true }))
      .toEqual({ status: 'opened' })
    expect(loadDiff).toHaveBeenCalledOnce()

    const picker = useOpenRepositoryStore().createSession()
    await picker.openRepository()

    expect(load).toHaveBeenCalledTimes(2)
    expect(loadDiff).toHaveBeenCalledTimes(2)
    expect(repository.workingDiffPath).toBe(filePath)
    expect(picker.openResult.value).toBe('opened')
    const finishFirstDiff = pendingDiff.resolve
    if (finishFirstDiff === null) throw new Error('The first diff restoration must be pending')
    finishFirstDiff()
    await Promise.resolve()
  })

  it.each([
    ['/repositories/link', '/repositories/actual'],
    ['/repositories/other/../actual', '/repositories/actual'],
  ])('recovers a blocked tab through its canonical selection for %s', async (expectedPath, selectedPath) => {
    openRepository.mockResolvedValue(ok({ kind: 'local', path: selectedPath }))
    canonicalizeRepositoryPath.mockResolvedValue({ status: 'ok', data: selectedPath })
    const repository = useRepositoryStore()
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
      repository.$patch({ repoPath: path, loadState: 'ready' })
      return { status: 'ready' }
    })
    const picker = useOpenRepositoryStore().createSession()

    await picker.openRepository(expectedPath)

    expect(canonicalizeRepositoryPath).toHaveBeenCalledWith(expectedPath)
    expect(load).toHaveBeenCalledWith(expectedPath, useWorkspaceStore().repositoryTabFor(expectedPath)?.id, true)
    expect(picker.openResult.value).toBe('opened')
  })

  it('reloads the tab when its confirmed grant overtakes an older load', async () => {
    const path = '/repositories/granted'
    openRepository.mockResolvedValue(ok({ kind: 'local', path }))
    canonicalizeRepositoryPath.mockResolvedValue({ status: 'ok', data: path })
    const tabId = useWorkspaceStore().openRepositoryTab(path)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: path, loadState: 'loading' })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async () => {
      repository.$patch({ loadState: 'ready', error: null })
      return { status: 'ready' }
    })

    const picker = useOpenRepositoryStore().createSession()
    await picker.openRepository(path)

    expect(load).toHaveBeenCalledOnce()
    expect(load).toHaveBeenCalledWith(path, tabId, true)
    expect(picker.openResult.value).toBe('opened')
  })

  it('rejects a selection whose filesystem identity differs from the blocked tab', async () => {
    openRepository.mockResolvedValue(ok({ kind: 'local', path: '/repositories/other' }))
    canonicalizeRepositoryPath.mockResolvedValue({ status: 'ok', data: '/repositories/expected' })
    const load = vi.spyOn(useRepositoryStore(), 'loadRepository').mockResolvedValue({ status: 'ready' })
    const picker = useOpenRepositoryStore().createSession()

    await picker.openRepository('/repositories/expected')

    expect(load).not.toHaveBeenCalled()
    expect(picker.openResult.value).toBe('failed')
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toMatchObject([{ identity: {
      kind: 'repository-open', subject: '/repositories/expected' }, text: REPOSITORY_COPY.grantPathMismatch, count: 1 }])
  })

  it('loads the exact selected local endpoint path and opens the repository view', async () => {
    const path = '/repositories/selected repo '
    openRepository.mockResolvedValue(ok({ kind: 'local', path }))
    const repository = useRepositoryStore()
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'ready' })
      return { status: 'ready' }
    })
    const shell = useShellStore()
    const navigate = vi.spyOn(shell, 'navigate')
    const picker = useOpenRepositoryStore().createSession()

    await picker.openRepository()

    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(1)
    const tab = useWorkspaceStore().repositoryTabFor(path)
    expect(tab).not.toBeNull()
    expect(load).toHaveBeenCalledWith(path, tab?.id, true)
    expect(navigate).toHaveBeenCalledTimes(1)
    expect(navigate).toHaveBeenCalledWith({ view: 'repository', surface: DEFAULT_REPOSITORY_SURFACE })
    expect(shell.activeView).toBe('repository')
    expect(picker.openResult.value).toBe('opened')
    expect(picker.opening.value).toBe(false)
  })

  it('reports a repository load refusal after the picker succeeds', async () => {
    const path = '/repositories/unavailable'
    const refusal: IpcError = { code: 'repository_not_in_session', message: 'Repository is not open in this session.' }
    openRepository.mockResolvedValue(ok({ kind: 'local', path }))
    const repository = useRepositoryStore()
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'error', error: refusal })
      return { status: 'unavailable', error: refusal }
    })
    const picker = useOpenRepositoryStore().createSession()

    await picker.openRepository()

    expect(load).toHaveBeenCalledTimes(1)
    expect(picker.openResult.value).toBe('failed')
    expect(repository.error?.message).toBe(refusal.message)
    expect(picker.opening.value).toBe(false)
  })

  it('reports the load result as failed when tab state looks ready after a refusal', async () => {
    const path = '/repositories/refused'
    const refusal: IpcError = { code: 'repository_not_in_session', message: 'Repository is not open in this session.' }
    openRepository.mockResolvedValue(ok({ kind: 'local', path }))
    const repository = useRepositoryStore()
    vi.spyOn(repository, 'loadRepository').mockImplementation(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'ready', error: null })
      return { status: 'unavailable', error: refusal }
    })
    const picker = useOpenRepositoryStore().createSession()

    await picker.openRepository()

    expect(picker.openResult.value).toBe('failed')
    expect(picker.opening.value).toBe(false)
  })

  it('settles Open as opened when an existing repository load succeeds', async () => {
    const path = '/repositories/loading'
    openRepository.mockResolvedValue(ok({ kind: 'local', path }))
    useWorkspaceStore().openRepositoryTab(path)
    const repository = useRepositoryStore()
    repository.$patch({ repoPath: path, loadState: 'loading' })
    const load = vi.spyOn(repository, 'loadRepository')
    const picker = useOpenRepositoryStore().createSession()
    const opening = picker.openRepository()

    await vi.waitFor(() => expect(useShellStore().activeView).toBe('repository'))
    expect(picker.openResult.value).toBe('pending')
    expect(picker.opening.value).toBe(true)
    repository.loadState = 'ready'
    await opening

    expect(load).not.toHaveBeenCalled()
    expect(picker.openResult.value).toBe('opened')
    expect(picker.opening.value).toBe(false)
  })

  it('settles Open as failed when an existing repository load fails', async () => {
    const path = '/repositories/loading'
    const refusal: IpcError = { code: 'repository_not_in_session', message: 'Repository is not open in this session.' }
    openRepository.mockResolvedValue(ok({ kind: 'local', path }))
    const tabId = useWorkspaceStore().openRepositoryTab(path)
    const repository = useRepositoryStore()
    let finish: () => void = () => { throw new Error('Load not started') }
    const load = vi.spyOn(repository, 'performRepositoryLoad').mockImplementation((repoPath) => {
      repository.$patch({ repoPath, loadState: 'loading' })
      return new Promise<void>(resolve => {
        finish = () => {
          repository.$patch({ loadState: 'error', error: refusal })
          resolve()
        }
      })
    })
    const inFlight = repository.loadRepository(path, tabId)
    const picker = useOpenRepositoryStore().createSession()
    const opening = picker.openRepository()

    await vi.waitFor(() => expect(useShellStore().activeView).toBe('repository'))
    expect(repository.pendingRepositoryLoad(tabId)).not.toBeNull()
    repository.loadState = 'ready'
    await Promise.resolve()
    expect(picker.openResult.value).toBe('pending')
    expect(picker.opening.value).toBe(true)
    finish()
    await Promise.all([inFlight, opening])

    expect(load).toHaveBeenCalledTimes(1)
    expect(repository.pendingRepositoryLoad(tabId)).toBeNull()
    expect(picker.openResult.value).toBe('failed')
    expect(repository.error?.message).toBe(refusal.message)
    expect(picker.opening.value).toBe(false)
  })

  it('waits for a ready tab load to finish before settling Open', async () => {
    const path = '/repositories/late-refusal'
    const refusal: IpcError = { code: 'repository_not_in_session', message: 'Repository is not open in this session.' }
    openRepository.mockResolvedValue(ok({ kind: 'local', path }))
    const tabId = useWorkspaceStore().openRepositoryTab(path)
    const repository = useRepositoryStore()
    let finish: () => void = () => { throw new Error('Load not started') }
    vi.spyOn(repository, 'performRepositoryLoad').mockImplementation((repoPath) => {
      repository.$patch({ repoPath, loadState: 'ready' })
      return new Promise<void>(resolve => {
        finish = () => {
          repository.$patch({ loadState: 'error', error: refusal })
          resolve()
        }
      })
    })
    const inFlight = repository.loadRepository(path, tabId)
    expect(repository.pendingRepositoryLoad(tabId)).not.toBeNull()

    const navigate = vi.spyOn(useShellStore(), 'navigate')
    const picker = useOpenRepositoryStore().createSession()
    const opening = picker.openRepository()
    await vi.waitFor(() => expect(navigate).toHaveBeenCalledWith({ view: 'repository', surface: DEFAULT_REPOSITORY_SURFACE }))

    expect(picker.openResult.value).toBe('pending')
    expect(picker.opening.value).toBe(true)

    finish()
    await Promise.all([inFlight, opening])

    expect(picker.openResult.value).toBe('failed')
    expect(repository.error?.message).toBe(refusal.message)
    expect(picker.opening.value).toBe(false)
  })

  it('leaves the current repository and view unchanged on cancellation', async () => {
    openRepository.mockResolvedValue(ok(null))
    const repository = useRepositoryStore()
    repository.repoPath = '/existing'
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'ready' })
    const shell = useShellStore()
    shell.activeView = 'agents'
    const navigate = vi.spyOn(shell, 'navigate')
    const picker = useOpenRepositoryStore().createSession()

    await picker.openRepository()

    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)
    expect(navigate).toHaveBeenCalledTimes(0)
    expect(repository.repoPath).toBe('/existing')
    expect(shell.activeView).toBe('agents')
    expect(picker.openResult.value).toBe('cancelled')
    expect(picker.opening.value).toBe(false)
  })

  it('reports a rejected command invocation without loading or changing the view', async () => {
    const failure = new Error('Dialog unavailable')
    openRepository.mockRejectedValue(failure)
    const load = vi.spyOn(useRepositoryStore(), 'loadRepository').mockResolvedValue({ status: 'ready' })
    const navigate = vi.spyOn(useShellStore(), 'navigate')
    const picker = useOpenRepositoryStore().createSession()

    await picker.openRepository()

    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)
    expect(navigate).toHaveBeenCalledTimes(0)
    expect(picker.openResult.value).toBe('failed')
    expect(useMessagesStore().items).toMatchObject([{ text: failure.message, count: 1 }])
    expect(useMessagesStore().items).toHaveLength(1)
    expect(picker.opening.value).toBe(false)
  })

  it('surfaces a structured IPC refusal from the command result', async () => {
    const refusal: IpcError = { code: 'validation', message: 'No repository was selected.' }
    openRepository.mockResolvedValue({ status: 'error', error: refusal })
    const load = vi.spyOn(useRepositoryStore(), 'loadRepository').mockResolvedValue({ status: 'ready' })
    const navigate = vi.spyOn(useShellStore(), 'navigate')
    const picker = useOpenRepositoryStore().createSession()

    await picker.openRepository()

    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)
    expect(navigate).toHaveBeenCalledTimes(0)
    expect(picker.openResult.value).toBe('failed')
    expect(useMessagesStore().items).toMatchObject([{ text: refusal.message, count: 1 }])
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it('rejects a non-local endpoint as an invalid selection', async () => {
    openRepository.mockResolvedValue(ok({ kind: 'remote', host: 'example.com', port: null, path: '/repo' }))
    const load = vi.spyOn(useRepositoryStore(), 'loadRepository').mockResolvedValue({ status: 'ready' })
    const navigate = vi.spyOn(useShellStore(), 'navigate')
    const picker = useOpenRepositoryStore().createSession()

    await picker.openRepository()

    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)
    expect(navigate).toHaveBeenCalledTimes(0)
    expect(picker.openResult.value).toBe('failed')
    expect(useMessagesStore().items).toMatchObject([{ text: REPOSITORY_COPY.invalidSelection, count: 1 }])
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it('rejects a local endpoint with an empty path as an invalid selection', async () => {
    openRepository.mockResolvedValue(ok({ kind: 'local', path: '' }))
    const load = vi.spyOn(useRepositoryStore(), 'loadRepository').mockResolvedValue({ status: 'ready' })
    const navigate = vi.spyOn(useShellStore(), 'navigate')
    const picker = useOpenRepositoryStore().createSession()

    await picker.openRepository()

    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)
    expect(navigate).toHaveBeenCalledTimes(0)
    expect(picker.openResult.value).toBe('failed')
    expect(useMessagesStore().items).toMatchObject([{ text: REPOSITORY_COPY.invalidSelection, count: 1 }])
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it('allows only one picker while a command invocation is pending', async () => {
    let cancel: (value: Result<RepositoryEndpoint | null, IpcError>) => void = () => { throw new Error('Command was not invoked') }
    openRepository.mockImplementation(() => new Promise<Result<RepositoryEndpoint | null, IpcError>>((resolve) => { cancel = resolve }))
    const load = vi.spyOn(useRepositoryStore(), 'loadRepository').mockResolvedValue({ status: 'ready' })
    const navigate = vi.spyOn(useShellStore(), 'navigate')
    const picker = useOpenRepositoryStore().createSession()

    const pending = picker.openRepository()
    expect(picker.opening.value).toBe(true)
    await picker.openRepository()
    expect(openRepository).toHaveBeenCalledTimes(1)
    cancel(ok(null))
    await pending

    expect(load).toHaveBeenCalledTimes(0)
    expect(navigate).toHaveBeenCalledTimes(0)
    expect(picker.opening.value).toBe(false)
  })

  it('shares the pending command guard between dashboard and topbar controls', async () => {
    let cancel: (value: Result<RepositoryEndpoint | null, IpcError>) => void = () => { throw new Error('Command was not invoked') }
    openRepository.mockImplementation(() => new Promise<Result<RepositoryEndpoint | null, IpcError>>((resolve) => { cancel = resolve }))
    const dashboard = useOpenRepositoryStore().createSession()
    const topbar = useOpenRepositoryStore().createSession()
    const pending = dashboard.openRepository()
    expect(topbar.opening.value).toBe(true)
    await topbar.openRepository()
    expect(openRepository).toHaveBeenCalledTimes(1)
    cancel(ok(null))
    await pending
    expect(dashboard.opening.value).toBe(false)
    expect(topbar.opening.value).toBe(false)
  })
})
