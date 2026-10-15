import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { computed, onScopeDispose, ref, unref, watch } from 'vue'

import { errorMessage, ipcErrorCode, isJobSuperseded } from '@/utils/ipcError'
import { isRecord as record } from '@/composables/validation'
import { REPOSITORY_COMMAND_COPY as copy, REPOSITORY_COMMAND_LOCK, PULL_REFUSAL_COPY, PULL_STATUS_COPY } from '@/constants/repositoryCommands'
import { isPullOutcome } from '@/composables/usePullOutcome'
import { pushWarningMessages } from '@/composables/pushWarnings'
import { TOAST_SUCCESS_MS } from '@/constants/toasts'
import { TASK_ABANDONED, TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskOutcome, BackgroundTaskStart } from '@/stores/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import { useCommitOperationsStore } from '@/stores/commitOperations'
import { useMessagesStore } from '@/stores/messages'
import type { TabId } from '@/stores/workspace'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { commands } from '@/api/ipcCommands'
import type { FetchOutcome, IpcError, JobId, PullOutcome, PullPolicy, PushOutcome, RemoteEntry, Result } from '@/types/generated/bindings'
import { ephemeralJobId, issueJobId } from '@/utils/jobId'

const FETCH_JOB_PREFIX = 'fetch:'
const PUSH_JOB_PREFIX = 'push:'

const validOid = (value: unknown): value is string => typeof value === 'string' && /^[a-f0-9]{40}$/i.test(value)
const isRefUpdate = (value: unknown): boolean => record(value)
  && typeof value.refName === 'string' && validOid(value.oldOid) && validOid(value.newOid)
const isFetchOutcome = (value: unknown, remoteName: string): value is FetchOutcome => record(value)
  && value.remoteName === remoteName && Array.isArray(value.updates) && value.updates.every(isRefUpdate)
const isPushOutcome = (value: unknown, remoteName: string, branchName: string): value is PushOutcome => record(value)
  && value.remoteName === remoteName && value.branchName === branchName && validOid(value.localOid)
  && (value.advertisedRemoteOid === null || validOid(value.advertisedRemoteOid))
  && Array.isArray(value.warnings)
  && (validOid(value.remoteOid) ? !value.warnings.includes('remoteOidUnknown')
    : value.remoteOid === null && value.warnings.includes('remoteOidUnknown'))

