import { graphData } from '@/tests/support/graphData'
import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useRepositoryStore } from '@/stores/repository'
import type { CommitNode, RemoteEntry } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listRemotes: vi.fn(), getCommitGraph: vi.fn(), listBranches: vi.fn(),
  getRepositoryStatus: vi.fn(), getCommitIndexStatus: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const repoPath = '/repo'
const otherRepoPath = '/other-repo'
const graph: CommitNode[] = []
const origin: RemoteEntry = { name: 'origin', sanitizedUrl: 'https://github.com/exploshot/next-git-gui.git' }
const otherOrigin: RemoteEntry = { name: 'origin', sanitizedUrl: 'https://github.com/exploshot/next-git-gui-other.git' }

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  commands.listRemotes.mockResolvedValue({ status: 'ok', data: [origin] })
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData(graph) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: null, headSha: null, detached: false, entries: [] } })
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: null })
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
    await vi.waitFor(() => expect(commands.listRemotes).toHaveBeenCalledWith(repoPath))
    expect(store.remoteEntries).toEqual([])
  })
})
