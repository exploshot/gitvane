import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, watchEffect } from 'vue'

import { STASH_COPY } from '@/constants/stash'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import type { StashEntry, StashListing } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listStashes: vi.fn(), saveStash: vi.fn(), applyStash: vi.fn(), popStash: vi.fn(), dropStash: vi.fn(), cancelJob: vi.fn(), issueJobSequence: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useStashStore } = await import('@/stores/stash')
const { useRepositoryStore } = await import('@/stores/repository')
const { useWorkspaceStore } = await import('@/stores/workspace')
const { useMessagesStore } = await import('@/stores/messages')

const REPO_PATH = '/tmp/next-git-gui'

function entry(overrides: Partial<StashEntry> = {}): StashEntry {
  return { index: 0, message: 'wip', oid: 'a'.repeat(40), parentOid: 'f'.repeat(40), untrackedParentOid: null, branchName: 'main', createdAt: 1_700_000_000, ...overrides }
}

function listing(entries: StashEntry[]): StashListing {
  return { entries }
}

beforeEach(() => {
  vi.resetAllMocks()
  let sequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence }))
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: { state: 'cancelled' } })
  setActivePinia(createPinia())
  vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
})

describe('useStashStore load', () => {
  it('evicts a closed repository listing and ignores its late load', async () => {
    commands.listStashes.mockResolvedValueOnce({ status: 'ok', data: listing([entry()]) })
    const workspace = useWorkspaceStore()
    const tabId = workspace.openRepositoryTab(REPO_PATH)
    const store = useStashStore()
    await store.load(REPO_PATH)
    expect(store.stateFor(REPO_PATH).entries).toHaveLength(1)

    let resolveLate!: (value: { status: 'ok'; data: StashListing }) => void
    commands.listStashes.mockImplementationOnce(() => new Promise(resolve => { resolveLate = resolve }))
    const pending = store.load(REPO_PATH)
    await flushPromises()
    expect(Object.keys(store.repos).length).toBeGreaterThanOrEqual(1)
    expect(Object.keys(store.generations).length).toBeGreaterThanOrEqual(1)
    workspace.closeTab(tabId)
    resolveLate({ status: 'ok', data: listing([entry({ index: 1 })]) })
    await pending

    expect(Object.keys(store.repos)).toHaveLength(0)
    expect(Object.keys(store.generations)).toHaveLength(0)
  })
  it('lists stashes for the repository and reports the entries', async () => {
    commands.listStashes.mockResolvedValue({ status: 'ok', data: listing([entry()]) })
    const store = useStashStore()
    await store.load(REPO_PATH)
    expect(store.stateFor(REPO_PATH).loadState).toBe('ready')
    expect(store.stateFor(REPO_PATH).entries).toEqual([entry()])
    expect(commands.listStashes).toHaveBeenCalledWith(REPO_PATH, expect.objectContaining({ queryKey: expect.any(String), sequence: expect.any(Number) }))
  })

  it('reuses its query key and advances the sequence across loads', async () => {
    commands.listStashes.mockResolvedValue({ status: 'ok', data: listing([]) })
    const store = useStashStore()
    await store.load(REPO_PATH)
    const first = commands.listStashes.mock.calls[0]?.[1]
    await store.load(REPO_PATH)
    const second = commands.listStashes.mock.calls[1]?.[1]
    expect(commands.listStashes).toHaveBeenCalledTimes(2)
    expect(first?.queryKey).toBe(second?.queryKey)
    expect(second?.sequence).toBe((first?.sequence ?? 0) + 1)
  })

  it('surfaces an IPC error without clearing a prior listing state incorrectly', async () => {
    commands.listStashes.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'stash list failed' } })
    const store = useStashStore()
    await store.load(REPO_PATH)
    expect(store.stateFor(REPO_PATH).loadState).toBe('error')
    expect(store.stateFor(REPO_PATH).loadError).toEqual({ code: 'git', message: 'stash list failed' })
    expect(useMessagesStore().items.filter(item => item.key === JSON.stringify(['stash', REPO_PATH, 'load', null]))).toMatchObject([
      { text: 'stash list failed', count: 1 },
    ])
  })

  it('surfaces a rejected IPC promise as a typed IpcError', async () => {
    commands.listStashes.mockRejectedValue(new Error('bridge down'))
    const store = useStashStore()
    await store.load(REPO_PATH)
    expect(store.stateFor(REPO_PATH).loadState).toBe('error')
    expect(store.stateFor(REPO_PATH).loadError?.message).toBe('bridge down')
    expect(useMessagesStore().items.filter(item => item.key === JSON.stringify(['stash', REPO_PATH, 'load', null]))).toMatchObject([
      { text: 'bridge down', count: 1 },
    ])
  })

  it.each(['returned', 'rejected'] as const)('keeps a %s superseded stash load silent', async outcome => {
    const failure = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older stash list was superseded' }
    if (outcome === 'returned') commands.listStashes.mockResolvedValueOnce({ status: 'error', error: failure })
    else commands.listStashes.mockRejectedValueOnce(failure)
    commands.listStashes.mockResolvedValueOnce({ status: 'ok', data: listing([entry()]) })
    const store = useStashStore()

    await store.load(REPO_PATH)
    expect(commands.listStashes).toHaveBeenCalledTimes(1)
    expect(store.stateFor(REPO_PATH).loadState).toBe('idle')
    expect(store.stateFor(REPO_PATH).loadError).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)

    await store.load(REPO_PATH)
    expect(store.stateFor(REPO_PATH).loadState).toBe('ready')
    expect(store.stateFor(REPO_PATH).entries).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('dismisses a successful stash load failure for only its repository', async () => {
    commands.listStashes.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'first failed' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'second failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: listing([]) })
    const store = useStashStore()
    await store.load(REPO_PATH)
    await store.load('/other')
    await store.load(REPO_PATH)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.key).toBe(JSON.stringify(['stash', '/other', 'load', null]))
  })

  it('discards a stale in-flight load when a newer load for the same repository resolves first', async () => {
    let resolveFirst: ((value: unknown) => void) | undefined
    let resolveSecond: ((value: unknown) => void) | undefined
    commands.listStashes
      .mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve }))
      .mockImplementationOnce(() => new Promise((resolve) => { resolveSecond = resolve }))
    const store = useStashStore()
    const first = store.load(REPO_PATH)
    await vi.waitFor(() => expect(commands.listStashes).toHaveBeenCalledTimes(1))
    const second = store.load(REPO_PATH)
    await vi.waitFor(() => expect(commands.listStashes).toHaveBeenCalledTimes(2))
    resolveSecond?.({ status: 'ok', data: listing([entry({ index: 1 })]) })
    await second
    resolveFirst?.({ status: 'ok', data: listing([entry({ index: 0 })]) })
    await first
    expect(store.stateFor(REPO_PATH).entries).toEqual([entry({ index: 1 })])
  })
})

