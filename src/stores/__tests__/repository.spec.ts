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
    expect(commits.length).toBeGreaterThanOrEqual(2)
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: commits })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', 'c2')] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })

    const store = useRepositoryStore()
    await store.loadRepository('/repo')

    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.commitGraph).toHaveLength(2)
    expect(store.branchNamesBySha.get('c2')).toEqual(['main'])
  })

  it('renders an explicit empty state for a repository with no commits', async () => {
    fetchCommitGraph.mockResolvedValue({ status: 'ok', data: [] })
    fetchBranches.mockResolvedValue({ status: 'ok', data: [] })
    fetchRepositoryStatus.mockResolvedValue({ status: 'ok', data: emptyStatus })

    const store = useRepositoryStore()
    await store.loadRepository('/repo')

    expect(store.loadState).toBe('ready')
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
