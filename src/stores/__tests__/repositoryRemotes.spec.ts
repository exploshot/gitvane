import { graphData } from '@/tests/support/graphData'
import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryStore } from '@/stores/repository'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { remoteRecentRepositoryUri } from '@/constants/remoteConnect'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import type { CommitNode, RemoteEntry } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listRemotes: vi.fn(), getCommitGraph: vi.fn(), listBranches: vi.fn(),
  getRepositoryStatus: vi.fn(), getCommitIndexStatus: vi.fn(), getRepositoryChangeToken: vi.fn(),
  loadRecentRepositories: vi.fn(), listRepositoryGrants: vi.fn(), replaceRecentRepositories: vi.fn(),
  registerWindow: vi.fn(), connect: vi.fn(), getJobProgress: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const repoPath = '/repo'
const otherRepoPath = '/other-repo'
const graph: CommitNode[] = []
const origin: RemoteEntry = { name: 'origin', sanitizedUrl: 'https://github.com/exploshot/next-git-gui.git' }
const otherOrigin: RemoteEntry = { name: 'origin', sanitizedUrl: 'https://github.com/exploshot/next-git-gui-other.git' }
const CHANGE_TOKEN = 'a'.repeat(40)

const TEST_TAB_ID = 'repository-test-tab'

beforeEach(() => {
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  vi.resetAllMocks()
  commands.listRemotes.mockResolvedValue({ status: 'ok', data: [origin] })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData(graph) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: null, headSha: null, detached: false, entries: [] } })
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: null })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: CHANGE_TOKEN })
  commands.loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [] })
  commands.listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
  commands.replaceRecentRepositories.mockResolvedValue({ status: 'ok', data: null })
  commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
  commands.getJobProgress.mockResolvedValue({ status: 'error', error: { code: 'job_not_found', message: 'Job is not registered' } })
})

