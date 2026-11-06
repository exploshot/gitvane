import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { readRecentRepositories, useRecentRepositories } from '@/stores/recentRepositories'
import { currentRecentRepositoriesKey, RECENT_REPOSITORIES_LIMIT, RECENT_REPOSITORY_PENDING_LIMIT,
  RECENT_REPOSITORY_PATH_MAX_BYTES, recentRepositoriesKey } from '@/constants/shell'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { remoteRecentRepositoryUri, SSH_CONFIG_PORT } from '@/constants/remoteConnect'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { transientRetryDelayMs } from '@/utils/ipcError'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

const { loadRecentRepositories, replaceRecentRepositories, listRepositoryGrants } = vi.hoisted(() => ({
  loadRecentRepositories: vi.fn(),
  replaceRecentRepositories: vi.fn(),
  listRepositoryGrants: vi.fn(),
}))

vi.mock('@/types/generated/bindings', () => ({
  commands: { loadRecentRepositories, replaceRecentRepositories, listRepositoryGrants },
}))

let storage: Map<string, string>

beforeEach(() => {
  setActivePinia(createPinia())
  storage = new Map<string, string>()
  vi.stubGlobal('localStorage', {
    getItem: vi.fn((key: string) => storage.get(key) ?? null),
    setItem: vi.fn((key: string, value: string) => { storage.set(key, value) }),
  })
  loadRecentRepositories.mockReset().mockResolvedValue({ status: 'ok', data: [] })
  replaceRecentRepositories.mockReset().mockResolvedValue({ status: 'ok', data: null })
  listRepositoryGrants.mockReset().mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
})

afterEach(() => {
  vi.useRealTimers()
  vi.unstubAllGlobals()
  vi.unstubAllEnvs()
  delete window.__GITVANE_E2E_PROFILE__
})

