import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { STASH_COPY } from '@/constants/stash'
import type { StashEntry, StashListing } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listStashes: vi.fn(), saveStash: vi.fn(), applyStash: vi.fn(), popStash: vi.fn(), dropStash: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const { useStashStore } = await import('@/stores/stash')
const { useRepositoryStore } = await import('@/stores/repository')

const REPO_PATH = '/tmp/next-git-gui'

function entry(overrides: Partial<StashEntry> = {}): StashEntry {
  return { index: 0, message: 'wip', oid: 'a'.repeat(40), parentOid: 'f'.repeat(40), branchName: 'main', createdAt: 1_700_000_000, ...overrides }
}

function listing(entries: StashEntry[]): StashListing {
  return { entries }
}

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
  vi.spyOn(useRepositoryStore(), 'refreshRepository').mockResolvedValue(true)
})

describe('useStashStore load', () => {
  it('lists stashes for the repository and reports the entries', async () => {
    commands.listStashes.mockResolvedValue({ status: 'ok', data: listing([entry()]) })
    const store = useStashStore()
    await store.load(REPO_PATH)
    expect(store.stateFor(REPO_PATH).loadState).toBe('ready')
    expect(store.stateFor(REPO_PATH).entries).toEqual([entry()])
    expect(commands.listStashes).toHaveBeenCalledWith(REPO_PATH, expect.objectContaining({ queryKey: expect.any(String), sequence: expect.any(Number) }))
  })

  it('surfaces an IPC error without clearing a prior listing state incorrectly', async () => {
    commands.listStashes.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'stash list failed' } })
    const store = useStashStore()
    await store.load(REPO_PATH)
    expect(store.stateFor(REPO_PATH).loadState).toBe('error')
    expect(store.stateFor(REPO_PATH).loadError).toEqual({ code: 'git', message: 'stash list failed' })
  })

  it('surfaces a rejected IPC promise as a typed IpcError', async () => {
    commands.listStashes.mockRejectedValue(new Error('bridge down'))
    const store = useStashStore()
    await store.load(REPO_PATH)
    expect(store.stateFor(REPO_PATH).loadState).toBe('error')
    expect(store.stateFor(REPO_PATH).loadError?.message).toBe('bridge down')
  })

  it('discards a stale in-flight load when a newer load for the same repository resolves first', async () => {
    let resolveFirst: ((value: unknown) => void) | undefined
    let resolveSecond: ((value: unknown) => void) | undefined
    commands.listStashes
      .mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve }))
      .mockImplementationOnce(() => new Promise((resolve) => { resolveSecond = resolve }))
    const store = useStashStore()
    const first = store.load(REPO_PATH)
    const second = store.load(REPO_PATH)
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
      error: { code: 'unknown', message: 'stash apply refused: stash at index 0 moved: expected aaaa, found bbbb' },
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

  it('surfaces a rejected mutation promise as a typed IpcError', async () => {
    commands.dropStash.mockRejectedValue(new Error('bridge down'))
    const store = useStashStore()
    const ok = await store.drop(REPO_PATH, 0, entry().oid)
    expect(ok).toBe(false)
    expect(store.stateFor(REPO_PATH).mutationError?.message).toBe('bridge down')
  })
})