describe('repository remote entries', () => {
  it('populates remoteEntries with a GitHub origin after opening the repository', async () => {
    const store = useRepositoryStore()
    await store.loadRepository(repoPath)
    await vi.waitFor(() => expect(store.remoteEntries).toEqual([origin]))
    expect(commands.listRemotes).toHaveBeenCalledWith(repoPath)
  })

  it('keeps the newest repository remotes after opening a different repository mid-flight', async () => {
    let finishOldListing!: () => void
    commands.listRemotes.mockImplementationOnce(() => new Promise(resolve => {
      finishOldListing = () => resolve({ status: 'ok', data: [origin] })
    })).mockResolvedValue({ status: 'ok', data: [otherOrigin] })
    const store = useRepositoryStore()
    const first = store.loadRepository(repoPath)
    await vi.waitFor(() => {
      expect(commands.listRemotes).toHaveBeenCalledTimes(1)
      expect(commands.listRemotes).toHaveBeenCalledWith(repoPath)
    })
    const second = store.loadRepository(otherRepoPath)
    await second
    await vi.waitFor(() => expect(store.remoteEntries).toEqual([otherOrigin]))
    expect(commands.listRemotes).toHaveBeenCalledTimes(2)
    expect(commands.listRemotes).toHaveBeenLastCalledWith(otherRepoPath)
    finishOldListing()
    await first
    await flushPromises()
    expect(store.remoteEntries).toEqual([otherOrigin])
    expect(store.repoPath).toBe(otherRepoPath)
  })

  it('leaves remoteEntries empty when listing remotes fails', async () => {
    commands.listRemotes.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'no remotes' } })
    const store = useRepositoryStore()
    await store.loadRepository(repoPath)
    await vi.waitFor(() => expect(store.remoteEntriesError).toEqual({ code: 'ipc', message: 'no remotes' }))
    expect(store.remoteEntries).toEqual([])
    const published = useMessagesStore().items.filter(item => item.text === 'no remotes')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('dismisses a remote listing failure after the same repository loads remotes', async () => {
    commands.listRemotes.mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'no remotes' } })
    const store = useRepositoryStore()
    await store.loadRepository(repoPath)
    await vi.waitFor(() => expect(store.remoteEntriesError?.message).toBe('no remotes'))
    expect(useMessagesStore().items.some(item => item.text === 'no remotes')).toBe(true)
    await store.loadRemoteEntries()
    expect(store.remoteEntries).toEqual([origin])
    expect(useMessagesStore().items.some(item => item.text === 'no remotes')).toBe(false)
  })

  it('returns a remotes failure to the caller during a remote reopen without publishing', async () => {
    const sessionId = 'session_a_1234567'
    const remoteEndpoint = `remote://${sessionId.length}-${sessionId}-incarnation_12345/grant_12345678901`
    const failure = { code: 'ipc', message: 'Remote config unavailable' }
    commands.listRemotes.mockResolvedValue({ status: 'error', error: failure })
    const store = useRepositoryStore()
    const loaded = await store.loadRepository(remoteEndpoint, TEST_TAB_ID, false, false)
    expect(loaded).toEqual({ status: 'unavailable', error: failure })
    expect(store.remoteEntriesError).toBeNull()
    expect(commands.listRemotes).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('keeps a reopen remotes failure under one recent identity and retries the whole open', async () => {
    const draft = { host: 'remote-host', user: 'ada', port: 22, path: '/home/ada/repo', label: 'Remote repo' }
    const recentPath = remoteRecentRepositoryUri(draft)
    const sessionId = 'session_a_1234567'
    const endpoint = `remote://${sessionId.length}-${sessionId}-incarnation_12345/grant_12345678901`
    const failure = { code: 'ipc', message: 'Remote config unavailable' }
    commands.loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [{ path: recentPath, openedAt: 1 }] })
    const recent = useRecentRepositories()
    await recent.load()
    recent.repositories = [{ path: recentPath, openedAt: 1 }]
    commands.listRemotes.mockResolvedValueOnce({ status: 'error', error: failure })
      .mockResolvedValueOnce({ status: 'ok', data: [origin] })
    commands.connect.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, sessionId,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint, grantId: 'grant_12345678901', label: draft.label, repositoryPath: draft.path }] } })
    const dashboard = useDashboardRepositoriesStore()
    const repository = useRepositoryStore()
    const messages = useMessagesStore()

    await dashboard.openRecentRepository(recentPath)

    expect(repository.remoteEntriesError).toBeNull()
    expect(recent.repositories).toEqual([{ path: recentPath, openedAt: 1 }])
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `remote-reopen:${recentPath}`,
      failure: { kind: 'remote-connect', repository: recentPath }, text: failure.message })
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useBackgroundTasksStore().failures[0]?.identityKey).toBe(recentPath)
    expect(messages.items.some(item => item.key === `repository-remotes:${endpoint}`)).toBe(false)
    const message = messages.items[0]
    if (message === undefined) throw new Error('Recent reopen failure must have a message')
    await messages.act(message.id)
    await flushPromises()

    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(commands.listRemotes).toHaveBeenCalledTimes(2)
    expect(repository.remoteEntriesError).toBeNull()
    expect(repository.remoteEntries).toEqual([origin])
    expect(messages.items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('publishes a repository remotes failure outside a reopen and retries the listing', async () => {
    const failure = { code: 'ipc', message: 'Remote config unavailable' }
    const store = useRepositoryStore()
    await store.loadRepository(repoPath)
    await flushPromises()
    commands.listRemotes.mockResolvedValueOnce({ status: 'error', error: failure })
      .mockResolvedValueOnce({ status: 'ok', data: [origin] })
    expect(await store.loadRemoteEntries(TEST_TAB_ID)).toEqual(failure)
    expect(store.remoteEntriesError).toEqual(failure)
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `repository-remotes:${repoPath}`,
      identity: { kind: 'component-progress', subject: JSON.stringify([repoPath, WORKBENCH_COPY.remoteLoading]) },
      failure: { kind: 'repository-remotes', code: failure.code, repository: repoPath },
      text: failure.message, action: { label: REPOSITORY_COPY.retry } })
    expect(useToastStore().items).toHaveLength(0)
    const message = messages.items[0]
    if (message === undefined) throw new Error('Remote listing failure must have a message')
    await messages.act(message.id)
    await flushPromises()
    expect(commands.listRemotes).toHaveBeenCalledTimes(3)
    expect(store.remoteEntries).toEqual([origin])
    expect(store.remoteEntriesError).toBeNull()
    expect(messages.items).toHaveLength(0)
  })

  it('reports invalid remote metadata and clears the error after retry succeeds', async () => {
    commands.listRemotes.mockResolvedValueOnce({ status: 'ok', data: [{ name: 'origin', sanitizedUrl: 42 }] })
    const store = useRepositoryStore()
    await store.loadRepository(repoPath)
    await vi.waitFor(() => expect(store.remoteEntriesError).toEqual({ code: 'validation', message: SHELL_COPY.invalidDto }))
    expect(store.remoteEntries).toEqual([])
    const published = useMessagesStore().items.filter(item => item.text === SHELL_COPY.invalidDto)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    await store.loadRemoteEntries()
    expect(store.remoteEntriesError).toBeNull()
    expect(store.remoteEntries).toEqual([origin])
  })

  it('reports rejected remote listings and ignores an obsolete failure', async () => {
    let rejectOldListing!: (error: Error) => void
    commands.listRemotes.mockImplementationOnce(() => new Promise((_resolve, reject) => {
      rejectOldListing = reject
    })).mockResolvedValue({ status: 'ok', data: [otherOrigin] })
    const store = useRepositoryStore()
    const first = store.loadRepository(repoPath)
    await vi.waitFor(() => expect(commands.listRemotes).toHaveBeenCalledTimes(1))
    await store.loadRepository(otherRepoPath)
    await vi.waitFor(() => expect(store.remoteEntries).toEqual([otherOrigin]))
    rejectOldListing(new Error('old remote failure'))
    await first
    await flushPromises()
    expect(store.remoteEntriesError).toBeNull()
    expect(store.remoteEntries).toEqual([otherOrigin])
    expect(useMessagesStore().items.some(item => item.text === 'old remote failure')).toBe(false)
  })

  it('ignores a stale binding failure after reopening the same repository', async () => {
    let rejectOldListing!: (error: string) => void
    commands.listRemotes.mockImplementationOnce(() => new Promise((_resolve, reject) => {
      rejectOldListing = reject
    }))
    const store = useRepositoryStore()
    const first = store.loadRepository(repoPath)
    await vi.waitFor(() => expect(commands.listRemotes).toHaveBeenCalledTimes(1))
    await store.loadRepository(repoPath)
    rejectOldListing('unknown command list_remotes')
    await first
    await flushPromises()

    expect(store.loadState).toBe('ready')
    expect(store.ipcContractState).toBe('current')
    expect(store.remoteEntries.length).toBeGreaterThan(0)
    expect(store.remoteEntries).toEqual([origin])
  })

  it('reports a rejected listing for the current repository', async () => {
    commands.listRemotes.mockRejectedValue(new Error('remote config failed'))
    const store = useRepositoryStore()
    await store.loadRepository(repoPath)
    await vi.waitFor(() => expect(store.remoteEntriesError).toEqual({ code: 'ipc', message: 'remote config failed' }))
    expect(store.loadState).toBe('ready')
    expect(store.ipcContractState).toBe('current')
    const published = useMessagesStore().items.filter(item => item.text === 'remote config failed')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('keeps a successful retry when the previous listing fails later', async () => {
    let rejectOldListing!: (error: Error) => void
    commands.listRemotes.mockImplementationOnce(() => new Promise((_resolve, reject) => {
      rejectOldListing = reject
    })).mockResolvedValue({ status: 'ok', data: [origin] })
    const store = useRepositoryStore()
    await store.loadRepository(repoPath)
    await vi.waitFor(() => expect(commands.listRemotes).toHaveBeenCalledTimes(1))
    await store.loadRemoteEntries()
    rejectOldListing(new Error('superseded failure'))
    await flushPromises()
    expect(store.remoteEntries).toEqual([origin])
    expect(store.remoteEntriesError).toBeNull()
    expect(useMessagesStore().items.some(item => item.text === 'superseded failure')).toBe(false)
  })
})
