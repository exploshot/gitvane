import { defineStore } from 'pinia'

import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { isDiffFileArray } from '@/composables/useDiffValidation'
import { DIFF_COPY } from '@/constants/diff'
import { SHELL_COPY } from '@/constants/copy'

import { fetchBranches, fetchCommitGraph, fetchDiff, fetchRepositoryStatus } from '@/composables/useRepository'
import type { BranchRef, CommitNode, DiffFile, DiffTarget, IpcError, RepositoryStatus, Result } from '@/types/generated/bindings'

export type RepositoryLoadState = 'idle' | 'loading' | 'ready' | 'error'

interface RepositoryStoreState {
  diffGeneration: number
  diffTarget: DiffTarget
  diffFiles: DiffFile[]
  diffLoadState: RepositoryLoadState
  diffError: IpcError | null
  loadGeneration: number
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
  return (
    isRecord(value) &&
    typeof value.name === 'string' &&
    typeof value.targetSha === 'string' &&
    typeof value.isHead === 'boolean' &&
    typeof value.ahead === 'number' &&
    Number.isSafeInteger(value.ahead) &&
    value.ahead >= 0 &&
    typeof value.behind === 'number' &&
    Number.isSafeInteger(value.behind) &&
    value.behind >= 0
  )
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
  return { code: 'ipc', message: SHELL_COPY.ipcFailed }
}

export const useRepositoryStore = defineStore('repository', {
  state: (): RepositoryStoreState => ({
    diffGeneration: 0,
    diffTarget: { kind: 'workdirToIndex' },
    diffFiles: [],
    diffLoadState: 'idle',
    diffError: null,
    loadGeneration: 0,
    repoPath: null,
    loadState: 'idle',
    error: null,
    commitGraph: [],
    branches: [],
    status: null,
  }),
  getters: {
    currentBranch(state): BranchRef | undefined {
      return state.branches.find((branch) => branch.isHead === true)
    },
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
    resetDiff(): void {
      ++this.diffGeneration
      this.diffFiles = []
      this.diffError = null
      this.diffLoadState = 'idle'
    },
    setDiffTarget(target: DiffTarget): void {
      this.resetDiff()
      this.diffTarget = { ...target }
    },
    async loadDiff(): Promise<void> {
      const generation = ++this.diffGeneration
      const repoPath = this.repoPath
      const target = { ...this.diffTarget }
      this.diffFiles = []
      this.diffError = null
      this.diffLoadState = 'loading'
      if (repoPath === null || (target.kind === 'treeToTree' && (!target.old_sha.trim() || !target.new_sha.trim()))) {
        this.diffLoadState = 'error'
        this.diffError = { code: 'validation', message: repoPath === null ? DIFF_COPY.noRepository : DIFF_COPY.invalidTarget }
        return
      }
      try {
        const result = await fetchDiff(repoPath, target)
        if (generation !== this.diffGeneration) return
        if (result.status === 'error') {
          this.diffLoadState = 'error'
          this.diffError = result.error
          return
        }
        if (!isDiffFileArray(result.data)) {
          this.diffLoadState = 'error'
          this.diffError = { code: 'validation', message: SHELL_COPY.invalidDto }
          return
        }
        this.diffFiles = result.data
        this.diffLoadState = 'ready'
      } catch (reason: unknown) {
        if (generation !== this.diffGeneration) return
        this.diffLoadState = 'error'
        this.diffError = rejectedIpcError(reason)
      }
    },
    async loadRepository(repoPath: string): Promise<void> {
      this.resetDiff()
      const generation = ++this.loadGeneration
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
        if (generation !== this.loadGeneration) return
        this.loadState = 'error'
        this.error = rejectedIpcError(reason)
        return
      }

      if (generation !== this.loadGeneration) return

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
        this.error = { code: 'validation', message: SHELL_COPY.invalidDto }
        return
      }

      this.commitGraph = graphResult.data
      this.branches = branchesResult.data
      this.status = statusResult.data
      this.loadState = 'ready'
      useRecentRepositories().recordRepository(repoPath)
    },
  },
})
