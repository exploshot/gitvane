import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { computed, onScopeDispose, ref, unref, watch } from 'vue'

import { errorMessage, ipcErrorCode, isJobSuperseded, retryTransientRead } from '@/utils/ipcError'
import { isRecord as record } from '@/composables/validation'
import { REPOSITORY_COMMAND_COMPLETION, REPOSITORY_COMMAND_COPY as copy, REPOSITORY_COMPLETION_COPY as completionCopy, REPOSITORY_COMMAND_LOCK, REPOSITORY_COMMAND_MESSAGE_IDENTITY, REPOSITORY_REMOTES_FAILURE_KIND, PULL_REFUSAL_COPY, PULL_STATUS_COPY } from '@/constants/repositoryCommands'
import { isPullOutcome } from '@/composables/usePullOutcome'
import { isPushOutcome, pushWarningMessages } from '@/composables/pushWarnings'
import { TOAST_SUCCESS_MS } from '@/constants/toasts'
import { useRepositoryStore } from '@/stores/repository'
import { useCommitOperationsStore } from '@/stores/commitOperations'
import type { TabId } from '@/stores/workspace'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryCommandOptionsStore } from '@/stores/repositoryCommandOptions'
import { commands } from '@/api/ipcCommands'
import { isConflictedEntry } from '@/constants/repositoryStatus'
import type { FetchOutcome, IpcError, JobId, PullOutcome, PullPolicy, PushOutcome, RemoteEntry, RepositoryCommandOptions, Result } from '@/types/generated/bindings'
import { ephemeralJobId, issueJobId } from '@/utils/jobId'
import { isFetchOutcome } from '@/composables/fetchOutcome'
import { commitCompletionText, fetchCompletionText, pushCompletionText } from '@/composables/repositoryCompletionText'
import { FULL_OID_PATTERN } from '@/constants/oid'
import { REMEMBERED_RUN } from '@/constants/repositoryCommands'
import type { RememberedCommandKind, RememberedRun } from '@/constants/repositoryCommands'
import { defaultRemoteTargets } from '@/utils/defaultRemoteName'

const FETCH_JOB_PREFIX = 'fetch:'
const PUSH_JOB_PREFIX = 'push:'

const validOid = (value: unknown): value is string => typeof value === 'string' && FULL_OID_PATTERN.test(value)

