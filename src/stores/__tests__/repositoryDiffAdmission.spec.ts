import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises } from '@vue/test-utils'

import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { summaries } from '@/stores/__tests__/lazyDiffFixtures'
import { useRepositoryStore } from '@/stores/repository'
import type { DiffFile, DiffFileSummary, IpcError, Result } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ listDiffFiles: vi.fn(), getDiffFile: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

function deferred<T>() {
  let resolve!: (value: T) => void
  let reject!: (reason: Error) => void
  const promise = new Promise<T>((accept, refuse) => { resolve = accept; reject = refuse })
  return { promise, resolve, reject }
}

function body(path: string): DiffFile { return { ...diffFile, oldPath: path, newPath: path } }
const paths = ['first.ts', 'second.ts', 'third.ts']
const files = paths.map(body)

function ready(tab = 'owner') {
  const store = useRepositoryStore()
  store.registerTab(tab)
  store.$patch({ repoPath: '/repo', loadState: 'ready', diffFileSummaries: summaries(files), diffLoadState: 'ready', commitGraph: [childCommit, rootCommit] })
  return store
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries(files) })
  commands.getDiffFile.mockImplementation(async (_repo: string, _target: unknown, path: string) => ({ status: 'ok', data: body(path) }))
})

describe('repository diff read admission', () => {
  it('sends only the active and latest of forty rapid file selections to native IPC', async () => {
    const store = ready()
    const first = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(first.promise)
    const active = store.selectDiffPath(paths[0]!)
    const intents = Array.from({ length: 40 }, (_, index) => paths[index % paths.length]!)
    expect(new Set(intents).size).toBe(3)
    const selections = intents.map(path => store.selectDiffPath(path))
    expect(commands.getDiffFile).toHaveBeenCalledTimes(1)
    await Promise.all(selections.slice(0, -1))
    first.resolve({ status: 'ok', data: files[0]! })
    await Promise.all([active, ...selections])
    expect(commands.getDiffFile).toHaveBeenCalledTimes(2)
    expect(store.workingDiffPath).toBe(intents[39])
    expect(store.diffFiles).toEqual([body(intents[39]!)])
    expect(store.diffLoadState).toBe('ready')
    expect(store.diffError).toBeNull()
  })

  it('publishes active hydration before admitting one coalesced refresh burst', async () => {
    const store = ready()
    const first = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(first.promise)
    const active = store.selectDiffPath(paths[1]!)
    const generation = store.diffGeneration
    const fileGeneration = store.diffFileGeneration
    const published: DiffFile[][] = []
    commands.listDiffFiles.mockImplementation(async () => {
      published.push([...store.diffFiles])
      return { status: 'ok', data: summaries(files) }
    })
    const refreshes = Array.from({ length: 12 }, () => store.loadDiff(true))
    expect(refreshes).toHaveLength(12)
    expect(store.diffGeneration).toBe(generation)
    expect(store.diffFileGeneration).toBe(fileGeneration)
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
    first.resolve({ status: 'ok', data: files[1]! })
    await Promise.all([active, ...refreshes])
    expect(published).toEqual([[files[1]!]])
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    expect(commands.getDiffFile).toHaveBeenCalledTimes(2)
    expect(store.diffFiles).toEqual([files[1]!])
    expect(store.diffLoadState).toBe('ready')
  })

  it('prioritizes the newest file intent before a queued refresh and preserves that path', async () => {
    const store = ready()
    const first = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(first.promise)
    const active = store.selectDiffPath(paths[0]!)
    const refresh = store.loadDiff(true)
    const middle = store.selectDiffPath(paths[1]!)
    const latest = store.selectDiffPath(paths[0]!)
    await middle
    first.resolve({ status: 'ok', data: files[0]! })
    await Promise.all([active, latest, refresh])
    expect(commands.getDiffFile.mock.calls.map(call => call[2])).toEqual([paths[0], paths[0], paths[0]])
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    expect(store.diffFiles).toEqual([files[0]!])
    expect(store.diffLoadState).toBe('ready')
  })

  it('skips pending file and refresh work after resetting the comparison', async () => {
    const store = ready()
    const first = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(first.promise)
    const active = store.selectDiffPath(paths[0]!)
    const selected = store.selectDiffPath(paths[1]!)
    const refresh = store.loadDiff(true)
    store.resetDiff()
    first.resolve({ status: 'ok', data: files[0]! })
    await Promise.all([active, selected, refresh])
    expect(commands.getDiffFile).toHaveBeenCalledTimes(1)
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
    expect(store.diffLoadState).toBe('idle')
    expect(store.diffFiles).toEqual([])
  })

  it('isolates closed and recreated tab lifetimes even when repository and generations repeat', async () => {
    const store = ready()
    const first = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(first.promise)
    const oldOwner = store.diffReadOwner.working
    const active = store.selectDiffPath(paths[0]!)
    const selected = store.selectDiffPath(paths[1]!)
    store.discardTab('owner')
    ready()
    expect(store.diffReadOwner.working).not.toBe(oldOwner)
    await store.selectDiffPath(paths[2]!)
    first.resolve({ status: 'ok', data: files[0]! })
    await Promise.all([active, selected])
    expect(commands.getDiffFile).toHaveBeenCalledTimes(2)
    expect(store.diffFiles).toEqual([files[2]!])
    expect(store.diffLoadState).toBe('ready')
  })

  it('releases a failed native read for the latest selection and retains explicit retry behavior', async () => {
    const store = ready()
    const first = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(first.promise)
    const active = store.selectDiffPath(paths[0]!)
    const selected = store.selectDiffPath(paths[1]!)
    first.reject(new Error('obsolete failure'))
    await Promise.all([active, selected])
    expect(store.diffFiles).toEqual([files[1]!])
    expect(store.diffError).toBeNull()
    commands.getDiffFile.mockRejectedValueOnce(new Error('current failure'))
    await store.selectDiffPath(paths[2]!)
    expect(store.diffLoadState).toBe('error')
    expect(store.diffError?.message).toContain('current failure')
    await store.selectDiffPath(paths[2]!)
    expect(store.diffLoadState).toBe('ready')
    expect(store.diffFiles).toEqual([files[2]!])
  })

  it('keeps history, working reads and other tabs independently usable', async () => {
    const store = ready()
    const first = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(first.promise)
    const working = store.selectDiffPath(paths[0]!)
    await store.selectCommit(childCommit.sha)
    expect(store.commitDiffLoadState).toBe('ready')
    expect(store.commitDiffFiles).toEqual([files[0]!])
    store.registerTab('other')
    store.activateTab('other')
    store.$patch({ repoPath: '/other', loadState: 'ready', diffFileSummaries: summaries(files) })
    await store.selectDiffPath(paths[2]!)
    first.resolve({ status: 'ok', data: files[0]! })
    await working
    expect(store.diffFiles).toEqual([files[2]!])
    expect(store.tabStates.owner?.diffFiles).toEqual([files[0]!])
    expect(commands.getDiffFile).toHaveBeenCalledTimes(3)
  })

  it('coalesces history selections and completes the newest list followed by its file without deadlock', async () => {
    const store = ready()
    const first = deferred<Result<DiffFileSummary[], IpcError>>()
    commands.listDiffFiles.mockReturnValueOnce(first.promise)
    const active = store.selectCommit(childCommit.sha)
    const middle = store.selectCommit(rootCommit.sha)
    const latest = store.selectCommit(childCommit.sha)
    await middle
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    first.resolve({ status: 'ok', data: summaries(files) })
    await Promise.all([active, latest])
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(2)
    expect(commands.getDiffFile).toHaveBeenCalledTimes(1)
    expect(store.selectedSha).toBe(childCommit.sha)
    expect(store.commitDiffLoadState).toBe('ready')
    expect(store.commitDiffFiles).toEqual([files[0]!])
  })

  it('adopts a newer file chosen during a list without dispatching its superseded queued hydration', async () => {
    const store = ready()
    const first = deferred<Result<DiffFileSummary[], IpcError>>()
    commands.listDiffFiles.mockReturnValueOnce(first.promise)
    const refresh = store.loadDiff(true)
    const selected = store.selectDiffPath(paths[2]!)
    first.resolve({ status: 'ok', data: summaries(files) })
    await Promise.all([refresh, selected])
    await flushPromises()
    expect(commands.getDiffFile).toHaveBeenCalledExactlyOnceWith('/repo', { kind: 'workdirToIndex' }, paths[2])
    expect(store.diffFiles).toEqual([files[2]!])
    expect(store.diffLoadState).toBe('ready')
  })
})
