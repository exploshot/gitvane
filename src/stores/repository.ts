import { defineStore } from 'pinia'
import { markRaw, toRaw } from 'vue'

import { abandonedWait, errorMessage, ipcErrorCode, isBindingsOutOfDate, isJobSuperseded, isNonFailureOperation, isSchedulerSaturated, isTransientBusy, refChangeRecaptureDelayMs, refChangeRecaptureExhausted, retryTransientRead, toIpcError } from '@/utils/ipcError'
import { isRetryableTransient, TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import { resolveGraphRefEntry } from '@/composables/useGraphRefMenu'
import type { GraphRefRequest, GraphRefWorktree } from '@/composables/useGraphRefMenu'
import { GRAPH_REF_MENU_COPY } from '@/constants/graphRefMenu'
import { isRecord } from '@/composables/validation'
import { commitDiffTarget, workingListScope } from '@/composables/useDiffTarget'
import { graphPinFor } from '@/composables/graphPin'
import { graphSeedFilterFor } from '@/composables/graphSeedFilter'
import { GRAPH_SEED_FILTER } from '@/constants/graphSeedFilter'
import { isOpaqueRemoteRepositoryUri } from '@/constants/remoteConnect'
import { localBranchNameOf, localFullNameOf } from '@/composables/useBranchTargets'
import { SWITCHER_COPY } from '@/constants/repositorySwitchers'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { isWorkingFileSave } from '@/composables/useWorkingFileEditor'
import { emptyFileStagingBatch, STAGING_COPY, STALE_HUNK_REASON, stagingKey } from '@/constants/staging'
import { copyHunkLines, validHunkLines } from '@/constants/lineSelection'
import type { HunkLineSelection } from '@/types/generated/bindings'
import { applyWithStaleRefresh, resolveRefreshedHunk } from '@/utils/staleHunk'
import type { RefreshedHunk, StaleHunkSource } from '@/utils/staleHunk'
import type { DiscardConfirmation, FileStagingBatch, StagingVerb } from '@/constants/staging'
import { commands, commandsForOwner, setIpcFailureObserver } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { AGENT_LEASE_COPY } from '@/constants/agentWorktreeLease'
import { BRANCH_HEALTH_COPY } from '@/constants/branchHealth'
import { REPOSITORY_GRANTS_COPY, REPOSITORY_GRANTS_MESSAGE_IDENTITY } from '@/constants/repositoryGrants'
import { SUBMODULE_COPY } from '@/constants/submodules'
import { useMessagesStore } from '@/stores/messages'
import { isAgentWorktreeLeaseList, isMergeCleanupError, isWorktreeList, isWorktreePruneResult, isWorktreeState, worktreeCleanupAttention, worktreeError, worktreePruneAttention } from '@/composables/useWorktrees'
import type { WorktreeConfirmation, WorktreeRow } from '@/composables/useWorktrees'

import { useRecentRepositories } from '@/stores/recentRepositories'
import { useSettingsStore } from '@/stores/settings'
import { useStacksStore } from '@/stores/stacks'
import { isDiffFileSummaryArray } from '@/composables/useDiffFileStats'
import { validateDiffFiles } from '@/composables/useDiffValidation'
import { DIFF_COPY } from '@/constants/diff'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import type { WorkingListScope } from '@/constants/repositoryWorkbench'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { REPOSITORY_STATUS_COPY, isConflictedEntry } from '@/constants/repositoryStatus'
import { UNATTACHED_TAB_KEY } from '@/constants/workspace'
import type { TabId } from '@/stores/workspace'
import { retryAlways, TASK_ABANDONED, TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { ephemeralJobId } from '@/utils/jobId'
import { READ_LANE, REFRESH_COPY, REPOSITORY_LOSS_ERROR_CODES, REPOSITORY_REFRESH, REPOSITORY_SESSION_ERROR_CODE, REPOSITORY_SETTINGS_TASK_IDENTITY, REPOSITORY_UNAVAILABLE_ERROR_CODES, TRANSIENT_READ_RETRY, WORKTREE_MISSING_ERROR_CODES, isRepositoryChangeCode, isRepositoryChangeToken } from '@/constants/repositoryRefresh'
import type { ReadLane } from '@/constants/repositoryRefresh'
import { PULL_REFUSAL_COPY, PULL_STATUS_COPY, REPOSITORY_COMMAND_COMPLETION, REPOSITORY_COMMAND_COPY, REPOSITORY_COMMAND_LOCK, REPOSITORY_COMMAND_MESSAGE_IDENTITY, REPOSITORY_FETCH_REFSPEC } from '@/constants/repositoryCommands'
import type { RepositoryCommandCompletion } from '@/constants/repositoryCommands'
import type { BackgroundTaskId, BackgroundTaskRetry } from '@/stores/backgroundTasks'
import { activateTabSlice, registerTabSlice } from '@/stores/tabScope'

import { INDEX_COPY, INDEX_SELECTED_CACHE_LIMIT } from '@/constants/indexedHistory'
import { fetchBranches, fetchCommitGraph, fetchDiffFiles, fetchDiffFile, fetchRepositoryChangeTokenSeed, fetchRepositoryStatus } from '@/composables/useRepository'
import { diffFilePath } from '@/composables/useDiffStats'
import { remoteNameOf } from '@/composables/useRefTone'
import { repositoryDisplay } from '@/composables/useRepositoryPath'
import { FIRST_PARENT_INDEX } from '@/constants/repositoryView'
import type { AgentWorktreeLease, BranchRef, CommitGraph, CommitNode, DiffFile, DiffFileSummary, DiffTarget, FetchOutcome, GraphLayoutRow, IpcError, JobId, PullOutcome, PullPolicy, PushOutcome, RemoteEntry, RepositoryStatus, Result, Worktree, WorktreeState, WorkingFileVersion } from '@/types/generated/bindings'
import { isPushOutcome, pushWarningMessages } from '@/composables/pushWarnings'
import { isPullOutcome } from '@/composables/usePullOutcome'
import { isFetchOutcome } from '@/composables/fetchOutcome'

const STATUS_JOB_PREFIX = 'repository-status:'
const DIFF_JOB_PREFIX = 'repository-diff:'
const WORKTREE_WIP_DIFF_JOB_PREFIX = 'worktree-wip-diff:'
const STARTUP_STATUS_SETTLE_DELAY_MS = TRANSIENT_READ_RETRY.initialDelayMs
  * TRANSIENT_READ_RETRY.multiplier ** TRANSIENT_READ_RETRY.attempts

function remoteRefusalRetry(repoPath: string, error: IpcError): BackgroundTaskRetry | null {
  if (error.code !== REPOSITORY_SESSION_ERROR_CODE || !isOpaqueRemoteRepositoryUri(repoPath)) return null
  return retryAlways(() => {
    void import('@/stores/remoteConnections').then(({ useRemoteConnectionsStore }) =>
      useRemoteConnectionsStore().reconnectAndOpen(repoPath))
  })
}

function repositoryFailureRetry(repoPath: string, error: IpcError, retry: () => void): BackgroundTaskRetry {
  return remoteRefusalRetry(repoPath, error) ?? retryAlways(retry)
}

function publishDiffFailure(repoPath: string | null, target: DiffTarget, path: string | null, error: IpcError,
  retry: () => Promise<void>): void {
  if (isRepositoryChangeCode(error.code)) return
  const subject = JSON.stringify([repoPath, target, path])
  useMessagesStore().add({ key: `diff-file:${subject}`, identity: { kind: 'diff', subject },
    severity: 'error', source: DIFF_COPY.heading, text: error.message,
    failure: { kind: 'diff', code: error.code, repository: repoPath },
    action: { label: WORKBENCH_COPY.retry, identity: `diff-file:${subject}`, run: retry } },
  { toast: !isRetryableTransient(error), exhaustedTransient: isRetryableTransient(error) })
}

function resolveDiffFailure(repoPath: string | null, target: DiffTarget, path: string | null): void {
  useMessagesStore().dismissIdentity({ kind: 'diff', subject: JSON.stringify([repoPath, target, path]) },
    { kind: 'diff', repository: repoPath })
}

function publishRemoteEntriesFailure(repoPath: string, failure: IpcError, retry: () => Promise<void>): void {
  useMessagesStore().add({ key: `repository-remotes:${repoPath}`,
    identity: { kind: 'component-progress', subject: JSON.stringify([repoPath, WORKBENCH_COPY.remoteLoading]) },
    severity: 'error', source: WORKBENCH_COPY.remoteLoading, text: failure.message,
    failure: { kind: 'repository-remotes', code: failure.code, repository: repoPath },
    action: { label: REPOSITORY_COPY.retry, identity: `repository-remotes:${repoPath}`, run: retry } }, { toast: false })
}

function resolveRemoteEntriesFailure(repoPath: string): void {
  useMessagesStore().dismissIdentity({ kind: 'component-progress', subject: JSON.stringify([repoPath, WORKBENCH_COPY.remoteLoading]) },
    { kind: 'repository-remotes', repository: repoPath })
}

async function retryRefreshBusyRead<T>(read: () => Promise<Result<T, IpcError>>): Promise<Result<T, IpcError>> {
  for (let attempt = 1; ; attempt += 1) {
    try {
      const result = await read()
      if (result.status !== 'error' || !isTransientBusy(result.error)
        || attempt >= TRANSIENT_READ_RETRY.attempts) return result
    } catch (reason: unknown) {
      if (!isTransientBusy(reason) || attempt >= TRANSIENT_READ_RETRY.attempts) throw reason
    }
    await new Promise<void>(resolve => setTimeout(resolve,
      TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1)))
  }
}

async function fetchRefreshGraph(repoPath: string, pinnedSha: string | null, lane: ReadLane): Promise<Result<CommitGraph, IpcError>> {
  const seedFilter = graphSeedFilterFor(repoPath)
  const result = await retryRefreshBusyRead(() => commands.getCommitGraph(repoPath, { seedFilter, pinnedSha, lane }))
  if (JSON.stringify(seedFilter) !== JSON.stringify(graphSeedFilterFor(repoPath))) {
    return { status: 'error', error: { code: TRANSIENT_ERROR_CODE.repositoryMetadataChanged, message: GRAPH_SEED_FILTER.refreshChanged } }
  }
  return result
}

async function readRefreshChangeToken(repoPath: string): Promise<Result<string, IpcError>> {
  const result = await retryRefreshBusyRead(() => commands.getRepositoryChangeToken(repoPath))
  if (result.status === 'error') return result
  if (!isRepositoryChangeToken(result.data)) {
    return { status: 'error', error: { code: 'validation', message: REFRESH_COPY.invalid } }
  }
  return result
}

async function fetchWorktreeRows(repoPath: string, worktrees: Worktree[], lane: ReadLane = READ_LANE.interactive): Promise<Result<WorktreeRow[], IpcError>> {
  if (worktrees.length === 0) return { status: 'ok', data: [] }
  const requested = new Map(worktrees.map(worktree => [worktree.path, worktree]))
  const readFailure = async (error: IpcError): Promise<Result<WorktreeRow[], IpcError>> => {
    if (isRepositoryChangeCode(error.code) || isTransientBusy(error)) return { status: 'error', error }
    if (error.code !== REPOSITORY_SESSION_ERROR_CODE || !worktrees.some(worktree => worktree.path !== repoPath)) {
      if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) return { status: 'error', error }
      return { status: 'ok', data: worktrees.map(worktree => ({ worktree, state: null, error })) }
    }
    let rootStatus: Result<RepositoryStatus, IpcError>
    try {
      rootStatus = await retryTransientRead(() => fetchRepositoryStatus(repoPath, null, {}))
    } catch (reason: unknown) {
      rootStatus = { status: 'error', error: repositoryIpcError(reason, WORKTREE_COPY.unavailable) }
    }
    if (rootStatus.status === 'error') {
      if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(rootStatus.error.code)) return rootStatus
      return { status: 'ok', data: worktrees.map(worktree => ({ worktree, state: null, error: { code: 'worktree', message: WORKTREE_COPY.unavailable } })) }
    }
    if (!isRefreshStatus(rootStatus.data)) return { status: 'ok', data: worktrees.map(worktree => ({ worktree, state: null, error: { code: 'validation', message: WORKTREE_COPY.invalid } })) }
    const verifiedStatus = rootStatus.data
    return { status: 'ok', data: worktrees.map(worktree => worktree.path === repoPath
      ? { worktree, state: { worktree, cleanupRecovery: [], isCurrent: true, status: verifiedStatus }, error: null }
      : { worktree, state: null, error: { code: 'worktree', message: WORKTREE_COPY.unavailable } }) }
  }
  try {
    const read = () => commands.getWorktreeStates(repoPath, worktrees.map(worktree => worktree.path), lane)
    const response = await retryRefreshBusyRead(read)
    if (response.status === 'error') return readFailure(response.error)
    if (!Array.isArray(response.data) || response.data.length !== requested.size) {
      return { status: 'ok', data: worktrees.map(worktree => ({ worktree, state: null, error: { code: 'validation', message: WORKTREE_COPY.invalid } })) }
    }
    const results = new Map<string, WorktreeRow>()
    for (const item of response.data) {
      if (!isRecord(item) || typeof item.path !== 'string' || !requested.has(item.path)
        || results.has(item.path)) {
        return { status: 'ok', data: worktrees.map(worktree => ({ worktree, state: null, error: { code: 'validation', message: WORKTREE_COPY.invalid } })) }
      }
      const worktree = requested.get(item.path)!
      if (typeof item.error === 'string' && item.state === null
        && (item.unavailableReason === 'missing' || item.unavailableReason === 'invalidRepository' || item.unavailableReason === 'permissionDenied')) {
        results.set(item.path, { worktree: { ...worktree, unavailableReason: item.unavailableReason }, state: null, error: null })
      } else if (typeof item.error === 'string' && item.state === null && item.unavailableReason == null) {
        results.set(item.path, { worktree, state: null, error: { code: 'worktree', message: WORKTREE_COPY.unavailable } })
      } else if (isWorktreeState(item.state) && item.state.worktree.path === item.path && item.error === null) {
        results.set(item.path, { worktree, state: item.state, error: null })
      } else {
        results.set(item.path, { worktree, state: null, error: { code: 'validation', message: WORKTREE_COPY.invalid } })
      }
    }
    return { status: 'ok', data: worktrees.map(worktree => results.get(worktree.path)!) }
  } catch (reason: unknown) {
    const error = repositoryIpcError(reason, WORKTREE_COPY.unavailable)
    if (isRepositoryChangeCode(error.code) || isTransientBusy(error)) return { status: 'error', error }
    if (!REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) {
      return { status: 'ok', data: worktrees.map(worktree => ({ worktree, state: null, error: worktreeError(reason) })) }
    }
    return readFailure(error)
  }
}

export type RepositoryLoadState = 'idle' | 'loading' | 'ready' | 'error'
export type AutomaticRefreshTrigger = 'restart' | 'reconcile' | 'native' | 'manual' | 'focus'

export interface AutomaticRefreshRequest {
  tabId: TabId
  path: string
  trigger: AutomaticRefreshTrigger
  remote: boolean
  nativeInvalidation: boolean
  forceStackReload: boolean
  acceptedToken: string | null
  acceptedGraphContext: string | null
  requestedGraphContext: string
  current: () => boolean
  visible: () => boolean
  retry: () => void
  listenerFailed: () => boolean
}

export interface AutomaticRefreshOutcome {
  refreshSkipped: boolean
  nativeStackChecked: boolean
  resetAccepted: boolean
  acceptedToken: string | null
  rebuildWatch: boolean
  refreshGenerationBeforeRefresh: number | null
  settledBeforeCheck: RepositoryLoadState
  remoteFailure: IpcError | null
  remoteFailureKind: 'retry' | 'notificationsUnavailable' | 'sessionUnavailable' | null
}
export type RepositoryUnavailableScope = 'repository' | 'worktree' | null
export type IpcContractState = 'current' | 'bindings-out-of-date'
export type RepositoryLoadResult =
  | { status: 'ready' }
  | { status: 'unavailable'; error: IpcError | null }

function repositoryIpcError(reason: unknown, fallback: string): IpcError {
  if (isRecord(reason) && isRecord(reason.ipcError) && typeof reason.ipcError.code === 'string'
    && isIpcErrorCode(reason.ipcError.code) && typeof reason.ipcError.message === 'string') {
    return { code: reason.ipcError.code, message: reason.ipcError.message }
  }
  if (isRecord(reason) && typeof reason.code === 'string'
    && isIpcErrorCode(reason.code) && typeof reason.message === 'string') {
    return { code: reason.code, message: reason.message }
  }
  return toIpcError(reason, fallback)
}

function isRefreshTransient(reason: unknown): boolean {
  const code = ipcErrorCode(reason)
  return isRepositoryChangeCode(code) || isTransientBusy(reason)
}

async function retryRefreshRead<T>(read: () => Promise<Result<T, IpcError> | { status: 'superseded' }>,
  current: () => boolean, retryBusy: (reason: unknown) => boolean = isTransientBusy):
  Promise<Result<T, IpcError> | { status: 'superseded' }> {
  let identityAttempts = 0
  for (;;) {
    if (!current()) return { status: 'superseded' }
    try {
      const result = await read()
      if (result.status !== 'error' || !isRefreshTransient(result.error)
        || isTransientBusy(result.error) && !isRepositoryChangeCode(result.error.code) && !retryBusy(result.error)) return result
      if (isRepositoryChangeCode(result.error.code)
        && ++identityAttempts >= REPOSITORY_REFRESH.identityRetryAttempts) return result
    } catch (reason: unknown) {
      if (!isRefreshTransient(reason)
        || isTransientBusy(reason) && !isRepositoryChangeCode(ipcErrorCode(reason)) && !retryBusy(reason)) throw reason
      if (isRepositoryChangeCode(ipcErrorCode(reason))
        && ++identityAttempts >= REPOSITORY_REFRESH.identityRetryAttempts) throw reason
    }
    await new Promise<void>(resolve => setTimeout(resolve, REPOSITORY_REFRESH.watchRetryInitialMs))
  }
}

function markBindingsOutOfDate(state: RepositoryTabState, error: IpcError): boolean {
  if (!isBindingsOutOfDate(error)) return false
  transitionRepositoryUnavailable(state, error)
  return true
}

function transitionRepositoryUnavailable(state: RepositoryTabState, error: IpcError): void {
  if (state.ipcContractState === 'bindings-out-of-date') return
  if (isBindingsOutOfDate(error)) state.ipcContractState = 'bindings-out-of-date'
  state.error = error
  state.unavailableScope = 'repository'
  state.loadState = 'error'
  if (state.refreshState === 'loading') {
    state.refreshError = error
    state.refreshState = 'error'
  }
}

function failRepositoryStatus(state: RepositoryTabState, error: IpcError): void {
  state.stagingError = error
  if (state.ipcContractState === 'bindings-out-of-date' || state.unavailableScope === 'repository') return
  if (isSchedulerSaturated(error)) {
    state.error = error
    state.loadState = 'error'
    return
  }
  if (markBindingsOutOfDate(state, error)) return
  if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) {
    transitionRepositoryUnavailable(state, error)
    return
  }
  state.error = error
  state.loadState = 'error'
}

function recordWorktreeUnavailable(state: RepositoryTabState, error: IpcError): void {
  if (WORKTREE_MISSING_ERROR_CODES.has(error.code) && !REPOSITORY_LOSS_ERROR_CODES.has(error.code)) {
    state.unavailableScope = 'worktree'
  } else if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) {
    transitionRepositoryUnavailable(state, error)
  }
}

function failRepositoryRefresh(state: RepositoryTabState, error: IpcError): void {
  if (isRepositoryChangeCode(error.code) || isTransientBusy(error)) {
    state.refreshError = null
    state.refreshState = 'idle'
    return
  }
  state.refreshError = error
  state.refreshState = 'error'
  if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) transitionRepositoryUnavailable(state, error)
  else markBindingsOutOfDate(state, error)
}

function pinnedShaFor(path: string, branches: readonly BranchRef[]): string | null {
  const pinnedRef = graphPinFor(path)
  return branches.find(branch => branch.fullName === pinnedRef)?.targetSha ?? null
}

// NGG-240
export type RepositoryWatchStatusKind = 'idle' | 'starting' | 'active' | 'polling'

export interface RepositoryWatchStatus {
  kind: RepositoryWatchStatusKind
  message: string
}

function idleWatchStatus(): RepositoryWatchStatus {
  return { kind: 'idle', message: '' }
}

interface RepositoryRefreshEntry {
  repoPath: string
  loadGeneration: number
  refreshGeneration: number
  skipGraph: boolean
  task: BackgroundTaskId
  result: Promise<boolean>
}

export interface RefreshOptions {
  lane?: ReadLane
  holdsCommandLock?: boolean
  onStatusApplied?: () => void
  onTransient?: () => void
}

function stagingBlocked(state: RepositoryTabState, holdsCommandLock: boolean): boolean {
  return Object.entries(state.stagingPending)
    .some(([key, pending]) => pending && !(holdsCommandLock && key === REPOSITORY_COMMAND_LOCK))
}

const repositoryRefreshes = new WeakMap<object, Map<string, RepositoryRefreshEntry>>()
const worktreeLoads = new WeakMap<object, Map<string, Promise<Result<Worktree[], IpcError>>>>()
const worktreeLoadCompletions = new WeakMap<object, Map<TabId | null, Promise<void>>>()
const stagingStatusTasks = new WeakMap<object, Map<string, BackgroundTaskId>>()

function statusTaskEntries(store: object): Map<string, BackgroundTaskId> {
  const existing = stagingStatusTasks.get(store)
  if (existing !== undefined) return existing
  const created = new Map<string, BackgroundTaskId>()
  stagingStatusTasks.set(store, created)
  return created
}

function abandonStatusTask(store: object, key: string): void {
  const entries = statusTaskEntries(store)
  const task = entries.get(key)
  if (task === undefined) return
  useBackgroundTasksStore().abandon(task)
  entries.delete(key)
}

function worktreeLoadEntries(store: object): Map<string, Promise<Result<Worktree[], IpcError>>> {
  const existing = worktreeLoads.get(store)
  if (existing !== undefined) return existing
  const created = new Map<string, Promise<Result<Worktree[], IpcError>>>()
  worktreeLoads.set(store, created)
  return created
}

function worktreeCompletionEntries(store: object): Map<TabId | null, Promise<void>> {
  const existing = worktreeLoadCompletions.get(store)
  if (existing !== undefined) return existing
  const created = new Map<TabId | null, Promise<void>>()
  worktreeLoadCompletions.set(store, created)
  return created
}