describe('useStashStore save', () => {
  it('sends a save request with a null message when none is given and refreshes afterward', async () => {
    commands.saveStash.mockResolvedValue({ status: 'ok', data: entry() })
    commands.listStashes.mockResolvedValue({ status: 'ok', data: listing([entry()]) })
    const store = useStashStore()
    const ok = await store.save(REPO_PATH, '', true)
    expect(ok).toBe(true)
    expect(commands.saveStash).toHaveBeenCalledWith(REPO_PATH, { message: null, includeUntracked: true, keepIndex: false })
    expect(commands.listStashes).toHaveBeenCalledTimes(1)
    expect(useRepositoryStore().refreshRepository).toHaveBeenCalledTimes(1)
  })

  it('sends the given message and surfaces a refusal without reloading or refreshing', async () => {
    commands.saveStash.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'stash save refused: no local changes to stash' } })
    const store = useStashStore()
    const ok = await store.save(REPO_PATH, 'checkpoint', false)
    expect(ok).toBe(false)
    expect(commands.saveStash).toHaveBeenCalledWith(REPO_PATH, { message: 'checkpoint', includeUntracked: false, keepIndex: false })
    expect(store.stateFor(REPO_PATH).mutationError?.message).toBe('stash save refused: no local changes to stash')
    expect(useMessagesStore().items.filter(item => item.key === JSON.stringify(['stash', REPO_PATH, 'save', null]))).toMatchObject([
      { text: 'stash save refused: no local changes to stash', count: 1 },
    ])
    expect(commands.listStashes).not.toHaveBeenCalled()
    expect(useRepositoryStore().refreshRepository).not.toHaveBeenCalled()
  })
})

