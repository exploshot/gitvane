import { defineStore } from 'pinia'

import { fetchBranches, fetchCommitGraph, fetchRepositoryStatus } from '@/composables/useRepository'
import type { BranchRef, CommitNode, IpcError, RepositoryStatus } from '@/types/generated/bindings'

export type RepositoryLoadState = 'idle' | 'loading' | 'ready' | 'error'

interface RepositoryStoreState {
  repoPath: string | null
  loadState: RepositoryLoadState
  error: IpcError | null
  commitGraph: CommitNode[]
  branches: BranchRef[]
  status: RepositoryStatus | null
}

function isCommitNodeArray(value: unknown): value is CommitNode[] {
  return Array.isArray(value)
}

function isBranchRefArray(value: unknown): value is BranchRef[] {
  return Array.isArray(value)
}

export const useRepositoryStore = defineStore('repository', {
  state: (): RepositoryStoreState => ({
    repoPath: null,
    loadState: 'idle',
    error: null,
    commitGraph: [],
    branches: [],
    status: null,
  }),
  getters: {
    branchNamesBySha(state): Map<string, string[]> {
      const grouped = new Map<string, string[]>()
      state.branches.forEach((branch) => {
        const names = grouped.get(branch.targetSha) ?? []
        names.push(branch.name)
        grouped.set(branch.targetSha, names)
      })
      return grouped
    },
  },
  actions: {
    async loadRepository(repoPath: string): Promise<void> {
      this.repoPath = repoPath
      this.loadState = 'loading'
      this.error = null

      const [graphResult, branchesResult, statusResult] = await Promise.all([
        fetchCommitGraph(repoPath),
        fetchBranches(repoPath),
        fetchRepositoryStatus(repoPath),
      ])

      if (graphResult.status === 'error') {
        this.loadState = 'error'
        this.error = graphResult.error
        return
      }
      if (branchesResult.status === 'error') {
        this.loadState = 'error'
        this.error = branchesResult.error
        return
      }
      if (statusResult.status === 'error') {
        this.loadState = 'error'
        this.error = statusResult.error
        return
      }
      if (!isCommitNodeArray(graphResult.data) || !isBranchRefArray(branchesResult.data)) {
        this.loadState = 'error'
        this.error = { code: 'validation', message: 'IPC response shape did not match the expected DTO' }
        return
      }

      this.commitGraph = graphResult.data
      this.branches = branchesResult.data
      this.status = statusResult.data
      this.loadState = 'ready'
    },
  },
})
