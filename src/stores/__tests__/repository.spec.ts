import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { BranchRef, CommitNode, RepositoryStatus } from '@/types/generated/bindings'

const { fetchCommitGraph, fetchBranches, fetchRepositoryStatus } = vi.hoisted(() => ({
  fetchCommitGraph: vi.fn(),
  fetchBranches: vi.fn(),
  fetchRepositoryStatus: vi.fn(),
}))

vi.mock('@/composables/useRepository', () => ({
  fetchCommitGraph,
  fetchBranches,
  fetchRepositoryStatus,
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
  return { name, fullName: `refs/heads/${name}`, kind: 'localBranch', targetSha, isHead: false, upstream: null, ahead: 0, behind: 0 }
}

const emptyStatus: RepositoryStatus = { head: 'main', headSha: null, detached: false, entries: [] }

beforeEach(() => {
  setActivePinia(createPinia())
  fetchCommitGraph.mockReset()
  fetchBranches.mockReset()
  fetchRepositoryStatus.mockReset()
})

describe('useRepositoryStore', () => {
  it('populates commit graph, branches and status on success', async () => {
    const commits = [makeCommit('c2'), makeCommit('c1')]
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: commits })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', 'c2')] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })

    const store = useRepositoryStore()
    await store.loadRepository('/repo')

    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.commitGraph.length).toBeGreaterThan(0)
    expect(store.commitGraph).toEqual(commits)
    const refs = store.refsBySha.get('c2')
    expect(refs).toHaveLength(1)
    expect(refs?.map((branch) => branch.name)).toEqual(['main'])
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
        .mockResolvedValueOnce({ status: 'ok', data: commitsB })
      fetchBranches.mockResolvedValueOnce(outcome === 'branches error'
        ? staleError : { status: 'ok', data: [makeBranch('a-branch', 'a-commit')] })
        .mockResolvedValueOnce({ status: 'ok', data: branchesB })
      fetchRepositoryStatus.mockResolvedValueOnce(outcome === 'status error'
        ? staleError : { status: 'ok', data: emptyStatus })
        .mockResolvedValueOnce({ status: 'ok', data: statusB })

      const store = useRepositoryStore()
      const loadA = store.loadRepository('/repo-a')
      await store.loadRepository('/repo-b')

      expect(fetchCommitGraph).toHaveBeenCalledWith('/repo-a')
      expect(fetchCommitGraph).toHaveBeenCalledWith('/repo-b')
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
          status: 'ok', data: outcome === 'invalid data' ? null : [makeCommit('a-commit')],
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
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: [] })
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

    expect(store.loadState).toBe('error')
    expect(store.error).toEqual({ code: 'repo', message: 'not a git repository' })
    expect(fetchCommitGraph).toHaveBeenCalledTimes(1)
    expect(store.commitGraph).toEqual([])
  })

  it('surfaces rejected IPC invocations as typed errors', async () => {
    fetchCommitGraph.mockRejectedValue(new Error('backend disconnected'))
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })

    const store = useRepositoryStore()
    await store.loadRepository('/repo')

    expect(store.loadState).toBe('error')
    expect(store.error).toEqual({ code: 'ipc', message: 'backend disconnected' })
  })
})
