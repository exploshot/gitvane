import { defineStore } from 'pinia'

import { commands } from '@/types/generated/bindings'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { isWorktreeList, isWorktreeState, worktreeError } from '@/composables/useWorktrees'
import type { WorktreeConfirmation, WorktreeRow } from '@/composables/useWorktrees'

import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { SHELL_COPY } from '@/constants/copy'

import { fetchBranches, fetchCommitGraph, fetchRepositoryStatus } from '@/composables/useRepository'
import type { BranchRef, CommitNode, IpcError, RepositoryStatus, Result } from '@/types/generated/bindings'

export type RepositoryLoadState = 'idle' | 'loading' | 'ready' | 'error'

interface RepositoryStoreState {
  worktreeGeneration: number
  worktreeRows: WorktreeRow[]
  worktreeLoadState: RepositoryLoadState
  worktreeError: IpcError | null
  worktreeMutationPending: boolean
  worktreeConfirmation: WorktreeConfirmation | null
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
    worktreeGeneration: 0,
    worktreeRows: [],
    worktreeLoadState: 'idle',
    worktreeError: null,
    worktreeMutationPending: false,
    worktreeConfirmation: null,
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
    resetWorktrees(): void {
      ++this.worktreeGeneration
      this.worktreeRows = []
      this.worktreeLoadState = 'idle'
      this.worktreeError = null
      this.worktreeMutationPending = false
      this.worktreeConfirmation = null
    },
    async loadWorktrees(): Promise<void> {
      if (this.worktreeMutationPending) return
      const repoPath = this.repoPath
      const generation = ++this.worktreeGeneration
      this.worktreeConfirmation = null
      this.worktreeError = null
      if (repoPath === null) {
        this.resetWorktrees()
        return
      }
      this.worktreeLoadState = 'loading'
      try {
        const result = await commands.listWorktrees(repoPath)
        if (generation !== this.worktreeGeneration || repoPath !== this.repoPath) return
        if (result.status === 'error') {
          this.worktreeError = result.error
          this.worktreeLoadState = 'error'
          return
        }
        if (!isWorktreeList(result.data)) {
          this.worktreeError = { code: 'validation', message: WORKTREE_COPY.invalid }
          this.worktreeLoadState = 'error'
          return
        }
        const rows = await Promise.all(result.data.map(async (worktree): Promise<WorktreeRow> => {
          try {
            const state = await commands.getWorktreeState(repoPath, worktree.path)
            if (state.status === 'error') return { worktree, state: null, error: state.error }
            if (!isWorktreeState(state.data) || state.data.worktree.path !== worktree.path) {
              return { worktree, state: null, error: { code: 'validation', message: WORKTREE_COPY.invalid } }
            }
            return { worktree, state: state.data, error: null }
          } catch (reason: unknown) {
            return { worktree, state: null, error: worktreeError(reason) }
          }
        }))
        if (generation !== this.worktreeGeneration || repoPath !== this.repoPath) return
        this.worktreeRows = rows
        this.worktreeLoadState = 'ready'
      } catch (reason: unknown) {
        if (generation !== this.worktreeGeneration || repoPath !== this.repoPath) return
        this.worktreeError = worktreeError(reason)
        this.worktreeLoadState = 'error'
      }
    },
    requestWorktreeRemoval(path: string): void {
      if (this.worktreeMutationPending || this.worktreeLoadState !== 'ready') return
      const row = this.worktreeRows.find((item) => item.worktree.path === path)
      this.worktreeConfirmation = null
      if (this.repoPath === null || row === undefined || row.state === null) {
        this.worktreeError = { code: 'validation', message: WORKTREE_COPY.missing }
        return
      }
      if (row.state.isCurrent || row.worktree.locked || row.state.worktree.locked) {
        this.worktreeError = { code: 'validation', message: WORKTREE_COPY.protected }
        return
      }
      this.worktreeError = null
      this.worktreeConfirmation = {
        kind: 'remove', repoPath: this.repoPath, paths: [path], generation: this.worktreeGeneration,
      }
    },
    requestWorktreePrune(): void {
      if (this.worktreeMutationPending || this.worktreeLoadState !== 'ready') return
      const paths = this.worktreeRows.filter((row) => row.worktree.prunable).map((row) => row.worktree.path)
      if (this.repoPath === null || paths.length === 0) {
        this.worktreeError = { code: 'validation', message: WORKTREE_COPY.missing }
        return
      }
      this.worktreeError = null
      this.worktreeConfirmation = {
        kind: 'prune', repoPath: this.repoPath, paths, generation: this.worktreeGeneration,
      }
    },
    cancelWorktreeConfirmation(): void {
      this.worktreeConfirmation = null
    },
    async confirmWorktreeMutation(): Promise<boolean> {
      const confirmation = this.worktreeConfirmation
      if (confirmation === null || confirmation.repoPath !== this.repoPath
        || confirmation.generation !== this.worktreeGeneration) {
        this.worktreeError = { code: 'validation', message: WORKTREE_COPY.stale }
        return false
      }
      if (confirmation.kind === 'remove') {
        const [path] = confirmation.paths
        if (path === undefined) {
          this.worktreeError = { code: 'validation', message: WORKTREE_COPY.missing }
          return false
        }
        this.requestWorktreeRemoval(path)
        if (this.worktreeConfirmation === null) return false
        return this.mutateWorktree(() => commands.removeWorktree(confirmation.repoPath, path), isWorktreeState)
      }
      return this.mutateWorktree(() => commands.pruneWorktrees(confirmation.repoPath), isWorktreeList)
    },
    async addWorktree(name: string, path: string, branch: string): Promise<boolean> {
      if (name.trim().length === 0 || path.trim().length === 0 || branch.trim().length === 0) {
        this.worktreeError = { code: 'validation', message: WORKTREE_COPY.required }
        return false
      }
      const repoPath = this.repoPath
      if (repoPath === null) {
        this.worktreeError = { code: 'validation', message: WORKTREE_COPY.noRepository }
        return false
      }
      return this.mutateWorktree(() => commands.addWorktree(repoPath, name, path, branch), isWorktreeState)
    },
    async mutateWorktree(
      operation: () => Promise<Result<unknown, IpcError>>,
      valid: (data: unknown) => boolean,
    ): Promise<boolean> {
      if (this.worktreeMutationPending) return false
      const repoPath = this.repoPath
      const generation = ++this.worktreeGeneration
      this.worktreeMutationPending = true
      this.worktreeConfirmation = null
      this.worktreeError = null
      try {
        const result = await operation()
        if (generation !== this.worktreeGeneration || repoPath !== this.repoPath) return false
        if (result.status === 'error') {
          this.worktreeError = result.error
          return false
        }
        if (!valid(result.data)) {
          this.worktreeError = { code: 'validation', message: WORKTREE_COPY.invalid }
          return false
        }
        this.worktreeMutationPending = false
        await this.loadWorktrees()
        return generation + 1 === this.worktreeGeneration && repoPath === this.repoPath
          && this.worktreeLoadState === 'ready'
      } catch (reason: unknown) {
        if (generation !== this.worktreeGeneration || repoPath !== this.repoPath) return false
        this.worktreeError = worktreeError(reason)
        return false
      } finally {
        if (generation === this.worktreeGeneration && repoPath === this.repoPath) {
          this.worktreeMutationPending = false
        }
      }
    },
    async loadRepository(repoPath: string): Promise<void> {
      this.resetWorktrees()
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
