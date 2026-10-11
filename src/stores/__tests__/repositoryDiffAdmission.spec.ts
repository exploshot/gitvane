import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { flushPromises } from '@vue/test-utils'

import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { summaries } from '@/stores/__tests__/lazyDiffFixtures'
import { useRepositoryStore } from '@/stores/repository'
import type { DiffFile, IpcError, Result } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ listDiffFiles: vi.fn(), getDiffFile: vi.fn(), cancelJob: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>(accept => { resolve = accept })
  return { promise, resolve }
}

function body(path: string): DiffFile { return { ...diffFile, oldPath: path, newPath: path } }
const paths = ['first.ts', 'second.ts']
const files = paths.map(body)

function ready() {
  const store = useRepositoryStore()
  store.registerTab('owner')
  store.$patch({ repoPath: '/repo', loadState: 'ready', diffFileSummaries: summaries(files), diffLoadState: 'ready' })
  return store
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: {} })
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries(files) })
  commands.getDiffFile.mockImplementation(async (_repo: string, _target: unknown, path: string) => ({ status: 'ok', data: body(path) }))
})

describe('repository diff read supersession', () => {
  it('starts file B immediately and cancels a slow file A read', async () => {
    const store = ready()
    const first = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(first.promise)
    const readingA = store.selectDiffPath(paths[0]!)
    await flushPromises()
    expect(commands.getDiffFile).toHaveBeenCalledTimes(1)
    const firstJob = commands.getDiffFile.mock.calls[0]![3]
    const readingB = store.selectDiffPath(paths[1]!)
    await flushPromises()
    expect(commands.getDiffFile).toHaveBeenCalledTimes(2)
    expect(commands.cancelJob).toHaveBeenCalledWith({ job: firstJob, reason: 'requestedByUser' })
    await Promise.all([readingA, readingB])
    expect(store.workingDiffPath).toBe(paths[1])
    expect(store.diffFiles).toEqual([files[1]!])
    expect(store.diffLoadState).toBe('ready')
    first.resolve({ status: 'ok', data: files[0]! })
    await flushPromises()
    expect(store.diffFiles).toEqual([files[1]!])
  })

  it('keeps file reads from separate tabs independent', async () => {
    const store = ready()
    const first = deferred<Result<DiffFile, IpcError>>()
    commands.getDiffFile.mockReturnValueOnce(first.promise)
    const readingA = store.selectDiffPath(paths[0]!)
    await flushPromises()
    store.registerTab('other')
    store.activateTab('other')
    store.$patch({ repoPath: '/other', loadState: 'ready', diffFileSummaries: summaries(files), diffLoadState: 'ready' })
    await store.selectDiffPath(paths[1]!)
    expect(commands.getDiffFile).toHaveBeenCalledTimes(2)
    expect(commands.cancelJob).not.toHaveBeenCalled()
    first.resolve({ status: 'ok', data: files[0]! })
    await readingA
    expect(store.diffFiles).toEqual([files[1]!])
    expect(store.tabStates.owner?.diffFiles).toEqual([files[0]!])
  })
})