describe('useRecentRepositories', () => {
  const sessionId = 'session_a_1234567'
  const endpoint = `remote://${sessionId.length}-${sessionId}-incarnation_12345/grant_12345678901`

  it('persists a reconnectable URI for a remote session endpoint', async () => {
    const draft = { host: 'box-96core', user: 'ada', port: 22, path: '/home/ada/project', label: 'project' }
    useRemoteConnectionsStore().connections[endpoint] = {
      ...draft, endpoint, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    const recent = useRecentRepositories()
    recent.recordRepository(endpoint, 1)
    await recent.flush()

    const uri = remoteRecentRepositoryUri(draft)
    expect(recent.repositories).toEqual([{ path: uri, openedAt: 1 }])
    expect(replaceRecentRepositories).toHaveBeenCalledWith(expect.any(String), [{ path: uri, openedAt: 1 }])
    expect(recent.displayRepositories[0]).toMatchObject({ displayName: draft.label,
      displayPath: `${draft.host}:${draft.path}` })
  })

  it('publishes one typed failure when a recent entry is too long to persist', () => {
    const path = `/${'a'.repeat(RECENT_REPOSITORY_PATH_MAX_BYTES)}`
    const recent = useRecentRepositories()
    recent.recordRepository(path, 1)
    recent.recordRepository(path, 1)
    expect(recent.repositories).toHaveLength(0)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ key: `recent-repository-invalid:${path}`,
      failure: { kind: 'recent-repository', code: 'validation', repository: path }, count: 2 })
    expect(replaceRecentRepositories).not.toHaveBeenCalled()
  })

  it('replaces a legacy remote at its position with one persisted write', async () => {
    const draft = { host: 'box-96core', user: 'ada', port: 22, path: '/home/ada/project', label: 'project' }
    const before = [{ path: '/alpha', openedAt: 30 }, { path: endpoint, openedAt: 20 },
      { path: '/omega', openedAt: 10 }]
    expect(before.length).toBeGreaterThan(0)
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: before })
    useRemoteConnectionsStore().connections[endpoint] = {
      ...draft, endpoint, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    const recent = useRecentRepositories()
    await recent.load()

    expect(recent.replaceLegacyRemoteRepository(endpoint, endpoint)).toBe(true)
    await recent.flush()

    const replacement = remoteRecentRepositoryUri(draft)
    const expected = [{ path: '/alpha', openedAt: 30 }, { path: replacement, openedAt: 20 },
      { path: '/omega', openedAt: 10 }]
    expect(recent.repositories).toEqual(expected)
    expect(replaceRecentRepositories).toHaveBeenCalledTimes(1)
    expect(replaceRecentRepositories).toHaveBeenCalledWith(expect.any(String), expected)
    const persisted = replaceRecentRepositories.mock.calls[0]?.[1]
    expect(persisted).toHaveLength(before.length)
    expect(persisted.some((entry: { path: string }) => entry.path === endpoint)).toBe(false)
  })

  it('records a live opaque endpoint through atomic replacement', async () => {
    const draft = { host: 'box-96core', user: 'ada', port: 22, path: '/home/ada/project', label: 'project' }
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [{ path: endpoint, openedAt: 1 }] })
    useRemoteConnectionsStore().connections[endpoint] = {
      ...draft, endpoint, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    const recent = useRecentRepositories()
    await recent.load()

    recent.recordRepository(endpoint)
    await recent.flush()

    const expected = [{ path: remoteRecentRepositoryUri(draft), openedAt: 1 }]
    expect(recent.repositories).toEqual(expected)
    expect(replaceRecentRepositories).toHaveBeenCalledTimes(1)
    expect(replaceRecentRepositories).toHaveBeenCalledWith(expect.any(String), expected)
  })

  it('collapses two spellings of one remote endpoint and records its canonical URI', async () => {
    const draft = { host: 'box-96core', user: '', port: SSH_CONFIG_PORT,
      path: '/home/ada/project', label: 'project' }
    const shorthand = `remote://${draft.host}${draft.path}`
    const canonical = remoteRecentRepositoryUri(draft)
    const before = [{ path: shorthand, openedAt: 20 }, { path: canonical, openedAt: 10 }]
    expect(before).toHaveLength(2)
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: before })
    const recent = useRecentRepositories()
    await recent.load()
    await recent.flush()
    expect(recent.repositories).toEqual([{ path: shorthand, openedAt: 20 }])
    expect(replaceRecentRepositories).toHaveBeenCalledWith(expect.any(String), [{ path: shorthand, openedAt: 20 }])
    useRemoteConnectionsStore().connections[endpoint] = {
      ...draft, endpoint, sessionId, incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }

    recent.recordRepository(endpoint, 30)
    await recent.flush()

    expect(recent.repositories).toEqual([{ path: canonical, openedAt: 30 }])
    expect(replaceRecentRepositories).toHaveBeenCalledWith(expect.any(String), [{ path: canonical, openedAt: 30 }])
  })

  it('rejects a persisted remote with an invalid SSH host as one typed message', async () => {
    const path = 'remote://host;command/home/ada/project'
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [{ path, openedAt: 1 }] })
    const recent = useRecentRepositories()

    await recent.load()

    const supplied = await loadRecentRepositories.mock.results[0]?.value
    expect(supplied.data.length).toBeGreaterThan(0)
    expect(recent.repositories).toHaveLength(0)
    expect(useMessagesStore().items).toMatchObject([{ key: `recent-repository-invalid:${path}`,
      failure: { kind: 'recent-repository', code: 'validation', repository: path } }])
    expect(useToastStore().items).toHaveLength(0)
  })

  it('keeps a restored identity mismatch on its recent row', async () => {
    const path = '/replaced/repository'
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [
      { path, openedAt: 1, availability: 'identityChanged' },
    ] })
    const recent = useRecentRepositories()

    await recent.load()
    await recent.load()

    expect(recent.repositories).toHaveLength(1)
    expect(recent.repositories[0]?.availability).toBe('identityChanged')
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })
  it('does not publish a mismatched grant absent from recents', async () => {
    const path = '/saved/only-in-grants'
    listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [
      { identity: 'volume:00000000000000000000000000000001:2', canonicalPath: path,
        active: false, identityChanged: true, grantedAtUnixSeconds: 1 },
    ], unreadableCount: 0 } })
    const recent = useRecentRepositories()
    await recent.load()
    await recent.load()
    expect(recent.repositories).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })
  it('retries a transient grant-list response until the cold-start load succeeds', async () => {
    vi.useFakeTimers()
    const saved = [{ path: '/saved/repository', openedAt: 1 }]
    expect(saved.length).toBeGreaterThan(0)
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: saved })
    listRepositoryGrants.mockResolvedValueOnce({ status: 'error', error: {
      code: 'repository_identity_changed', message: 'Grant list failed',
    } }).mockResolvedValueOnce({ status: 'error', error: {
      code: 'scheduler_saturated', message: 'Grant list is busy',
    } })
    const recent = useRecentRepositories()
    const loading = recent.load()
    await vi.advanceTimersByTimeAsync(0)
    expect(listRepositoryGrants).toHaveBeenCalledOnce()
    expect(recent.initialLoadPending).toBe(true)
    expect(recent.storageUnavailable).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(1))
    expect(listRepositoryGrants).toHaveBeenCalledTimes(2)
    expect(recent.initialLoadPending).toBe(true)
    expect(recent.storageUnavailable).toBe(false)
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(2))
    await loading
    expect(listRepositoryGrants).toHaveBeenCalledTimes(3)
    expect(recent.initialLoadPending).toBe(false)
    expect(recent.storageUnavailable).toBe(false)
    expect(recent.repositories).toEqual(saved)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })
  it('reports a thrown grant-list failure to the message centre', async () => {
    listRepositoryGrants.mockRejectedValue({ code: 'repository_path_unavailable', message: 'Transport failed' })
    const recent = useRecentRepositories()
    await recent.load()
    expect(recent.storageUnavailable).toBe(true)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toMatchObject([{ text: 'Transport failed', count: 1,
      failure: { kind: 'grant-list', code: 'repository_path_unavailable' } }])
    expect(useToastStore().items).toHaveLength(1)
  })
  it('keeps development and e2e profiles separate from release', async () => {
    expect(recentRepositoriesKey(false, true, true)).toBe('gitvane.recentRepositories.e2e.v1')
    expect(recentRepositoriesKey(false, false, true)).toBe('gitvane.recentRepositories.v1')
    expect(recentRepositoriesKey(true, false, true)).toBe('gitvane.recentRepositories.dev.v1')
    expect(recentRepositoriesKey(false, undefined, true)).toBeNull()
    window.__GITVANE_E2E_PROFILE__ = true
    const recent = useRecentRepositories()
    recent.recordRepository('/qa/fixture', 1)
    await recent.flush()
    expect(loadRecentRepositories).toHaveBeenCalledWith('e2e', [])
    expect(replaceRecentRepositories).toHaveBeenCalledWith('e2e', [{ path: '/qa/fixture', openedAt: 1 }])
    expect(localStorage.setItem).not.toHaveBeenCalled()
  })

  it('imports validated legacy entries through IPC once on first load', async () => {
    const key = currentRecentRepositoriesKey()
    if (key === null) throw new Error('Expected the browser profile key')
    storage.set(key, JSON.stringify([
      { path: '/alpha', openedAt: 1 },
      { path: '/beta', openedAt: 3 },
      { path: '/alpha', openedAt: 2 },
    ]))
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [
      { path: '/beta', openedAt: 3 }, { path: '/alpha', openedAt: 2 },
    ] })
    const recent = useRecentRepositories()
    await recent.load()
    await recent.load()
    expect(recent.repositories.length).toBeGreaterThan(0)
    expect(recent.repositories).toEqual([
      { path: '/beta', openedAt: 3 }, { path: '/alpha', openedAt: 2 },
    ])
    expect(loadRecentRepositories).toHaveBeenCalledTimes(1)
    expect(loadRecentRepositories).toHaveBeenCalledWith('development',
      [{ path: '/beta', openedAt: 3 }, { path: '/alpha', openedAt: 2 }])
    expect(replaceRecentRepositories).not.toHaveBeenCalled()
    expect(localStorage.setItem).not.toHaveBeenCalled()
  })

  it('records, removes, and restores only through the typed IPC command', async () => {
    const recent = useRecentRepositories()
    await recent.load()
    recent.recordRepository('/alpha', 1)
    recent.recordRepository('/beta', 2)
    await recent.flush()
    expect(recent.repositories.length).toBeGreaterThan(0)
    expect(replaceRecentRepositories).toHaveBeenLastCalledWith('development',
      [{ path: '/beta', openedAt: 2 }, { path: '/alpha', openedAt: 1 }])

    const removed = recent.removeRepository('/alpha')
    if (removed === null) throw new Error('Expected seeded repository')
    await recent.flush()
    expect(replaceRecentRepositories).toHaveBeenLastCalledWith('development',
      [{ path: '/beta', openedAt: 2 }])
    expect(recent.restoreRepository(removed, 3)).toBe(true)
    await recent.flush()
    expect(replaceRecentRepositories).toHaveBeenLastCalledWith('development',
      [{ path: '/alpha', openedAt: 3 }, { path: '/beta', openedAt: 2 }])
    expect(localStorage.setItem).not.toHaveBeenCalled()
  })

  it('caps the persisted history and deduplicates a path', async () => {
    const recent = useRecentRepositories()
    await recent.load()
    const paths = Array.from({ length: RECENT_REPOSITORIES_LIMIT + 3 }, (_, index) => `/repo-${index}`)
    expect(paths.length).toBeGreaterThan(RECENT_REPOSITORIES_LIMIT)
    paths.forEach((path, index) => recent.recordRepository(path, index))
    recent.recordRepository(paths[0]!, paths.length)
    await recent.flush()
    expect(recent.repositories).toHaveLength(RECENT_REPOSITORIES_LIMIT)
    expect(recent.repositories[0]).toEqual({ path: paths[0], openedAt: paths.length })
    expect(replaceRecentRepositories).toHaveBeenLastCalledWith('development', recent.repositories)
    expect(localStorage.setItem).not.toHaveBeenCalled()
  })

  it('keeps queued edits when IPC persistence fails', async () => {
    const recent = useRecentRepositories()
    await recent.load()
    replaceRecentRepositories.mockResolvedValueOnce({
      status: 'error', error: { code: 'store', message: 'Storage unavailable' },
    })
    recent.recordRepository('/alpha', 1)
    await recent.flush()
    expect(recent.repositories.length).toBeGreaterThan(0)
    expect(recent.storageUnavailable).toBe(true)
    expect(localStorage.setItem).not.toHaveBeenCalled()
    recent.recordRepository('/beta', 2)
    await recent.flush()
    expect(recent.storageUnavailable).toBe(false)
    expect(replaceRecentRepositories).toHaveBeenLastCalledWith('development',
      [{ path: '/beta', openedAt: 2 }, { path: '/alpha', openedAt: 1 }])
  })

  it('suppresses a transient recent-repository persistence response', async () => {
    replaceRecentRepositories.mockResolvedValue({ status: 'error', error: {
      code: 'repository_identity_changed', message: 'Repository identity changed',
    } })
    const recent = useRecentRepositories()
    await recent.load()
    recent.recordRepository('/changed', 1)
    await recent.flush()
    expect(recent.storageUnavailable).toBe(true)
    expect(recent.repositories).toContainEqual({ path: '/changed', openedAt: 1 })
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('reports a thrown recent-repository persistence failure', async () => {
    replaceRecentRepositories.mockRejectedValue({ code: 'store', message: 'Persistence transport failed' })
    const recent = useRecentRepositories()
    await recent.load()
    recent.recordRepository('/pending', 1)
    await recent.flush()
    expect(recent.storageUnavailable).toBe(true)
    expect(recent.repositories).toContainEqual({ path: '/pending', openedAt: 1 })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toMatchObject([{ text: 'Persistence transport failed', count: 1,
      failure: { kind: 'persist', code: 'store' } }])
    expect(useToastStore().items).toHaveLength(1)
  })

  it('coalesces and caps pending mutations while persistence stays unavailable', async () => {
    const recent = useRecentRepositories()
    await recent.load()
    replaceRecentRepositories.mockResolvedValue({
      status: 'error', error: { code: 'store', message: 'Storage unavailable' },
    })
    Array.from({ length: RECENT_REPOSITORY_PENDING_LIMIT }, (_, index) => index)
      .forEach((openedAt) => recent.recordRepository('/repeated', openedAt))
    expect(recent.repositories).toContainEqual({ path: '/repeated', openedAt: RECENT_REPOSITORY_PENDING_LIMIT - 1 })
    const paths = Array.from({ length: RECENT_REPOSITORY_PENDING_LIMIT * 3 }, (_, index) => `/repo-${index}`)
    expect(paths.length).toBeGreaterThan(RECENT_REPOSITORY_PENDING_LIMIT)
    paths.forEach((path, index) => recent.recordRepository(path, index))
    recent.recordRepository(paths[0]!, paths.length)
    await recent.flush()
    expect(recent.repositories.length).toBeGreaterThan(0)
    expect(recent.repositories.length).toBeLessThanOrEqual(RECENT_REPOSITORIES_LIMIT)
    replaceRecentRepositories.mockResolvedValue({ status: 'ok', data: null })
    await recent.flush()
    expect(replaceRecentRepositories).toHaveBeenLastCalledWith('development', recent.repositories)
    expect(recent.storageUnavailable).toBe(false)
  })

  it('rejects malformed legacy input without writing it', async () => {
    const key = currentRecentRepositoriesKey()
    if (key === null) throw new Error('Expected the browser profile key')
    storage.set(key, JSON.stringify([{ path: '/valid', openedAt: 1 }, { path: 42, openedAt: 2 }]))
    expect(storage.size).toBeGreaterThan(0)
    expect(readRecentRepositories()).toEqual([])
    const recent = useRecentRepositories()
    await recent.load()
    expect(loadRecentRepositories).toHaveBeenCalledWith('development', [])
    expect(localStorage.setItem).not.toHaveBeenCalled()
  })

  it('routes development fixture paths to the development profile', async () => {
    window.__GITVANE_E2E_PROFILE__ = false
    const recent = useRecentRepositories()
    recent.recordRepository('/private/var/folders/fixture/mixed', 1)
    await recent.flush()
    expect(recent.repositories.length).toBeGreaterThan(0)
    expect(replaceRecentRepositories).toHaveBeenCalledWith('development',
      [{ path: '/private/var/folders/fixture/mixed', openedAt: 1 }])
    expect(storage.size).toBe(0)
  })

  it('loads an empty history when the legacy entry is absent', async () => {
    const recent = useRecentRepositories()
    await recent.load()
    expect(recent.repositories).toEqual([])
    expect(loadRecentRepositories).toHaveBeenCalledWith('development', [])
    expect(localStorage.getItem).toHaveBeenCalledWith(currentRecentRepositoriesKey())
  })

  it('moves a recorded duplicate to the front', async () => {
    const recent = useRecentRepositories()
    await recent.load()
    recent.recordRepository('/alpha', 1)
    recent.recordRepository('/beta', 2)
    await recent.flush()
    const population = recent.repositories.length
    expect(population).toBeGreaterThan(0)
    recent.recordRepository('/alpha', 3)
    await recent.flush()
    expect(recent.repositories).toHaveLength(population)
    expect(recent.repositories).toEqual([{ path: '/alpha', openedAt: 3 }, { path: '/beta', openedAt: 2 }])
  })

  it('restores the oldest removed entry after the bounded list fills', async () => {
    const recent = useRecentRepositories()
    await recent.load()
    const paths = Array.from({ length: RECENT_REPOSITORIES_LIMIT }, (_, index) => `/repo-${index}`)
    expect(paths.length).toBeGreaterThan(0)
    paths.forEach((path, index) => recent.recordRepository(path, index))
    await recent.flush()
    const oldest = recent.removeRepository(paths[0]!)
    if (oldest === null) throw new Error('Expected oldest entry')
    recent.recordRepository('/new', RECENT_REPOSITORIES_LIMIT)
    await recent.flush()
    expect(recent.restoreRepository(oldest, RECENT_REPOSITORIES_LIMIT + 1)).toBe(true)
    await recent.flush()
    expect(recent.repositories).toHaveLength(RECENT_REPOSITORIES_LIMIT)
    expect(recent.repositories[0]?.path).toBe(paths[0])
  })

  it('ignores malformed legacy JSON without throwing', async () => {
    const key = currentRecentRepositoriesKey()
    if (key === null) throw new Error('Expected the browser profile key')
    storage.set(key, '{broken')
    expect(storage.size).toBeGreaterThan(0)
    expect(readRecentRepositories()).toEqual([])
    await useRecentRepositories().load()
    expect(loadRecentRepositories).toHaveBeenCalledWith('development', [])
  })

  it('loads from SQLite when legacy localStorage access is denied', async () => {
    vi.stubGlobal('localStorage', { getItem: vi.fn(() => { throw new Error('Storage denied') }), setItem: vi.fn() })
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [{ path: '/stored', openedAt: 1 }] })
    const recent = useRecentRepositories()
    await recent.load()
    expect(recent.repositories.length).toBeGreaterThan(0)
    expect(recent.repositories).toEqual([{ path: '/stored', openedAt: 1 }])
    expect(loadRecentRepositories).toHaveBeenCalledWith('development', [])
    expect(localStorage.setItem).not.toHaveBeenCalled()
  })

  it('keeps the typed unavailable flag returned for a stored repository', async () => {
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [
      { path: '/missing', openedAt: 1, availability: 'missing' },
    ] })
    const recent = useRecentRepositories()
    await recent.load()
    expect(recent.repositories).toHaveLength(1)
    expect(recent.repositories[0]?.availability).toBe('missing')
    expect(recent.displayRepositories[0]?.availability).toBe('missing')
  })

  it('escapes stored path text without changing its identity', async () => {
    const path = '/qa/\u202eevil'
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [{ path, openedAt: 1 }] })
    const recent = useRecentRepositories()
    await recent.load()
    expect(recent.repositories.length).toBeGreaterThan(0)
    expect(recent.repositories).toEqual([{ path, openedAt: 1 }])
    expect(recent.displayRepositories).toEqual([{
      path, openedAt: 1, displayPath: '/qa/\\u202Eevil', displayName: '\\u202Eevil',
    }])
  })

  it('rejects malformed IPC history without replacing in-memory edits', async () => {
    loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [{ path: 42, openedAt: 1 }] })
    const recent = useRecentRepositories()
    recent.recordRepository('/pending', 1)
    await recent.flush()
    expect(recent.repositories.length).toBeGreaterThan(0)
    expect(recent.repositories).toEqual([{ path: '/pending', openedAt: 1 }])
    expect(recent.storageUnavailable).toBe(true)
    expect(replaceRecentRepositories).not.toHaveBeenCalled()
  })

  it('retries a failed initial load on the next explicit load', async () => {
    loadRecentRepositories.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Unavailable' } })
    const recent = useRecentRepositories()
    await recent.load()
    expect(recent.storageUnavailable).toBe(true)
    await recent.load()
    expect(loadRecentRepositories).toHaveBeenCalledTimes(2)
    expect(recent.storageUnavailable).toBe(false)
  })
})
