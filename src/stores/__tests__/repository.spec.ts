import { graphData } from '@/tests/support/graphData'
import { clearGraphPins, seedGraphPin } from '@/composables/graphPin'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { BranchRef, CommitNode, IpcError, RepositoryStatus } from '@/types/generated/bindings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'

const issueJobSequence = vi.hoisted(() => vi.fn())
vi.mock('@/types/generated/bindings', async (importOriginal) => {
  const original = await importOriginal<typeof import('@/types/generated/bindings')>()
  return { ...original, commands: { ...original.commands, issueJobSequence } }
})

const { fetchCommitGraph, fetchBranches, fetchRepositoryStatus, fetchRepositoryChangeTokenSeed } = vi.hoisted(() => ({
  fetchCommitGraph: vi.fn(),
  fetchBranches: vi.fn(),
  fetchRepositoryStatus: vi.fn(),
  fetchRepositoryChangeTokenSeed: vi.fn(),
}))

vi.mock('@/composables/useRepository', () => ({
  fetchCommitGraph,
  fetchBranches,
  fetchRepositoryStatus,
  fetchRepositoryChangeTokenSeed,
}))

const { useRepositoryStore } = await import('@/stores/repository')

function makeCommit(sha: string): CommitNode {
  return {
    sha,
    parents: [],
    author: { name: 'Author', email: 'author@example.com', timestamp: 0, offsetMinutes: 0 },
    committer: { name: 'Author', email: 'author@example.com', timestamp: 0, offsetMinutes: 0 },
    summary: sha,
    body: null,
  }
}

function makeBranch(name: string, targetSha: string): BranchRef {
  return { name, fullName: `refs/heads/${name}`, kind: 'localBranch', remoteName: null, targetSha, isHead: false, upstream: null, ahead: 0, behind: 0 }
}

const emptyStatus: RepositoryStatus = { head: 'main', headSha: null, detached: false, entries: [] }

const TOKEN = 'a'.repeat(40)

const TEST_TAB_ID = 'repository-test-tab'
let jobSequence = 0

beforeEach(() => {
  jobSequence = 0
  issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  clearGraphPins()
  setActivePinia(createPinia())
  useRepositoryStore().registerTab(TEST_TAB_ID)
  fetchCommitGraph.mockReset()
  fetchBranches.mockReset()
  fetchRepositoryStatus.mockReset()
  fetchRepositoryChangeTokenSeed.mockReset().mockResolvedValue(TOKEN)
})