interface RepositoryLoadEntry {
  repoPath: string
  task: BackgroundTaskId
  result: Promise<RepositoryLoadResult>
}

interface RepositoryFailurePublication {
  reportedPathFailure: boolean
  reportedStatusFailure: IpcError | null
  reportedLoadFailure: IpcError | null
}

function sameRepositoryFailure(left: IpcError | null, right: IpcError): boolean {
  return left?.code === right.code && left.message === right.message
}

function publishStagingFailure(repoPath: string | null, key: string, error: IpcError): void {
  useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath,
    subject: STAGING_COPY.staging, identityKey: key },
    error.message, null, true, error.code)
}

function resolveStagingFailure(repoPath: string | null, key: string): void {
  useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath,
    subject: STAGING_COPY.staging, identityKey: key })
}

const repositoryLoads = new WeakMap<object, Map<TabId, RepositoryLoadEntry>>()

function loadEntries(store: object): Map<TabId, RepositoryLoadEntry> {
  const existing = repositoryLoads.get(store)
  if (existing !== undefined) return existing
  const created = new Map<TabId, RepositoryLoadEntry>()
  repositoryLoads.set(store, created)
  return created
}

function refreshEntries(store: object): Map<string, RepositoryRefreshEntry> {
  const existing = repositoryRefreshes.get(store)
  if (existing !== undefined) return existing
  const created = new Map<string, RepositoryRefreshEntry>()
  repositoryRefreshes.set(store, created)
  return created
}

export interface WorktreeDraft {
  name: string
  path: string
  branch: string
}

export interface RepositoryTabState {
  historySelection: {
    repoPath: string
    loadGeneration: number
    sha: string
    path: string | null
    node: CommitNode | null
    graphScrollAnchor: { sha: string; offset: number } | null
    diffScrollTop: number
    diffScrollLeft: number
  } | null
  branchesLoaded: boolean
  remoteEntriesLoaded: boolean
  branchCheckoutPending: boolean
  branchCheckoutError: IpcError | null
  refreshState: RepositoryLoadState
  refreshError: IpcError | null
  refreshRevision: number
  graphRefreshRevision: number
  stagingPending: Record<string, boolean>
  stagingError: IpcError | null
  stagingBatch: FileStagingBatch
  discardConfirmation: DiscardConfirmation | null
  worktreeRows: WorktreeRow[]
  worktreeLoadState: RepositoryLoadState
  worktreeError: IpcError | null
  unavailableScope: RepositoryUnavailableScope
  worktreeMutationPending: boolean
  worktreeConfirmation: WorktreeConfirmation | null
  worktreeDraft: WorktreeDraft
  agentWorktreeLeases: AgentWorktreeLease[]
  agentWorktreeLeasesUnavailable: boolean
  diffFileSummaries: DiffFileSummary[]
  diffLoadedFor: WorkingListScope | null
  workingDiffPath: string | null
  commitDiffFileSummaries: DiffFileSummary[]
  diffTarget: DiffTarget
  diffFiles: DiffFile[]
  diffLoadState: RepositoryLoadState
  diffError: IpcError | null
  selectedSha: string | null
  selectedPath: string | null
  commitDiffFiles: DiffFile[]
  commitDiffLoadState: RepositoryLoadState
  commitDiffError: IpcError | null
  repoPath: string | null
  loadState: RepositoryLoadState
  ipcContractState: IpcContractState
  loadChangeToken: string | null
  error: IpcError | null
  branchLoadError: IpcError | null
  graphLoadError: IpcError | null
  commitIndexError: IpcError | null
  commitGraph: CommitNode[]
  commitGraphLayout: GraphLayoutRow[]
  indexedCommits: CommitNode[]
  branches: BranchRef[]
  remoteEntries: RemoteEntry[]
  remoteEntriesError: IpcError | null
  status: RepositoryStatus | null
  watchStatus: RepositoryWatchStatus
}

export interface RepositoryTabHandles {
  diffReadOwner: { working: symbol; workingFile: symbol; commit: symbol }
  fileReadOwners: { working: object; commit: object }
  refreshGeneration: number
  statusGeneration: number
  graphStale: boolean
  worktreeGeneration: number
  worktreeScanGeneration: number
  checkoutWorktreeListGeneration: number | null
  worktreeMutationGeneration: number
  agentWorktreeLeaseGeneration: number
  diffFileGeneration: number
  commitDiffFileGeneration: number
  pathSelectionGeneration: number
  pendingCommitPath: string | null
  diffGeneration: number
  commitDiffGeneration: number
  loadGeneration: number
  remoteEntriesGeneration: number
}

export interface RepositoryTabSlice {
  state: RepositoryTabState
  handles: RepositoryTabHandles
}

function retirePendingWorktreeReload(tab: RepositoryTabSlice): void {
  if (tab.state.worktreeLoadState !== 'loading' && tab.state.worktreeLoadState !== 'error') return
  ++tab.handles.worktreeGeneration
  tab.state.worktreeLoadState = tab.state.worktreeRows.length > 0 ? 'ready' : 'idle'
}

interface RepositoryStoreState extends RepositoryTabState, RepositoryTabHandles {
  activeTabId: TabId | null
  // NGG-150: monotonic, never reused across a tab round trip.
  activeTabEpoch: number
  tabStates: Record<TabId, RepositoryTabState>
  tabHandles: Record<TabId, RepositoryTabHandles>
}

function emptyWorktreeDraft(): WorktreeDraft {
  return { name: '', path: '', branch: '' }
}

function initialTabState(): RepositoryTabState {
  return {
    historySelection: null,
    branchesLoaded: false,
    remoteEntriesLoaded: false,
    branchCheckoutPending: false,
    branchCheckoutError: null,
    refreshState: 'idle',
    refreshError: null,
    refreshRevision: 0,
    graphRefreshRevision: 0,
    stagingPending: {},
    stagingError: null,
    stagingBatch: emptyFileStagingBatch(),
    discardConfirmation: null,
    worktreeRows: [],
    worktreeLoadState: 'idle',
    worktreeError: null,
    unavailableScope: null,
    worktreeMutationPending: false,
    worktreeConfirmation: null,
    worktreeDraft: emptyWorktreeDraft(),
    agentWorktreeLeases: [],
    agentWorktreeLeasesUnavailable: false,
    diffFileSummaries: [],
    diffLoadedFor: null,
    workingDiffPath: null,
    commitDiffFileSummaries: [],
    diffTarget: { kind: 'workdirToIndex' },
    diffFiles: [],
    diffLoadState: 'idle',
    diffError: null,
    selectedSha: null,
    selectedPath: null,
    commitDiffFiles: [],
    commitDiffLoadState: 'idle',
    commitDiffError: null,
    repoPath: null,
    loadState: 'idle',
    ipcContractState: 'current',
    loadChangeToken: null,
    error: null,
    branchLoadError: null,
    graphLoadError: null,
    commitIndexError: null,
    commitGraph: [],
    commitGraphLayout: [],
    indexedCommits: [],
    branches: [],
    remoteEntries: [],
    remoteEntriesError: null,
    status: null,
    watchStatus: idleWatchStatus(),
  }
}

function initialTabHandles(): RepositoryTabHandles {
  return {
    diffReadOwner: markRaw({ working: Symbol(), workingFile: Symbol(), commit: Symbol() }),
    fileReadOwners: markRaw({ working: {}, commit: {} }),
    refreshGeneration: 0,
    statusGeneration: 0,
    graphStale: false,
    worktreeGeneration: 0,
    worktreeScanGeneration: 0,
    checkoutWorktreeListGeneration: null,
    worktreeMutationGeneration: 0,
    agentWorktreeLeaseGeneration: 0,
    diffFileGeneration: 0,
    commitDiffFileGeneration: 0,
    pathSelectionGeneration: 0,
    pendingCommitPath: null,
    diffGeneration: 0,
    commitDiffGeneration: 0,
    loadGeneration: 0,
    remoteEntriesGeneration: 0,
  }
}

function snapshotTabState(source: RepositoryTabState): RepositoryTabState {
  return {
    historySelection: source.historySelection,
    branchesLoaded: source.branchesLoaded,
    remoteEntriesLoaded: source.remoteEntriesLoaded,
    branchCheckoutPending: source.branchCheckoutPending,
    branchCheckoutError: source.branchCheckoutError,
    refreshState: source.refreshState,
    refreshError: source.refreshError,
    refreshRevision: source.refreshRevision,
    graphRefreshRevision: source.graphRefreshRevision,
    stagingPending: { ...source.stagingPending },
    stagingError: source.stagingError,
    stagingBatch: source.stagingBatch,
    discardConfirmation: source.discardConfirmation,
    worktreeRows: source.worktreeRows,
    worktreeLoadState: source.worktreeLoadState,
    worktreeError: source.worktreeError,
    unavailableScope: source.unavailableScope,
    worktreeMutationPending: source.worktreeMutationPending,
    worktreeConfirmation: source.worktreeConfirmation,
    worktreeDraft: { ...source.worktreeDraft },
    agentWorktreeLeases: source.agentWorktreeLeases,
    agentWorktreeLeasesUnavailable: source.agentWorktreeLeasesUnavailable,
    diffFileSummaries: source.diffFileSummaries,
    diffLoadedFor: source.diffLoadedFor,
    workingDiffPath: source.workingDiffPath,
    commitDiffFileSummaries: source.commitDiffFileSummaries,
    diffTarget: source.diffTarget,
    diffFiles: source.diffFiles,
    diffLoadState: source.diffLoadState,
    diffError: source.diffError,
    selectedSha: source.selectedSha,
    selectedPath: source.selectedPath,
    commitDiffFiles: source.commitDiffFiles,
    commitDiffLoadState: source.commitDiffLoadState,
    commitDiffError: source.commitDiffError,
    repoPath: source.repoPath,
    loadState: source.loadState,
    ipcContractState: source.ipcContractState,
    loadChangeToken: source.loadChangeToken,
    error: source.error,
    branchLoadError: source.branchLoadError,
    graphLoadError: source.graphLoadError,
    commitIndexError: source.commitIndexError,
    commitGraph: source.commitGraph,
    commitGraphLayout: source.commitGraphLayout,
    indexedCommits: source.indexedCommits,
    branches: source.branches,
    remoteEntries: source.remoteEntries,
    remoteEntriesError: source.remoteEntriesError,
    status: source.status,
    watchStatus: source.watchStatus,
  }
}

function snapshotTabHandles(source: RepositoryTabHandles): RepositoryTabHandles {
  return {
    diffReadOwner: source.diffReadOwner,
    fileReadOwners: source.fileReadOwners,
    refreshGeneration: source.refreshGeneration,
    statusGeneration: source.statusGeneration,
    graphStale: source.graphStale,
    worktreeGeneration: source.worktreeGeneration,
    worktreeScanGeneration: source.worktreeScanGeneration,
    checkoutWorktreeListGeneration: source.checkoutWorktreeListGeneration,
    worktreeMutationGeneration: source.worktreeMutationGeneration,
    agentWorktreeLeaseGeneration: source.agentWorktreeLeaseGeneration,
    diffFileGeneration: source.diffFileGeneration,
    commitDiffFileGeneration: source.commitDiffFileGeneration,
    pathSelectionGeneration: source.pathSelectionGeneration,
    pendingCommitPath: source.pendingCommitPath,
    diffGeneration: source.diffGeneration,
    commitDiffGeneration: source.commitDiffGeneration,
    loadGeneration: source.loadGeneration,
    remoteEntriesGeneration: source.remoteEntriesGeneration,
  }
}

function applyTabState(target: RepositoryTabState, source: RepositoryTabState): void {
  Object.assign(target, snapshotTabState(source))
}

function applyTabHandles(target: RepositoryTabHandles, source: RepositoryTabHandles): void {
  Object.assign(target, snapshotTabHandles(source))
}

function currentBranchOf(state: RepositoryTabState): BranchRef | undefined {
  return state.branches.find((branch) => branch.isHead === true)
}

function localBranchesOf(state: RepositoryTabState): BranchRef[] {
  return state.branches.filter((branch) => branch.kind === 'localBranch')
}

function remoteBranchOf(state: RepositoryTabState, fullName: string): BranchRef | undefined {
  return state.branches.find((branch) => branch.kind === 'remoteBranch' && branch.fullName === fullName)
}

function resolveCheckoutBranch(state: RepositoryTabState, target: string): BranchRef | null {
  const local = localBranchesOf(state).find((branch) => branch.fullName === target)
  if (local !== undefined) return local
  const remote = remoteBranchOf(state, target)
  if (remote === undefined) return null
  const name = localBranchNameOf(remote)
  if (name === null) return null
  return localBranchesOf(state).find((branch) => branch.name === name) ?? remote
}

function checkoutRefusal(state: RepositoryTabState, target: string): string {
  return remoteBranchOf(state, target) === undefined ? SWITCHER_COPY.invalid : SWITCHER_COPY.remoteHead
}

function selectedCommitOf(state: RepositoryTabState): CommitNode | undefined {
  return state.commitGraph.find((commit) => commit.sha === state.selectedSha)
    ?? state.indexedCommits.find((commit) => commit.sha === state.selectedSha)
}

function isCommitNode(value: unknown): value is CommitNode {
  return isRecord(value) && typeof value.sha === 'string'
    && Array.isArray(value.parents) && value.parents.every(parent => typeof parent === 'string')
    && isRecord(value.author) && typeof value.author.name === 'string' && typeof value.author.email === 'string'
    && typeof value.author.timestamp === 'number' && Number.isFinite(value.author.timestamp)
    && typeof value.author.offsetMinutes === 'number' && Number.isFinite(value.author.offsetMinutes)
    && isRecord(value.committer) && typeof value.committer.name === 'string' && typeof value.committer.email === 'string'
    && typeof value.committer.timestamp === 'number' && Number.isFinite(value.committer.timestamp)
    && typeof value.committer.offsetMinutes === 'number' && Number.isFinite(value.committer.offsetMinutes)
    && typeof value.summary === 'string' && (value.body === null || typeof value.body === 'string')
}

function isBranchRef(value: unknown): value is BranchRef {
  return (
    isRecord(value) &&
    typeof value.name === 'string' &&
    (value.remoteName === null || typeof value.remoteName === 'string') &&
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
    (value.mergeState === undefined || (isRecord(value.mergeState)
      && (value.mergeState.sourceRef === null || typeof value.mergeState.sourceRef === 'string'))) &&
    Array.isArray(value.entries) && value.entries.every((entry: unknown) => isRecord(entry)
      && typeof entry.path === 'string'
      && (entry.origPath === null || typeof entry.origPath === 'string')
      && typeof entry.indexStatus === 'string' && Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.indexStatus)
      && typeof entry.worktreeStatus === 'string' && Object.hasOwn(REPOSITORY_STATUS_COPY.statuses, entry.worktreeStatus))
  )
}

function isRefreshStatus(value: unknown): value is RepositoryStatus {
  return isRepositoryStatus(value) && (value.headSha === null || typeof value.headSha === 'string')
}

function isRefreshGraph(value: unknown): value is CommitGraph {
  return isRecord(value) && isCommitNodeArray(value.nodes) && isGraphLayout(value.layout, value.nodes)
    && value.layout.every((row, index) => row.row === index)
}

export function isGraphLayout(value: unknown, nodes: readonly CommitNode[], rowOffset = 0): value is GraphLayoutRow[] {
  return Array.isArray(value) && value.length === nodes.length && value.every((row, index) =>
    isRecord(row) && row.sha === nodes[index]?.sha && typeof row.row === 'number' && Number.isSafeInteger(row.row) && row.row >= rowOffset
    && typeof row.lane === 'number' && Number.isSafeInteger(row.lane) && row.lane >= 0
    && Array.isArray(row.edges) && row.edges.every((edge: unknown) => isRecord(edge)
      && typeof edge.parentSha === 'string' && typeof edge.parentRow === 'number' && Number.isSafeInteger(edge.parentRow) && edge.parentRow >= 0
      && typeof edge.parentLane === 'number' && Number.isSafeInteger(edge.parentLane) && edge.parentLane >= 0))
}

function isRefreshBranches(value: unknown): value is BranchRef[] {
  return isBranchRefArray(value) && value.every(branch => typeof branch.fullName === 'string'
    && (branch.upstream === null || typeof branch.upstream === 'string')
    && (branch.kind === 'localBranch' || branch.kind === 'remoteBranch' || branch.kind === 'tag'))
}

function sameMetadata(previous: unknown, next: unknown): boolean {
  return JSON.stringify(previous) === JSON.stringify(next)
}

export function isCommitNodeArray(value: unknown): value is CommitNode[] {
  return Array.isArray(value) && value.every(isCommitNode)
}

function isBranchRefArray(value: unknown): value is BranchRef[] {
  return Array.isArray(value) && value.every(isBranchRef)
}

function isRemoteEntry(value: unknown): value is RemoteEntry {
  return isRecord(value) && typeof value.name === 'string' && typeof value.sanitizedUrl === 'string'
}

function isRemoteEntryArray(value: unknown): value is RemoteEntry[] {
  return Array.isArray(value) && value.every(isRemoteEntry)
}

type RepositorySettingsFlags = { structuralMergeEnabled: boolean; osSandboxAgentsEnabled: boolean }
type StoredRepositorySettingsFlags = {
  structuralMergeEnabled: boolean | null; osSandboxAgentsEnabled: boolean | null }

function isOptionalFlag(value: unknown): value is boolean | null {
  return value === null || typeof value === 'boolean'
}

function isRepositorySettingsFlags(value: unknown): value is StoredRepositorySettingsFlags {
  return isRecord(value) && isOptionalFlag(value.structuralMergeEnabled)
    && isOptionalFlag(value.osSandboxAgentsEnabled)
}

