import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { DIFF_COPY } from '@/constants/diff'
import { useRepositoryStore } from '@/stores/repository'
import type { DiffFile, IpcError, Result } from '@/types/generated/bindings'

const { getDiff } = vi.hoisted(() => ({ getDiff: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({
  commands: {
    getDiff,
    getCommitGraph: vi.fn().mockResolvedValue({ status: 'ok', data: [] }),
    listBranches: vi.fn().mockResolvedValue({ status: 'ok', data: [] }),
    getRepositoryStatus: vi.fn().mockResolvedValue({ status: 'ok', data: { head: null, headSha: null, detached: false, entries: [] } }),
  },
}))

function deferred() {
  let resolve!: (result: Result<DiffFile[], IpcError>) => void
  let reject!: (reason: Error) => void
  const promise = new Promise<Result<DiffFile[], IpcError>>((resolvePromise, rejectPromise) => {
    resolve = resolvePromise
    reject = rejectPromise
  })
  return { promise, resolve, reject }
}

beforeEach(() => {
  setActivePinia(createPinia())
  getDiff.mockReset()
  localStorage.clear()
})

describe('repository diff slice', () => {
  it.each(['success', 'error', 'rejection'] as const)('ignores stale %s after a newer request resolves first', async (outcome) => {
    const older = deferred()
    const newer = deferred()
    getDiff.mockReturnValueOnce(older.promise).mockReturnValueOnce(newer.promise)
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    const oldRequest = store.loadDiff()
    store.setDiffTarget({ kind: 'indexToHead' })
    const newRequest = store.loadDiff()
    const currentFile = { ...diffFile, newPath: 'current.ts' }
    newer.resolve({ status: 'ok', data: [currentFile] })
    await newRequest
    expect(store.diffFiles.length).toBeGreaterThan(0)
    expect(store.diffFiles).toEqual([currentFile])
    if (outcome === 'success') older.resolve({ status: 'ok', data: [diffFile] })
    else if (outcome === 'error') older.resolve({ status: 'error', error: { code: 'diff', message: 'stale' } })
    else older.reject(new Error('stale transport'))
    await oldRequest
    expect(getDiff).toHaveBeenCalledTimes(2)
    expect(store.diffFiles.length).toBeGreaterThan(0)
    expect(store.diffFiles).toEqual([currentFile])
    expect(store.diffLoadState).toBe('ready')
    expect(store.diffError).toBeNull()
    expect(store.diffTarget).toEqual({ kind: 'indexToHead' })
  })

  it('invalidates a pending diff when the repository changes', async () => {
    const pending = deferred()
    getDiff.mockReturnValueOnce(pending.promise)
    const store = useRepositoryStore()
    store.repoPath = '/old'
    const request = store.loadDiff()
    await store.loadRepository('/new')
    pending.resolve({ status: 'ok', data: [diffFile] })
    await request
    expect(getDiff).toHaveBeenCalledTimes(1)
    expect(store.repoPath).toBe('/new')
    expect(store.diffLoadState).toBe('idle')
    expect(store.diffFiles).toHaveLength(0)
  })

  it('invalidates a pending diff when the target changes without a new request', async () => {
    const pending = deferred()
    getDiff.mockReturnValueOnce(pending.promise)
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    const request = store.loadDiff()
    store.setDiffTarget({ kind: 'treeToTree', old_sha: 'old', new_sha: 'new' })
    pending.resolve({ status: 'ok', data: [diffFile] })
    await request
    expect(getDiff).toHaveBeenCalledTimes(1)
    expect(store.diffLoadState).toBe('idle')
    expect(store.diffFiles).toHaveLength(0)
  })

  it('surfaces transport rejection as a typed error', async () => {
    getDiff.mockRejectedValue(new Error('Disconnected'))
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(getDiff).toHaveBeenCalledTimes(1)
    expect(store.diffLoadState).toBe('error')
    expect(store.diffError).toEqual({ code: 'ipc', message: 'Disconnected' })
  })

  it.each([
    { ...diffFile, status: 'unknown' },
    { ...diffFile, hunks: [{ header: 'bad' }] },
  ])('rejects malformed diff DTOs: %j', async (invalidFile) => {
    getDiff.mockResolvedValue({ status: 'ok', data: [invalidFile] })
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    await store.loadDiff()
    expect(getDiff).toHaveBeenCalledTimes(1)
    expect(store.diffLoadState).toBe('error')
    expect(store.diffError?.code).toBe('validation')
  })

  it('rejects a comparison without a repository', async () => {
    const store = useRepositoryStore()
    await store.loadDiff()
    expect(store.diffLoadState).toBe('error')
    expect(store.diffError?.message).toBe(DIFF_COPY.noRepository)
    expect(getDiff).not.toHaveBeenCalled()
  })

  it('rejects blank commit SHA inputs without invoking IPC', async () => {
    const store = useRepositoryStore()
    store.repoPath = '/repo'
    store.setDiffTarget({ kind: 'treeToTree', old_sha: ' ', new_sha: 'new' })
    await store.loadDiff()
    expect(store.diffLoadState).toBe('error')
    expect(store.diffError?.message).toBe(DIFF_COPY.invalidTarget)
    expect(getDiff).not.toHaveBeenCalled()
  })
})