export function useRepositoryCommands() {
  const repository = useRepositoryStore()
  const commitOperations = useCommitOperationsStore()
  const messages = useMessagesStore()
  const optionsStore = useRepositoryCommandOptionsStore()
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
  const stagedCount = computed(() => repository.status?.entries.filter(entry => !isConflictedEntry(entry) && !['unmodified', 'ignored', 'untracked'].includes(entry.indexStatus)).length ?? 0)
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

  async function execute(action: (path: string, current: () => boolean) => Promise<Result<unknown, IpcError>>, validate: (data: unknown) => boolean, onValid: ((data: unknown) => void) | undefined, completionText: (() => string) | null): Promise<boolean> {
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
      const completion = await repository.completeCommand(scope, path, revision, releaseLock,
        () => epoch === requestEpoch && current() !== null, completionText)
      releaseLock()
      if (epoch !== requestEpoch || current() === null || completion === REPOSITORY_COMMAND_COMPLETION.abandoned) return false
      if (completion === REPOSITORY_COMMAND_COMPLETION.refreshFailed) {
        error.value = copy.refreshFailed
        return true
      }
      messages.dismissKey(REPOSITORY_COMMAND_MESSAGE_IDENTITY.refreshFailed(path))
      if (completionText !== null) notice.value = completionText()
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
    remotesCancelled.value = false; remotesLoading.value = true; remotesLoaded.value = false; error.value = null; errorCode.value = null
    try {
      const result = await retryTransientRead(() => commands.listRemotes(path))
      if (requestEpoch !== epoch || request !== remoteRequest) return
      if (result.status === 'error') {
        if (isJobSuperseded(result.error)) { remotesCancelled.value = true; return }
        error.value = result.error.message; errorCode.value = result.error.code; return
      }
      if (!Array.isArray(result.data) || !result.data.every(item => record(item) && typeof item.name === 'string' && typeof item.sanitizedUrl === 'string')) {
        error.value = copy.invalid; return
      }
      remotes.value = result.data
      remotesLoaded.value = true
    } catch (reason: unknown) {
      if (requestEpoch === epoch && request === remoteRequest) {
        if (isJobSuperseded(reason)) remotesCancelled.value = true
        else { error.value = errorMessage(reason, copy.error); errorCode.value = ipcErrorCode(reason) ?? null }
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
    let committedOid: string | null = null
    return execute((path, current) => commitOperations.commit(path, request, amend, onCommitted, current, validOid),
      data => {
        if (!record(data) || !validOid(data.commitOid)) return false
        committedOid = data.commitOid
        return true
      }, undefined, () => committedOid === null ? copy.invalid : commitCompletionText(committedOid, amend, repository.currentBranch))
  }
  function createBranch(branchName: string, startPoint: string): Promise<boolean> {
    return execute((path, current) => repository.createCommandBranch(path, branchName, startPoint, current), data => data === null,
      undefined, () => completionCopy.createdBranch(branchName))
  }
  function deleteBranch(branchName: string): Promise<boolean> {
    return execute((path, current) => repository.deleteCommandBranch(path, branchName, current), data => data === null,
      undefined, () => completionCopy.deletedBranch(branchName))
  }
  async function fetch(remoteName: string, prune: boolean, downloadTags: boolean): Promise<boolean> {
    const remote = remotes.value.find(item => item.name === remoteName)
    if (remote === undefined) return invalid()
    const requestEpoch = epoch
    const repoPath = repository.repoPath
    fetchOutcome.value = null
    let fetched: FetchOutcome | null = null
    const job = await ephemeralJobId(FETCH_JOB_PREFIX, [repoPath, remoteName, prune, downloadTags])
    return execute(path => repository.fetchRepositoryRemote(path, remoteName, prune, downloadTags, job,
      { available: () => repository.repoPath === path && !busy.value,
        run: () => { void fetch(remoteName, prune, downloadTags) } }), data => {
      if (!isFetchOutcome(data, remoteName)) return false
      fetched = data
      if (requestEpoch === epoch) fetchOutcome.value = data
      return true
    }, undefined, () => fetched === null ? copy.invalid : fetchCompletionText(fetched, repository.currentBranch)).then(success => {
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
    let pushed: PushOutcome | null = null
    const job = await ephemeralJobId(PUSH_JOB_PREFIX, [repoPath, remoteName, branchName])
    return execute((path, current) => repository.pushRepositoryBranch(path, remoteName, branchName, job, current,
      { available: () => repository.repoPath === path && !busy.value, run: () => { void push(remoteName) } }), data => {
      const warnings = pushWarningMessages(data)
      if (!isPushOutcome(data, remoteName, branchName) || warnings === null) return false
      pushed = data
      if (requestEpoch === epoch) {
        pushOutcome.value = data
        pushWarnings.value = warnings
      }
      return true
    }, undefined, () => pushed === null ? copy.invalid : pushCompletionText(pushed, repository.currentBranch)).then(success => {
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
      const completed = await execute(path => repository.pullRepositoryBranch(path, policy, job,
        () => { void cancelPull() }, { available: () => repository.repoPath === path && !busy.value,
          run: () => { void pull(policy) } }), data => {
        if (!isPullOutcome(data)) return false
        if (requestEpoch === epoch) pullOutcome.value = data
        return true
      }, undefined, null)
      const outcome = unref(pullOutcome)
      if (requestEpoch !== epoch || outcome === null) return false
      if (completed) {
        const message = outcome.refusalReason === null ? PULL_STATUS_COPY[outcome.status] : PULL_REFUSAL_COPY[outcome.refusalReason]
        notice.value = message
        if (repository.repoPath !== null) repository.completeRepositoryPullOutcome(repository.repoPath, outcome.status, message)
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
  function loadOptions(): Promise<RepositoryCommandOptions | null> {
    const path = repository.repoPath
    if (path === null) return Promise.resolve(null)
    const requestEpoch = epoch
    return optionsStore.load(path, () => requestEpoch === epoch)
  }
  async function rememberOptions(patch: Partial<RepositoryCommandOptions>): Promise<boolean> {
    const path = repository.repoPath
    if (path === null) return false
    const requestEpoch = epoch
    const current = () => requestEpoch === epoch
    const base = await optionsStore.load(path, current)
    if (base === null || !current()) return false
    return optionsStore.save(path, { ...base, ...patch }, current, () => { void rememberOptions(patch) })
  }
  async function runRemembered(kind: RememberedCommandKind): Promise<RememberedRun> {
    if (busy.value) return REMEMBERED_RUN.failed
    const requestEpoch = epoch
    const saved = await loadOptions()
    if (saved === null || requestEpoch !== epoch) return REMEMBERED_RUN.failed
    if (kind === 'pull') {
      if (repository.currentBranch === undefined) return REMEMBERED_RUN.needsOptions
      return await pull(saved.pullPolicy) ? REMEMBERED_RUN.ran : REMEMBERED_RUN.failed
    }
    const path = repository.repoPath
    if (path === null) return REMEMBERED_RUN.failed
    if (!remotesLoaded.value) await loadRemotes()
    if (requestEpoch !== epoch) return REMEMBERED_RUN.failed
    if (!remotesLoaded.value) {
      if (!remotesCancelled.value && error.value !== null) reportRemotesUnavailable(path)
      return REMEMBERED_RUN.failed
    }
    messages.dismissKey(REPOSITORY_COMMAND_MESSAGE_IDENTITY.remotesUnavailable(path))
    const targets = defaultRemoteTargets(remotes.value, kind === 'fetch' ? saved.fetchRemote : saved.pushRemote)
    if (targets.length === 0) return REMEMBERED_RUN.needsOptions
    if (kind === 'push' && repository.currentBranch === undefined) return REMEMBERED_RUN.needsOptions
    for (const remote of targets) {
      const succeeded = kind === 'fetch' ? await fetch(remote, saved.fetchPrune, saved.fetchTags) : await push(remote)
      if (!succeeded) return REMEMBERED_RUN.failed
    }
    return REMEMBERED_RUN.ran
  }
  function reportRemotesUnavailable(path: string): void {
    messages.add({ key: REPOSITORY_COMMAND_MESSAGE_IDENTITY.remotesUnavailable(path), severity: 'error',
      source: copy.error, text: error.value ?? copy.error,
      failure: { kind: REPOSITORY_REMOTES_FAILURE_KIND, code: errorCode.value ?? undefined, repository: path } })
    error.value = null; errorCode.value = null
  }
  return { loadOptions, rememberOptions, runRemembered, pending, busy, error, errorCode, notice, remotes, remotesLoading, remotesLoaded, remotesCancelled, stagedCount, deletableBranches, clearFeedback, loadRemotes, commit, canCommitStaged, createBranch, deleteBranch, fetch, push, pull, cancelPull, pullOutcome, pullJob, fetchOutcome, pushOutcome, pushWarnings }
}
