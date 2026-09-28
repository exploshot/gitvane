import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { emptyFileStagingBatch } from '@/constants/staging'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'

const FIRST_REPO = '/repos/staging-owner'
const SECOND_REPO = '/repos/staging-other'
const PATHS = ['first.ts', 'shared.ts']

function tabs() {
  const store = useRepositoryStore()
  const workspace = useWorkspaceStore()
  const first = workspace.openRepositoryTab(FIRST_REPO)
  store.$patch({ repoPath: FIRST_REPO, loadState: 'ready' })
  const second = workspace.openRepositoryTab(SECOND_REPO)
  store.$patch({ repoPath: SECOND_REPO, loadState: 'ready' })
  workspace.activateTab(first)
  expect(workspace.tabs).toHaveLength(2)
  return { store, workspace, first, second }
}

function deferred() {
  let complete: (value: boolean) => void = () => { throw new Error('Deferred result unavailable') }
  const result = new Promise<boolean>(resolve => { complete = resolve })
  return { result, complete }
}

beforeEach(() => setActivePinia(createPinia()))
afterEach(() => vi.restoreAllMocks())

describe('repository staging batches', () => {
  it.each(['stage', 'unstage'] as const)('keeps %s mutations and progress on the originating tab across a switch', async verb => {
    const { store, workspace, first, second } = tabs()
    const pending = deferred()
    const mutate = vi.spyOn(store, 'mutateFile').mockResolvedValue(true)
    mutate.mockReturnValueOnce(pending.result)
    const batch = store.mutateFiles([...PATHS, PATHS[0]], verb)
    expect(store.stagingBatch.progress?.total).toBe(2)
    workspace.activateTab(second)

    expect(store.stagingBatch).toEqual(emptyFileStagingBatch())
    expect(store.resolveTab(first)?.state.stagingBatch.pending).toBe(true)
    pending.complete(true)
    await batch

    expect(mutate.mock.calls).toEqual(PATHS.map(path => [path, verb, first]))
    expect(workspace.activeTabId).toBe(second)
    expect(store.stagingBatch).toEqual(emptyFileStagingBatch())
    expect(store.resolveTab(first)?.state.stagingBatch).toEqual(emptyFileStagingBatch())
  })

  it('stops remaining files when the owner closes', async () => {
    const { store, workspace, first, second } = tabs()
    const pending = deferred()
    const mutate = vi.spyOn(store, 'mutateFile').mockReturnValue(pending.result)
    const batch = store.mutateFiles(PATHS, 'stage')
    workspace.closeTab(first)
    pending.complete(true)
    await batch

    expect(mutate).toHaveBeenCalledTimes(1)
    expect(mutate).toHaveBeenCalledWith(PATHS[0], 'stage', first)
    expect(workspace.activeTabId).toBe(second)
    expect(store.stagingBatch).toEqual(emptyFileStagingBatch())
  })

  it('stops an old batch after its repository reload generation changes', async () => {
    const { store, first } = tabs()
    const pending = deferred()
    const mutate = vi.spyOn(store, 'mutateFile').mockReturnValue(pending.result)
    const batch = store.mutateFiles(PATHS, 'stage')
    store.loadGeneration += 1
    store.stagingBatch = emptyFileStagingBatch()
    pending.complete(true)
    await batch

    expect(mutate).toHaveBeenCalledTimes(1)
    expect(mutate).toHaveBeenCalledWith(PATHS[0], 'stage', first)
    expect(store.stagingBatch).toEqual(emptyFileStagingBatch())
  })

  it('ignores a competing batch for the same owner', async () => {
    const { store } = tabs()
    const pending = deferred()
    const mutate = vi.spyOn(store, 'mutateFile').mockReturnValue(pending.result)
    const batch = store.mutateFiles([PATHS[0]], 'stage')
    await store.mutateFiles([PATHS[1]], 'unstage')
    expect(mutate).toHaveBeenCalledTimes(1)
    pending.complete(true)
    await batch
  })

  it('stops on failure and leaves the error on the owner while another tab is active', async () => {
    const { store, workspace, first, second } = tabs()
    const pending = deferred()
    const mutate = vi.spyOn(store, 'mutateFile').mockReturnValue(pending.result)
    const batch = store.mutateFiles(PATHS, 'stage')
    workspace.activateTab(second)
    const owner = store.resolveTab(first)
    if (owner === null) throw new Error('Owner missing')
    owner.state.stagingError = { code: 'git', message: 'Index locked' }
    pending.complete(false)
    await batch

    expect(mutate).toHaveBeenCalledTimes(1)
    expect(owner.state.stagingBatch).toEqual({ pending: false, progress: null, failures: [{ path: PATHS[0], message: 'Index locked' }] })
    expect(store.stagingBatch).toEqual(emptyFileStagingBatch())
  })

  it('reports rejected mutations and stops the remaining files', async () => {
    const { store } = tabs()
    const mutate = vi.spyOn(store, 'mutateFile').mockRejectedValue(new Error('Transport unavailable'))
    await store.mutateFiles(PATHS, 'unstage')
    expect(mutate).toHaveBeenCalledTimes(1)
    expect(store.stagingBatch).toEqual({ pending: false, progress: null, failures: [{ path: PATHS[0], message: 'Transport unavailable' }] })
  })
})