describe('useStashStore apply/pop/drop', () => {
  it('sends the index and oid on apply and refreshes working-changes state', async () => {
    commands.applyStash.mockResolvedValue({ status: 'ok', data: listing([entry()]) })
    const store = useStashStore()
    const ok = await store.apply(REPO_PATH, 0, entry().oid, false)
    expect(ok).toBe(true)
    expect(commands.applyStash).toHaveBeenCalledWith(REPO_PATH, { index: 0, oid: entry().oid, reinstateIndex: false })
    expect(useRepositoryStore().refreshRepository).toHaveBeenCalledTimes(1)
  })

  it('sends the index and oid on pop', async () => {
    commands.popStash.mockResolvedValue({ status: 'ok', data: listing([]) })
    const store = useStashStore()
    await store.pop(REPO_PATH, 0, entry().oid, true)
    expect(commands.popStash).toHaveBeenCalledWith(REPO_PATH, { index: 0, oid: entry().oid, reinstateIndex: true })
  })

  it('sends the index and oid on drop', async () => {
    commands.dropStash.mockResolvedValue({ status: 'ok', data: listing([]) })
    const store = useStashStore()
    await store.drop(REPO_PATH, 0, entry().oid)
    expect(commands.dropStash).toHaveBeenCalledWith(REPO_PATH, { index: 0, oid: entry().oid })
  })

  it('tracks the pending index only while its own mutation is in flight', async () => {
    let resolveApply: ((value: unknown) => void) | undefined
    commands.applyStash.mockImplementation(() => new Promise((resolve) => { resolveApply = resolve }))
    const store = useStashStore()
    const pending = store.apply(REPO_PATH, 2, entry({ index: 2 }).oid, false)
    expect(store.isPendingFor(REPO_PATH, 2)).toBe(true)
    resolveApply?.({ status: 'ok', data: listing([]) })
    await pending
    expect(store.isPendingFor(REPO_PATH, 2)).toBe(false)
  })

  it('replaces a generic refusal message verbatim and does not reload the list', async () => {
    commands.dropStash.mockResolvedValue({
      status: 'error',
      error: { code: 'git', message: 'stash drop refused: stash index 3 is out of range (2 stash(es) present)' },
    })
    const store = useStashStore()
    const ok = await store.drop(REPO_PATH, 3, entry().oid)
    expect(ok).toBe(false)
    expect(store.stateFor(REPO_PATH).mutationError?.message).toBe('stash drop refused: stash index 3 is out of range (2 stash(es) present)')
    expect(commands.listStashes).not.toHaveBeenCalled()
  })

  it('surfaces an EntryMoved refusal as the refresh-and-retry copy and reloads the listing', async () => {
    commands.applyStash.mockResolvedValue({
      status: 'error',
      error: { code: 'git', message: 'The stash identity changed.', refusal: { kind: 'stash', reason: 'entryMoved' } },
    })
    commands.listStashes.mockResolvedValue({ status: 'ok', data: listing([entry({ oid: 'b'.repeat(40) })]) })
    const store = useStashStore()
    const ok = await store.apply(REPO_PATH, 0, 'a'.repeat(40), false)
    expect(ok).toBe(false)
    expect(store.stateFor(REPO_PATH).mutationError?.message).toBe(STASH_COPY.entryMoved)
    expect(commands.listStashes).toHaveBeenCalledTimes(1)
    expect(store.stateFor(REPO_PATH).entries).toEqual([entry({ oid: 'b'.repeat(40) })])
    expect(useRepositoryStore().refreshRepository).not.toHaveBeenCalled()
  })

  it('does not interpret message text as a stash identity refusal', async () => {
    const message = 'moved: expected aaaa, found bbbb'
    commands.dropStash.mockResolvedValue({ status: 'error', error: { code: 'git', message } })
    const store = useStashStore()
    expect(await store.drop(REPO_PATH, 0, entry().oid)).toBe(false)
    expect(store.stateFor(REPO_PATH).mutationError?.message).toBe(message)
    expect(commands.listStashes).not.toHaveBeenCalled()
  })

  it('surfaces a rejected mutation promise as a typed IpcError', async () => {
    commands.dropStash.mockRejectedValue(new Error('bridge down'))
    const store = useStashStore()
    const ok = await store.drop(REPO_PATH, 0, entry().oid)
    expect(ok).toBe(false)
    expect(store.stateFor(REPO_PATH).mutationError?.message).toBe('bridge down')
  })
})