describe('useRepositoryStore', () => {
  it('publishes one submodule navigation failure from the repository action', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/repo'
    const failure: IpcError = { code: 'worktree', message: 'Submodule is unavailable' }
    const open = vi.fn().mockResolvedValue(failure)

    expect(await repository.openSubmoduleWithNavigation('/repo', '/repo/vendor/module', open)).toEqual(failure)

    expect(open).toHaveBeenCalledOnce()
    const published = useMessagesStore().items.filter(item => item.text === failure.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('ignores a submodule navigation failure after changing repository tabs', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/repo'
    let finishOpen: ((failure: IpcError) => void) | undefined
    const open = vi.fn().mockReturnValue(new Promise<IpcError>(resolve => { finishOpen = resolve }))
    const navigation = repository.openSubmoduleWithNavigation('/repo', '/repo/vendor/module', open)
    repository.registerTab('another-repository-tab')
    repository.activateTab('another-repository-tab')
    if (finishOpen === undefined) throw new Error('Missing submodule navigation completion')
    finishOpen({ code: 'worktree', message: 'Submodule is unavailable' })
    await navigation

    expect(open).toHaveBeenCalledOnce()
    expect(useMessagesStore().items.filter(item => item.text === 'Submodule is unavailable')).toHaveLength(0)
  })

  it('registers and settles one repository load task for the full request', async () => {
    let finishGraph!: (value: { status: 'ok'; data: ReturnType<typeof graphData> }) => void
    fetchCommitGraph.mockReturnValue(new Promise(done => { finishGraph = done }))
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })
    const store = useRepositoryStore()
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    const load = store.loadRepository('/repo')
    expect(begin.mock.calls.filter(([start]) => start.kind === 'repository-load')).toHaveLength(1)
    const task = tasks.tasks.find(item => item.kind === 'repository-load')
    expect(task?.repoPath).toBe('/repo')
    await vi.waitFor(() => expect(fetchCommitGraph).toHaveBeenCalledTimes(1))
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(true)
    finishGraph({ status: 'ok', data: graphData([makeCommit('c1')]) })
    await load
    expect(settle.mock.calls.filter(([id]) => id === task?.id)).toHaveLength(1)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
  })

  it('abandons a superseded repository load task while its request is still pending', async () => {
    let finishOldSeed!: (value: string | null) => void
    fetchRepositoryChangeTokenSeed.mockReturnValueOnce(new Promise(resolve => { finishOldSeed = resolve }))
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([makeCommit('new')]) })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })
    const store = useRepositoryStore()
    const tasks = useBackgroundTasksStore()
    const abandon = vi.spyOn(tasks, 'abandon')
    const oldLoad = store.loadRepository('/old')
    const oldTask = tasks.tasks.find(task => task.kind === 'repository-load')
    expect(oldTask).toBeDefined()

    const newLoad = store.loadRepository('/new')
    const activeLoads = tasks.tasks.filter(task => task.kind === 'repository-load')
    expect(abandon).toHaveBeenCalledWith(oldTask?.id)
    expect(activeLoads).toHaveLength(1)
    expect(activeLoads[0]?.id).not.toBe(oldTask?.id)
    expect(activeLoads[0]?.repoPath).toBe('/new')
    const pending = store.pendingRepositoryLoad(TEST_TAB_ID)
    expect(pending).not.toBeNull()
    await expect(pending).resolves.toEqual({ status: 'ready' })

    await expect(newLoad).resolves.toEqual({ status: 'ready' })
    finishOldSeed(TOKEN)
    await expect(oldLoad).resolves.toEqual({ status: 'unavailable', error: null })
  })

  it('reports the replacement result when the same tab reloads the same repository', async () => {
    let finishOldGraph!: (value: { status: 'ok'; data: ReturnType<typeof graphData> }) => void
    fetchCommitGraph.mockReturnValueOnce(new Promise(done => { finishOldGraph = done }))
      .mockResolvedValue({ status: 'ok', data: graphData([makeCommit('new')]) })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })
    const store = useRepositoryStore()
    const oldLoad = store.loadRepository('/repo')
    await vi.waitFor(() => expect(fetchCommitGraph).toHaveBeenCalledTimes(1))
    const replacement = store.loadRepository('/repo', TEST_TAB_ID, true)
    await expect(replacement).resolves.toEqual({ status: 'ready' })
    finishOldGraph({ status: 'ok', data: graphData([makeCommit('old')]) })
    await expect(oldLoad).resolves.toEqual({ status: 'ready' })
    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
  })

  it('returns typed unavailable when no repository tab is open', async () => {
    const store = useRepositoryStore()
    store.discardTab(TEST_TAB_ID)

    await expect(store.loadRepository('/missing')).resolves.toEqual({ status: 'unavailable', error: null })
    expect(fetchRepositoryChangeTokenSeed).not.toHaveBeenCalled()
  })

  it('passes a non-first pinned branch commit on load', async () => {
    const pinnedSha = 'a'.repeat(40)
    const commits = [makeCommit('b'.repeat(40)), makeCommit(pinnedSha)]
    const branch = makeBranch('pinned', pinnedSha)
    seedGraphPin('/repo', branch.fullName)
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: graphData(commits) })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [branch] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })
    await useRepositoryStore().loadRepository('/repo')
    expect(fetchCommitGraph).toHaveBeenCalledWith('/repo', pinnedSha)
  })

  it('populates commit graph, branches and status on success', async () => {
    const commits = [makeCommit('c2'), makeCommit('c1')]
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: graphData(commits) })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', 'c2')] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })

    const store = useRepositoryStore()
    await store.loadRepository('/repo')

    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.commitGraph.length).toBeGreaterThan(0)
    expect(store.commitGraph).toEqual(commits)
    expect(store.loadChangeToken).toBe(TOKEN)
    expect(fetchRepositoryChangeTokenSeed).toHaveBeenCalledWith('/repo')
    const refs = store.refsBySha.get('c2')
    expect(refs).toHaveLength(1)
    expect(refs?.map((branch) => branch.name)).toEqual(['main'])
  })

  it('completes the load unseeded when the change token cannot be observed', async () => {
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([makeCommit('c1')]) })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })
    fetchRepositoryChangeTokenSeed.mockResolvedValue(null)

    const store = useRepositoryStore()
    await store.loadRepository('/repo')

    expect(store.loadState).toBe('ready')
    expect(store.loadChangeToken).toBeNull()
  })

  it('starts repository reads without waiting for the change token seed and ignores a superseded seed', async () => {
    let resolveSeedA!: (value: string | null) => void
    const seedA = new Promise<string | null>((resolve) => { resolveSeedA = resolve })
    fetchRepositoryChangeTokenSeed.mockReturnValueOnce(seedA)
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([makeCommit('b-commit')]) })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })

    const store = useRepositoryStore()
    const loadA = store.loadRepository('/repo-a')
    await vi.waitFor(() => expect(fetchRepositoryChangeTokenSeed).toHaveBeenCalledWith('/repo-a'))
    await vi.waitFor(() => expect(fetchCommitGraph).toHaveBeenCalledWith('/repo-a', null))

    const loadB = store.loadRepository('/repo-b')
    await loadB

    expect(fetchCommitGraph).toHaveBeenCalledWith('/repo-b', null)
    expect(store.repoPath).toBe('/repo-b')

    await loadA
    resolveSeedA(TOKEN)
    await Promise.resolve()

    expect(store.repoPath).toBe('/repo-b')
    expect(store.loadState).toBe('ready')
    expect(store.loadChangeToken).toBe(TOKEN)
  })

  it.each(['success', 'graph error', 'branches error', 'status error', 'invalid data', 'rejection'] as const)(
    'keeps repository B when superseded repository A completes with %s',
    async (outcome) => {
      let resolveSlow!: (value: unknown) => void
      let rejectSlow!: (reason: Error) => void
      const slowGraph = new Promise<unknown>((resolve, reject) => {
        resolveSlow = resolve
        rejectSlow = reject
      })
      const commitsB = [makeCommit('b-commit')]
      const branchesB = [makeBranch('b-branch', 'b-commit')]
      const statusB: RepositoryStatus = {
        head: 'b-branch', headSha: 'b-commit', detached: false, entries: [],
      }
      const staleError = { status: 'error', error: { code: 'repo', message: 'A failed' } }
      fetchCommitGraph.mockReturnValueOnce(slowGraph)
        .mockResolvedValueOnce({ status: 'ok', data: graphData(commitsB) })
      fetchBranches.mockResolvedValueOnce(outcome === 'branches error'
        ? staleError : { status: 'ok', data: [makeBranch('a-branch', 'a-commit')] })
        .mockResolvedValueOnce({ status: 'ok', data: branchesB })
      fetchRepositoryStatus.mockResolvedValueOnce(outcome === 'status error'
        ? staleError : { status: 'ok', data: emptyStatus })
        .mockResolvedValueOnce({ status: 'ok', data: statusB })

      const store = useRepositoryStore()
      const loadA = store.loadRepository('/repo-a')
      await Promise.resolve()
      await store.loadRepository('/repo-b')

      expect(fetchCommitGraph).toHaveBeenCalledWith('/repo-a', null)
      expect(fetchCommitGraph).toHaveBeenCalledWith('/repo-b', null)
      expect(store.repoPath).toBe('/repo-b')
      expect(store.loadState).toBe('ready')
      expect(store.error).toBeNull()
      expect(store.commitGraph.length).toBeGreaterThan(0)
      expect(store.commitGraph).toEqual(commitsB)
      expect(store.branches.length).toBeGreaterThan(0)
      expect(store.branches).toEqual(branchesB)
      expect(store.status).toEqual(statusB)

      if (outcome === 'rejection') {
        rejectSlow(new Error('A disconnected'))
      } else {
        resolveSlow(outcome === 'graph error' ? staleError : {
          status: 'ok', data: outcome === 'invalid data' ? null : graphData([makeCommit('a-commit')]),
        })
      }
      await loadA

      expect(store.repoPath).toBe('/repo-b')
      expect(store.loadState).toBe('ready')
      expect(store.error).toBeNull()
      expect(store.commitGraph.length).toBeGreaterThan(0)
      expect(store.commitGraph).toEqual(commitsB)
      expect(store.branches.length).toBeGreaterThan(0)
      expect(store.branches).toEqual(branchesB)
      expect(store.status).toEqual(statusB)
    },
  )

  it('renders an explicit empty state for a repository with no commits', async () => {
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([]) })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })

    const store = useRepositoryStore()
    await store.loadRepository('/repo')

    expect(store.loadState).toBe('ready')
    expect(fetchCommitGraph).toHaveBeenCalledTimes(1)
    expect(store.commitGraph).toEqual([])
  })

  it('surfaces a typed IPC error without throwing', async () => {
    fetchCommitGraph.mockResolvedValue({ status: 'error', error: { code: 'repo', message: 'not a git repository' } })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })

    const store = useRepositoryStore()
    await store.loadRepository('/bad-path')

    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.graphLoadError).toEqual({ code: 'repo', message: 'not a git repository' })
    expect(fetchCommitGraph).toHaveBeenCalledTimes(1)
    expect(store.commitGraph).toEqual([])
  })

  it('surfaces rejected IPC invocations as typed errors', async () => {
    fetchCommitGraph.mockRejectedValue(new Error('backend disconnected'))
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })

    const store = useRepositoryStore()
    await store.loadRepository('/repo')

    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.graphLoadError).toEqual({ code: 'ipc', message: 'backend disconnected' })
  })
})