export const useRepositoryStore = defineStore('repository', {
  state: (): RepositoryStoreState => ({
    ...initialTabState(),
    ...initialTabHandles(),
    activeTabId: null,
    activeTabEpoch: 0,
    tabStates: {},
    tabHandles: {},
  }),
  getters: {
    currentBranch(state): BranchRef | undefined {
      return currentBranchOf(state)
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
      return localBranchesOf(state)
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
    repositoryName(state): string | null {
      return state.repoPath === null ? null : repositoryDisplay(state.repoPath).displayName
    },
    displayRepositoryPath(state): string | null {
      return state.repoPath === null ? null : repositoryDisplay(state.repoPath).displayPath
    },
    selectedCommit(state): CommitNode | undefined {
      return selectedCommitOf(state)
    },
    selectedParentSha(): string | null {
      return this.selectedCommit?.parents[FIRST_PARENT_INDEX] ?? null
    },
    selectedDiffFile(state): DiffFile | undefined {
      return state.commitDiffFiles.find((file) => diffFilePath(file) === state.selectedPath)
    },
  },
  actions: {
    fetchRepositoryRemote(path: string, remoteName: string, prune: boolean, downloadTags: boolean,
      job: JobId, retry: BackgroundTaskRetry): Promise<Result<FetchOutcome, IpcError>> {
      return useBackgroundTasksStore().track({ kind: 'fetch', repoPath: path, subject: remoteName, job },
        async (): Promise<Result<FetchOutcome, IpcError>> => {
          const result = await commands.fetchRemote(path,
            { remoteName, refspecs: [REPOSITORY_FETCH_REFSPEC(remoteName)], prune, downloadTags }, job)
          if (result.status === 'error') return result
          if (!isFetchOutcome(result.data, remoteName)) {
            return { status: 'error', error: { code: 'validation', message: REPOSITORY_COMMAND_COPY.invalid } }
          }
          return result
        }, { outcome: result => result.status === 'error'
          ? taskFailed(result.error.message, result.error.code) : TASK_SETTLED,
        retry, retryJob: retry.run, pollDuringRun: true })
    },
    pullRepositoryBranch(path: string, policy: PullPolicy, job: JobId, cancel: () => void,
      retry: BackgroundTaskRetry): Promise<Result<PullOutcome, IpcError>> {
      return useBackgroundTasksStore().track({ kind: 'pull', repoPath: path, subject: this.currentBranch?.name ?? null,
        job, cancel }, async (): Promise<Result<PullOutcome, IpcError>> => {
        const result = await commands.pullBranch(path, { policy }, job)
        if (result.status === 'error') return result
        if (!isPullOutcome(result.data)) {
          return { status: 'error', error: { code: 'validation', message: REPOSITORY_COMMAND_COPY.invalid } }
        }
        return result
      }, { outcome: result => {
        if (result.status === 'error') return taskFailed(result.error.message, result.error.code)
        if (result.data.status === 'cancelled') return TASK_ABANDONED
        if (result.data.status === 'refused') return taskFailed(result.data.refusalReason === null
          ? PULL_STATUS_COPY.refused : PULL_REFUSAL_COPY[result.data.refusalReason])
        return TASK_SETTLED
      }, retry, retryJob: retry.run, pollDuringRun: true })
    },
    async pushRepositoryBranch(path: string, remoteName: string, branchName: string, job: JobId,
      current: () => boolean, retry: BackgroundTaskRetry): Promise<Result<PushOutcome, IpcError>> {
      let warnings: string[] = []
      const result = await useBackgroundTasksStore().track({ kind: 'push', repoPath: path, subject: remoteName, job },
        async (): Promise<Result<PushOutcome, IpcError>> => {
          const response = await commands.pushBranch(path, { remoteName, branchName, force: false }, job)
          if (response.status === 'error') return response
          const parsed = pushWarningMessages(response.data)
          if (!isPushOutcome(response.data, remoteName, branchName) || parsed === null) {
            return { status: 'error', error: { code: 'validation', message: REPOSITORY_COMMAND_COPY.invalid } }
          }
          warnings = parsed
          return response
        },
        { outcome: response => response.status === 'error'
          ? taskFailed(response.error.message, response.error.code) : TASK_SETTLED,
          retry, retryJob: retry.run, pollDuringRun: true })
      if (result.status === 'ok' && current()) warnings.forEach((warning, index) => {
        useBackgroundTasksStore().warn({ kind: 'push', repoPath: path,
          subject: remoteName, identityKey: JSON.stringify([branchName, index]) }, warning)
      })
      return result
    },
    completeRepositoryPullOutcome(path: string, status: PullOutcome['status'], message: string): void {
      if (status === 'refused') return
      useMessagesStore().add({ key: REPOSITORY_COMMAND_MESSAGE_IDENTITY.pull(path, status),
        severity: 'info', source: REPOSITORY_COMMAND_COPY.pull, text: message })
    },
    validateCommandData(data: unknown, valid: (data: unknown) => boolean, path: string, publish: boolean): boolean {
      if (valid(data)) {
        useMessagesStore().dismissKey(REPOSITORY_COMMAND_MESSAGE_IDENTITY.invalid(path))
        return true
      }
      if (publish) useMessagesStore().add({ key: REPOSITORY_COMMAND_MESSAGE_IDENTITY.invalid(path), severity: 'error',
        source: REPOSITORY_COMMAND_COPY.error, text: REPOSITORY_COMMAND_COPY.invalid })
      return false
    },
    async runCommandBranch(path: string, operation: 'create' | 'delete', action: () => Promise<Result<null, IpcError>>,
      current: () => boolean): Promise<Result<null, IpcError>> {
      let result: Result<null, IpcError>
      try {
        result = await action()
      } catch (reason: unknown) {
        result = { status: 'error', error: repositoryIpcError(reason, REPOSITORY_COMMAND_COPY.error) }
      }
      if (result.status === 'ok' && result.data !== null) {
        result = { status: 'error', error: { code: 'validation', message: REPOSITORY_COMMAND_COPY.invalid } }
      }
      if (result.status === 'error' && current() && !isJobSuperseded(result.error)) {
        useMessagesStore().add({ key: REPOSITORY_COMMAND_MESSAGE_IDENTITY.branch(path, operation),
          severity: 'error', source: REPOSITORY_COMMAND_COPY.branch, text: result.error.message,
          failure: { kind: 'branch', code: result.error.code, repository: path } })
      }
      return result
    },
    createCommandBranch(path: string, branchName: string, startPoint: string,
      current: () => boolean): Promise<Result<null, IpcError>> {
      const name = branchName.trim()
      const start = startPoint.trim()
      return this.runCommandBranch(path, 'create', () => name && start
        ? commands.createBranch(path, { branchName: name, startPoint: start })
        : Promise.resolve<Result<null, IpcError>>({ status: 'error',
          error: { code: 'validation', message: REPOSITORY_COMMAND_COPY.invalidInput } }), current)
    },
    deleteCommandBranch(path: string, branchName: string,
      current: () => boolean): Promise<Result<null, IpcError>> {
      const available = this.localBranches.some(branch => branch.name === branchName && !branch.isHead
        && !this.worktreeRows.some(row => row.worktree.branchName === branch.name))
      return this.runCommandBranch(path, 'delete', () => available
        ? commands.deleteBranch(path, { branchName, expectedTipOid: null })
        : Promise.resolve<Result<null, IpcError>>({ status: 'error',
          error: { code: 'validation', message: REPOSITORY_COMMAND_COPY.invalidInput } }), current)
    },
    async completeCommand(scope: TabId | null, path: string, revision: number, onStatusApplied: () => void,
      isCurrent: () => boolean, completionText: (() => string) | null): Promise<RepositoryCommandCompletion> {
      let attempt = 0
      let refreshed = false
      for (;;) {
        let transient = false
        refreshed = await this.refreshRepository(scope, false, { lane: READ_LANE.interactive,
          holdsCommandLock: true, onStatusApplied, onTransient: () => { transient = true } })
        if (!isCurrent()) return REPOSITORY_COMMAND_COMPLETION.abandoned
        if (refreshed || !transient) break
        const delay = Math.min(REPOSITORY_REFRESH.watchRetryMaxMs,
          REPOSITORY_REFRESH.watchRetryInitialMs * REPOSITORY_REFRESH.watchRetryMultiplier ** Math.min(attempt,
            TRANSIENT_READ_RETRY.attempts))
        attempt += 1
        await new Promise(resolve => setTimeout(resolve, delay))
      }
      if (!isCurrent()) return REPOSITORY_COMMAND_COMPLETION.abandoned
      if (!refreshed && this.refreshRevision === revision) {
        useMessagesStore().add({ key: REPOSITORY_COMMAND_MESSAGE_IDENTITY.refreshFailed(path),
          severity: 'error', source: REPOSITORY_COMMAND_COPY.error, text: REPOSITORY_COMMAND_COPY.refreshFailed })
        return REPOSITORY_COMMAND_COMPLETION.refreshFailed
      }
      if (completionText !== null) useMessagesStore().add({ key: REPOSITORY_COMMAND_MESSAGE_IDENTITY.completed(path),
        severity: 'info', source: SHELL_COPY.repository, text: completionText() })
      return REPOSITORY_COMMAND_COMPLETION.completed
    },
    async operateWorkdirFile(repoPath: string, path: string, action: 'open' | 'reveal', subject: string | null): Promise<IpcError | null> {
      const tasks = useBackgroundTasksStore()
      let active = true
      const task = tasks.begin({ kind: 'component-progress', phase: 'running', repoPath, subject,
        identityKey: path, cancel: () => { active = false } })
      try {
        const result = await retryTransientRead(async () => {
          tasks.setPhase(task, 'running')
          try {
            const response = await (action === 'open'
              ? commands.openWorkdirFile(repoPath, path) : commands.revealWorkdirFile(repoPath, path))
            if (response.status === 'error' && isTransientBusy(response.error)) tasks.wait(task)
            return response
          } catch (reason: unknown) {
            if (isTransientBusy(reason)) tasks.wait(task)
            throw reason
          }
        }, { retryRepositoryChange: false, wait: () => active })
        if (!active) { tasks.abandon(task); return null }
        if (result.status === 'error') {
          tasks.fail(task, result.error.message, null, subject !== null, result.error.code)
          return result.error
        }
        tasks.settle(task)
        return null
      } catch (reason: unknown) {
        if (!active) { tasks.abandon(task); return null }
        const failure = toIpcError(reason, SHELL_COPY.ipcFailed)
        tasks.fail(task, failure.message, null, subject !== null, failure.code)
        return failure
      }
    },
    async actOnGraphRef(request: GraphRefRequest, action: 'switch' | 'openWorktree', contextKey: string,
      openWorktree: (parentRepoPath: string, worktreePath: string) => Promise<IpcError | null>,
      isCurrent: () => boolean): Promise<{ failure: string | null; selectedSha: string | null }> {
      const messages = useMessagesStore()
      const failureKey = `graph-ref:${JSON.stringify([request.repositoryKey, action, request])}`
      const reject = (failure: string): { failure: string; selectedSha: null } => {
        if (isCurrent()) messages.add({ key: failureKey, severity: 'error',
          source: GRAPH_REF_MENU_COPY.heading, text: failure })
        return { failure, selectedSha: null }
      }
      if (request.repositoryKey !== this.repoPath || request.contextKey !== contextKey) return { failure: null, selectedSha: null }
      if (this.worktreeLoadState !== 'ready') return reject(GRAPH_REF_MENU_COPY.worktreesLoading)
      const worktrees: GraphRefWorktree[] = this.worktreeRows.map(row => ({ path: row.worktree.path, branchName: row.worktree.branchName }))
      const entry = resolveGraphRefEntry(request, this.refsBySha.get(request.sha) ?? [], worktrees)
      if (entry === null || entry.action !== action) return reject(GRAPH_REF_MENU_COPY.unavailable)
      try {
        if (action === 'openWorktree' && entry.worktreePath !== null) {
          const parentRepoPath = this.repoPath
          if (parentRepoPath === null) return reject(GRAPH_REF_MENU_COPY.unavailable)
          const failure = await openWorktree(parentRepoPath, entry.worktreePath)
          if (!isCurrent()) return { failure: null, selectedSha: null }
          if (failure === null) messages.dismissKey(failureKey)
          return failure === null ? { failure: null, selectedSha: null } : reject(failure.message)
        }
        if (action === 'switch' && await this.checkoutBranch(entry.fullName)) {
          const currentBranch = this.currentBranch
          if (!isCurrent() || currentBranch === undefined || currentBranch.fullName !== entry.fullName) return { failure: null, selectedSha: null }
          messages.dismissKey(failureKey)
          return { failure: null, selectedSha: currentBranch.targetSha }
        }
        if (!isCurrent()) return { failure: null, selectedSha: null }
        const issue = this.branchCheckoutError
        if (issue === null || messages.items.some(item => item.key === JSON.stringify(['branch-checkout', this.repoPath]))) {
          return { failure: issue?.message ?? null, selectedSha: null }
        }
        return reject(issue.message)
      } catch (reason: unknown) {
        if (!isCurrent()) return { failure: null, selectedSha: null }
        return reject(errorMessage(reason, GRAPH_REF_MENU_COPY.failed))
      }
    },
    reportUnreadableRepositoryGrants(count: number): void {
      const key = REPOSITORY_GRANTS_MESSAGE_IDENTITY.unreadable(count)
      const messages = useMessagesStore()
      if (messages.items.some(item => item.key === key)) return
      messages.add({ key, severity: 'warning', source: REPOSITORY_GRANTS_COPY.loading,
        text: REPOSITORY_GRANTS_COPY.unreadable(count) })
    },
    reportRepositoryGrantRevocationFailure(identity: string, message: string): void {
      useMessagesStore().add({ key: REPOSITORY_GRANTS_MESSAGE_IDENTITY.revoke(identity), severity: 'error',
        source: REPOSITORY_GRANTS_COPY.revoke, text: message })
    },
    reportRepositoryGrantReadFailure(error: IpcError, retry: () => Promise<void>): void {
      useMessagesStore().add({ key: REPOSITORY_GRANTS_MESSAGE_IDENTITY.read, severity: 'error',
        failure: { kind: 'repository-grants', code: error.code },
        source: REPOSITORY_GRANTS_COPY.loading, text: error.message,
        action: { label: REPOSITORY_GRANTS_COPY.retry, run: retry } })
    },
    reportRepositoryGrantAuthorizationFailure(message: string): void {
      useMessagesStore().add({ key: REPOSITORY_GRANTS_MESSAGE_IDENTITY.authorize, severity: 'error',
        source: REPOSITORY_GRANTS_COPY.authorize, text: message })
    },
    async readRepositoryGrants(current: () => boolean, retry: () => Promise<void>) {
      try {
        const result = await retryTransientRead(() => commands.listRepositoryGrants(), { wait: current })
        if (current() && result.status === 'error' && !isNonFailureOperation(result.error)) {
          this.reportRepositoryGrantReadFailure(result.error, retry)
        }
        else if (current() && result.status === 'ok') {
          const messages = useMessagesStore()
          for (const message of messages.items) {
            if (message.key.startsWith(REPOSITORY_GRANTS_MESSAGE_IDENTITY.unreadablePrefix)) messages.dismiss(message.id)
          }
          if (result.data.unreadableCount > 0) this.reportUnreadableRepositoryGrants(result.data.unreadableCount)
          messages.dismissKey(REPOSITORY_GRANTS_MESSAGE_IDENTITY.read)
        }
        return result
      } catch (reason: unknown) {
        const error = worktreeError(reason)
        if (current() && !isNonFailureOperation(error)) this.reportRepositoryGrantReadFailure(error, retry)
        return { status: 'error', error } as const
      }
    },
    async authorizeRepositoryGrant(current: () => boolean) {
      try {
        const result = await commands.openRepository()
        if (current() && result.status === 'error' && !isNonFailureOperation(result.error)
          && !isTransientBusy(result.error)) this.reportRepositoryGrantAuthorizationFailure(result.error.message)
        return result
      } catch (reason: unknown) {
        const error = worktreeError(reason)
        if (current() && !isNonFailureOperation(error) && !isTransientBusy(error)) this.reportRepositoryGrantAuthorizationFailure(error.message)
        return { status: 'error', error } as const
      }
    },
    async revokeRepositoryGrant(identity: string, current: () => boolean) {
      try {
        const result = await commands.revokeRepositoryGrant(identity)
        if (current() && result.status === 'error' && !isNonFailureOperation(result.error)
          && !isTransientBusy(result.error)) this.reportRepositoryGrantRevocationFailure(identity, result.error.message)
        else if (current() && result.status === 'ok' && !result.data) useMessagesStore().add({ key: REPOSITORY_GRANTS_MESSAGE_IDENTITY.stale(identity),
          severity: 'warning', source: REPOSITORY_GRANTS_COPY.loading, text: REPOSITORY_GRANTS_COPY.staleNotice })
        else if (current() && result.status === 'ok') useMessagesStore().dismissKey(REPOSITORY_GRANTS_MESSAGE_IDENTITY.revoke(identity))
        return result
      } catch (reason: unknown) {
        const error = worktreeError(reason)
        if (current() && !isNonFailureOperation(error) && !isTransientBusy(error)) this.reportRepositoryGrantRevocationFailure(identity, error.message)
        return { status: 'error', error } as const
      }
    },
    reportInvalidBranchHealthDays(repoPath: string | null): void {
      useMessagesStore().add({ key: `branch-health:${repoPath}:days`, severity: 'error',
        source: BRANCH_HEALTH_COPY.heading, text: BRANCH_HEALTH_COPY.invalidDays })
    },
    settleRepositoryRefreshFailure(tabId: TabId, path: string, failure: IpcError, retry: () => void): void {
      const tab = this.resolveTab(tabId)
      if (tab === null || tab.state.repoPath !== path) return
      tab.state.refreshError = failure
      tab.state.refreshState = 'error'
      useBackgroundTasksStore().recordFailure({ kind: 'refresh', repoPath: path }, failure.message,
        retryAlways(retry), true, failure.code)
    },
    async readAutomaticRefreshToken(path: string, current: () => boolean): Promise<string | null> {
      const result = await retryRefreshRead(() => commands.getRepositoryChangeToken(path), current)
      if (result.status === 'superseded') return null
      if (result.status === 'error') throw result.error
      if (!isRepositoryChangeToken(result.data)) {
        const failure: IpcError = { code: 'validation', message: REFRESH_COPY.invalid }
        throw failure
      }
      return result.data
    },
    async readAutomaticStackRevision(path: string): Promise<Result<number, IpcError>> {
      const result = await commands.stackRevision(path)
      if (result.status === 'error') return result
      if (!Number.isSafeInteger(result.data) || result.data < 0) {
        const failure: IpcError = { code: 'validation', message: REFRESH_COPY.invalidStackRevision }
        throw failure
      }
      return result
    },
    async refreshAutomaticStacks(path: string, force: boolean): Promise<void> {
      const stacks = useStacksStore()
      const result = await this.readAutomaticStackRevision(path)
      if (result.status === 'error') {
        const state = stacks.repoState(path)
        state.loadError = result.error
        state.loadState = 'error'
        return
      }
      const revision = result.data
      if (force || stacks.revisions[path] !== revision || stacks.stateFor(path).loadState === 'error') {
        await stacks.reload(path, revision)
        if (stacks.stateFor(path).loadState === 'ready' && stacks.revisions[path] !== revision) await stacks.reload(path, revision)
      }
    },
    async performAutomaticRefresh(request: AutomaticRefreshRequest): Promise<AutomaticRefreshOutcome> {
      const { tabId, path, trigger, remote, nativeInvalidation, forceStackReload,
        acceptedToken, acceptedGraphContext, requestedGraphContext, current, visible, retry, listenerFailed } = request
      const outcome: AutomaticRefreshOutcome = {
        refreshSkipped: false, nativeStackChecked: false,
        resetAccepted: false, acceptedToken: null, rebuildWatch: false,
        refreshGenerationBeforeRefresh: null, settledBeforeCheck: 'idle',
        remoteFailure: null, remoteFailureKind: null,
      }
      let stackChecked = false
      try {
        if (nativeInvalidation || (remote && trigger === 'manual')) {
          const refreshed = await this.refreshRepository(tabId)
          outcome.refreshSkipped = !refreshed
          if (refreshed && current()) {
            outcome.resetAccepted = true
            if (!remote) {
              await this.refreshAutomaticStacks(path, forceStackReload)
              outcome.nativeStackChecked = true
            }
          }
          return outcome
        }
        const checking = this.resolveTab(tabId)
        if (checking !== null && checking.state.refreshState !== 'error') {
          if (checking.state.refreshState !== 'loading') outcome.settledBeforeCheck = checking.state.refreshState
          outcome.refreshGenerationBeforeRefresh = checking.handles.refreshGeneration
          checking.state.refreshState = 'loading'
        }
        const token = await this.readAutomaticRefreshToken(path, current)
        if (token === null || !current() || !visible()) return outcome
        const tab = this.resolveTab(tabId)
        if (trigger === 'reconcile' || trigger === 'focus' || trigger === 'manual'
          || token !== acceptedToken || tab?.state.refreshState === 'error') {
          const skipGraph = (trigger === 'reconcile' || trigger === 'focus') && acceptedToken !== null
            && token === acceptedToken && tab?.state.graphLoadError === null
            && acceptedGraphContext === requestedGraphContext
          outcome.refreshGenerationBeforeRefresh = tab?.handles.refreshGeneration ?? null
          const refreshed = await this.refreshRepository(tabId, skipGraph)
          outcome.refreshSkipped = !refreshed
          if (refreshed && current()) {
            const settled = this.resolveTab(tabId)
            if (settled !== null) {
              settled.state.refreshError = null
              settled.state.refreshState = 'ready'
            }
            outcome.acceptedToken = token
            outcome.rebuildWatch = acceptedToken !== null && token !== acceptedToken
              && tab?.state.watchStatus.kind === 'active'
            if (!remote && (token !== acceptedToken || trigger === 'manual')) {
              await this.refreshAutomaticStacks(path, true)
              stackChecked = true
            }
          }
          if (!refreshed) return outcome
        }
        if (!remote && (trigger === 'focus' || trigger === 'reconcile') && !stackChecked && current()) {
          await this.refreshAutomaticStacks(path, false)
        }
      } catch (reason: unknown) {
        if (!current() || !visible()) return outcome
        const failure = repositoryIpcError(reason, REFRESH_COPY.failed)
        if (isRepositoryChangeCode(failure.code)) {
          outcome.refreshSkipped = true
          if (remote) {
            outcome.remoteFailure = failure
            outcome.remoteFailureKind = 'retry'
          }
          return outcome
        }
        if (isTransientBusy(failure)) {
          outcome.refreshSkipped = true
          return outcome
        }
        if (remote) {
          outcome.remoteFailure = failure
          if (listenerFailed()) {
            outcome.remoteFailureKind = 'notificationsUnavailable'
            return outcome
          }
          if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(failure.code)) {
            outcome.remoteFailureKind = 'sessionUnavailable'
            return outcome
          }
          outcome.remoteFailureKind = 'retry'
        }
        this.settleRepositoryRefreshFailure(tabId, path, failure, retry)
      }
      return outcome
    },
    async readRepositorySettings(path: string, current: () => boolean,
      retry: () => void): Promise<RepositorySettingsFlags | null> {
      const tasks = useBackgroundTasksStore()
      const task = tasks.begin({ kind: 'component-progress', phase: 'running', repoPath: path,
        subject: WORKBENCH_COPY.settings, identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.read })
      let failure: IpcError | null = null
      try {
        const result = await retryTransientRead(() => commands.getRepositorySettings(path))
        if (!current() || this.repoPath !== path) { tasks.abandon(task); return null }
        if (result.status === 'ok' && isRepositorySettingsFlags(result.data)) {
          tasks.settle(task)
          return { structuralMergeEnabled: result.data.structuralMergeEnabled !== false,
            osSandboxAgentsEnabled: result.data.osSandboxAgentsEnabled === true }
        }
        failure = result.status === 'error' ? result.error : { code: 'ipc', message: WORKBENCH_COPY.structuralMergeFailed }
      } catch (reason: unknown) {
        if (!current() || this.repoPath !== path) { tasks.abandon(task); return null }
        failure = worktreeError(reason)
      }
      if (failure !== null && !isNonFailureOperation(failure) && !isTransientBusy(failure)) {
        tasks.fail(task, WORKBENCH_COPY.structuralMergeFailed,
          { available: current, run: retry }, true, failure.code)
      } else tasks.abandon(task)
      return null
    },
    async setRepositoryStructuralMerge(path: string, enabled: boolean, current: () => boolean,
      retry: () => void): Promise<boolean | null> {
      let failure: IpcError | null = null
      try {
        const result = await commands.setRepositorySettings(path, enabled)
        if (!current() || this.repoPath !== path) return null
        if (result.status === 'ok' && isRepositorySettingsFlags(result.data)) {
          useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath: path,
            subject: WORKBENCH_COPY.structuralMerge, identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.structuralMerge })
          return result.data.structuralMergeEnabled !== false
        }
        failure = result.status === 'error' ? result.error : { code: 'ipc', message: WORKBENCH_COPY.structuralMergeFailed }
      } catch (reason: unknown) {
        if (!current() || this.repoPath !== path) return null
        failure = worktreeError(reason)
      }
      if (failure !== null && !isNonFailureOperation(failure) && !isTransientBusy(failure)) {
        useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: path,
          subject: WORKBENCH_COPY.structuralMerge, identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.structuralMerge },
          WORKBENCH_COPY.structuralMergeFailed, { available: current, run: retry }, true, failure.code)
      }
      return null
    },
    async setRepositoryOsSandboxAgents(path: string, enabled: boolean, current: () => boolean,
      retry: () => void): Promise<boolean | null> {
      let failure: IpcError | null = null
      try {
        const result = await commands.setOsSandboxAgentsEnabled(path, enabled)
        if (!current() || this.repoPath !== path) return null
        if (result.status === 'ok' && isRepositorySettingsFlags(result.data)) {
          useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath: path,
            subject: WORKBENCH_COPY.agents, identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.osSandboxAgents })
          return result.data.osSandboxAgentsEnabled === true
        }
        failure = result.status === 'error' ? result.error : { code: 'ipc', message: WORKBENCH_COPY.osSandboxAgentsFailed }
      } catch (reason: unknown) {
        if (!current() || this.repoPath !== path) return null
        failure = worktreeError(reason)
      }
      if (failure !== null && !isNonFailureOperation(failure) && !isTransientBusy(failure)) {
        useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: path,
          subject: WORKBENCH_COPY.agents, identityKey: REPOSITORY_SETTINGS_TASK_IDENTITY.osSandboxAgents },
          WORKBENCH_COPY.osSandboxAgentsFailed, { available: current, run: retry }, true, failure.code)
      }
      return null
    },
    async listDiffFiles(repoPath: string, target: DiffTarget,
      current: () => boolean = () => true): Promise<Result<DiffFileSummary[], IpcError>> {
      const tasks = useBackgroundTasksStore()
      let cancelled = false
      const task = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'diff', repoPath,
        cancel: () => { cancelled = true } })
      try {
        const result = await retryTransientRead(async () => {
          const job = await ephemeralJobId(DIFF_JOB_PREFIX, [repoPath, target])
          const pending = commandsForOwner(this).listDiffFiles(repoPath, target, job)
          tasks.submitted(task, job, () => { void this.listDiffFiles(repoPath, target, current) })
          return pending
        }, { wait: () => current() && !cancelled })
        if (cancelled && result.status === 'error') tasks.settleCancelled(task)
        else if (result.status === 'error' && isJobSuperseded(result.error)) tasks.abandon(task)
        else if (result.status === 'error') tasks.fail(task, result.error.message, null, true, result.error.code)
        else tasks.settle(task)
        return result
      } catch (reason: unknown) {
        const error = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
        if (isJobSuperseded(error)) tasks.abandon(task)
        else tasks.fail(task, error.message, null, true, error.code)
        return { status: 'error', error }
      }
    },
    async getWorktreeWipDiff(worktreePath: string, target: string,
      current: () => boolean = () => true): Promise<Result<DiffFile[], IpcError>> {
      const tasks = useBackgroundTasksStore()
      const task = tasks.begin({ kind: 'diff', repoPath: worktreePath,
        subject: WORKTREE_COPY.compareLoading, identityKey: worktreePath })
      try {
        const result = await retryTransientRead(async () => {
          const job = await ephemeralJobId(WORKTREE_WIP_DIFF_JOB_PREFIX, [worktreePath, target])
          const pending = commands.getWorktreeWipDiff(worktreePath, target, job)
          tasks.submitted(task, job, () => { void this.getWorktreeWipDiff(worktreePath, target, current) })
          return pending
        }, { wait: current })
        if (!current()) tasks.abandon(task)
        else if (result.status === 'error') tasks.fail(task, result.error.message, null, true, result.error.code)
        else if (!await validateDiffFiles(result.data, current)) {
          if (!current()) tasks.abandon(task)
          else tasks.fail(task, SHELL_COPY.invalidDto, null, true, 'validation')
          return { status: 'error', error: { code: 'validation', message: SHELL_COPY.invalidDto } }
        } else tasks.settle(task)
        return result
      } catch (reason: unknown) {
        const error = repositoryIpcError(reason, WORKTREE_COPY.failed)
        if (current()) tasks.fail(task, error.message, null, true, error.code)
        else tasks.abandon(task)
        return { status: 'error', error }
      }
    },
    resolveTab(tabId: TabId | null): RepositoryTabSlice | null {
      if (tabId === null || tabId === this.activeTabId) return { state: this, handles: this }
      const state = this.tabStates[tabId]
      const handles = this.tabHandles[tabId]
      if (state === undefined || handles === undefined) return null
      return { state, handles }
    },
    captureRemoteReopenState(tabId: TabId, endpoint: string): RepositoryTabState | null {
      const tab = this.resolveTab(tabId)
      if (tab === null || tab.state.repoPath !== null && tab.state.repoPath !== endpoint) return null
      return { ...snapshotTabState(tab.state), repoPath: endpoint }
    },
    restoreRemoteReopenState(tabId: TabId, state: RepositoryTabState): void {
      const tab = this.resolveTab(tabId)
      if (tab === null) return
      applyTabState(tab.state, state)
      if (state.historySelection !== null) {
        tab.state.historySelection = { ...state.historySelection, loadGeneration: tab.handles.loadGeneration }
      }
    },
    setTabWatchStatus(tabId: TabId, status: RepositoryWatchStatus): boolean {
      const tab = this.resolveTab(tabId)
      if (tab === null) return false
      tab.state.watchStatus = status
      return true
    },
    registerTab(tabId: TabId): boolean {
      setIpcFailureObserver(() => {
        const tabIds = this.activeTabId === null ? Object.keys(this.tabStates) : [this.activeTabId, ...Object.keys(this.tabStates)]
        const snapshots = tabIds.flatMap(id => {
          const tab = this.resolveTab(id)
          if (tab === null || tab.state.repoPath === null) return []
          return [{ id, path: tab.state.repoPath, generation: tab.handles.loadGeneration }]
        })
        return issue => {
          if (isTransientBusy(issue) || isJobSuperseded(issue)) return
          if (!isBindingsOutOfDate(issue)) return
          const affected = new Set<string>()
          for (const snapshot of snapshots) {
            const live = this.resolveTab(snapshot.id)
            if (live !== null && live.state.repoPath === snapshot.path
              && live.handles.loadGeneration === snapshot.generation) {
              transitionRepositoryUnavailable(live.state, issue)
              affected.add(snapshot.path)
            }
          }
          for (const path of affected) this.publishRepositoryContractFailure(path, issue)
        }
      })
      return registerTabSlice(tabId, this.activeTabId, this.tabStates, this.tabHandles,
        initialTabState, initialTabHandles, id => {
          this.activeTabId = id
          this.activeTabEpoch += 1
        })
    },
    activateTab(tabId: TabId): boolean {
      return activateTabSlice(tabId, this.activeTabId, this.tabStates, this.tabHandles,
        { state: this, handles: this }, snapshotTabState, snapshotTabHandles,
        applyTabState, applyTabHandles, id => {
          this.activeTabId = id
          this.activeTabEpoch += 1
        })
    },
    discardTab(tabId: TabId): void {
      abandonStatusTask(toRaw(this), tabId)
      delete this.tabStates[tabId]
      delete this.tabHandles[tabId]
      const refreshes = refreshEntries(toRaw(this))
      const refresh = refreshes.get(tabId)
      if (refresh !== undefined) useBackgroundTasksStore().abandon(refresh.task)
      refreshes.delete(tabId)
      if (this.activeTabId !== tabId) return
      this.activeTabId = null
      this.activeTabEpoch += 1
      applyTabState(this, initialTabState())
      applyTabHandles(this, initialTabHandles())
    },
    publishRepositoryContractFailure(path: string, issue: IpcError): void {
      useMessagesStore().add({ key: `repository-contract:${path}`,
        failure: { kind: 'repository-contract', code: issue.code, repository: path }, severity: 'error',
        source: SHELL_COPY.ipcFailed, text: issue.message })
    },
    publishBranchCheckoutFailure(tabId: TabId | null, issue: IpcError): void {
      const tab = this.resolveTab(tabId)
      if (tab === null) return
      tab.state.branchCheckoutError = issue
      useMessagesStore().add({ key: JSON.stringify(['branch-checkout', tab.state.repoPath]),
        failure: { kind: 'branch-checkout', code: issue.code, repository: tab.state.repoPath },
        severity: 'error', source: SWITCHER_COPY.failed, text: issue.message })
    },
    publishLazyWorktreeFailure(repoPath: string, path: string | null, issue: IpcError): void {
      useMessagesStore().add({ key: JSON.stringify(['worktree-status', repoPath, path]),
        failure: { kind: 'worktree-status', code: issue.code, repository: repoPath },
        severity: 'error', source: WORKTREE_COPY.heading, text: issue.message })
    },
    async checkoutBranch(target: string, tabId: TabId | null = null): Promise<boolean> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return false
      if (tab.state.branchCheckoutPending || tab.state.loadState !== 'ready' || tab.state.worktreeMutationPending
        || Object.values(tab.state.stagingPending).some(Boolean)) {
        this.publishBranchCheckoutFailure(scope, { code: 'validation', message: SWITCHER_COPY.busy })
        return false
      }
      const repoPath = tab.state.repoPath
      const generation = tab.handles.loadGeneration
      if (repoPath === null) {
        this.publishBranchCheckoutFailure(scope, { code: 'validation', message: SWITCHER_COPY.noRepositoryOpen })
        return false
      }
      const branch = resolveCheckoutBranch(tab.state, target)
      const expectedName = branch === null ? null : localBranchNameOf(branch)
      const expectedFullName = branch === null ? null : localFullNameOf(branch)
      if (branch === null || expectedName === null || expectedFullName === null) {
        this.publishBranchCheckoutFailure(scope, { code: 'validation', message: checkoutRefusal(tab.state, target) })
        return false
      }
      if (branch.isHead) return true
      const request = branch.fullName
      this.cancelRepositoryRefresh(scope)
      tab.state.branchCheckoutPending = true
      tab.state.branchCheckoutError = null
      try {
        const result = await commands.checkoutBranch(repoPath, { target: request })
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.loadGeneration || repoPath !== live.state.repoPath) return false
        if (result.status === 'error') {
          if (result.error.code === 'worktree') {
            const reloadGeneration = live.handles.loadGeneration + 1
            await this.loadRepository(repoPath, scope)
            const reloaded = this.resolveTab(scope)
            if (reloaded !== null && repoPath === reloaded.state.repoPath
              && reloaded.handles.loadGeneration === reloadGeneration) {
              this.publishBranchCheckoutFailure(scope, result.error)
            }
          } else {
            this.publishBranchCheckoutFailure(scope, result.error)
          }
          return false
        }
        if (result.data.refusalReason === 'dirtyWorktree') {
          this.publishBranchCheckoutFailure(scope, { code: 'git', message: SWITCHER_COPY.dirty })
          return false
        }
        if (result.data.refusalReason !== null || result.data.branchName !== expectedName
          || typeof result.data.headOid !== 'string' || !/^[a-f0-9]{40}$/i.test(result.data.headOid)) {
          this.publishBranchCheckoutFailure(scope, { code: 'validation', message: SHELL_COPY.invalidDto })
          return false
        }
        this.selectUncommitted(scope)
        const reloadGeneration = live.handles.loadGeneration + 1
        await this.loadRepository(repoPath, scope)
        const reloaded = this.resolveTab(scope)
        if (reloaded === null || repoPath !== reloaded.state.repoPath
          || reloaded.handles.loadGeneration !== reloadGeneration) return false
        if (reloaded.state.loadState !== 'ready') {
          this.publishBranchCheckoutFailure(scope, { code: 'ipc', message: SWITCHER_COPY.refreshFailed })
          return false
        }
        const refreshFailed = reloaded.state.graphLoadError !== null || reloaded.state.branchLoadError !== null
        reloaded.handles.checkoutWorktreeListGeneration = reloadGeneration
        await this.loadWorktrees(scope)
        const settled = this.resolveTab(scope)
        if (settled === null || repoPath !== settled.state.repoPath
          || settled.handles.loadGeneration !== reloadGeneration) return false
        if (refreshFailed) {
          this.publishBranchCheckoutFailure(scope, { code: 'ipc', message: SWITCHER_COPY.refreshFailed })
          return false
        }
        if (settled.state.worktreeLoadState !== 'ready') {
          this.publishBranchCheckoutFailure(scope, { code: 'ipc', message: SWITCHER_COPY.worktreeRefreshFailed })
          return false
        }
        if (currentBranchOf(settled.state)?.fullName !== expectedFullName) {
          this.publishBranchCheckoutFailure(scope, { code: 'git', message: SWITCHER_COPY.changedDuringReload })
          return false
        }
        useMessagesStore().dismissKey(JSON.stringify(['branch-checkout', repoPath]))
        return true
      } catch (reason: unknown) {
        const live = this.resolveTab(scope)
        if (live !== null && generation === live.handles.loadGeneration && repoPath === live.state.repoPath) {
          this.publishBranchCheckoutFailure(scope, toIpcError(reason, SHELL_COPY.ipcFailed))
        }
        return false
      } finally {
        const live = this.resolveTab(scope)
        if (live !== null) live.state.branchCheckoutPending = false
      }
    },
    cancelRepositoryRefresh(tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      ++tab.handles.refreshGeneration
      if (tab.state.refreshState === 'loading') tab.state.refreshState = 'idle'
      const entries = refreshEntries(toRaw(this))
      const key = scope ?? UNATTACHED_TAB_KEY
      const pending = entries.get(key)
      if (pending !== undefined) {
        useBackgroundTasksStore().abandon(pending.task)
        entries.delete(key)
      }
    },
    async refreshRepository(tabId: TabId | null = null, skipGraph = false, options: RefreshOptions = {}): Promise<boolean> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return false
      const repoPath = tab.state.repoPath
      const loadGeneration = tab.handles.loadGeneration
      const lane = options.lane ?? READ_LANE.background
      const holdsCommandLock = options.holdsCommandLock === true
      if (repoPath === null || tab.state.loadState !== 'ready'
        || tab.state.refreshError !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(tab.state.refreshError.code)
        || tab.state.branchCheckoutPending || tab.state.worktreeMutationPending
        || stagingBlocked(tab.state, holdsCommandLock)) return false
      const entries = refreshEntries(toRaw(this))
      const entryKey = scope ?? UNATTACHED_TAB_KEY
      const pending = entries.get(entryKey)
      if (pending?.repoPath === repoPath && pending.loadGeneration === loadGeneration
        && pending.refreshGeneration === tab.handles.refreshGeneration
        && (!pending.skipGraph || skipGraph) && !holdsCommandLock) return pending.result
      const generation = ++tab.handles.refreshGeneration
      let statusGeneration = tab.handles.statusGeneration
      let worktreeGeneration = tab.handles.worktreeGeneration
      const current = (): RepositoryTabSlice | null => {
        const slice = this.resolveTab(scope)
        if (slice === null) return null
        const live = generation === slice.handles.refreshGeneration && repoPath === slice.state.repoPath
          && loadGeneration === slice.handles.loadGeneration && slice.state.loadState === 'ready'
          && statusGeneration === slice.handles.statusGeneration
          && worktreeGeneration === slice.handles.worktreeGeneration
          && !slice.state.branchCheckoutPending && !slice.state.worktreeMutationPending
          && !stagingBlocked(slice.state, holdsCommandLock)
        return live ? slice : null
      }
      tab.state.refreshState = 'loading'
      tab.state.refreshError = null
      const tasks = useBackgroundTasksStore()
      const task = tasks.begin({ kind: 'refresh', repoPath })
      const promise = (async (): Promise<boolean> => {
        try {
          let job = await ephemeralJobId(STATUS_JOB_PREFIX, [repoPath])
          let statusAttempted = false
          if (current() === null) { tasks.abandon(task); return false }
          tasks.setJob(task, job)
          const captured = await retryRefreshRead(async () => {
            const before = await readRefreshChangeToken(repoPath)
            if (before.status === 'error') return before
            const [branches, status, worktrees] = await Promise.all([
              retryRefreshBusyRead(() => commands.listBranches(repoPath)),
              retryRefreshBusyRead(async () => {
                if (statusAttempted) job = await ephemeralJobId(STATUS_JOB_PREFIX, [repoPath])
                statusAttempted = true
                tasks.setJob(task, job)
                return fetchRepositoryStatus(repoPath, job, toRaw(this))
              }),
              retryRefreshBusyRead(() => commands.listWorktrees(repoPath)),
            ])
            if (isSuperseded(status)) return { status: 'superseded' as const }
            const identityFailure = [branches, status, worktrees].find(result => result.status === 'error'
              && isRepositoryChangeCode(result.error.code))
            if (identityFailure?.status === 'error') return { status: 'error' as const, error: identityFailure.error }
            if (branches.status === 'error') return { status: 'error' as const, error: branches.error }
            if (status.status === 'error') return { status: 'error' as const, error: status.error }
            if (worktrees.status === 'error') return { status: 'error' as const, error: worktrees.error }
            if (!isRefreshBranches(branches.data) || !isRefreshStatus(status.data)
              || !isWorktreeList(worktrees.data)) {
              return { status: 'error' as const, error: { code: 'validation', message: SHELL_COPY.invalidDto } }
            }
            const target = current()
            if (target === null) return { status: 'superseded' as const }
            const readGraph = !skipGraph || target.state.graphLoadError !== null || target.handles.graphStale
              || !sameMetadata(target.state.branches, branches.data)
            const existingPaths = new Set(target.state.worktreeRows
              .filter(row => row.state !== null).map(row => row.worktree.path))
            const refreshTargets = worktrees.data.filter(worktree => worktree.path !== repoPath
              && existingPaths.has(worktree.path))
            const refreshedRows = await fetchWorktreeRows(repoPath, refreshTargets, lane)
            if (refreshedRows.status === 'error') {
              return { status: 'error' as const, error: refreshedRows.error }
            }
            const refreshed = new Map(refreshedRows.data.map(row => [row.worktree.path, row]))
            const rows = worktrees.data.map((worktree): WorktreeRow => {
              if (worktree.path === repoPath) {
                return { worktree, state: { worktree, cleanupRecovery: [], isCurrent: true, status: status.data }, error: null }
              }
              return refreshed.get(worktree.path) ?? { worktree, state: null, error: null }
            })
            if (readGraph) target.handles.graphStale = true
            const graph = readGraph ? await fetchRefreshGraph(repoPath, pinnedShaFor(repoPath, branches.data), lane) : null
            if (graph?.status === 'error') {
              return { status: 'error' as const, error: graph.error }
            }
            if (graph !== null && !isRefreshGraph(graph.data)) {
              return { status: 'error' as const, error: { code: 'validation', message: SHELL_COPY.invalidDto } }
            }
            const after = await readRefreshChangeToken(repoPath)
            if (after.status === 'error') return after
            if (before.data !== after.data) {
              return { status: 'error' as const, error: { code: TRANSIENT_ERROR_CODE.repositoryMetadataChanged,
                message: REFRESH_COPY.changedDuringCapture } }
            }
            tasks.submitted(task, job, () => {
              this.cancelRepositoryRefresh(scope)
              void this.refreshRepository(scope, skipGraph, options)
            })
            return { status: 'ok' as const, data: { branches: branches.data, status: status.data,
              graph: graph?.status === 'ok' ? graph.data : null, rows } }
          }, () => current() !== null)
          const settled = current()
          if (settled === null) {
            const owner = this.resolveTab(scope)
            if (owner !== null && generation === owner.handles.refreshGeneration
              && loadGeneration === owner.handles.loadGeneration && repoPath === owner.state.repoPath
              && captured.status === 'error' && !isRepositoryChangeCode(captured.error.code)
              && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(captured.error.code)) {
              failRepositoryRefresh(owner.state, captured.error)
            } else tasks.abandon(task)
            return false
          }
          if (captured.status === 'superseded') { settled.state.refreshState = 'idle'; tasks.abandon(task); return false }
          if (captured.status === 'error') {
            if (isRepositoryChangeCode(captured.error.code)) settled.handles.graphStale = true
            if (isRefreshTransient(captured.error)) options.onTransient?.()
            failRepositoryRefresh(settled.state, captured.error)
            return false
          }
          if (captured.data === undefined) {
            failRepositoryRefresh(settled.state, { code: 'validation', message: SHELL_COPY.invalidDto })
            return false
          }
          const { graph, rows } = captured.data
          const { branches, status } = captured.data
          const sameGraph = graph === null || settled.state.commitGraph.length === graph.nodes.length
            && settled.state.commitGraph.every((commit, index) => commit.sha === graph.nodes[index]!.sha)
          const sameWorktrees = sameMetadata(settled.state.worktreeRows, rows)
          const selectedCommit = selectedCommitOf(settled.state)
          if (selectedCommit !== undefined) this.rememberIndexedCommit(selectedCommit, scope)
          if (!sameMetadata(settled.state.branches, branches)) settled.state.branches = branches
          settled.state.branchesLoaded = true
          settled.state.branchLoadError = null
          if (!sameMetadata(settled.state.status, status)) settled.state.status = status
          if (graph !== null) {
            if (!sameGraph) settled.state.commitGraph = graph.nodes
            settled.state.commitGraphLayout = graph.layout
          }
          if (graph !== null) {
            settled.state.graphLoadError = null
            settled.handles.graphStale = false
          }
          settled.state.error = null
          settled.state.stagingError = null
          if (!sameWorktrees) settled.state.worktreeRows = rows
          settled.state.worktreeLoadState = 'ready'
          settled.state.worktreeError = null
          worktreeGeneration = ++settled.handles.worktreeGeneration
          statusGeneration = ++settled.handles.statusGeneration
          if (rows.every(row => row.error === null)) ++settled.handles.worktreeScanGeneration
          abandonStatusTask(toRaw(this), entryKey)
          const confirmation = settled.state.worktreeConfirmation
          if (confirmation !== null && confirmation.kind === 'remove' && confirmation.repoPath === repoPath) {
            const [path] = confirmation.paths
            if (path === undefined) {
              settled.state.worktreeConfirmation = null
              settled.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.missing }
            } else {
              this.requestWorktreeRemoval(path, scope)
            }
          } else {
            settled.state.worktreeConfirmation = null
          }
          settled.state.discardConfirmation = null
          settled.state.refreshState = 'ready'
          ++settled.state.refreshRevision
          if (graph !== null) ++settled.state.graphRefreshRevision
          options.onStatusApplied?.()
          return true
        } catch (reason: unknown) {
          const failed = current()
          if (failed === null) return false
          const error = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
          if (isRepositoryChangeCode(error.code)) failed.handles.graphStale = true
          if (isRefreshTransient(error)) options.onTransient?.()
          failRepositoryRefresh(failed.state, error)
          return false
        } finally {
          const slice = this.resolveTab(scope)
          if (slice !== null && generation === slice.handles.refreshGeneration
            && slice.state.refreshState === 'loading') slice.state.refreshState = 'idle'
        }
      })()
      if (pending !== undefined) tasks.abandon(pending.task)
      entries.set(entryKey, { repoPath, loadGeneration, refreshGeneration: generation, skipGraph, task, result: promise })
      void promise.then(refreshed => {
        if (entries.get(entryKey)?.result === promise) entries.delete(entryKey)
        const slice = this.resolveTab(scope)
        const failure = slice !== null && generation === slice.handles.refreshGeneration
          && slice.state.refreshState === 'error' ? slice.state.refreshError : null
        if (failure !== null && (isRepositoryChangeCode(failure.code) || isTransientBusy(failure))) tasks.abandon(task)
        else if (failure !== null) {
          const retry = remoteRefusalRetry(repoPath, failure) ?? (slice?.state.loadState === 'ready'
            ? retryAlways(() => { void this.refreshRepository(scope) }) : null)
          tasks.fail(task, failure.message, retry, !holdsCommandLock, failure.code)
        }
        else if (refreshed) tasks.settle(task)
        else tasks.abandon(task)
      })
      return promise
    },
    async mutateStaging(key: string, operation: () => Promise<Result<unknown, IpcError>>, tabId: TabId | null = null,
      waitForRefresh = true, publishFailure = true, messageOperation = key, onBusy?: (error: IpcError) => void): Promise<boolean> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return false
      if (tab.state.branchCheckoutPending || tab.state.stagingPending[key] || tab.state.stagingPending[REPOSITORY_COMMAND_LOCK]) {
        tab.state.stagingError = { code: 'validation', message: STAGING_COPY.busy }
        if (publishFailure) publishStagingFailure(tab.state.repoPath, messageOperation, tab.state.stagingError)
        return false
      }
      this.cancelRepositoryRefresh(scope)
      const repoPath = tab.state.repoPath
      const generation = tab.handles.loadGeneration
      if (repoPath === null) {
        tab.state.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        if (publishFailure) publishStagingFailure(null, messageOperation, tab.state.stagingError)
        return false
      }
      tab.state.stagingPending[key] = true
      tab.state.stagingError = null
      const tasks = useBackgroundTasksStore()
      const task = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'component-progress', repoPath,
        subject: STAGING_COPY.staging, identityKey: messageOperation })
      const busy = (code: IpcError['code']): false => {
        const error: IpcError = { code, message: STAGING_COPY.leaseBusy }
        onBusy?.(error)
        if (publishFailure) {
          const available = () => {
            const live = this.resolveTab(scope)
            return live !== null && live.state.repoPath === repoPath && live.handles.loadGeneration === generation
          }
          const retry: BackgroundTaskRetry = { available, run: () => {
            if (available()) void this.mutateStaging(key, operation, scope, waitForRefresh, publishFailure, messageOperation)
          } }
          tasks.fail(task, error.message, retry, false, error.code, false, undefined, true)
        }
        return false
      }
      try {
        const result = await retryTransientRead(operation, { onRetry: () => {
          tasks.describe(task, STAGING_COPY.waitingForLease)
          tasks.reveal(task)
        } })
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.loadGeneration || repoPath !== live.state.repoPath) return false
        if (result.status === 'error' && isTransientBusy(result.error) && !isSchedulerSaturated(result.error)) {
          return busy(result.error.code)
        }
        if (result.status === 'error') {
          live.state.stagingError = result.error
          if (publishFailure) publishStagingFailure(repoPath, messageOperation, result.error)
          return false
        }
        const statusRefresh = this.refreshStagingStatus(scope)
        const refreshFailed = (reason: unknown): void => {
          const settled = this.resolveTab(scope)
          if (settled !== null && generation === settled.handles.loadGeneration && repoPath === settled.state.repoPath) {
            settled.state.stagingError = toIpcError(reason, STAGING_COPY.failed)
            if (publishFailure) publishStagingFailure(repoPath, messageOperation, settled.state.stagingError)
          }
        }
        void this.loadDiff(false, scope).catch(refreshFailed)
        if (waitForRefresh) await statusRefresh
        else void statusRefresh.catch(refreshFailed)
        resolveStagingFailure(repoPath, messageOperation)
        return true
      } catch (reason: unknown) {
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.loadGeneration || repoPath !== live.state.repoPath) return false
        if (isTransientBusy(reason) && !isSchedulerSaturated(reason)) {
          const code = ipcErrorCode(reason)
          if (code === undefined || !isIpcErrorCode(code)) throw reason
          return busy(code)
        }
        if (isRecord(reason) && typeof reason.code === 'string' && isIpcErrorCode(reason.code)
          && typeof reason.message === 'string') {
          live.state.stagingError = { code: reason.code, message: reason.message }
        } else {
          live.state.stagingError = toIpcError(reason, STAGING_COPY.failed)
        }
        if (publishFailure) publishStagingFailure(repoPath, messageOperation, live.state.stagingError)
        return false
      } finally {
        tasks.abandon(task)
        const live = this.resolveTab(scope)
        if (live !== null && generation === live.handles.loadGeneration && repoPath === live.state.repoPath) {
          delete live.state.stagingPending[key]
        }
      }
    },
    async refreshStagingStatus(tabId: TabId | null = null): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      this.cancelRepositoryRefresh(scope)
      const repoPath = tab.state.repoPath
      const taskKey = scope ?? UNATTACHED_TAB_KEY
      abandonStatusTask(toRaw(this), taskKey)
      const generation = ++tab.handles.statusGeneration
      const repositoryGeneration = tab.handles.loadGeneration
      if (repoPath === null) return
      const tasks = useBackgroundTasksStore()
      let job = await ephemeralJobId(STATUS_JOB_PREFIX, [repoPath])
      let statusAttempted = false
      const task = tasks.begin({ kind: 'refresh', repoPath, job })
      statusTaskEntries(toRaw(this)).set(taskKey, task)
      try {
        const result = await retryRefreshRead(() => retryTransientRead(async () => {
          if (statusAttempted) job = await ephemeralJobId(STATUS_JOB_PREFIX, [repoPath])
          statusAttempted = true
          tasks.setJob(task, job)
          return fetchRepositoryStatus(repoPath, job, toRaw(this))
        }, { retryRepositoryChange: false, retrySchedulerSaturated: false }), () => {
          const live = this.resolveTab(scope)
          return live !== null && generation === live.handles.statusGeneration
            && repositoryGeneration === live.handles.loadGeneration && repoPath === live.state.repoPath
        }, reason => isSchedulerSaturated(reason)
          || ipcErrorCode(reason) === TRANSIENT_ERROR_CODE.repositoryScopeBusy)
        const live = this.resolveTab(scope)
        if (result.status === 'superseded') { tasks.abandon(task); return }
        if (result.status === 'ok' && live !== null && generation === live.handles.statusGeneration
          && repositoryGeneration === live.handles.loadGeneration && !isSuperseded(result)) tasks.submitted(task, job,
          () => { void this.refreshStagingStatus(scope) })
        if (live === null || generation !== live.handles.statusGeneration
          || repositoryGeneration !== live.handles.loadGeneration || isSuperseded(result)) { tasks.abandon(task); return }
        if (result.status === 'error') {
          const busy = isTransientBusy(result.error) && !isSchedulerSaturated(result.error)
          if (!busy) live.state.stagingError = result.error
          if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(result.error.code)) {
            transitionRepositoryUnavailable(live.state, result.error)
          }
          tasks.fail(task, result.error.message, retryAlways(() => { void this.refreshStagingStatus(scope) }),
            !busy, result.error.code, false, undefined, busy)
        } else if (!isRepositoryStatus(result.data)) {
          const error: IpcError = { code: 'validation', message: SHELL_COPY.invalidDto }
          live.state.stagingError = error
          tasks.fail(task, error.message, null, true, error.code)
        } else {
          live.state.status = result.data
          tasks.settle(task)
        }
      } catch (reason: unknown) {
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.statusGeneration
          || repositoryGeneration !== live.handles.loadGeneration) { tasks.abandon(task); return }
        const error = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
        const busy = isTransientBusy(error) && !isSchedulerSaturated(error)
        if (!busy) live.state.stagingError = error
        if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) {
          transitionRepositoryUnavailable(live.state, error)
        }
        tasks.fail(task, error.message, retryAlways(() => { void this.refreshStagingStatus(scope) }),
          !busy, error.code, false, undefined, busy)
      } finally {
        const entries = statusTaskEntries(toRaw(this))
        if (entries.get(taskKey) === task) entries.delete(taskKey)
      }
    },
    async mutateFiles(paths: readonly string[], verb: StagingVerb, tabId: TabId | null = null): Promise<void> {
      const owner = tabId ?? this.activeTabId
      if (owner === null) return
      const tab = this.resolveTab(owner)
      if (tab === null || tab.state.repoPath === null || tab.state.stagingBatch.pending) return
      const repoPath = tab.state.repoPath
      const generation = tab.handles.loadGeneration
      const targets = [...new Set(paths)]
      if (targets.length === 0) return
      const current = () => {
        const live = this.resolveTab(owner)
        return live !== null && live.state.repoPath === repoPath && live.handles.loadGeneration === generation ? live : null
      }
      tab.state.stagingBatch = { pending: true, progress: { verb, current: 0, total: targets.length }, failures: [] }
      const tasks = useBackgroundTasksStore()
      const task = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'component-progress', repoPath,
        subject: verb === 'stage' ? STAGING_COPY.staging : STAGING_COPY.unstaging })
      let missingWorktreeFailure: IpcError | null = null
      const busyFailure: { error: IpcError | null; remaining: string[] } = { error: null, remaining: [] }
      try {
        for (const [index, path] of targets.entries()) {
          const live = current()
          if (live === null) return
          live.state.stagingBatch = { ...live.state.stagingBatch, progress: { verb, current: index + 1, total: targets.length } }
          let failure: IpcError | null = null
          try {
            const completed = await this.mutateFile(path, verb, owner, false, error => {
              busyFailure.error = error
              busyFailure.remaining = targets.slice(index)
            })
            const settled = current()
            if (settled === null) return
            if (!completed) failure = busyFailure.error ?? settled.state.stagingError ?? { code: 'validation', message: STAGING_COPY.failed }
          } catch (reason: unknown) {
            failure = repositoryIpcError(reason, STAGING_COPY.failed)
          }
          const settled = current()
          if (settled === null) return
          if (failure !== null) {
            settled.state.stagingBatch = { ...settled.state.stagingBatch, failures: [...settled.state.stagingBatch.failures, { path, message: failure.message }] }
            if (WORKTREE_MISSING_ERROR_CODES.has(failure.code)) {
              missingWorktreeFailure = failure
              void this.loadWorktrees(owner)
              return
            }
            return
          }
          tasks.report(task, index + 1, targets.length)
        }
      } finally {
        const live = current()
        if (live === null) tasks.abandon(task)
        else {
          live.state.stagingBatch = { ...live.state.stagingBatch, pending: false, progress: null }
          const failure = live.state.stagingBatch.failures[0]
          const exhaustedBusy = busyFailure.error
          if (failure === undefined) tasks.settle(task)
          else if (missingWorktreeFailure !== null) tasks.fail(task, missingWorktreeFailure.message,
            null, true, missingWorktreeFailure.code)
          else if (exhaustedBusy !== null) {
            const available = () => current() !== null
            const retry: BackgroundTaskRetry = { available, run: () => {
              if (available()) void this.mutateFiles(busyFailure.remaining, verb, owner)
            } }
            tasks.fail(task, STAGING_COPY.failureDetail(failure.path, exhaustedBusy.message),
              retry, false, exhaustedBusy.code, false, undefined, true)
          }
          else tasks.fail(task, STAGING_COPY.failureDetail(failure.path, failure.message), null)
        }
      }
    },
    async mutateFile(path: string, verb: StagingVerb, tabId: TabId | null = null, publishFailure = true,
      onBusy?: (error: IpcError) => void): Promise<boolean> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return false
      const repoPath = tab.state.repoPath
      if (repoPath === null || !tab.state.status?.entries.some((entry) => entry.path === path)) {
        tab.state.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        if (publishFailure) publishStagingFailure(repoPath, JSON.stringify([verb, stagingKey('file', path)]), tab.state.stagingError)
        return false
      }
      const generation = tab.handles.loadGeneration
      const previousStatus = tab.state.status
      if (previousStatus !== null) {
        tab.state.status = {
          ...previousStatus,
          entries: previousStatus.entries.map(entry => entry.path !== path ? entry : {
            ...entry,
            indexStatus: verb === 'stage'
              ? entry.worktreeStatus === 'untracked' ? 'added' : entry.worktreeStatus
              : isConflictedEntry(entry) ? entry.indexStatus : 'unmodified',
          }),
        }
      }
      const key = stagingKey('file', path)
      const completed = await this.mutateStaging(key, () => verb === 'stage'
        ? commands.stageFile(repoPath, path) : commands.unstageFile(repoPath, path), scope, true, publishFailure,
      JSON.stringify([verb, key]), onBusy)
      if (!completed) {
        const live = this.resolveTab(scope)
        if (live !== null && previousStatus !== null
          && generation === live.handles.loadGeneration && repoPath === live.state.repoPath) {
          live.state.status = previousStatus
        }
      }
      return completed
    },
    async ignoreFile(path: string, tabId: TabId | null = null): Promise<boolean> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return false
      const repoPath = tab.state.repoPath
      if (repoPath === null || !tab.state.status?.entries.some((entry) => entry.path === path)) {
        tab.state.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        publishStagingFailure(repoPath, stagingKey('ignore', path), tab.state.stagingError)
        return false
      }
      return this.mutateStaging(stagingKey('ignore', path), () => commands.ignoreFile(repoPath, path), scope)
    },
    async saveWorkingFile(path: string, content: string, version: WorkingFileVersion, tabId: TabId | null = null): Promise<IpcError | null> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      const invalid: IpcError = { code: 'validation', message: STAGING_COPY.invalid }
      const operation = stagingKey('source', path)
      if (tab === null) {
        publishStagingFailure(null, operation, invalid)
        return invalid
      }
      const repoPath = tab.state.repoPath
      if (repoPath === null || tab.state.diffLoadState !== 'ready' || tab.state.diffTarget.kind !== 'workdirToIndex'
        || !tab.state.diffFiles.some((file) => !file.binary && (file.newPath ?? file.oldPath) === path)) {
        tab.state.stagingError = invalid
        publishStagingFailure(repoPath, operation, invalid)
        return invalid
      }
      const saved = await this.mutateStaging(operation, async (): Promise<Result<unknown, IpcError>> => {
        const result = await commands.saveWorkingFile(repoPath, { path, content, version })
        if (result.status === 'ok' && !isWorkingFileSave(result.data, path)) return { status: 'error', error: invalid }
        return result
      }, scope)
      if (saved) return null
      return this.resolveTab(scope)?.state.stagingError ?? { code: 'ipc', message: STAGING_COPY.failed }
    },
    async mutateHunk(id: string, verb: StagingVerb, tabId: TabId | null = null, lines: HunkLineSelection = { kind: 'wholeHunk' }): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const repoPath = tab.state.repoPath
      const target = verb === 'stage' ? 'workdirToIndex' : 'indexToHead'
      const source = this.staleHunkSource(tab, id, lines)
      if (repoPath === null || tab.state.diffLoadState !== 'ready' || tab.state.diffTarget.kind !== target || source === null) {
        tab.state.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        publishStagingFailure(repoPath, JSON.stringify([verb, stagingKey('hunk', id)]), tab.state.stagingError)
        return
      }
      const key = stagingKey('hunk', id)
      await this.mutateStaging(key, () => applyWithStaleRefresh(source, selection => verb === 'stage'
        ? commands.stageHunk(repoPath, selection) : commands.unstageHunk(repoPath, selection),
      () => this.refreshStaleHunk(scope, source)), scope, false, true,
      JSON.stringify([verb, key]))
    },
    staleHunkSource(tab: RepositoryTabSlice, id: string, lines: HunkLineSelection): StaleHunkSource | null {
      for (const file of tab.state.diffFiles) {
        const path = diffFilePath(file)
        if (file.binary || path === null) continue
        const hunk = file.hunks.find(item => item.selection?.id === id)
        if (hunk !== undefined && validHunkLines(hunk, lines)) {
          return { path, hunk: structuredClone(toRaw(hunk)), selection: { id, lines: copyHunkLines(lines) } }
        }
      }
      return null
    },
    async refreshStaleHunk(scope: TabId | null, source: StaleHunkSource): Promise<RefreshedHunk> {
      const busy: { error: IpcError | null } = { error: null }
      await this.loadDiff(true, scope, source.path, error => { busy.error = error })
      const live = this.resolveTab(scope)
      if (busy.error !== null && live !== null && live.state.diffLoadState === 'idle') {
        return { kind: 'busy', error: busy.error }
      }
      if (live === null || live.state.diffLoadState !== 'ready') {
        return { kind: 'unresolved', reason: STALE_HUNK_REASON.refreshFailed }
      }
      return resolveRefreshedHunk(live.state.diffFiles, source)
    },
    requestDiscard(id: string, tabId: TabId | null = null, lines: HunkLineSelection = { kind: 'wholeHunk' }): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      tab.state.discardConfirmation = null
      const file = tab.state.diffFiles.find((item) => !item.binary && item.hunks.some((hunk) => hunk.selection?.id === id))
      const hunk = file?.hunks.find((item) => item.selection?.id === id)
      const path = file?.newPath ?? file?.oldPath
      const repoPath = tab.state.repoPath
      if (repoPath === null || tab.state.diffLoadState !== 'ready' || tab.state.diffTarget.kind !== 'workdirToIndex'
        || hunk === undefined || path === null || path === undefined || !validHunkLines(hunk, lines)) {
        tab.state.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        publishStagingFailure(repoPath, JSON.stringify([STAGING_COPY.discard, stagingKey('hunk', id)]), tab.state.stagingError)
        return
      }
      if (tab.state.stagingPending[stagingKey('hunk', id)]) return
      tab.state.discardConfirmation = { id, path, header: hunk.header, repoPath, generation: tab.handles.diffGeneration,
        lines: copyHunkLines(lines), hunk: structuredClone(toRaw(hunk)) }
      useBackgroundTasksStore().warn({ kind: 'component-progress', repoPath,
        subject: STAGING_COPY.discard, identityKey: id }, STAGING_COPY.warning)
    },
    cancelDiscard(tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      tab.state.discardConfirmation = null
    },
    async confirmDiscard(tabId: TabId | null = null): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const confirmation = tab.state.discardConfirmation
      tab.state.discardConfirmation = null
      if (confirmation === null || confirmation.repoPath !== tab.state.repoPath
        || confirmation.generation !== tab.handles.diffGeneration || tab.state.diffTarget.kind !== 'workdirToIndex') {
        tab.state.stagingError = { code: 'validation', message: STAGING_COPY.invalid }
        publishStagingFailure(tab.state.repoPath, JSON.stringify([STAGING_COPY.discard, confirmation?.id]), tab.state.stagingError)
        return
      }
      const key = stagingKey('hunk', confirmation.id)
      const source: StaleHunkSource = { path: confirmation.path, hunk: confirmation.hunk,
        selection: { id: confirmation.id, lines: copyHunkLines(confirmation.lines) } }
      const completed = await this.mutateStaging(key,
        () => applyWithStaleRefresh(source, selection => commands.discardHunk(confirmation.repoPath, selection),
          () => this.refreshStaleHunk(scope, source)),
        scope, false, true, JSON.stringify([STAGING_COPY.discard, key]))
      if (completed) useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath: confirmation.repoPath,
        subject: STAGING_COPY.discard, identityKey: confirmation.id })
    },

    resetWorktrees(tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      if (tab.state.repoPath !== null) worktreeLoadEntries(toRaw(this)).delete(tab.state.repoPath)
      ++tab.handles.worktreeGeneration
      ++tab.handles.worktreeMutationGeneration
      ++tab.handles.agentWorktreeLeaseGeneration
      tab.state.worktreeRows = []
      tab.state.worktreeLoadState = 'idle'
      Object.assign(tab.state, { worktreeError: null })
      const currentScope = tab.state.unavailableScope
      if (currentScope === 'worktree') Object.assign(tab.state, { unavailableScope: null })
      tab.state.worktreeMutationPending = false
      tab.state.worktreeConfirmation = null
      tab.state.agentWorktreeLeases = []
      Object.assign(tab.state, { agentWorktreeLeasesUnavailable: false })
    },
    resetWorktreeDraft(tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      tab.state.worktreeDraft = emptyWorktreeDraft()
    },
    setWorktreeDraftBranch(branch: string, tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      tab.state.worktreeDraft = { ...tab.state.worktreeDraft, branch }
    },
    loadWorktrees(tabId: TabId | null = null, lazy = false): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null || tab.state.worktreeMutationPending || tab.state.repoPath === null
        || tab.state.loadState === 'error' && tab.state.error !== null
          && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(tab.state.error.code)
        || tab.state.refreshError !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(tab.state.refreshError.code)) return Promise.resolve()
      const repoPath = tab.state.repoPath
      const entries = worktreeLoadEntries(toRaw(this))
      const pending = entries.get(repoPath)
      const listing = pending ?? retryTransientRead(() => commands.listWorktrees(repoPath))
      if (pending === undefined) {
        entries.set(repoPath, listing)
        void listing.then(() => {
          if (entries.get(repoPath) === listing) entries.delete(repoPath)
        }, () => {
          if (entries.get(repoPath) === listing) entries.delete(repoPath)
        })
      }
      const load = this.performWorktreeLoad(scope, lazy, listing)
      const completions = worktreeCompletionEntries(toRaw(this))
      completions.set(scope, load)
      void load.then(() => {
        if (completions.get(scope) === load) completions.delete(scope)
      }, () => {
        if (completions.get(scope) === load) completions.delete(scope)
      })
      return load
    },
    async performWorktreeLoad(scope: TabId | null, lazy: boolean, listing: Promise<Result<Worktree[], IpcError>>): Promise<void> {
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const repoPath = tab.state.repoPath
      const generation = ++tab.handles.worktreeGeneration
      const confirmation = tab.state.worktreeConfirmation?.kind === 'remove'
        && tab.state.worktreeConfirmation.repoPath === repoPath ? tab.state.worktreeConfirmation : null
      tab.state.worktreeConfirmation = confirmation
      tab.state.worktreeError = null
      if (tab.state.unavailableScope === 'worktree') tab.state.unavailableScope = null
      if (repoPath === null) {
        this.resetWorktrees(scope)
        return
      }
      tab.state.worktreeLoadState = 'loading'
      const tasks = useBackgroundTasksStore()
      const task = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'component-progress', repoPath,
        subject: WORKTREE_COPY.loading })
      const deferTransient = (error: IpcError, live: RepositoryTabSlice): boolean => {
        if (!isRepositoryChangeCode(error.code) && !isTransientBusy(error)) return false
        live.state.worktreeLoadState = live.state.worktreeRows.length > 0 ? 'ready' : 'idle'
        tasks.abandon(task)
        setTimeout(() => {
          const current = this.resolveTab(scope)
          if (current !== null && current.state.repoPath === repoPath
            && current.handles.worktreeGeneration === generation
            && current.state.unavailableScope !== 'repository'
            && !current.state.worktreeMutationPending) void this.loadWorktrees(scope, lazy)
        }, REPOSITORY_REFRESH.watchRetryInitialMs)
        return true
      }
      try {
        const result = await listing
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.worktreeGeneration || repoPath !== live.state.repoPath) {
          tasks.abandon(task)
          return
        }
        if (result.status === 'error') {
          if (deferTransient(result.error, live)) return
          if (live.state.worktreeConfirmation === confirmation) live.state.worktreeConfirmation = null
          live.state.worktreeError = result.error
          if (!live.state.worktreeMutationPending) live.state.worktreeRows = []
          recordWorktreeUnavailable(live.state, result.error)
          live.state.worktreeLoadState = 'error'
          tasks.fail(task, result.error.message, retryAlways(() => { void this.loadWorktrees(scope) }), true, result.error.code)
          return
        }
        if (!isWorktreeList(result.data)) {
          if (live.state.worktreeConfirmation === confirmation) live.state.worktreeConfirmation = null
          live.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.invalid }
          if (!live.state.worktreeMutationPending) live.state.worktreeRows = []
          live.state.worktreeLoadState = 'error'
          tasks.fail(task, WORKTREE_COPY.invalid, retryAlways(() => { void this.loadWorktrees(scope) }), true, 'validation')
          return
        }
        const rows = lazy
          ? { status: 'ok' as const, data: result.data.map((worktree): WorktreeRow => {
            const status = live.state.loadState === 'ready' ? live.state.status : null
            return {
              worktree,
              state: worktree.path === repoPath && status !== null
                ? { worktree, cleanupRecovery: [], isCurrent: true, status } : null,
              error: null,
            }
          }) }
          : await fetchWorktreeRows(repoPath, result.data)
        const settled = this.resolveTab(scope)
        if (settled === null || generation !== settled.handles.worktreeGeneration
          || repoPath !== settled.state.repoPath) {
          tasks.abandon(task)
          return
        }
        if (rows.status === 'error') {
          if (deferTransient(rows.error, settled)) return
          settled.state.worktreeError = rows.error
          settled.state.worktreeRows = []
          recordWorktreeUnavailable(settled.state, rows.error)
          settled.state.worktreeLoadState = 'error'
          tasks.fail(task, rows.error.message, retryAlways(() => { void this.loadWorktrees(scope) }), true, rows.error.code)
          return
        }
        settled.state.worktreeRows = rows.data
        settled.state.worktreeLoadState = 'ready'
        useMessagesStore().dismissKey(JSON.stringify(['worktree-status', repoPath, null]))
        for (const row of rows.data) {
          if (row.error === null) useMessagesStore().dismissKey(JSON.stringify(['worktree-status', repoPath, row.worktree.path]))
        }
        const rowFailure = rows.data.find(row => row.error !== null)?.error ?? null
        if (rowFailure === null) {
          ++settled.handles.worktreeScanGeneration
          tasks.settle(task)
        }
        else tasks.fail(task, rowFailure.message, retryAlways(() => { void this.loadWorktrees(scope) }), true, rowFailure.code)
        if (confirmation !== null && settled.state.worktreeConfirmation === confirmation) {
          const [path] = confirmation.paths
          if (path === undefined) {
            settled.state.worktreeConfirmation = null
            settled.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.missing }
          } else {
            this.requestWorktreeRemoval(path, scope)
          }
        }
      } catch (reason: unknown) {
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.worktreeGeneration || repoPath !== live.state.repoPath) {
          tasks.abandon(task)
          return
        }
        const error = repositoryIpcError(reason, WORKTREE_COPY.unavailable)
        if (deferTransient(error, live)) return
        if (live.state.worktreeConfirmation === confirmation) live.state.worktreeConfirmation = null
        live.state.worktreeError = worktreeError(reason)
        recordWorktreeUnavailable(live.state, error)
        live.state.worktreeLoadState = 'error'
        tasks.fail(task, error.message, retryAlways(() => { void this.loadWorktrees(scope) }), true, error.code)
      }
    },
    async loadLazyWorktreeStatuses(tabId: TabId | null = null): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const repoPath = tab.state.repoPath
      if (repoPath === null) return
      const generation = tab.handles.worktreeGeneration
      const loadGeneration = tab.handles.loadGeneration
      const epoch = this.activeTabEpoch
      const current = () => {
        const live = this.resolveTab(scope)
        return live !== null && this.activeTabEpoch === epoch
          && generation === live.handles.worktreeGeneration
          && loadGeneration === live.handles.loadGeneration && repoPath === live.state.repoPath
          && !live.state.worktreeMutationPending ? live : null
      }
      const live = current()
      if (live === null) return
      const pending: { index: number; worktree: Worktree }[] = []
      for (const [index, row] of live.state.worktreeRows.entries()) {
        if (row.state === null && row.error === null) pending.push({ index, worktree: row.worktree })
      }
      if (pending.length === 0) return
      const updates = await fetchWorktreeRows(repoPath, pending.map(item => item.worktree))
      const settled = current()
      if (settled === null) return
      if (updates.status === 'error') {
        if (isRepositoryChangeCode(updates.error.code) || isTransientBusy(updates.error)) {
          setTimeout(() => {
            if (current() !== null) void this.loadLazyWorktreeStatuses(scope)
          }, REPOSITORY_REFRESH.watchRetryInitialMs)
          return
        }
        transitionRepositoryUnavailable(settled.state, updates.error)
        this.publishLazyWorktreeFailure(repoPath, null, updates.error)
        return
      }
      useMessagesStore().dismissKey(JSON.stringify(['worktree-status', repoPath, null]))
      for (const [position, item] of pending.entries()) {
        const row = settled.state.worktreeRows[item.index]
        if (row?.state === null && row.error === null) {
          const update = updates.data[position]
          if (update === undefined) continue
          settled.state.worktreeRows[item.index] = update
          if (update.error !== null) this.publishLazyWorktreeFailure(repoPath, item.worktree.path, update.error)
          else useMessagesStore().dismissKey(JSON.stringify(['worktree-status', repoPath, item.worktree.path]))
        }
      }
    },
    async prepareWorktreeRemoval(path: string): Promise<void> {
      const scope = this.activeTabId
      const epoch = this.activeTabEpoch
      const tab = this.resolveTab(scope)
      if (tab === null || tab.state.worktreeMutationPending || tab.state.worktreeLoadState !== 'ready') return
      const repoPath = tab.state.repoPath
      const generation = tab.handles.worktreeGeneration
      const row = tab.state.worktreeRows.find(item => item.worktree.path === path)
      if (repoPath === null || row === undefined || row.state !== null || row.worktree.locked) {
        this.requestWorktreeRemoval(path, scope)
        return
      }
      tab.state.worktreeError = null
      tab.state.worktreeConfirmation = null
      const current = () => {
        const live = this.resolveTab(scope)
        return this.activeTabId === scope && this.activeTabEpoch === epoch && live !== null && live.state.repoPath === repoPath
          && live.handles.worktreeGeneration === generation && !live.state.worktreeMutationPending
          ? live : null
      }
      try {
        const result = await retryTransientRead(() => commands.getWorktreeState(repoPath, path))
        const live = current()
        if (live === null) return
        if (result.status === 'error') {
          live.state.worktreeError = result.error
          this.publishWorktreeActionFailure(result.error, repoPath, path)
          return
        }
        if (!isWorktreeState(result.data) || result.data.worktree.path !== path) {
          live.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.invalid }
          this.publishWorktreeActionFailure(live.state.worktreeError, repoPath, path)
          return
        }
        live.state.worktreeRows = live.state.worktreeRows.map(item => item.worktree.path === path
          ? { worktree: result.data.worktree, state: result.data, error: null } : item)
        useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath,
          subject: WORKTREE_COPY.heading, identityKey: path })
        this.requestWorktreeRemoval(path, scope)
      } catch (reason: unknown) {
        const live = current()
        if (live !== null) {
          live.state.worktreeError = worktreeError(reason)
          this.publishWorktreeActionFailure(live.state.worktreeError, repoPath, path)
        }
      }
    },
    requestWorktreeRemoval(path: string, tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      if (tab.state.worktreeMutationPending || tab.state.worktreeLoadState !== 'ready') return
      const row = tab.state.worktreeRows.find((item) => item.worktree.path === path)
      tab.state.worktreeConfirmation = null
      const repoPath = tab.state.repoPath
      if (repoPath === null || row === undefined || row.state === null) {
        tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.missing }
        return
      }
      if (row.state.isCurrent || row.worktree.locked || row.state.worktree.locked) {
        tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.protected }
        return
      }
      tab.state.worktreeError = null
      tab.state.worktreeConfirmation = {
        kind: 'remove', repoPath, paths: [path], generation: tab.handles.worktreeGeneration,
      }
    },
    requestWorktreeRegistrationRemoval(path: string, tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null || tab.state.worktreeMutationPending || tab.state.worktreeLoadState !== 'ready') return
      const row = tab.state.worktreeRows.find(item => item.worktree.path === path)
      const repoPath = tab.state.repoPath
      tab.state.worktreeConfirmation = null
      if (repoPath === null || row === undefined || row.worktree.unavailableReason !== 'permissionDenied') {
        tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.missing }
        return
      }
      if (row.worktree.locked || row.state?.isCurrent === true) {
        tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.protected }
        return
      }
      tab.state.worktreeError = null
      tab.state.worktreeConfirmation = {
        kind: 'removeRegistration', repoPath, paths: [path], generation: tab.handles.worktreeGeneration,
      }
    },
    requestWorktreePrune(tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      if (tab.state.worktreeMutationPending || tab.state.worktreeLoadState !== 'ready') return
      const paths = tab.state.worktreeRows.filter((row) => row.worktree.prunable).map((row) => row.worktree.path)
      const repoPath = tab.state.repoPath
      if (repoPath === null || paths.length === 0) {
        tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.missing }
        return
      }
      tab.state.worktreeError = null
      tab.state.worktreeConfirmation = {
        kind: 'prune', repoPath, paths, generation: tab.handles.worktreeGeneration,
      }
    },
    cancelWorktreeConfirmation(tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      tab.state.worktreeConfirmation = null
    },
    async confirmWorktreeMutation(tabId: TabId | null = null): Promise<boolean> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return false
      const confirmation = tab.state.worktreeConfirmation
      if (confirmation === null || confirmation.repoPath !== tab.state.repoPath
        || confirmation.generation !== tab.handles.worktreeGeneration) {
        tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.stale }
        return false
      }
      if (confirmation.kind === 'remove') {
        const [path] = confirmation.paths
        if (path === undefined) {
          tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.missing }
          return false
        }
        this.requestWorktreeRemoval(path, scope)
        if (tab.state.worktreeConfirmation === null) return false
        return this.mutateWorktree(() => commands.removeWorktree(confirmation.repoPath, path, false), isWorktreeState, scope)
      }
      if (confirmation.kind === 'removeRegistration') {
        const [path] = confirmation.paths
        const row = tab.state.worktreeRows.find(item => item.worktree.path === path)
        if (path === undefined || row?.worktree.unavailableReason !== 'permissionDenied' || row.worktree.locked) {
          tab.state.worktreeConfirmation = null
          tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.stale }
          return false
        }
        return this.mutateWorktree(() => commands.removeWorktreeRegistration(confirmation.repoPath, path), isWorktreeState, scope)
      }
      if (confirmation.kind === 'breakLease') {
        const ok = await this.mutateWorktree(
          () => commands.breakAgentWorktreeLease(confirmation.repoPath, confirmation.leaseId),
          () => true,
          scope,
        )
        await this.loadAgentWorktreeLeases(scope)
        return ok
      }
      return this.mutateWorktree(() => commands.pruneWorktrees(confirmation.repoPath), isWorktreePruneResult, scope,
        true, data => worktreePruneAttention(data))
    },
    requestBreakAgentWorktreeLease(leaseId: string, tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      if (tab.state.worktreeMutationPending || tab.state.worktreeLoadState !== 'ready') return
      const repoPath = tab.state.repoPath
      const lease = tab.state.agentWorktreeLeases.find((entry) => entry.leaseId === leaseId)
      if (repoPath === null || lease === undefined) {
        tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.missing }
        return
      }
      tab.state.worktreeError = null
      tab.state.worktreeConfirmation = {
        kind: 'breakLease',
        repoPath,
        paths: [lease.worktreePath],
        generation: tab.handles.worktreeGeneration,
        leaseId: lease.leaseId,
        owner: lease.owner,
        taskId: lease.taskId,
      }
    },
    async loadAgentWorktreeLeases(tabId: TabId | null = null): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const repoPath = tab.state.repoPath
      if (repoPath === null) {
        tab.state.agentWorktreeLeases = []
        tab.state.agentWorktreeLeasesUnavailable = false
        return
      }
      const generation = ++tab.handles.agentWorktreeLeaseGeneration
      try {
        const result = await commands.listAgentWorktreeLeases(repoPath)
        const live = this.resolveTab(scope)
        if (live === null || generation !== live.handles.agentWorktreeLeaseGeneration || repoPath !== live.state.repoPath) return
        if (result.status === 'ok' && isAgentWorktreeLeaseList(result.data)) {
          live.state.agentWorktreeLeases = result.data
          live.state.agentWorktreeLeasesUnavailable = false
          useMessagesStore().dismissKey(`agent-worktree-leases:${repoPath}`)
        } else {
          live.state.agentWorktreeLeasesUnavailable = true
          useMessagesStore().add({ key: `agent-worktree-leases:${repoPath}`,
            identity: { kind: 'worktree-inspection', subject: `agent-worktree-leases:${repoPath}` },
            severity: 'warning', source: WORKTREE_COPY.heading, text: AGENT_LEASE_COPY.leaseStatusUnknown })
        }
      } catch {
        const live = this.resolveTab(scope)
        if (live !== null && generation === live.handles.agentWorktreeLeaseGeneration && repoPath === live.state.repoPath) {
          live.state.agentWorktreeLeasesUnavailable = true
          useMessagesStore().add({ key: `agent-worktree-leases:${repoPath}`,
            identity: { kind: 'worktree-inspection', subject: `agent-worktree-leases:${repoPath}` },
            severity: 'warning', source: WORKTREE_COPY.heading, text: AGENT_LEASE_COPY.leaseStatusUnknown })
        }
      }
    },
    async addWorktree(name: string, path: string, branch: string, tabId: TabId | null = null): Promise<boolean> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return false
      if (name.trim().length === 0 || path.trim().length === 0 || branch.trim().length === 0) {
        tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.required }
        this.publishWorktreeActionFailure(tab.state.worktreeError, tab.state.repoPath, path)
        return false
      }
      const repoPath = tab.state.repoPath
      if (repoPath === null) {
        tab.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.noRepository }
        this.publishWorktreeActionFailure(tab.state.worktreeError, null, path)
        return false
      }
      const completed = await this.mutateWorktree(() => commands.addWorktree(repoPath, name, path, branch), isWorktreeState,
        scope, false, null, (rows, data) => rows.some(row => row.worktree.path === data.worktree.path))
      if (completed) useBackgroundTasksStore().resolveFailure({ kind: 'component-progress', repoPath,
        subject: WORKTREE_COPY.heading, identityKey: path })
      return completed
    },
    async mutateWorktree<T>(
      operation: () => Promise<Result<T, IpcError>>,
      valid: (data: unknown) => boolean,
      tabId: TabId | null = null,
      messageCentreOnly = false,
      inspect: ((data: T) => IpcError | null) | null = null,
      confirmRows: ((rows: WorktreeRow[], data: T) => boolean) | null = null,
    ): Promise<boolean> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return false
      if (tab.state.branchCheckoutPending || tab.state.worktreeMutationPending || tab.state.stagingPending[REPOSITORY_COMMAND_LOCK]) return false
      this.cancelRepositoryRefresh(scope)
      const repoPath = tab.state.repoPath
      const loadGeneration = tab.handles.loadGeneration
      const mutationGeneration = ++tab.handles.worktreeMutationGeneration
      const tasks = useBackgroundTasksStore()
      const identityKey = tab.state.worktreeConfirmation?.paths[0] ?? null
      const task = tasks.begin({ kind: 'component-progress', repoPath,
        subject: WORKTREE_COPY.heading, identityKey })
      tab.state.worktreeMutationPending = true
      tab.state.worktreeConfirmation = null
      tab.state.worktreeError = null
      let recovery: IpcError | null = null
      try {
        const result = await operation()
        const validResult = result.status === 'ok' && valid(result.data)
        const cleanup = validResult && isWorktreeState(result.data)
          ? worktreeCleanupAttention(result.data.cleanupRecovery) : null
        const attention = validResult ? inspect?.(result.data) : null
        recovery = cleanup ?? (attention?.code === 'merge_cleanup_recovery' ? attention : null)
        const live = this.resolveTab(scope)
        if (live === null || loadGeneration !== live.handles.loadGeneration || repoPath !== live.state.repoPath
          || mutationGeneration !== live.handles.worktreeMutationGeneration
          || !live.state.worktreeMutationPending) {
          tasks.abandon(task)
          return false
        }
        if (result.status === 'error') {
          if (!messageCentreOnly && !isMergeCleanupError(result.error)) live.state.worktreeError = result.error
          retirePendingWorktreeReload(live)
          tasks.fail(task, result.error.message, null, true, result.error.code)
          return false
        }
        if (!validResult) {
          if (!messageCentreOnly) live.state.worktreeError = { code: 'validation', message: WORKTREE_COPY.invalid }
          retirePendingWorktreeReload(live)
          tasks.fail(task, WORKTREE_COPY.invalid, null, true, 'validation')
          return false
        }
        if (attention !== null && attention !== undefined && attention.code !== 'merge_cleanup_recovery') {
          tasks.fail(task, attention.message, null, true, attention.code)
          live.state.worktreeMutationPending = false
          await this.loadWorktrees(scope)
          return false
        }
        live.state.worktreeMutationPending = false
        const scanGeneration = live.handles.worktreeScanGeneration
        let followUp = this.loadWorktrees(scope)
        for (;;) {
          await followUp
          const active = this.resolveTab(scope)
          if (active === null || loadGeneration !== active.handles.loadGeneration
            || repoPath !== active.state.repoPath || mutationGeneration !== active.handles.worktreeMutationGeneration
            || active.state.worktreeLoadState !== 'loading') break
          const latest = worktreeCompletionEntries(toRaw(this)).get(scope)
          if (latest === undefined || latest === followUp) break
          followUp = latest
        }
        const settled = this.resolveTab(scope)
        if (settled === null || loadGeneration !== settled.handles.loadGeneration || repoPath !== settled.state.repoPath) {
          tasks.abandon(task)
          return false
        }
        const confirmed = settled.handles.worktreeScanGeneration > scanGeneration
          && settled.state.worktreeLoadState === 'ready'
          && (confirmRows === null || confirmRows(settled.state.worktreeRows, result.data))
        const completed = confirmed || confirmRows !== null
        if (completed) tasks.settle(task)
        else tasks.abandon(task)
        return completed
      } catch (reason: unknown) {
        const live = this.resolveTab(scope)
        if (live === null || loadGeneration !== live.handles.loadGeneration || repoPath !== live.state.repoPath
          || mutationGeneration !== live.handles.worktreeMutationGeneration
          || !live.state.worktreeMutationPending) { tasks.abandon(task); return false }
        const error = worktreeError(reason)
        if (!messageCentreOnly && !isMergeCleanupError(error)) live.state.worktreeError = error
        retirePendingWorktreeReload(live)
        tasks.fail(task, error.message, null, true, error.code)
        return false
      } finally {
        const live = this.resolveTab(scope)
        if (live !== null && loadGeneration === live.handles.loadGeneration && repoPath === live.state.repoPath
          && mutationGeneration === live.handles.worktreeMutationGeneration) {
          live.state.worktreeMutationPending = false
        }
        if (recovery !== null) tasks.warn({ kind: 'component-progress', repoPath,
          subject: WORKTREE_COPY.heading, identityKey }, recovery.message)
      }
    },
    resetCommitDiff(tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      ++tab.handles.commitDiffGeneration
      ++tab.handles.commitDiffFileGeneration
      tab.state.commitDiffFileSummaries = []
      tab.state.commitDiffFiles = []
      tab.state.commitDiffLoadState = 'idle'
      tab.state.commitDiffError = null
      tab.state.selectedPath = null
      tab.handles.pendingCommitPath = null
    },
    selectUncommitted(tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      ++tab.handles.pathSelectionGeneration
      tab.state.selectedSha = null
      this.resetCommitDiff(scope)
    },
    rememberIndexedCommit(node: CommitNode, tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null || !isCommitNode(node)) return
      const selected = tab.state.indexedCommits.filter(commit => commit.sha === tab.state.selectedSha && commit.sha !== node.sha)
      const others = tab.state.indexedCommits.filter(commit => commit.sha !== node.sha && commit.sha !== tab.state.selectedSha)
      tab.state.indexedCommits = markRaw([...selected, ...others.slice(-(INDEX_SELECTED_CACHE_LIMIT - selected.length - 1)), node])
    },
    async selectCommit(sha: string, tabId: TabId | null = null): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      if (!tab.state.commitGraph.some((commit) => commit.sha === sha)
        && !tab.state.indexedCommits.some(commit => commit.sha === sha)) {
        this.resetCommitDiff(scope)
        tab.state.commitDiffLoadState = 'error'
        tab.state.commitDiffError = { code: 'validation', message: REPOSITORY_COPY.unknownCommit }
        return
      }
      tab.state.selectedSha = sha
      tab.handles.pendingCommitPath = null
      await this.loadCommitDiff(scope)
    },
    retainCommitPathForRetry(path: string, tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null || tab.state.selectedSha === null || tab.state.commitDiffLoadState !== 'error'
        || tab.state.commitDiffFileSummaries.length !== 0) return
      tab.handles.pendingCommitPath = path
    },
    async selectPath(path: string, tabId: TabId | null = null): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      if (!tab.state.commitDiffFileSummaries.some(file => diffFilePath(file) === path)) {
        tab.state.commitDiffLoadState = 'error'
        tab.state.commitDiffError = { code: 'validation', message: REPOSITORY_COPY.unknownFile }
        return
      }
      ++tab.handles.pathSelectionGeneration
      tab.handles.pendingCommitPath = null
      tab.state.selectedPath = path
      await this.hydrateDiffFile('commit', scope)
    },
    async selectDiffPath(path: string, tabId: TabId | null = null): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      if (!tab.state.diffFileSummaries.some(file => diffFilePath(file) === path)) {
        const error: IpcError = { code: 'validation', message: REPOSITORY_COPY.unknownFile }
        tab.state.diffError = error
        publishDiffFailure(tab.state.repoPath, tab.state.diffTarget, path, error,
          () => this.loadDiff(true, scope))
        return
      }
      tab.state.workingDiffPath = path
      await this.hydrateDiffFile('working', scope)
    },
    async hydrateDiffFile(kind: 'working' | 'commit', tabId: TabId | null, preserve = false,
      onBusy?: (error: IpcError) => void): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const history = kind === 'commit'
      const owner = history ? tab.handles.diffReadOwner.commit : tab.handles.diffReadOwner.workingFile
      const fileGenerationKey = history ? 'commitDiffFileGeneration' : 'diffFileGeneration'
      const collectionGenerationKey = history ? 'commitDiffGeneration' : 'diffGeneration'
      const filesKey = history ? 'commitDiffFiles' : 'diffFiles'
      const loadStateKey = history ? 'commitDiffLoadState' : 'diffLoadState'
      const errorKey = history ? 'commitDiffError' : 'diffError'
      const pathKey = history ? 'selectedPath' : 'workingDiffPath'
      const generation = ++tab.handles[fileGenerationKey]
      const collectionGeneration = tab.handles[collectionGenerationKey]
      const loadGeneration = tab.handles.loadGeneration
      const repoPath = tab.state.repoPath
      const path = tab.state[pathKey]
      const commit = history ? selectedCommitOf(tab.state) : undefined
      const target: DiffTarget | null = history
        ? commit === undefined ? null : commitDiffTarget(commit)
        : { ...tab.state.diffTarget }
      const publishFailure = (error: IpcError): void => {
        if (target !== null) publishDiffFailure(repoPath, target, path, error,
          () => this.hydrateDiffFile(kind, scope))
      }
      if (!preserve || !tab.state[filesKey].some(file => diffFilePath(file) === path)) tab.state[filesKey] = []
      tab.state[errorKey] = null
      if (repoPath === null || path === null || target === null) return
      const current = (): RepositoryTabSlice | null => {
        const live = this.resolveTab(scope)
        return live !== null && (history ? live.handles.diffReadOwner.commit : live.handles.diffReadOwner.workingFile) === owner
          && live.handles[fileGenerationKey] === generation
          && live.handles[collectionGenerationKey] === collectionGeneration
          && live.handles.loadGeneration === loadGeneration && live.state.repoPath === repoPath
          && live.state[pathKey] === path ? live : null
      }
      const retryTransient = (error: IpcError): boolean => {
        if (!isTransientBusy(error) && !isRepositoryChangeCode(error.code)) return false
        const live = current()
        if (live !== null) {
          live.state[loadStateKey] = 'idle'
          if (onBusy === undefined) {
            setTimeout(() => { if (current() !== null) void this.hydrateDiffFile(kind, scope, preserve) },
              REPOSITORY_REFRESH.watchRetryInitialMs)
          } else onBusy(error)
        }
        return true
      }
      tab.state[loadStateKey] = 'loading'
      const read = async (): Promise<void> => {
        try {
          const result = await retryTransientRead(async () => {
            const job = await ephemeralJobId(DIFF_JOB_PREFIX, [repoPath, target, path])
            if (current() === null) return abandonedWait<DiffFile>()
            return fetchDiffFile(repoPath, target, path, job,
              history ? tab.handles.fileReadOwners.commit : tab.handles.fileReadOwners.working)
          }, { retrySchedulerSaturated: false })
          const live = current()
          if (live === null) return
          if (isSuperseded(result)) { live.state[loadStateKey] = 'idle'; return }
          if (result.status === 'error') {
            if (isJobSuperseded(result.error)) { live.state[loadStateKey] = 'idle'; return }
            if (retryTransient(result.error)) return
            const error: IpcError = { ...result.error, message: WORKBENCH_COPY.fileDiffError(path, result.error.message) }
            live.state[errorKey] = error
            live.state[loadStateKey] = 'error'
            publishFailure(error)
            return
          }
          const valid = await validateDiffFiles([result.data], () => current() !== null)
          const settled = current()
          if (settled === null) return
          if (!valid || diffFilePath(result.data) !== path) {
            const error: IpcError = { code: 'validation', message: WORKBENCH_COPY.fileDiffError(path, SHELL_COPY.invalidDto) }
            settled.state[errorKey] = error
            settled.state[loadStateKey] = 'error'
            publishFailure(error)
            return
          }
          settled.state[filesKey] = markRaw([result.data])
          settled.state[loadStateKey] = 'ready'
          resolveDiffFailure(repoPath, target, path)
        } catch (reason: unknown) {
          const live = current()
          if (live === null) return
          if (isJobSuperseded(reason)) { live.state[loadStateKey] = 'idle'; return }
          const ipcError = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
          if (retryTransient(ipcError)) return
          const error: IpcError = { ...ipcError, message: WORKBENCH_COPY.fileDiffError(path, ipcError.message) }
          live.state[errorKey] = error
          live.state[loadStateKey] = 'error'
          publishFailure(error)
        }
      }
      await read()
    },
    async retryCommitDiff(tabId: TabId | null = null): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null || tab.state.selectedSha === null || tab.state.commitDiffLoadState !== 'error') return
      const path = tab.state.selectedPath
      if (path !== null && tab.state.commitDiffFileSummaries.some(file => diffFilePath(file) === path)) {
        await this.hydrateDiffFile('commit', scope)
      } else {
        await this.loadCommitDiff(scope)
      }
    },
    async loadCommitDiff(tabId: TabId | null = null): Promise<void> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const pendingCommitPath = tab.handles.pendingCommitPath
      this.resetCommitDiff(scope)
      const owner = tab.handles.diffReadOwner.commit
      const generation = tab.handles.commitDiffGeneration
      const loadGeneration = tab.handles.loadGeneration
      const repoPath = tab.state.repoPath
      const commit = selectedCommitOf(tab.state)
      if (repoPath === null || commit === undefined) return
      tab.handles.pendingCommitPath = pendingCommitPath
      const current = (): RepositoryTabSlice | null => {
        const live = this.resolveTab(scope)
        return live !== null && live.handles.diffReadOwner.commit === owner && generation === live.handles.commitDiffGeneration
          && loadGeneration === live.handles.loadGeneration && repoPath === live.state.repoPath
          && live.state.selectedSha === commit.sha ? live : null
      }
      tab.state.commitDiffLoadState = 'loading'
      const tasks = useBackgroundTasksStore()
      let cancelled = false
      const task = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'diff', repoPath, detail: commit.sha,
        cancel: () => { cancelled = true } })
      try {
        const result = await retryTransientRead(async () => {
          const job = await ephemeralJobId(DIFF_JOB_PREFIX, [repoPath, commitDiffTarget(commit)])
          const pending = fetchDiffFiles(repoPath, commitDiffTarget(commit), job, toRaw(this))
          tasks.submitted(task, job, () => { void this.loadCommitDiff(scope) })
          return pending
        }, { wait: () => current() !== null && !cancelled })
        const live = current()
        if (live === null) return
        if (isSuperseded(result)) { live.state.commitDiffLoadState = 'idle'; return }
        if (result.status === 'error' && (cancelled || isJobSuperseded(result.error))) {
          live.state.commitDiffLoadState = 'idle'; return
        }
        if (result.status === 'error') {
          live.state.commitDiffLoadState = 'error'; live.state.commitDiffError = result.error; return
        }
        if (!isDiffFileSummaryArray(result.data)) {
          live.state.commitDiffLoadState = 'error'
          live.state.commitDiffError = { code: 'validation', message: SHELL_COPY.invalidDto }; return
        }
        live.state.commitDiffFileSummaries = markRaw(result.data.map(({ oldPath, newPath, status }) => ({ oldPath, newPath, status })))
        const first = result.data[0]
        const restored = pendingCommitPath === null ? undefined
          : result.data.find(file => diffFilePath(file) === pendingCommitPath)
        const selected = restored ?? first
        live.state.selectedPath = selected === undefined ? null : diffFilePath(selected)
        live.handles.pendingCommitPath = null
        live.state.commitDiffLoadState = 'ready'
        if (live.state.selectedPath !== null) await this.hydrateDiffFile('commit', scope)
      } catch (reason: unknown) {
        const live = current()
        if (live !== null && isJobSuperseded(reason)) live.state.commitDiffLoadState = 'idle'
        else if (live !== null) {
          const error = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
          live.state.commitDiffLoadState = 'error'; live.state.commitDiffError = error
        }
      } finally {
        const settled = current()
        if (settled === null) tasks.abandon(task)
        else if (settled.state.commitDiffLoadState === 'idle' && cancelled) tasks.settleCancelled(task)
        else if (settled.state.commitDiffLoadState === 'idle') tasks.abandon(task)
        else if (settled.state.commitDiffError !== null) {
          tasks.fail(task, settled.state.commitDiffError.message,
            retryAlways(() => { void this.retryCommitDiff(scope) }), true, settled.state.commitDiffError.code)
          if (WORKTREE_MISSING_ERROR_CODES.has(settled.state.commitDiffError.code)) void this.loadWorktrees(scope)
        }
        else tasks.settle(task)
      }
    },
    resetDiff(tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null) return
      tab.state.discardConfirmation = null
      ++tab.handles.diffGeneration
      ++tab.handles.diffFileGeneration
      tab.state.diffFiles = []
      tab.state.diffFileSummaries = []
      tab.state.diffLoadedFor = null
      tab.state.workingDiffPath = null
      tab.state.diffError = null
      tab.state.diffLoadState = 'idle'
    },
    setDiffTarget(target: DiffTarget, tabId: TabId | null = null): void {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      this.resetDiff(scope)
      tab.handles.diffReadOwner = markRaw({ ...tab.handles.diffReadOwner, workingFile: Symbol() })
      tab.state.diffTarget = { ...target }
    },
    async loadDiff(preserve = false, tabId: TabId | null = null, preferredPath: string | null = null,
      onBusy?: (error: IpcError) => void): Promise<void> {
      const tasks = useBackgroundTasksStore()
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const owner = tab.handles.diffReadOwner.working
      tab.state.discardConfirmation = null
      const generation = ++tab.handles.diffGeneration
      const initialFileGeneration = ++tab.handles.diffFileGeneration
      const loadGeneration = tab.handles.loadGeneration
      const repoPath = tab.state.repoPath
      const target = { ...tab.state.diffTarget }
      const previousPath = preferredPath ?? tab.state.workingDiffPath
      if (preferredPath !== null) tab.state.workingDiffPath = preferredPath
      if (!preserve) { tab.state.diffFiles = []; tab.state.diffFileSummaries = []; tab.state.diffLoadedFor = null }
      tab.state.diffError = null
      tab.state.diffLoadState = 'loading'
      if (repoPath === null || (target.kind === 'treeToTree' && (!target.oldSha.trim() || !target.newSha.trim()))
        || (target.kind === 'emptyTreeToTree' && !target.newSha.trim())) {
        tab.state.diffLoadedFor = repoPath === null ? null : workingListScope(repoPath, target)
        tab.state.diffLoadState = 'error'
        const error: IpcError = { code: 'validation', message: repoPath === null ? DIFF_COPY.noRepository : DIFF_COPY.invalidTarget }
        tab.state.diffError = error
        publishDiffFailure(repoPath, target, null, error, () => this.loadDiff(true, scope))
        return
      }
      const current = (): RepositoryTabSlice | null => {
        const live = this.resolveTab(scope)
        return live !== null && live.handles.diffReadOwner.working === owner && generation === live.handles.diffGeneration
          && loadGeneration === live.handles.loadGeneration && repoPath === live.state.repoPath ? live : null
      }
      if (current() === null) return
      let cancelled = false
      const loadedFor = workingListScope(repoPath, target)
      const pendingHydration: { promise: Promise<void> | null } = { promise: null }
      const read = async (): Promise<void> => {
        try {
          const result = await retryTransientRead(async () => {
            const job = await ephemeralJobId(DIFF_JOB_PREFIX, [repoPath, target])
            const pending = fetchDiffFiles(repoPath, target, job, toRaw(this))
            tasks.submitted(task, job, () => { void this.loadDiff(true, scope) })
            return pending
          }, { wait: onBusy === undefined ? () => current() !== null && !cancelled : undefined })
          const live = current()
          if (live === null) return
          if (isSuperseded(result)) { live.state.diffLoadState = 'idle'; return }
          if (result.status === 'error' && (cancelled || isJobSuperseded(result.error))) {
            live.state.diffLoadState = 'idle'; return
          }
          if (result.status === 'error') {
            if (onBusy !== undefined && isTransientBusy(result.error)) {
              live.state.diffLoadState = 'idle'
              onBusy(result.error)
              return
            }
            live.state.diffLoadedFor = loadedFor
            live.state.diffLoadState = 'error'; live.state.diffError = result.error
            publishDiffFailure(repoPath, target, null, result.error, () => this.loadDiff(true, scope))
            return
          }
          live.state.diffLoadedFor = loadedFor
          if (!isDiffFileSummaryArray(result.data)) {
            live.state.diffLoadState = 'error'
            const error: IpcError = { code: 'validation', message: SHELL_COPY.invalidDto }
            live.state.diffError = error
            publishDiffFailure(repoPath, target, null, error, () => this.loadDiff(true, scope))
            return
          }
          live.state.diffFileSummaries = markRaw(result.data.map(({ oldPath, newPath, status, identity }) => ({ oldPath, newPath, status, identity })))
          const first = result.data[0]
          const wantedPath = live.handles.diffFileGeneration === initialFileGeneration ? previousPath : live.state.workingDiffPath
          live.state.workingDiffPath = result.data.some(file => diffFilePath(file) === wantedPath)
            ? wantedPath : first === undefined ? null : diffFilePath(first)
          live.state.diffLoadState = 'ready'
          resolveDiffFailure(repoPath, target, null)
          if (live.state.workingDiffPath === null) live.state.diffFiles = []
          else if (live.handles.diffFileGeneration === initialFileGeneration || live.state.workingDiffPath !== wantedPath) {
            pendingHydration.promise = this.hydrateDiffFile('working', scope, preserve, onBusy)
          }
        } catch (reason: unknown) {
          const live = current()
          if (live === null) return
          const error = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
          if (isJobSuperseded(error)) { live.state.diffLoadState = 'idle'; return }
          if (onBusy !== undefined && isTransientBusy(error)) {
            live.state.diffLoadState = 'idle'
            onBusy(error)
            return
          }
          live.state.diffLoadedFor = loadedFor
          live.state.diffLoadState = 'error'; live.state.diffError = error
          publishDiffFailure(repoPath, target, null, error, () => this.loadDiff(true, scope))
        }
      }
      const task = tasks.begin({ kind: 'diff', repoPath, detail: previousPath, cancel: () => { cancelled = true } })
      try {
        await read()
        if (pendingHydration.promise !== null) await pendingHydration.promise
      } finally {
        const settled = current()
        if (settled === null) tasks.abandon(task)
        else if (settled.state.diffLoadState === 'idle' && cancelled) tasks.settleCancelled(task)
        else if (settled.state.diffLoadState === 'idle') tasks.abandon(task)
        else if (settled.state.diffLoadState === 'error' && settled.state.diffError !== null) {
          tasks.fail(task, settled.state.diffError.message, retryAlways(() => { void this.loadDiff(true, scope) }),
            false, settled.state.diffError.code)
          if (WORKTREE_MISSING_ERROR_CODES.has(settled.state.diffError.code)) void this.loadWorktrees(scope)
        } else tasks.settle(task)
      }
    },
    // see NGG-294
    async loadRemoteEntries(tabId: TabId | null = null, publishFailure = true,
      retainError = true): Promise<IpcError | null> {
      const scope = tabId ?? this.activeTabId
      const tab = this.resolveTab(scope)
      if (tab === null) return null
      const repoPath = tab.state.repoPath
      if (repoPath === null) return null
      const generation = tab.handles.loadGeneration
      const remoteGeneration = ++tab.handles.remoteEntriesGeneration
      const current = (): RepositoryTabSlice | null => {
        const live = this.resolveTab(scope)
        return live !== null && generation === live.handles.loadGeneration
          && remoteGeneration === live.handles.remoteEntriesGeneration
          && repoPath === live.state.repoPath ? live : null
      }
      const report = (error: IpcError): IpcError => {
        if (publishFailure) publishRemoteEntriesFailure(repoPath, error, async () => { await this.loadRemoteEntries(scope) })
        return error
      }
      try {
        const result = await retryTransientRead(() => commands.listRemotes(repoPath))
        const live = current()
        if (live === null) return null
        if (result.status === 'error') {
          if (retainError) live.state.remoteEntriesError = result.error
          return report(result.error)
        }
        if (!isRemoteEntryArray(result.data)) {
          const error: IpcError = { code: 'validation', message: SHELL_COPY.invalidDto }
          if (retainError) live.state.remoteEntriesError = error
          return report(error)
        }
        live.state.remoteEntries = result.data
        live.state.remoteEntriesLoaded = true
        live.state.remoteEntriesError = null
        resolveRemoteEntriesFailure(repoPath)
      } catch (reason: unknown) {
        const live = current()
        if (live !== null) {
          const error = toIpcError(reason, SHELL_COPY.ipcFailed)
          if (retainError) live.state.remoteEntriesError = error
          return report(error)
        }
      }
      return null
    },
    clearCommitIndexError(repoPath: string, tabId: TabId | null = null): void {
      const tab = this.resolveTab(tabId ?? this.activeTabId)
      if (tab === null || tab.state.repoPath !== repoPath) return
      tab.state.commitIndexError = null
    },
    markRecentUnavailable(repoPath: string, scope: TabId): boolean {
      const availability = useRecentRepositories().repositories.find(entry => entry.path === repoPath)?.availability
      if (availability === undefined || availability === 'available') return false
      useBackgroundTasksStore().resolveFailure({ kind: 'repository-load', repoPath, subject: null, identityKey: null })
      const tab = this.resolveTab(scope)
      if (tab !== null) {
        tab.state.repoPath = repoPath
        tab.state.unavailableScope = 'repository'
        tab.state.loadState = 'error'
        tab.state.error = { code: REPOSITORY_SESSION_ERROR_CODE, message: REPOSITORY_COPY.unavailableDetail }
      }
      return true
    },
    loadRepository(repoPath: string, tabId: TabId | null = null, reloadGranted = false,
      publishFailure = true): Promise<RepositoryLoadResult> {
      const scope = tabId ?? this.activeTabId
      if (scope === null) return Promise.resolve({ status: 'unavailable', error: null })
      const recents = useRecentRepositories()
      if (!reloadGranted && this.markRecentUnavailable(repoPath, scope)) {
        return Promise.resolve({ status: 'unavailable', error: this.resolveTab(scope)?.state.error ?? null })
      }
      const entries = loadEntries(toRaw(this))
      const tasks = useBackgroundTasksStore()
      const publication: RepositoryFailurePublication = { reportedPathFailure: false, reportedStatusFailure: null,
        reportedLoadFailure: null }
      const previous = entries.get(scope)
      if (previous !== undefined) tasks.abandon(previous.task)
      const task = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'repository-load', repoPath })
      let exhaustedRecapture: IpcError | null = null
      const result = (async () => {
        await recents.load()
        if (!reloadGranted && this.markRecentUnavailable(repoPath, scope)) {
          publication.reportedPathFailure = true
          return
        }
        let refChangeAttempts = 0
        for (let attempt = 0; ; attempt += 1) {
          if (attempt > 0 && entries.get(scope)?.task !== task) return
          let rejectedIdentity: IpcError | null = null
          try {
            await this.performRepositoryLoad(repoPath, scope, publication, publishFailure)
          } catch (reason: unknown) {
            if (!isRepositoryChangeCode(ipcErrorCode(reason))) throw reason
            rejectedIdentity = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
          }
          const loaded = this.resolveTab(scope)
          const failure = rejectedIdentity ?? loaded?.state.error ?? loaded?.state.graphLoadError
            ?? loaded?.state.branchLoadError ?? null
          if (loaded === null || loaded.state.repoPath !== repoPath || failure === null
            || !isRetryableTransient(failure)) return
          const refChange = isRepositoryChangeCode(failure.code)
          if (refChange) refChangeAttempts += 1
          if (refChange && refChangeRecaptureExhausted(refChangeAttempts)) {
            exhaustedRecapture = { code: failure.code, message: INDEX_COPY.recaptureExhausted }
            return
          }
          const delay = refChange ? refChangeRecaptureDelayMs(refChangeAttempts) : Math.min(REPOSITORY_REFRESH.watchRetryMaxMs,
            REPOSITORY_REFRESH.watchRetryInitialMs * REPOSITORY_REFRESH.watchRetryMultiplier ** Math.min(attempt, TRANSIENT_READ_RETRY.attempts))
          await new Promise(resolve => setTimeout(resolve, delay))
        }
      })().then(async (): Promise<RepositoryLoadResult> => {
        const loaded = this.resolveTab(scope)
        if (entries.get(scope)?.result !== result || loaded?.state.repoPath !== repoPath) {
          tasks.abandon(task)
          const replacement = entries.get(scope)
          if (replacement?.repoPath === repoPath && replacement.result !== result) return replacement.result
          if (replacement === undefined && loaded?.state.repoPath === repoPath && loaded.state.loadState === 'ready') {
            return { status: 'ready' }
          }
          if (replacement === undefined && loaded?.state.repoPath === repoPath && loaded.state.error !== null) {
            return { status: 'unavailable', error: loaded.state.error }
          }
          return { status: 'unavailable', error: null }
        }
        if (exhaustedRecapture !== null) {
          const exhausted: IpcError = exhaustedRecapture
          loaded.state.error = exhausted
          loaded.state.loadState = 'error'
          if (publishFailure) {
            tasks.fail(task, exhausted.message, repositoryFailureRetry(repoPath, exhausted,
              () => { void this.loadRepository(repoPath, scope, true) }), true, exhausted.code, false, undefined, true)
            publication.reportedLoadFailure = exhausted
          } else tasks.abandon(task)
          return { status: 'unavailable', error: exhausted }
        }
        if (loaded.state.loadState === 'ready') {
          useMessagesStore().dismissKey(`repository-contract:${repoPath}`)
          const graphError = loaded.state.graphLoadError
          if (useSettingsStore().settings.worktrees.pruneStaleOnOpen) void this.pruneStaleWorktreesOnOpen(repoPath)
          if (graphError === null) tasks.settle(task)
          else if (isRepositoryChangeCode(graphError.code)) tasks.abandon(task)
          else if (publishFailure && !sameRepositoryFailure(publication.reportedStatusFailure, graphError)) {
            tasks.fail(task, graphError.message,
              repositoryFailureRetry(repoPath, graphError,
                () => { void this.loadRepository(repoPath, scope, true) }), true, graphError.code)
            publication.reportedLoadFailure = graphError
          }
          else tasks.abandon(task)
          if (!publishFailure && graphError !== null) {
            return { status: 'unavailable', error: graphError }
          }
          return { status: 'ready' }
        }
        const error = loaded.state.error ?? loaded.state.graphLoadError
        if (error !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) {
          transitionRepositoryUnavailable(loaded.state, error)
        }
        if (error === null || isRepositoryChangeCode(error.code)
          || sameRepositoryFailure(publication.reportedStatusFailure, error)
          || REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code) && publication.reportedPathFailure) tasks.abandon(task)
        else if (!publishFailure) tasks.abandon(task)
        else {
          tasks.fail(task, error.message,
            repositoryFailureRetry(repoPath, error, () => { void this.loadRepository(repoPath, scope, true) }), true, error.code)
          publication.reportedLoadFailure = error
          if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) publication.reportedPathFailure = true
        }
        return { status: 'unavailable', error }
      }).catch(async (reason: unknown): Promise<RepositoryLoadResult> => {
        if (entries.get(scope)?.result !== result) {
          tasks.abandon(task)
          const replacement = entries.get(scope)
          if (replacement?.repoPath === repoPath && replacement.result !== result) return replacement.result
          const settled = this.resolveTab(scope)
          if (replacement === undefined && settled?.state.repoPath === repoPath && settled.state.loadState === 'ready') {
            return { status: 'ready' }
          }
          if (replacement === undefined && settled?.state.repoPath === repoPath && settled.state.error !== null) {
            return { status: 'unavailable', error: settled.state.error }
          }
          return { status: 'unavailable', error: null }
        }
        const error = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
        const loaded = this.resolveTab(scope)
        if (loaded?.state.repoPath === repoPath) {
          loaded.state.error = error
          loaded.state.loadState = 'error'
          markBindingsOutOfDate(loaded.state, error)
          if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) transitionRepositoryUnavailable(loaded.state, error)
        }
        if (!publishFailure || isRepositoryChangeCode(error.code)
          || sameRepositoryFailure(publication.reportedStatusFailure, error)
          || REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code) && publication.reportedPathFailure) tasks.abandon(task)
        else {
          tasks.fail(task, error.message,
            repositoryFailureRetry(repoPath, error, () => { void this.loadRepository(repoPath, scope, true) }), true, error.code)
          publication.reportedLoadFailure = error
          if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) publication.reportedPathFailure = true
        }
        return { status: 'unavailable', error }
      }).finally(() => {
        if (entries.get(scope)?.result === result) entries.delete(scope)
      })
      entries.set(scope, { repoPath, task, result })
      return result
    },
    async pruneStaleWorktreesOnOpen(repoPath: string): Promise<void> {
      const tasks = useBackgroundTasksStore()
      const task = tasks.begin({ kind: 'worktree-prune', repoPath })
      try {
        const result = await retryTransientRead(() => commands.pruneWorktrees(repoPath))
        if (result.status === 'error') tasks.fail(task, result.error.message,
          retryAlways(() => { void this.pruneStaleWorktreesOnOpen(repoPath) }), true, result.error.code)
        else if (!isWorktreePruneResult(result.data)) tasks.fail(task, WORKTREE_COPY.invalid,
          retryAlways(() => { void this.pruneStaleWorktreesOnOpen(repoPath) }), true, 'validation')
        else {
          const attention = worktreePruneAttention(result.data)
          if (attention === null) tasks.settle(task)
          else if (attention.code === 'merge_cleanup_recovery') {
            tasks.settle(task)
            tasks.warn({ kind: 'worktree-prune', repoPath }, attention.message)
          } else tasks.fail(task, attention.message,
            retryAlways(() => { void this.pruneStaleWorktreesOnOpen(repoPath) }), true, attention.code)
        }
      } catch (reason) {
        const error = repositoryIpcError(reason, WORKTREE_COPY.failed)
        tasks.fail(task, error.message,
          retryAlways(() => { void this.pruneStaleWorktreesOnOpen(repoPath) }), true, error.code)
      }
    },
    publishWorktreeActionFailure(error: IpcError, repoPath: string | null, identityKey: string): void {
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath,
        subject: WORKTREE_COPY.heading, identityKey }, error.message, null, true, error.code)
    },
    async openWorktreeWithNavigation(repoPath: string, worktreePath: string,
      open: () => Promise<IpcError | null>): Promise<IpcError | null> {
      const tasks = useBackgroundTasksStore()
      const ownerTabId = this.activeTabId
      const ownerEpoch = this.activeTabEpoch
      const ownerGeneration = this.loadGeneration
      const current = () => this.activeTabId === ownerTabId && this.activeTabEpoch === ownerEpoch
        && this.loadGeneration === ownerGeneration && this.repoPath === repoPath
      const task = tasks.begin({ kind: 'component-progress', repoPath,
        subject: WORKTREE_COPY.heading, identityKey: `${WORKTREE_COPY.open}:${worktreePath}` })
      try {
        const result = await retryTransientRead(async () => {
          tasks.setPhase(task, 'running')
          try {
            const failure = await open()
            if (failure !== null && isTransientBusy(failure)) tasks.wait(task)
            return failure === null ? { status: 'ok' as const, data: null }
              : { status: 'error' as const, error: failure }
          } catch (reason: unknown) {
            if (isTransientBusy(reason)) tasks.wait(task)
            throw reason
          }
        }, { retryRepositoryChange: false, wait: current })
        if (!current()) { tasks.abandon(task); return null }
        if (result.status === 'ok') { tasks.settle(task); return null }
        tasks.fail(task, result.error.message, null, true, result.error.code)
        return result.error
      } catch (reason: unknown) {
        const error = repositoryIpcError(reason, WORKTREE_COPY.failed)
        if (current()) tasks.fail(task, error.message, null, true, error.code)
        else tasks.abandon(task)
        return error
      }
    },
    async openSubmoduleWithNavigation(repoPath: string, workdirPath: string,
      open: () => Promise<IpcError | null>): Promise<IpcError | null> {
      const ownerTabId = this.activeTabId
      const ownerEpoch = this.activeTabEpoch
      const ownerGeneration = this.loadGeneration
      const current = () => this.activeTabId === ownerTabId && this.activeTabEpoch === ownerEpoch
        && this.loadGeneration === ownerGeneration && this.repoPath === repoPath
      let failure: IpcError | null
      try {
        failure = await open()
      } catch (reason: unknown) {
        failure = repositoryIpcError(reason, SUBMODULE_COPY.inspector)
      }
      if (failure !== null && current()) useMessagesStore().add({ key: `submodule-open:${repoPath}:${workdirPath}`,
        severity: 'error', source: SUBMODULE_COPY.inspector, text: failure.message })
      if (failure === null && current()) useMessagesStore().dismissKey(`submodule-open:${repoPath}:${workdirPath}`)
      return failure
    },
    async performWorktreeAction(repoPath: string, identityKey: string,
      operation: () => Promise<Result<WorktreeState, IpcError>>,
      partial: { message: string } | null = null,
      notice: string | null = null): Promise<Result<WorktreeState, IpcError>> {
      const tasks = useBackgroundTasksStore()
      const ownerTabId = this.activeTabId
      const ownerEpoch = this.activeTabEpoch
      const ownerGeneration = this.loadGeneration
      const current = () => this.activeTabId === ownerTabId && this.activeTabEpoch === ownerEpoch
        && this.loadGeneration === ownerGeneration && this.repoPath === repoPath
      let cancelled = false
      const task = tasks.begin({ kind: 'component-progress', repoPath,
        subject: WORKTREE_COPY.heading, identityKey, cancel: () => { cancelled = true } })
      try {
        const result = await retryTransientRead(operation,
          { retryRepositoryChange: false, wait: () => current() && !cancelled })
        const cleanup = result.status === 'ok' && isWorktreeState(result.data)
          ? worktreeCleanupAttention(result.data.cleanupRecovery) : null
        if (cancelled && result.status === 'error') tasks.settleCancelled(task)
        else if (!current()) tasks.abandon(task)
        else if (result.status === 'ok') {
          if (!isWorktreeState(result.data)) {
            const error: IpcError = { code: 'validation', message: WORKTREE_COPY.invalid }
            tasks.fail(task, error.message, null, true, error.code)
            return { status: 'error', error }
          }
          tasks.settle(task)
          if (notice !== null) useMessagesStore().add({ key: `${repoPath}:${notice}`, severity: 'info',
            source: WORKTREE_COPY.heading, text: notice })
        }
        else if (result.error.code === 'worktree_removal_partially_succeeded' && partial !== null) {
          tasks.abandon(task)
          tasks.warn({ kind: 'component-progress', repoPath, subject: WORKTREE_COPY.heading,
            identityKey, detail: result.error.message }, partial.message)
        } else tasks.fail(task, result.error.message, null, true, result.error.code)
        if (cleanup !== null) tasks.warn({ kind: 'component-progress', repoPath,
          subject: WORKTREE_COPY.heading, identityKey }, cleanup.message)
        return result
      } catch (reason: unknown) {
        const error = repositoryIpcError(reason, WORKTREE_COPY.failed)
        if (current()) tasks.fail(task, error.message, null, true, error.code)
        else tasks.abandon(task)
        return { status: 'error', error }
      }
    },
    setWorktreeLock(repoPath: string | null, worktreePath: string, locked: boolean) {
      if (repoPath === null) {
        const error: IpcError = { code: 'validation', message: WORKTREE_COPY.noRepository }
        this.publishWorktreeActionFailure(error, null, worktreePath)
        return Promise.resolve({ status: 'error' as const, error })
      }
      return this.performWorktreeAction(repoPath, worktreePath,
        () => commands.setWorktreeLock(repoPath, { worktreePath, locked, reason: null }), null,
        locked ? WORKTREE_COPY.lockedNotice(worktreePath) : WORKTREE_COPY.unlockedNotice(worktreePath))
    },
    removeWorktreeWithBranch(repoPath: string, worktreePath: string, branchName: string) {
      return this.performWorktreeAction(repoPath, worktreePath,
        () => commands.removeWorktreeWithBranch(repoPath, { worktreePath, branchName }),
        { message: WORKTREE_COPY.branchSurvives(worktreePath, branchName) },
        WORKTREE_COPY.removedWithBranch(worktreePath, branchName))
    },
    pendingRepositoryLoad(tabId: TabId): Promise<RepositoryLoadResult> | null {
      return loadEntries(toRaw(this)).get(tabId)?.result ?? null
    },
    async performRepositoryLoad(repoPath: string, scope: TabId, publication: RepositoryFailurePublication,
      publishFailure = true): Promise<void> {
      const tab = this.resolveTab(scope)
      if (tab === null) return
      const sameRepository = tab.state.repoPath === repoPath
      const selectedCommit = sameRepository ? selectedCommitOf(tab.state) : undefined
      const workingDiffPath = sameRepository ? tab.state.workingDiffPath : null
      const restartCommitDiff = sameRepository && tab.state.commitDiffLoadState === 'loading'
      const pendingCommitPath = restartCommitDiff ? tab.state.selectedPath : null
      tab.state.branchCheckoutError = null
      tab.state.historySelection = null
      tab.state.branchesLoaded = false
      tab.state.remoteEntriesLoaded = false
      this.cancelRepositoryRefresh(scope)
      const startupRefreshGeneration = tab.handles.refreshGeneration
      tab.state.refreshState = 'idle'
      tab.state.refreshError = null
      tab.state.stagingPending = {}
      tab.state.stagingError = null
      tab.state.stagingBatch = emptyFileStagingBatch()
      abandonStatusTask(toRaw(this), scope)
      const startupStatusGeneration = ++tab.handles.statusGeneration
      this.resetWorktrees(scope)
      this.resetDiff(scope)
      tab.state.workingDiffPath = workingDiffPath
      if (!sameRepository) tab.state.selectedSha = null
      if (!sameRepository || restartCommitDiff) {
        this.resetCommitDiff(scope)
        if (restartCommitDiff) tab.handles.pendingCommitPath = pendingCommitPath
      }
      const generation = ++tab.handles.loadGeneration
      tab.state.repoPath = repoPath
      tab.state.loadState = 'loading'
      tab.state.loadChangeToken = null
      tab.state.error = null
      tab.state.unavailableScope = null
      tab.state.branchLoadError = null
      tab.state.graphLoadError = null
      tab.handles.graphStale = false
      tab.state.commitIndexError = null
      tab.state.commitGraph = []
      tab.state.commitGraphLayout = []
      tab.state.indexedCommits = selectedCommit === undefined ? [] : [selectedCommit]
      tab.state.branches = []
      tab.state.remoteEntries = []
      tab.state.remoteEntriesError = null
      tab.state.status = null

      const recordIndexFailure = (error: IpcError): void => {
        const live = this.resolveTab(scope)
        if (live !== null && generation === live.handles.loadGeneration && live.state.repoPath === repoPath) {
          live.state.commitIndexError = error
        }
      }
      void Promise.resolve().then(() => commands.getCommitIndexStatus(repoPath, null, false)).then(result => {
        if (result.status === 'error') recordIndexFailure(result.error)
      }).catch((reason: unknown) => {
        recordIndexFailure(repositoryIpcError(reason, SHELL_COPY.ipcFailed))
      })

      const current = () => {
        const live = this.resolveTab(scope)
        return live !== null && generation === live.handles.loadGeneration
          && live.state.repoPath === repoPath ? live : null
      }
      void retryRefreshRead(async () => ({ status: 'ok', data: await fetchRepositoryChangeTokenSeed(repoPath) }),
        () => current() !== null && startupRefreshGeneration === current()?.handles.refreshGeneration).then(result => {
        const live = current()
        if (result.status === 'ok' && live !== null && startupRefreshGeneration === live.handles.refreshGeneration) {
          live.state.loadChangeToken = result.data
        }
      }).catch((reason: unknown) => {
        const live = current()
        if (live === null || startupRefreshGeneration !== live.handles.refreshGeneration) return
        const error = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
        if (markBindingsOutOfDate(live.state, error)) return
        if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) {
          transitionRepositoryUnavailable(live.state, error)
        } else {
          live.state.refreshError = error
          live.state.refreshState = 'error'
        }
      })
      const statusTasks = useBackgroundTasksStore()
      let job = await ephemeralJobId(STATUS_JOB_PREFIX, [repoPath])
      let statusAttempted = false
      const statusTask = statusTasks.begin({ kind: 'repository-status', repoPath, job })
      statusTaskEntries(toRaw(this)).set(scope, statusTask)
      const publishStatusFailure = (error: IpcError): void => {
        if (!publishFailure || isRepositoryChangeCode(error.code)) {
          statusTasks.abandon(statusTask)
          return
        }
        if (sameRepositoryFailure(publication.reportedStatusFailure, error)) {
          statusTasks.abandon(statusTask)
          return
        }
        if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code) && publication.reportedLoadFailure !== null) {
          statusTasks.resolveFailure({ kind: 'repository-load', repoPath, subject: null, identityKey: null })
          publication.reportedLoadFailure = null
        }
        statusTasks.fail(statusTask, error.message,
          repositoryFailureRetry(repoPath, error, () => { void this.loadRepository(repoPath, scope, true) }),
          true, error.code)
        publication.reportedStatusFailure = error
        if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) publication.reportedPathFailure = true
      }
      const retryStatusRead = async (): Promise<Result<RepositoryStatus, IpcError>> => {
        for (let attempt = 1; ; attempt += 1) {
          let identity = false
          try {
            if (statusAttempted) job = await ephemeralJobId(STATUS_JOB_PREFIX, [repoPath])
            statusAttempted = true
            statusTasks.setJob(statusTask, job)
            const result = await fetchRepositoryStatus(repoPath, job, toRaw(this))
            if (result.status !== 'error') return result
            identity = isRepositoryChangeCode(result.error.code)
            if (!identity && !isTransientBusy(result.error)
              || current() === null) return result
          } catch (reason: unknown) {
            identity = isRepositoryChangeCode(ipcErrorCode(reason))
            if (!identity && !isTransientBusy(reason)
              || current() === null) throw reason
          }
          await new Promise(resolve => setTimeout(resolve,
            identity ? REPOSITORY_REFRESH.watchRetryInitialMs
              : attempt >= TRANSIENT_READ_RETRY.attempts ? TRANSIENT_READ_RETRY.waitDelayMs
                : TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1)))
        }
      }
      const statusPromise = Promise.resolve().then(() => retryStatusRead()).then(result => {
        const live = current()
        if (result.status === 'ok' && live !== null && startupStatusGeneration === live.handles.statusGeneration
          && !isSuperseded(result)) statusTasks.submitted(statusTask, job,
          () => { void this.loadRepository(repoPath, scope, true) })
        if (live === null || startupStatusGeneration !== live.handles.statusGeneration || isSuperseded(result)
          || (result.status === 'error' && isJobSuperseded(result.error))) {
          statusTasks.abandon(statusTask)
          return
        }
        if (result.status === 'error') {
          failRepositoryStatus(live.state, result.error)
          if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(result.error.code) && publication.reportedPathFailure
            || sameRepositoryFailure(publication.reportedLoadFailure, result.error)
            && !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(result.error.code)) statusTasks.abandon(statusTask)
          else publishStatusFailure(result.error)
        } else if (!isRepositoryStatus(result.data)) {
          const error: IpcError = { code: 'validation', message: SHELL_COPY.invalidDto }
          failRepositoryStatus(live.state, error)
          if (sameRepositoryFailure(publication.reportedLoadFailure, error)) statusTasks.abandon(statusTask)
          else publishStatusFailure(error)
        } else {
          live.state.status = result.data
          live.state.worktreeRows = live.state.worktreeRows.map(row => row.worktree.path === repoPath
            ? { ...row, state: { worktree: row.worktree, cleanupRecovery: [], isCurrent: true, status: result.data }, error: null }
            : row)
          statusTasks.settle(statusTask)
          publication.reportedStatusFailure = null
        }
      }).catch((reason: unknown) => {
        const live = current()
        if (isJobSuperseded(reason)) { statusTasks.abandon(statusTask); return }
        if (live !== null && startupStatusGeneration === live.handles.statusGeneration) {
          const error = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
          failRepositoryStatus(live.state, error)
          if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code) && publication.reportedPathFailure
            || sameRepositoryFailure(publication.reportedLoadFailure, error)
            && !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) statusTasks.abandon(statusTask)
          else publishStatusFailure(error)
        } else {
          statusTasks.abandon(statusTask)
        }
      }).finally(() => {
        const entries = statusTaskEntries(toRaw(this))
        if (entries.get(scope) === statusTask) entries.delete(scope)
      })
      const unpinnedGraphRead = graphPinFor(repoPath) === null
        ? Promise.resolve().then(() => fetchCommitGraph(repoPath, null)) : null
      const branchRead: Promise<Result<BranchRef[], IpcError>> = Promise.resolve()
        .then(() => fetchBranches(repoPath))
        .catch((reason: unknown) => ({ status: 'error' as const, error: repositoryIpcError(reason, SHELL_COPY.ipcFailed) }))
      const graphRead: Promise<Result<CommitGraph, IpcError> | null> = unpinnedGraphRead ?? branchRead.then(async branches => {
        if (branches.status === 'error' || !isRefreshBranches(branches.data)) return null
        return fetchCommitGraph(repoPath, pinnedShaFor(repoPath, branches.data))
      })
      const graphPromise = graphRead.then(result => {
        const live = current()
        if (live === null) return
        if (result === null) {
          if (live.state.error === null) live.state.loadState = 'ready'
          return
        }
        if (result.status === 'error') {
          live.state.graphLoadError = result.error
          if (isRetryableTransient(result.error)) {
            live.state.loadState = 'loading'
          } else if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(result.error.code)) {
            transitionRepositoryUnavailable(live.state, result.error)
          } else live.state.loadState = live.state.error !== null ? 'error' : 'ready'
          return
        }
        if (!isRefreshGraph(result.data)) {
          const error: IpcError = { code: 'validation', message: SHELL_COPY.invalidDto }
          live.state.graphLoadError = error
          if (live.state.error === null) live.state.loadState = 'ready'
          return
        }
        live.state.commitGraph = result.data.nodes
        live.state.commitGraphLayout = result.data.layout
        if (live.state.error === null) live.state.loadState = 'ready'
        if (restartCommitDiff && live.state.selectedSha === selectedCommit?.sha) void this.loadCommitDiff(scope)
      }).catch((reason: unknown) => {
        const live = current()
        if (live === null) return
        const error = repositoryIpcError(reason, SHELL_COPY.ipcFailed)
        live.state.graphLoadError = error
        if (markBindingsOutOfDate(live.state, error)) return
        if (isRetryableTransient(error)) {
          live.state.loadState = 'loading'
        } else if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) {
          transitionRepositoryUnavailable(live.state, error)
        } else if (live.state.error === null) live.state.loadState = 'ready'
      })
      const branchesPromise = branchRead.then(result => {
        const live = current()
        if (live === null || startupRefreshGeneration !== live.handles.refreshGeneration) return
        if (result.status === 'error') {
          live.state.branchLoadError = result.error
          if (markBindingsOutOfDate(live.state, result.error)) return
          if (isRepositoryChangeCode(result.error.code)) {
            live.state.loadState = 'loading'
          } else if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(result.error.code)) {
            transitionRepositoryUnavailable(live.state, result.error)
          } else {
            live.state.error = result.error
            live.state.loadState = 'error'
          }
          return
        }
        if (!isBranchRefArray(result.data)) {
          const error: IpcError = { code: 'validation', message: SHELL_COPY.invalidDto }
          live.state.branchLoadError = error
          live.state.error = error
          live.state.loadState = 'error'
          return
        }
        live.state.branches = result.data
        live.state.branchesLoaded = true
      })
      const remoteEntries = this.loadRemoteEntries(scope, false, publishFailure)
      await Promise.all([graphPromise, branchesPromise])
      if (publishFailure) void statusPromise
      else await statusPromise
      if (!publishFailure) {
        const remoteError = await remoteEntries
        const settled = current()
        if (remoteError !== null && settled !== null && settled.state.loadState === 'ready'
          && settled.state.graphLoadError === null) {
          settled.state.error = remoteError
          settled.state.loadState = 'error'
        }
      }
      const live = current()
      if (live !== null && (live.state.error !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(live.state.error.code)
        || live.state.graphLoadError !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(live.state.graphLoadError.code))) {
        await Promise.race([statusPromise, new Promise<void>(resolve => setTimeout(resolve, STARTUP_STATUS_SETTLE_DELAY_MS))])
      }
      if (live === null || live.state.loadState !== 'ready' || live.state.graphLoadError !== null) return
      if (live.state.selectedSha === null && live.state.workingDiffPath !== null) {
        void this.loadDiff(false, scope, live.state.workingDiffPath)
      }
      if (publishFailure) void remoteEntries.then(error => {
        const settled = current()
        if (error !== null && settled !== null && settled.state.loadState === 'ready'
          && settled.state.graphLoadError === null) {
          publishRemoteEntriesFailure(repoPath, error, async () => { await this.loadRemoteEntries(scope) })
        }
      })
      useRecentRepositories().recordRepository(repoPath)
    },
  },
})