describe('useStashStore repoState', () => {
  it('returns a reference read back from the reactive container, so a write through it reaches watchers reading the store', async () => {
    const store = useStashStore()
    const held = store.repoState(REPO_PATH)
    const observed: string[] = []
    const scope = effectScope()
    scope.run(() => {
      watchEffect(() => { observed.push(store.stateFor(REPO_PATH).loadState) })
    })
    await nextTick()
    expect(observed).toEqual(['idle'])

    held.loadState = 'ready'
    await nextTick()

    expect(observed.at(-1)).toBe('ready')
    scope.stop()
  })

  it('returns the same reactive reference on a second call for an already-created entry', () => {
    const store = useStashStore()
    const first = store.repoState(REPO_PATH)
    const second = store.repoState(REPO_PATH)
    expect(second).toBe(first)
  })
})

describe.each(['apply', 'pop'] as const)('useStashStore %s refusal refresh', operation => {
  const conflict = { code: 'git', message: 'stash operation refused: conflicts in tracked.txt' }
  const command = () => operation === 'apply' ? commands.applyStash : commands.popStash

  it('refreshes the changed repository and preserves the conflict error', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = REPO_PATH
    command().mockResolvedValue({ status: 'error', error: conflict })
    const store = useStashStore()
    expect(await store[operation](REPO_PATH, 0, entry().oid, false)).toBe(false)
    expect(repository.refreshRepository).toHaveBeenCalledTimes(1)
    expect(repository.refreshRepository).toHaveBeenCalledWith(null)
    expect(store.stateFor(REPO_PATH).mutationError).toEqual(conflict)
    expect(store.isPendingFor(REPO_PATH, 0)).toBe(false)
  })

  it('preserves the operation error when refreshing also rejects', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = REPO_PATH
    vi.mocked(repository.refreshRepository).mockRejectedValue(new Error('refresh unavailable'))
    command().mockResolvedValue({ status: 'error', error: conflict })
    const store = useStashStore()
    expect(await store[operation](REPO_PATH, 0, entry().oid, false)).toBe(false)
    expect(repository.refreshRepository).toHaveBeenCalledTimes(1)
    expect(store.stateFor(REPO_PATH).mutationError).toEqual(conflict)
    expect(repository.refreshError).toEqual({ code: 'ipc', message: 'refresh unavailable' })
    expect(repository.refreshState).toBe('error')
  })

  it('refreshes after a lost mutation reply without retrying or masking the operation error', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = REPO_PATH
    vi.mocked(repository.refreshRepository).mockRejectedValue(new Error('refresh unavailable'))
    command().mockRejectedValue(new Error('mutation reply lost'))
    const store = useStashStore()
    expect(await store[operation](REPO_PATH, 0, entry().oid, false)).toBe(false)
    expect(command()).toHaveBeenCalledTimes(1)
    expect(repository.refreshRepository).toHaveBeenCalledTimes(1)
    expect(repository.refreshRepository).toHaveBeenCalledWith(null)
    expect(store.stateFor(REPO_PATH).mutationError).toEqual({ code: 'ipc', message: 'mutation reply lost' })
    expect(store.isPendingFor(REPO_PATH, 0)).toBe(false)
    expect(repository.refreshError).toEqual({ code: 'ipc', message: 'refresh unavailable' })
  })

  it.each(['reset', 'replacement'] as const)('does not refresh after a lost reply following %s', async change => {
    const repository = useRepositoryStore()
    repository.repoPath = REPO_PATH
    let reject: ((reason: Error) => void) | undefined
    command().mockImplementation(() => new Promise((_resolve, fail) => { reject = fail }))
    const store = useStashStore()
    const pending = store[operation](REPO_PATH, 0, entry().oid, false)
    expect(store.isPendingFor(REPO_PATH, 0)).toBe(true)
    if (change === 'reset') store.reset(REPO_PATH)
    else {
      repository.repoPath = '/tmp/another-repository'
      repository.loadGeneration += 1
    }
    reject?.(new Error('mutation reply lost'))
    expect(await pending).toBe(false)
    expect(command()).toHaveBeenCalledTimes(1)
    expect(repository.refreshRepository).not.toHaveBeenCalled()
    expect(store.isPendingFor(REPO_PATH, 0)).toBe(false)
    expect(store.stateFor(REPO_PATH).mutationError).toEqual(change === 'reset' ? null : { code: 'ipc', message: 'mutation reply lost' })
  })

  it('does not refresh a replacement repository while a refusal is in flight', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = REPO_PATH
    let resolve: ((value: unknown) => void) | undefined
    command().mockImplementation(() => new Promise(done => { resolve = done }))
    const store = useStashStore()
    const pending = store[operation](REPO_PATH, 0, entry().oid, false)
    repository.repoPath = '/tmp/another-repository'
    repository.loadGeneration += 1
    resolve?.({ status: 'error', error: conflict })
    expect(await pending).toBe(false)
    expect(repository.refreshRepository).not.toHaveBeenCalled()
    expect(store.stateFor(REPO_PATH).mutationError).toEqual(conflict)
  })

  it('refreshes the originating tab after the user switches to another repository', async () => {
    const repository = useRepositoryStore()
    repository.registerTab('stash-origin')
    repository.repoPath = REPO_PATH
    repository.registerTab('other-tab')
    let resolve: ((value: unknown) => void) | undefined
    command().mockImplementation(() => new Promise(done => { resolve = done }))
    const store = useStashStore()
    const pending = store[operation](REPO_PATH, 0, entry().oid, false)
    expect(repository.activateTab('other-tab')).toBe(true)
    repository.repoPath = '/tmp/another-repository'
    resolve?.({ status: 'error', error: conflict })
    expect(await pending).toBe(false)
    expect(repository.refreshRepository).toHaveBeenCalledTimes(1)
    expect(repository.refreshRepository).toHaveBeenCalledWith('stash-origin')
    expect(store.stateFor(REPO_PATH).mutationError).toEqual(conflict)
    expect(repository.repoPath).toBe('/tmp/another-repository')
  })

  it('does not refresh a reopened lifetime of the same repository', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = REPO_PATH
    let resolve: ((value: unknown) => void) | undefined
    command().mockImplementation(() => new Promise(done => { resolve = done }))
    const store = useStashStore()
    const pending = store[operation](REPO_PATH, 0, entry().oid, false)
    repository.loadGeneration += 1
    resolve?.({ status: 'error', error: conflict })
    expect(await pending).toBe(false)
    expect(repository.refreshRepository).not.toHaveBeenCalled()
  })

  it('leaves a reset stash lifetime untouched by a late refusal', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = REPO_PATH
    let resolve: ((value: unknown) => void) | undefined
    command().mockImplementation(() => new Promise(done => { resolve = done }))
    const store = useStashStore()
    const pending = store[operation](REPO_PATH, 0, entry().oid, false)
    store.reset(REPO_PATH)
    resolve?.({ status: 'error', error: conflict })
    expect(await pending).toBe(false)
    expect(repository.refreshRepository).not.toHaveBeenCalled()
    expect(store.stateFor(REPO_PATH).mutationError).toBeNull()
    expect(store.stateFor(REPO_PATH).loadState).toBe('idle')
  })
})
