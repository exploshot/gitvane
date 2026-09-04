import { defineStore } from 'pinia'

import { fetchBranches, fetchCommitGraph, fetchRepositoryStatus } from '@/composables/useRepository'
import type { BranchRef, CommitNode, IpcError, RepositoryStatus, Result } from '@/types/generated/bindings'

export type RepositoryLoadState = 'idle' | 'loading' | 'ready' | 'error'

interface RepositoryStoreState {
  repoPath: string | null
  loadState: RepositoryLoadState
  error: IpcError | null
  commitGraph: CommitNode[]
  branches: BranchRef[]
  status: RepositoryStatus | null
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null
}

function isCommitNode(value: unknown): value is CommitNode {
  return isRecord(value) && typeof value.sha === 'string' && Array.isArray(value.parents)
}

function isBranchRef(value: unknown): value is BranchRef {
  return isRecord(value) && typeof value.name === 'string' && typeof value.targetSha === 'string'
}

function isRepositoryStatus(value: unknown): value is RepositoryStatus {
  return (
    isRecord(value) &&
    (typeof value.head === 'string' || value.head === null) &&
    typeof value.detached === 'boolean' &&
    Array.isArray(value.entries)
  )
}

function isCommitNodeArray(value: unknown): value is CommitNode[] {
  return Array.isArray(value) && value.every(isCommitNode)
}

function isBranchRefArray(value: unknown): value is BranchRef[] {
  return Array.isArray(value) && value.every(isBranchRef)
}

function rejectedIpcError(reason: unknown): IpcError {
  if (reason instanceof Error) {
    return { code: 'ipc', message: reason.message }
  }
  return { code: 'ipc', message: 'IPC invocation failed' }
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
      this.commitGraph = []
      this.branches = []
      this.status = null

      let graphResult: Result<CommitNode[], IpcError>
      let branchesResult: Result<BranchRef[], IpcError>
      let statusResult: Result<RepositoryStatus, IpcError>

      try {
        [graphResult, branchesResult, statusResult] = await Promise.all([
          fetchCommitGraph(repoPath),
          fetchBranches(repoPath),
          fetchRepositoryStatus(repoPath),
        ])
      } catch (reason: unknown) {
        this.loadState = 'error'
        this.error = rejectedIpcError(reason)
        return
      }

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
      if (
        !isCommitNodeArray(graphResult.data) ||
        !isBranchRefArray(branchesResult.data) ||
        !isRepositoryStatus(statusResult.data)
      ) {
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
