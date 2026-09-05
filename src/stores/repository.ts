import { SWITCHER_COPY } from '@/constants/repositorySwitchers'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { STAGING_COPY, stagingKey } from '@/constants/staging'
import type { DiscardConfirmation, StagingVerb } from '@/constants/staging'
import { defineStore } from 'pinia'
import { markRaw } from 'vue'

import { commands } from '@/types/generated/bindings'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { isWorktreeList, isWorktreeState, worktreeError } from '@/composables/useWorktrees'
import type { WorktreeConfirmation, WorktreeRow } from '@/composables/useWorktrees'

import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { validateDiffFiles } from '@/composables/useDiffValidation'
import { DIFF_COPY } from '@/constants/diff'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'

import { fetchBranches, fetchCommitGraph, fetchDiff, fetchRepositoryStatus } from '@/composables/useRepository'
import { diffFilePath } from '@/composables/useDiffStats'
import { remoteNameOf } from '@/composables/useRefTone'
import { FIRST_PARENT_INDEX, NO_STASHES, PATH_SEPARATOR_PATTERN } from '@/constants/repositoryView'
import type { BranchRef, CommitNode, DiffFile, DiffTarget, IpcError, RepositoryStatus, Result } from '@/types/generated/bindings'

export type RepositoryLoadState = 'idle' | 'loading' | 'ready' | 'error'

const repositoryRefreshes = new WeakMap<object, { repoPath: string; loadGeneration: number; refreshGeneration: number; promise: Promise<boolean> }>()

interface RepositoryStoreState {
  branchCheckoutPending: boolean
  branchCheckoutError: IpcError | null
  refreshState: RepositoryLoadState
  refreshError: IpcError | null
  refreshGeneration: number
  refreshRevision: number
  stagingPending: Record<string, boolean>
  stagingError: IpcError | null
  discardConfirmation: DiscardConfirmation | null
  statusGeneration: number
  worktreeGeneration: number
  worktreeRows: WorktreeRow[]
  worktreeLoadState: RepositoryLoadState
  worktreeError: IpcError | null
  worktreeMutationPending: boolean
  worktreeConfirmation: WorktreeConfirmation | null
  diffGeneration: number
  diffTarget: DiffTarget
  diffFiles: DiffFile[]
  diffLoadState: RepositoryLoadState
  diffError: IpcError | null
  selectedSha: string | null
  selectedPath: string | null
  commitDiffGeneration: number
  commitDiffFiles: DiffFile[]
  commitDiffLoadState: RepositoryLoadState
  commitDiffError: IpcError | null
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

function isRefreshStatus(value: unknown): value is RepositoryStatus {
  return isRepositoryStatus(value) && (value.headSha === null || typeof value.headSha === 'string')
    && value.entries.every((entry: unknown) => isRecord(entry) && typeof entry.path === 'string'
      && (entry.origPath === null || typeof entry.origPath === 'string')
      && typeof entry.indexStatus === 'string' && Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.indexStatus)
      && typeof entry.worktreeStatus === 'string' && Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.worktreeStatus))
}

function isRefreshGraph(value: unknown): value is CommitNode[] {
  const signature = (item: unknown) => isRecord(item) && typeof item.name === 'string' && typeof item.email === 'string'
    && typeof item.timestamp === 'number' && Number.isFinite(item.timestamp)
    && typeof item.offsetMinutes === 'number' && Number.isFinite(item.offsetMinutes)
  return isCommitNodeArray(value) && value.every(commit => commit.parents.every(parent => typeof parent === 'string')
    && signature(commit.author) && signature(commit.committer) && typeof commit.summary === 'string'
    && (commit.body === null || typeof commit.body === 'string'))
}

function isRefreshBranches(value: unknown): value is BranchRef[] {
  return isBranchRefArray(value) && value.every(branch => typeof branch.fullName === 'string'
    && (branch.upstream === null || typeof branch.upstream === 'string')
    && (branch.kind === 'localBranch' || branch.kind === 'remoteBranch' || branch.kind === 'tag'))
}