export function useRepositoryCommands() {
  const messages = useMessagesStore()
  const repository = useRepositoryStore()
  const commitOperations = useCommitOperationsStore()
  const tasks = useBackgroundTasksStore()
  const pending = ref(false)
  const error = ref<string | null>(null)
  const errorCode = ref<string | null>(null)
  const notice = ref<string | null>(null)
  const remotes = ref<RemoteEntry[]>([])
  const remotesLoading = ref(false)
  const remotesLoaded = ref(false)
  const remotesCancelled = ref(false)
  const pullOutcome = ref<PullOutcome | null>(null)
  const pullJob = ref<JobId | null>(null)
  const fetchOutcome = ref<FetchOutcome | null>(null)
  const pushOutcome = ref<PushOutcome | null>(null)
  const pushWarnings = ref<string[]>([])
  const pullQueryKey = `pull:${crypto.randomUUID()}`
  let epoch = 0
  let remoteRequest = 0
  const commandLockOwners = new Map<TabId | null, symbol>()
  const busy = computed(() => pending.value || repository.loadState !== 'ready' || repository.repoPath === null
    || repository.branchCheckoutPending || repository.worktreeMutationPending || Object.values(repository.stagingPending).some(Boolean))
  const stagedCount = computed(() => repository.status?.entries.filter(entry => !['unmodified', 'ignored', 'untracked', 'conflicted'].includes(entry.indexStatus)).length ?? 0)
  const deletableBranches = computed(() => repository.localBranches.filter(branch => !branch.isHead
    && !repository.worktreeRows.some(row => row.worktree.branchName === branch.name)))
  watch([() => repository.repoPath, () => repository.activeTabId, () => repository.loadGeneration], () => {
    epoch += 1; remoteRequest += 1; pending.value = false; error.value = null; errorCode.value = null; notice.value = null; remotes.value = []; remotesLoading.value = false; remotesLoaded.value = false; remotesCancelled.value = false; pullOutcome.value = null; pullJob.value = null
    fetchOutcome.value = null; pushOutcome.value = null; pushWarnings.value = []
  })
  watch(notice, (message, _previous, onCleanup) => {
    if (message === null || pullOutcome.value?.status === 'refused') return
    const timer = setTimeout(() => { notice.value = null }, TOAST_SUCCESS_MS)
    onCleanup(() => clearTimeout(timer))
  })
  watch(() => repository.refreshRevision, () => {
    if (pullOutcome.value?.status !== 'refused') notice.value = null
    if (error.value === copy.refreshFailed) error.value = null
  }, { flush: 'sync' })
  onScopeDispose(() => { epoch += 1; remoteRequest += 1 })

  function clearFeedback(): void { error.value = null; errorCode.value = null; notice.value = null; pullOutcome.value = null }

  function resultOutcome(result: Result<unknown, IpcError>): BackgroundTaskOutcome {
    return result.status === 'error' ? taskFailed(result.error.message, result.error.code) : TASK_SETTLED
  }
  function pullOutcomeOf(result: Result<PullOutcome, IpcError>): BackgroundTaskOutcome {
    if (result.status === 'error') return taskFailed(result.error.message, result.error.code)
    if (!isPullOutcome(result.data)) return taskFailed(copy.invalid)
    const { status, refusalReason } = result.data
    if (status === 'cancelled') return TASK_ABANDONED
    if (status === 'refused') return taskFailed(refusalReason === null ? PULL_STATUS_COPY.refused : PULL_REFUSAL_COPY[refusalReason])
    return TASK_SETTLED
  }
  function tracked<T>(
    start: Omit<BackgroundTaskStart, 'repoPath'>, action: (path: string) => Promise<Result<T, IpcError>>, again: () => void,
    outcome: (result: Result<T, IpcError>) => BackgroundTaskOutcome = resultOutcome,
  ) {
    return (path: string): Promise<Result<T, IpcError>> => tasks.track({ ...start, repoPath: path }, () => action(path), {
      outcome,
      retry: { available: () => repository.repoPath === path && !busy.value, run: again },
    })
  }

  async function execute(action: (path: string, current: () => boolean) => Promise<Result<unknown, IpcError>>, validate: (data: unknown) => boolean, onValid?: (data: unknown) => void): Promise<boolean> {
    if (busy.value) return false
    const scope = repository.activeTabId
    const original = repository.resolveTab(scope)
    if (original === null || original.state.repoPath === null) return false
    const path = original.state.repoPath
    const generation = original.handles.loadGeneration
    const requestEpoch = epoch
    const lockOwner = Symbol()
    let lockReleased = false
    let stopRefreshWatch: (() => void) | null = null
    const current = () => {
      const slice = repository.resolveTab(scope)
      return slice !== null && slice.state.repoPath === path && slice.handles.loadGeneration === generation ? slice : null
    }
    repository.cancelRepositoryRefresh(scope)
    commandLockOwners.set(scope, lockOwner)
    original.state.stagingPending[REPOSITORY_COMMAND_LOCK] = true
    pending.value = true; clearFeedback()
    const releaseLock = (): void => {
      if (lockReleased) return
      const slice = current()
      if (commandLockOwners.get(scope) === lockOwner) {
        if (slice !== null) delete slice.state.stagingPending[REPOSITORY_COMMAND_LOCK]
        commandLockOwners.delete(scope)
      }
      lockReleased = true
    }
    try {
      const result = await action(path, () => current() !== null && epoch === requestEpoch)
      const slice = current()
      if (slice === null) return false
      if (result.status === 'error') {
        releaseLock()
        if (epoch === requestEpoch && !isJobSuperseded(result.error)) {
          error.value = result.error.message; errorCode.value = result.error.code
        }
        return false
      }
      if (!repository.validateCommandData(result.data, validate, path, epoch === requestEpoch)) {
        releaseLock()
        if (epoch === requestEpoch) error.value = copy.invalid
        return false
      }
      if (epoch === requestEpoch) onValid?.(result.data)
      let refreshAbandoned = false
      stopRefreshWatch = watch(() => repository.activeTabId, () => {
        if (refreshAbandoned || repository.activeTabId === scope) return
        refreshAbandoned = true
        repository.cancelRepositoryRefresh(scope)
        if (commandLockOwners.get(scope) === lockOwner) {
          const slice = current()
          if (slice !== null) delete slice.state.stagingPending[REPOSITORY_COMMAND_LOCK]
        }
      })
      const revision = repository.refreshRevision
      const refreshed = await repository.completeCommand(scope, revision, releaseLock,
        () => epoch === requestEpoch && current() !== null, pullOutcome.value === null)
      releaseLock()
      if (epoch !== requestEpoch || current() === null) return false
      if (!refreshed) {
        error.value = copy.refreshFailed
        messages.add({ key: `${repository.repoPath}:${copy.refreshFailed}`,
          severity: 'error', source: copy.error, text: copy.refreshFailed })
        return true
      }
      notice.value = copy.completed
      return true
    } catch (reason: unknown) {
      if (epoch === requestEpoch && !isJobSuperseded(reason)) {
        error.value = errorMessage(reason, copy.error); errorCode.value = ipcErrorCode(reason) ?? null
      }
      return false
    } finally {
      stopRefreshWatch?.()
      releaseLock()
      if (epoch === requestEpoch) pending.value = false
    }
  }

  async function loadRemotes(): Promise<void> {
    const path = repository.repoPath
    if (path === null) return
    const requestEpoch = epoch
    const request = ++remoteRequest
    remotesCancelled.value = false; remotesLoading.value = true; remotesLoaded.value = false; error.value = null
    try {
      const result = await commands.listRemotes(path)
      if (requestEpoch !== epoch || request !== remoteRequest) return
      if (result.status === 'error') {
        if (isJobSuperseded(result.error)) { remotesCancelled.value = true; return }
        error.value = result.error.message; return
      }
      if (!Array.isArray(result.data) || !result.data.every(item => record(item) && typeof item.name === 'string' && typeof item.sanitizedUrl === 'string')) {
        error.value = copy.invalid; return
      }
      remotes.value = result.data
      remotesLoaded.value = true
    } catch (reason: unknown) {
      if (requestEpoch === epoch && request === remoteRequest) {
        if (isJobSuperseded(reason)) remotesCancelled.value = true
        else error.value = errorMessage(reason, copy.error)
      }
    } finally { if (requestEpoch === epoch && request === remoteRequest) remotesLoading.value = false }
  }
  function invalid(): Promise<boolean> { error.value = copy.invalidInput; return Promise.resolve(false) }
  function canCommitStaged(amend: boolean): boolean {
    return commitOperations.canCommitStaged(repository.repoPath, stagedCount.value, amend)
  }
  // see NGG-136: the receipt reports a confirmed backend commit even when the
  // originating tab is gone; execute keeps its own epoch guards for the view.
  function commit(message: string, name: string, email: string, amend = false, onCommitted?: (commitOid: string) => void): Promise<boolean> {
    if (!message.trim() || !name.trim() || !email.trim() || (!amend && stagedCount.value === 0) || amend && !repository.status?.headSha) return invalid()
    const date = new Date()
    const request = { message, author: { name: name.trim(), email: email.trim(), timestamp: Math.floor(date.getTime() / MILLISECONDS_PER_SECOND), offsetMinutes: -date.getTimezoneOffset() }, authorDate: null, committerDate: null, noVerify: false }
    return execute((path, current) => commitOperations.commit(path, request, amend, onCommitted, current, validOid),
      data => record(data) && validOid(data.commitOid))
  }
  function createBranch(branchName: string, startPoint: string): Promise<boolean> {
    if (!branchName.trim() || !startPoint.trim()) return invalid()
    return execute(path => commands.createBranch(path, { branchName: branchName.trim(), startPoint: startPoint.trim() }), data => data === null)
  }
  function deleteBranch(branchName: string): Promise<boolean> {
    if (!deletableBranches.value.some(branch => branch.name === branchName)) return invalid()
    return execute(path => commands.deleteBranch(path, { branchName, expectedTipOid: null }), data => data === null)
  }
  async function fetch(remoteName: string, prune: boolean, downloadTags: boolean): Promise<boolean> {
    const remote = remotes.value.find(item => item.name === remoteName)
    if (remote === undefined) return invalid()
    const requestEpoch = epoch
    const repoPath = repository.repoPath
    fetchOutcome.value = null
    const job = await ephemeralJobId(FETCH_JOB_PREFIX, [repoPath, remoteName, prune, downloadTags])
    return execute(tracked({ kind: 'fetch', subject: remoteName, job },
      path => commands.fetchRemote(path, { remoteName, refspecs: [`+refs/heads/*:refs/remotes/${remoteName}/*`], prune, downloadTags }, job),
      () => { void fetch(remoteName, prune, downloadTags) }), data => {
      if (!isFetchOutcome(data, remoteName)) return false
      if (requestEpoch === epoch) fetchOutcome.value = data
      return true
    }).then(success => {
      if (success && repoPath !== null) usePullRequestDashboardStore().onRemoteTransport(repoPath, remote.sanitizedUrl)
      return success
    })
  }
  async function push(remoteName: string): Promise<boolean> {
    const branchName = repository.currentBranch?.name
    const remote = remotes.value.find(item => item.name === remoteName)
    if (branchName === undefined || remote === undefined) return invalid()
    const requestEpoch = epoch
    const repoPath = repository.repoPath
    pushOutcome.value = null
    pushWarnings.value = []
    const job = await ephemeralJobId(PUSH_JOB_PREFIX, [repoPath, remoteName, branchName])
    return execute(tracked({ kind: 'push', subject: remoteName, job },
      path => commands.pushBranch(path, { remoteName, branchName, force: false }, job),
      () => { void push(remoteName) }), data => {
      const warnings = pushWarningMessages(data)
      if (!isPushOutcome(data, remoteName, branchName) || warnings === null) return false
      if (requestEpoch === epoch) {
        pushOutcome.value = data
        pushWarnings.value = warnings
        warnings.forEach((warning, index) => tasks.warn({ kind: 'push', repoPath,
          subject: remoteName, identityKey: JSON.stringify([branchName, index]) }, warning))
      }
      return true
    }).then(success => {
      if (success && repoPath !== null) usePullRequestDashboardStore().onRemoteTransport(repoPath, remote.sanitizedUrl)
      return success
    })
  }
  async function pull(policy: PullPolicy): Promise<boolean> {
    if (policy !== 'fastForwardOnly' && policy !== 'merge' && policy !== 'rebase') return invalid()
    if (busy.value) return false
    const requestEpoch = epoch
    pullOutcome.value = null
    try {
      const job = await issueJobId(pullQueryKey)
      pullJob.value = job
      const completed = await execute(tracked({ kind: 'pull', subject: repository.currentBranch?.name ?? null, job, cancel: () => { void cancelPull() } },
        async path => {
          return commands.pullBranch(path, { policy }, job)
        },
        () => { void pull(policy) }, pullOutcomeOf), data => {
        if (!isPullOutcome(data)) return false
        if (requestEpoch === epoch) pullOutcome.value = data
        return true
      })
      const outcome = unref(pullOutcome)
      if (requestEpoch !== epoch || outcome === null) return false
      if (completed) {
        const message = outcome.refusalReason === null ? PULL_STATUS_COPY[outcome.status] : PULL_REFUSAL_COPY[outcome.refusalReason]
        notice.value = message
        if (repository.repoPath !== null) messages.add({
          key: `repository-command:${repository.repoPath}:pull:${outcome.status}`,
          severity: 'info', source: copy.pull, text: message,
        })
      }
      return completed && outcome.status !== 'refused' && outcome.status !== 'cancelled'
    } finally { if (requestEpoch === epoch) pullJob.value = null }
  }
  async function cancelPull(): Promise<void> {
    const job = pullJob.value
    if (job === null) return
    const requestEpoch = epoch
    try {
      const result = await commands.cancelJob({ job, reason: 'requestedByUser' })
      if (requestEpoch !== epoch) return
      if (result.status === 'error') {
        if (!isJobSuperseded(result.error)) error.value = result.error.message
      } else notice.value = copy.cancellingPull
    } catch (reason: unknown) {
      if (requestEpoch === epoch && !isJobSuperseded(reason)) error.value = errorMessage(reason, copy.error)
    }
  }
  return { pending, busy, error, errorCode, notice, remotes, remotesLoading, remotesLoaded, remotesCancelled, stagedCount, deletableBranches, clearFeedback, loadRemotes, commit, canCommitStaged, createBranch, deleteBranch, fetch, push, pull, cancelPull, pullOutcome, pullJob, fetchOutcome, pushOutcome, pushWarnings }
}