function sameMetadata(previous: unknown, next: unknown): boolean {
  return JSON.stringify(previous) === JSON.stringify(next)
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
    branchCheckoutPending: false,
    branchCheckoutError: null,
    refreshState: 'idle',
    refreshError: null,
    refreshGeneration: 0,
    refreshRevision: 0,
    stagingPending: {},
    stagingError: null,
    discardConfirmation: null,
    statusGeneration: 0,
    worktreeGeneration: 0,
    worktreeRows: [],
    worktreeLoadState: 'idle',
    worktreeError: null,
    worktreeMutationPending: false,
    worktreeConfirmation: null,
    diffGeneration: 0,
    diffTarget: { kind: 'workdirToIndex' },
    diffFiles: [],
    diffLoadState: 'idle',
    diffError: null,
    selectedSha: null,
    selectedPath: null,
    commitDiffGeneration: 0,
    commitDiffFiles: [],
    commitDiffLoadState: 'idle',
    commitDiffError: null,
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
    refsBySha(state): Map<string, BranchRef[]> {
      const grouped = new Map<string, BranchRef[]>()
      state.branches.forEach((branch) => {
        const refs = grouped.get(branch.targetSha) ?? []
        refs.push(branch)
        grouped.set(branch.targetSha, refs)
      })
      return grouped
    },
    localBranches(state): BranchRef[] {
      return state.branches.filter((branch) => branch.kind === 'localBranch')
    },
    remoteBranches(state): BranchRef[] {
      return state.branches.filter((branch) => branch.kind === 'remoteBranch')
    },
    tags(state): BranchRef[] {
      return state.branches.filter((branch) => branch.kind === 'tag')
    },
    remoteNames(): string[] {
      return [...new Set(this.remoteBranches.flatMap((branch) => {
        const remote = remoteNameOf(branch)
        return remote === null ? [] : [remote]
      }))]
    },
    stashes(): readonly string[] {
      return NO_STASHES
    },
    repositoryName(state): string | null {
      if (state.repoPath === null) return null
      const segments = state.repoPath.split(PATH_SEPARATOR_PATTERN).filter((segment) => segment.length > 0)
      return segments.at(-1) ?? null
    },
    selectedCommit(state): CommitNode | undefined {
      return state.commitGraph.find((commit) => commit.sha === state.selectedSha)
    },
    selectedParentSha(): string | null {
      return this.selectedCommit?.parents[FIRST_PARENT_INDEX] ?? null
    },
    selectedDiffFile(state): DiffFile | undefined {
      return state.commitDiffFiles.find((file) => diffFilePath(file) === state.selectedPath)
    },
  },
  actions: {
    async checkoutBranch(target: string): Promise<boolean> {
      if (this.branchCheckoutPending || this.loadState !== 'ready' || this.worktreeMutationPending
        || Object.values(this.stagingPending).some(Boolean)) return false
      const repoPath = this.repoPath
      const generation = this.loadGeneration
      const branch = this.localBranches.find(item => item.fullName === target)
      if (repoPath === null || branch === undefined) {
        this.branchCheckoutError = { code: 'validation', message: SWITCHER_COPY.invalid }
        return false
      }
      if (branch.isHead) return true
      this.cancelRepositoryRefresh()
      this.branchCheckoutPending = true
      this.branchCheckoutError = null
      try {
        const result = await commands.checkoutBranch(repoPath, { target })
        if (generation !== this.loadGeneration || repoPath !== this.repoPath) return false
        if (result.status === 'error') { this.branchCheckoutError = result.error; return false }
        if (result.data.refusalReason === 'dirtyWorktree') {
          this.branchCheckoutError = { code: 'git', message: SWITCHER_COPY.dirty }
          return false
        }
        if (result.data.refusalReason !== null || result.data.branchName !== branch.name
          || typeof result.data.headOid !== 'string' || !/^[a-f0-9]{40}$/i.test(result.data.headOid)) {
          this.branchCheckoutError = { code: 'validation', message: SHELL_COPY.invalidDto }
          return false
        }
        const reloadGeneration = this.loadGeneration + 1
        await this.loadRepository(repoPath)
        if (repoPath !== this.repoPath || this.loadGeneration !== reloadGeneration) return false
        if (this.loadState !== 'ready') {
          this.branchCheckoutError = { code: 'ipc', message: SWITCHER_COPY.refreshFailed }
          return false
        }
        await this.loadWorktrees()
        if (repoPath !== this.repoPath || this.loadGeneration !== reloadGeneration) return false
        if (this.worktreeLoadState !== 'ready') {
          this.branchCheckoutError = { code: 'ipc', message: SWITCHER_COPY.worktreeRefreshFailed }
          return false
        }
        if (this.currentBranch?.fullName !== target) {
          this.branchCheckoutError = { code: 'git', message: SWITCHER_COPY.changedDuringReload }
          return false
        }
        return true
      } catch (reason: unknown) {
        if (generation === this.loadGeneration && repoPath === this.repoPath) this.branchCheckoutError = rejectedIpcError(reason)
        return false
      } finally { this.branchCheckoutPending = false }
    },
    cancelRepositoryRefresh(): void {
      ++this.refreshGeneration
      if (this.refreshState === 'loading') this.refreshState = 'idle'
    },
    refreshRepository(): Promise<boolean> {
      const repoPath = this.repoPath
      const loadGeneration = this.loadGeneration
      if (repoPath === null || this.loadState !== 'ready' || this.branchCheckoutPending || this.worktreeMutationPending
        || Object.values(this.stagingPending).some(Boolean)) return Promise.resolve(false)
      const pending = repositoryRefreshes.get(this)
      if (pending?.repoPath === repoPath && pending.loadGeneration === loadGeneration
        && pending.refreshGeneration === this.refreshGeneration) return pending.promise
      const generation = ++this.refreshGeneration
      const statusGeneration = this.statusGeneration
      const worktreeGeneration = this.worktreeGeneration
      const current = () => generation === this.refreshGeneration && repoPath === this.repoPath
        && loadGeneration === this.loadGeneration && this.loadState === 'ready'
        && statusGeneration === this.statusGeneration && worktreeGeneration === this.worktreeGeneration
        && !this.branchCheckoutPending && !this.worktreeMutationPending && !Object.values(this.stagingPending).some(Boolean)
      this.refreshState = 'loading'
      this.refreshError = null
      const promise = (async (): Promise<boolean> => {
        try {
          const [graph, branches, status, worktrees] = await Promise.all([
            fetchCommitGraph(repoPath), fetchBranches(repoPath), fetchRepositoryStatus(repoPath), commands.listWorktrees(repoPath),
          ])
          if (!current()) return false
          if (graph.status === 'error') { this.refreshError = graph.error; this.refreshState = 'error'; return false }
          if (branches.status === 'error') { this.refreshError = branches.error; this.refreshState = 'error'; return false }
          if (status.status === 'error') { this.refreshError = status.error; this.refreshState = 'error'; return false }
          if (worktrees.status === 'error') { this.refreshError = worktrees.error; this.refreshState = 'error'; return false }
          if (!isRefreshGraph(graph.data) || !isRefreshBranches(branches.data) || !isRefreshStatus(status.data)
            || !isWorktreeList(worktrees.data)) {
            this.refreshError = { code: 'validation', message: SHELL_COPY.invalidDto }
            this.refreshState = 'error'
            return false
          }
          const rows = await Promise.all(worktrees.data.map(async (worktree): Promise<WorktreeRow> => {
            try {
              const result = await commands.getWorktreeState(repoPath, worktree.path)
              if (result.status === 'error') return { worktree, state: null, error: result.error }
              if (!isWorktreeState(result.data) || result.data.worktree.path !== worktree.path) {
                return { worktree, state: null, error: { code: 'validation', message: WORKTREE_COPY.invalid } }
              }
              return { worktree, state: result.data, error: null }
            } catch (reason: unknown) {
              return { worktree, state: null, error: worktreeError(reason) }
            }
          }))
          if (!current()) return false
          const sameGraph = this.commitGraph.length === graph.data.length
            && this.commitGraph.every((commit, index) => commit.sha === graph.data[index]!.sha)
          const sameBranches = sameMetadata(this.branches, branches.data)
          const sameStatus = sameMetadata(this.status, status.data)
          const sameWorktrees = sameMetadata(this.worktreeRows, rows)
          if (!sameGraph) this.commitGraph = graph.data
          if (!sameBranches) this.branches = branches.data
          if (!sameStatus) this.status = status.data
          if (!sameWorktrees) this.worktreeRows = rows
          this.worktreeLoadState = 'ready'
          this.worktreeError = null
          ++this.worktreeGeneration
          ++this.statusGeneration
          this.worktreeConfirmation = null
          this.discardConfirmation = null
          if (this.selectedSha !== null && !graph.data.some(commit => commit.sha === this.selectedSha)) {
            this.selectedSha = null
            this.resetCommitDiff()
            this.commitDiffLoadState = 'error'
            this.commitDiffError = { code: 'validation', message: REPOSITORY_COPY.unknownCommit }
          }
          this.refreshState = 'ready'
          ++this.refreshRevision
          return true
        } catch (reason: unknown) {
          if (!current()) return false
          this.refreshError = rejectedIpcError(reason)
          this.refreshState = 'error'
          return false
        } finally {
          if (generation === this.refreshGeneration && this.refreshState === 'loading') this.refreshState = 'idle'
        }
      })()
      repositoryRefreshes.set(this, { repoPath, loadGeneration, refreshGeneration: generation, promise })
      void promise.then(() => {
        if (repositoryRefreshes.get(this)?.promise === promise) repositoryRefreshes.delete(this)
      })
      return promise
    },
    async mutateStaging(key: string, operation: () => Promise<Result<unknown, IpcError>>): Promise<void> {
      if (this.branchCheckoutPending || this.stagingPending[key]) return
      this.cancelRepositoryRefresh()
      const repoPath = this.repoPath
      const generation = this.loadGeneration
      if (repoPath === null) {
        this.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        return
      }
      this.stagingPending[key] = true
      this.stagingError = null
      try {
        const result = await operation()
        if (generation !== this.loadGeneration || repoPath !== this.repoPath) return
        if (result.status === 'error') {
          this.stagingError = result.error
          return
        }
        await Promise.all([this.refreshStagingStatus(), this.loadDiff()])
      } catch (reason: unknown) {
        if (generation !== this.loadGeneration || repoPath !== this.repoPath) return
        if (isRecord(reason) && typeof reason.code === 'string' && isIpcErrorCode(reason.code)
          && typeof reason.message === 'string') {
          this.stagingError = { code: reason.code, message: reason.message }
        } else {
          this.stagingError = { code: 'ipc', message: reason instanceof Error ? reason.message : STAGING_COPY.failed }
        }
      } finally {
        if (generation === this.loadGeneration && repoPath === this.repoPath) delete this.stagingPending[key]
      }
    },
    async refreshStagingStatus(): Promise<void> {
      const repoPath = this.repoPath
      const generation = ++this.statusGeneration
      const repositoryGeneration = this.loadGeneration
      if (repoPath === null) return
      try {
        const result = await fetchRepositoryStatus(repoPath)
        if (generation !== this.statusGeneration || repositoryGeneration !== this.loadGeneration) return
        if (result.status === 'error') {
          this.stagingError = result.error
        } else if (!isRepositoryStatus(result.data)) {
          this.stagingError = { code: 'validation', message: SHELL_COPY.invalidDto }
        } else {
          this.status = result.data
        }
      } catch (reason: unknown) {
        if (generation !== this.statusGeneration || repositoryGeneration !== this.loadGeneration) return
        this.stagingError = rejectedIpcError(reason)
      }
    },
    async mutateFile(path: string, verb: StagingVerb): Promise<void> {
      const repoPath = this.repoPath
      if (repoPath === null || !this.status?.entries.some((entry) => entry.path === path)) {
        this.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        return
      }
      await this.mutateStaging(stagingKey('file', path), () => verb === 'stage'
        ? commands.stageFile(repoPath, path) : commands.unstageFile(repoPath, path))
    },
    async mutateHunk(id: string, verb: StagingVerb): Promise<void> {
      const repoPath = this.repoPath
      const target = verb === 'stage' ? 'workdirToIndex' : 'indexToHead'
      if (repoPath === null || this.diffLoadState !== 'ready' || this.diffTarget.kind !== target
        || !this.diffFiles.some((file) => !file.binary && file.hunks.some((hunk) => hunk.selection?.id === id))) {
        this.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        return
      }
      await this.mutateStaging(stagingKey('hunk', id), () => verb === 'stage'
        ? commands.stageHunk(repoPath, { id }) : commands.unstageHunk(repoPath, { id }))
    },
    requestDiscard(id: string): void {
      this.discardConfirmation = null
      const file = this.diffFiles.find((item) => !item.binary && item.hunks.some((hunk) => hunk.selection?.id === id))
      const hunk = file?.hunks.find((item) => item.selection?.id === id)
      const path = file?.newPath ?? file?.oldPath
      if (this.repoPath === null || this.diffLoadState !== 'ready' || this.diffTarget.kind !== 'workdirToIndex'
        || hunk === undefined || path === null || path === undefined) {
        this.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        return
      }
      if (this.stagingPending[stagingKey('hunk', id)]) return
      this.discardConfirmation = { id, path, header: hunk.header, repoPath: this.repoPath, generation: this.diffGeneration }
    },
    cancelDiscard(): void {
      this.discardConfirmation = null
    },
    async confirmDiscard(): Promise<void> {
      const confirmation = this.discardConfirmation
      this.discardConfirmation = null
      if (confirmation === null || confirmation.repoPath !== this.repoPath
        || confirmation.generation !== this.diffGeneration || this.diffTarget.kind !== 'workdirToIndex') {
        this.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        return
      }
      await this.mutateStaging(stagingKey('hunk', confirmation.id), () => commands.discardHunk(confirmation.repoPath, { id: confirmation.id }))
    },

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
      if (this.branchCheckoutPending || this.worktreeMutationPending) return false
      this.cancelRepositoryRefresh()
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
    resetCommitDiff(): void {
      ++this.commitDiffGeneration
      this.commitDiffFiles = []
      this.commitDiffLoadState = 'idle'
      this.commitDiffError = null
      this.selectedPath = null
    },
    selectUncommitted(): void {
      this.selectedSha = null
      this.resetCommitDiff()
    },
    async selectCommit(sha: string): Promise<void> {
      if (!this.commitGraph.some((commit) => commit.sha === sha)) {
        this.resetCommitDiff()
        this.commitDiffLoadState = 'error'
        this.commitDiffError = { code: 'validation', message: REPOSITORY_COPY.unknownCommit }
        return
      }
      this.selectedSha = sha
      await this.loadCommitDiff()
    },
    selectPath(path: string): void {
      if (!this.commitDiffFiles.some((file) => diffFilePath(file) === path)) {
        this.commitDiffError = { code: 'validation', message: REPOSITORY_COPY.unknownFile }
        return
      }
      this.commitDiffError = null
      this.selectedPath = path
    },
    async loadCommitDiff(): Promise<void> {
      const generation = ++this.commitDiffGeneration
      const repoPath = this.repoPath
      const commit = this.selectedCommit
      this.commitDiffFiles = []
      this.commitDiffError = null
      this.selectedPath = null
      if (repoPath === null || commit === undefined) {
        this.commitDiffLoadState = 'idle'
        return
      }
      const parent = commit.parents[FIRST_PARENT_INDEX]
      if (parent === undefined) {
        this.commitDiffLoadState = 'error'
        this.commitDiffError = { code: 'validation', message: REPOSITORY_COPY.rootCommitDiff }
        return
      }
      this.commitDiffLoadState = 'loading'
      try {
        const result = await fetchDiff(repoPath, { kind: 'treeToTree', old_sha: parent, new_sha: commit.sha })
        if (generation !== this.commitDiffGeneration) return
        if (result.status === 'error') {
          this.commitDiffLoadState = 'error'
          this.commitDiffError = result.error
          return
        }
        const valid = await validateDiffFiles(result.data, () => generation === this.commitDiffGeneration)
        if (generation !== this.commitDiffGeneration) return
        if (!valid) {
          this.commitDiffLoadState = 'error'
          this.commitDiffError = { code: 'validation', message: SHELL_COPY.invalidDto }
          return
        }
        this.commitDiffFiles = markRaw(result.data)
        const [first] = result.data
        this.selectedPath = first === undefined ? null : diffFilePath(first)
        this.commitDiffLoadState = 'ready'
      } catch (reason: unknown) {
        if (generation !== this.commitDiffGeneration) return
        this.commitDiffLoadState = 'error'
        this.commitDiffError = rejectedIpcError(reason)
      }
    },
    resetDiff(): void {
      this.discardConfirmation = null
      ++this.diffGeneration
      this.diffFiles = []
      this.diffError = null
      this.diffLoadState = 'idle'
    },
    setDiffTarget(target: DiffTarget): void {
      this.resetDiff()
      this.diffTarget = { ...target }
    },
    async loadDiff(preserve = false): Promise<void> {
      this.discardConfirmation = null
      const generation = ++this.diffGeneration
      const repoPath = this.repoPath
      const target = { ...this.diffTarget }
      if (!preserve) this.diffFiles = []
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
        const valid = await validateDiffFiles(result.data, () => generation === this.diffGeneration)
        if (generation !== this.diffGeneration) return
        if (!valid) {
          this.diffLoadState = 'error'
          this.diffError = { code: 'validation', message: SHELL_COPY.invalidDto }
          return
        }
        this.diffFiles = markRaw(result.data)
        this.diffLoadState = 'ready'
      } catch (reason: unknown) {
        if (generation !== this.diffGeneration) return
        this.diffLoadState = 'error'
        this.diffError = rejectedIpcError(reason)
      }
    },
    async loadRepository(repoPath: string): Promise<void> {
      this.branchCheckoutError = null
      this.cancelRepositoryRefresh()
      this.refreshState = 'idle'
      this.refreshError = null
      this.stagingPending = {}
      this.stagingError = null
      ++this.statusGeneration
      this.resetWorktrees()
      this.resetDiff()
      this.selectedSha = null
      this.resetCommitDiff()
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
