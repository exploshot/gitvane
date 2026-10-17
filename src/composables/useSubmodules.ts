import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue';
import { cancelSubmoduleJob, fetchSubmoduleInspection, fetchSubmodules, fetchSubtrees } from '@/composables/useRepository';
import { SUBMODULE_COPY, SUBMODULE_DIRTY_UNKNOWN_LABELS, SUBMODULE_INSPECT_JOB_PREFIX, SUBMODULE_ISSUE_LABELS, SUBMODULE_LIST_JOB_PREFIX, SUBMODULE_OPEN_FAILURE_LABELS, SUBMODULE_REFUSAL_LABELS, SUBMODULE_TRUNCATION_LABELS, SUBTREE_ADD_ACTION_KEY, SUBTREE_LIST_JOB_PREFIX, SUBTREE_PULL_ACTION_KEY_PREFIX } from '@/constants/submodules';
import { useRepositoryStore } from '@/stores/repository';
import { useBackgroundTasksStore } from '@/stores/backgroundTasks';
import { useMessagesStore } from '@/stores/messages';
import { commands } from '@/api/ipcCommands';
import { isSuperseded } from '@/utils/superseded';
import { isJobSuperseded } from '@/utils/ipcError';
import { issueJobId } from '@/utils/jobId';
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh';
import type { IpcError, JobId, Result, SubmoduleEntry, SubmoduleInspection, SubmoduleIssue, SubmoduleTruncation, SubtreeEntry } from '@/types/generated/bindings';
import { type SubmoduleLoadState, isSubmoduleListing, isSubmoduleInspection, isSubtreeListing, submoduleCheckoutDetail, submoduleError } from '@/composables/submoduleValidation';

export * from '@/composables/submoduleValidation'

export function useSubmodules() {
  const repository = useRepositoryStore()
  const messages = useMessagesStore()
  const readOwner = {}
  const entries = shallowRef<SubmoduleEntry[]>([])
  const issues = shallowRef<SubmoduleIssue[]>([])
  const truncation = ref<SubmoduleTruncation | null>(null)
  const listState = ref<SubmoduleLoadState>('idle')
  const listError = ref<IpcError | null>(null)
  const listRefreshing = ref(false)
  const selectedPath = ref<string | null>(null)
  const inspection = shallowRef<SubmoduleInspection | null>(null)
  const inspectState = ref<SubmoduleLoadState>('idle')
  const inspectError = ref<IpcError | null>(null)
  const subtrees = shallowRef<SubtreeEntry[]>([])
  const subtreeComplete = ref(true)
  const subtreeState = ref<SubmoduleLoadState>('idle')
  const subtreeError = ref<IpcError | null>(null)
  const pendingActionPaths = shallowRef<ReadonlySet<string>>(new Set())
  const actionError = ref<IpcError | null>(null)
  const uncancelledJobs = shallowRef<JobId[]>([])
  useBackgroundTasksStore().observeNotices(() => subtreeError.value, error => {
    const path = repository.repoPath
    if (error === null || path === null || REPOSITORY_UNAVAILABLE_ERROR_CODES.has(error.code)) return []
    return [{ kind: 'message', input: { key: `subtree-list:${path}`,
      identity: { kind: 'submodule-inspection', subject: `${path}:subtree-list` },
      failure: { kind: 'submodule-inspection', code: error.code, repository: path },
      severity: 'error', source: SUBMODULE_COPY.subtreesHeading, text: error.message,
      action: { label: SUBMODULE_COPY.retry, disabled: () => disposed || repository.repoPath !== path,
        run: () => loadSubtrees() } } }]
  })
  const listQueryKey = `${SUBMODULE_LIST_JOB_PREFIX}${crypto.randomUUID()}`
  const inspectQueryKey = `${SUBMODULE_INSPECT_JOB_PREFIX}${crypto.randomUUID()}`
  const subtreeQueryKey = `${SUBTREE_LIST_JOB_PREFIX}${crypto.randomUUID()}`
  let listGeneration = 0
  let inspectGeneration = 0
  let subtreeGeneration = 0
  let reloadGeneration = 0
  let listJob: JobId | null = null
  let inspectJob: JobId | null = null
  let subtreeJob: JobId | null = null
  let disposed = false

  const scope = () => JSON.stringify([repository.activeTabId, repository.activeTabEpoch, repository.repoPath, repository.loadGeneration])
  const selectedEntry = computed(() => entries.value.find(entry => entry.path === selectedPath.value) ?? null)
  const checkout = computed(() => inspection.value === null ? null : submoduleCheckoutDetail(inspection.value.checkout))
  const openable = computed(() => checkout.value !== null && inspectState.value === 'ready'
    && !listRefreshing.value && listState.value !== 'loading' && listState.value !== 'error')
  const issuesFor = (path: string | null) => issues.value.filter(issue => issue.path === path)
  const isActionPending = (path: string) => pendingActionPaths.value.has(path)

  function trackJob(job: JobId): void {
    if (uncancelledJobs.value.some(candidate => candidate.queryKey === job.queryKey && candidate.sequence === job.sequence)) return
    uncancelledJobs.value = [...uncancelledJobs.value, job]
  }

  function finishJob(job: JobId): void {
    uncancelledJobs.value = uncancelledJobs.value.filter(candidate =>
      candidate.queryKey !== job.queryKey || candidate.sequence !== job.sequence)
  }

  async function releaseJob(job: JobId | null, report: (error: IpcError) => void): Promise<void> {
    if (job === null) return
    try {
      const result = await cancelSubmoduleJob(job)
      if (result.status === 'error' && result.error.code !== 'job_not_found' && !isJobSuperseded(result.error)) {
        trackJob(job)
        report(result.error)
      }
    } catch (reason: unknown) {
      if (isJobSuperseded(reason)) return
      trackJob(job)
      report(submoduleError(reason))
    }
  }

  function setActionPending(path: string, pending: boolean): void {
    const next = new Set(pendingActionPaths.value)
    if (pending) next.add(path)
    else next.delete(path)
    pendingActionPaths.value = next
  }

  function clearInspection(): void {
    inspectGeneration += 1
    reloadGeneration += 1
    const job = inspectJob
    inspectJob = null
    selectedPath.value = null
    inspection.value = null
    inspectError.value = null
    inspectState.value = 'idle'
    void releaseJob(job, error => { inspectError.value = error; inspectState.value = 'error' })
  }

  function resetSubtrees(): void {
    subtreeGeneration += 1
    const job = subtreeJob
    subtreeJob = null
    subtrees.value = []
    subtreeComplete.value = true
    subtreeError.value = null
    subtreeState.value = 'idle'
    void releaseJob(job, error => { subtreeError.value = error; subtreeState.value = 'error' })
  }

  function resetActions(): void {
    pendingActionPaths.value = new Set()
    actionError.value = null
  }

  function reset(): void {
    listGeneration += 1
    const job = listJob
    listJob = null
    entries.value = []
    issues.value = []
    truncation.value = null
    listError.value = null
    listState.value = 'idle'
    listRefreshing.value = false
    void releaseJob(job, error => { listError.value = error; listState.value = 'error' })
    resetSubtrees()
    resetActions()
    clearInspection()
  }

  async function load(): Promise<void> {
    const path = repository.repoPath
    const context = scope()
    const request = ++listGeneration
    const superseded = listJob
    listJob = null
    listError.value = null
    const current = () => !disposed && request === listGeneration && context === scope()
    await releaseJob(superseded, error => {
      if (!current()) return
      listError.value = error
      listState.value = 'error'
    })
    if (path === null) {
      entries.value = []
      issues.value = []
      truncation.value = null
      listError.value = null
      listState.value = 'idle'
      listRefreshing.value = false
      return
    }
    let job: JobId
    try {
      job = await issueJobId(`${listQueryKey}:${request}`)
    } catch (reason: unknown) {
      if (current()) {
        if (isJobSuperseded(reason)) { listRefreshing.value = false; return }
        listError.value = submoduleError(reason)
        listState.value = 'error'
        listRefreshing.value = false
      }
      return
    }
    if (!current()) return
    listJob = job
    if (listState.value === 'ready') listRefreshing.value = true
    else if (listError.value === null) {
      listState.value = 'loading'
    }
    try {
      const result = await fetchSubmodules(path, job, readOwner)
      if (!current()) return
      if (isSuperseded(result)) { if (listState.value === 'loading') listState.value = 'idle'; return }
      if (result.status === 'error') {
        if (isJobSuperseded(result.error)) { if (listState.value === 'loading') listState.value = 'idle'; return }
        listError.value = result.error
        listState.value = 'error'
        return
      }
      if (!isSubmoduleListing(result.data)) {
        listError.value = { code: 'ipc', message: SUBMODULE_COPY.invalid }
        listState.value = 'error'
        return
      }
      entries.value = result.data.entries
      issues.value = result.data.issues
      const activeWarnings = new Set<string>()
      for (const issue of result.data.issues) {
        activeWarnings.add(`${path}:issue:${issue.path ?? ''}:${issue.reason}`)
        messages.add({
          key: `submodule-issue:${path}:${issue.path ?? ''}:${issue.reason}`,
          identity: { kind: 'submodule-inspection', subject: `${path}:issue:${issue.path ?? ''}:${issue.reason}` },
          severity: 'warning', source: SUBMODULE_COPY.heading, text: SUBMODULE_ISSUE_LABELS[issue.reason],
          detail: issue.path ?? undefined,
        })
      }
      for (const entry of result.data.entries) if (entry.presence.kind === 'refused') {
        activeWarnings.add(`${path}:presence:${entry.path}`)
        messages.add({
          key: `submodule-presence:${path}:${entry.path}`,
          identity: { kind: 'submodule-inspection', subject: `${path}:presence:${entry.path}` },
          severity: 'warning', source: SUBMODULE_COPY.heading, text: SUBMODULE_REFUSAL_LABELS[entry.presence.reason],
          detail: entry.path,
        })
      }
      truncation.value = result.data.truncation
      if (result.data.truncation !== null) {
        activeWarnings.add(`${path}:truncation`)
        messages.add({
          key: `submodule-truncation:${path}`,
          identity: { kind: 'submodule-inspection', subject: `${path}:truncation` },
          severity: 'warning', source: SUBMODULE_COPY.heading,
          text: SUBMODULE_TRUNCATION_LABELS[result.data.truncation],
        })
      }
      for (const message of messages.items) {
        if (message.identity.kind === 'submodule-inspection'
          && (message.identity.subject.startsWith(`${path}:issue:`)
            || message.identity.subject.startsWith(`${path}:presence:`)
            || message.identity.subject === `${path}:truncation`)
          && !activeWarnings.has(message.identity.subject)) messages.dismiss(message.id)
      }
      if (listError.value === null) listState.value = 'ready'
      if (selectedPath.value !== null && !result.data.entries.some(entry => entry.path === selectedPath.value)) clearInspection()
    } catch (reason: unknown) {
      if (!current()) return
      if (isJobSuperseded(reason)) { if (listState.value === 'loading') listState.value = 'idle'; return }
      listError.value = submoduleError(reason)
      listState.value = 'error'
    } finally {
      finishJob(job)
      if (request === listGeneration) {
        listJob = null
        listRefreshing.value = false
      }
    }
  }

  async function inspect(path: string, preserve: boolean): Promise<void> {
    const repoPath = repository.repoPath
    const context = scope()
    const request = ++inspectGeneration
    const superseded = inspectJob
    inspectJob = null
    void releaseJob(superseded, () => undefined)
    selectedPath.value = path
    if (!preserve || inspection.value?.entry.path !== path) inspection.value = null
    inspectError.value = null
    if (repoPath === null) {
      inspectState.value = 'idle'
      return
    }
    const current = () => !disposed && request === inspectGeneration && context === scope() && selectedPath.value === path
    let job: JobId
    try {
      job = await issueJobId(inspectQueryKey)
    } catch (reason: unknown) {
      if (current()) {
        if (isJobSuperseded(reason)) { inspectState.value = 'idle'; return }
        inspectError.value = submoduleError(reason)
        inspectState.value = 'error'
      }
      return
    }
    if (!current()) return
    inspectJob = job
    inspectState.value = 'loading'
    try {
      const result = await fetchSubmoduleInspection(repoPath, path, job, readOwner)
      if (!current()) return
      if (isSuperseded(result)) { inspectState.value = 'idle'; return }
      if (result.status === 'error') {
        if (isJobSuperseded(result.error)) { inspectState.value = 'idle'; return }
        inspectError.value = result.error
        inspectState.value = 'error'
        return
      }
      if (!isSubmoduleInspection(result.data) || result.data.entry.path !== path) {
        inspectError.value = { code: 'ipc', message: SUBMODULE_COPY.invalid }
        inspectState.value = 'error'
        return
      }
      inspection.value = result.data
      const checkout = result.data.checkout
      const reason = checkout.kind === 'refused' ? SUBMODULE_REFUSAL_LABELS[checkout.reason]
        : checkout.kind === 'unreadable' ? SUBMODULE_OPEN_FAILURE_LABELS[checkout.reason]
          : checkout.kind === 'available' && checkout.dirty.kind === 'unknown'
            ? SUBMODULE_DIRTY_UNKNOWN_LABELS[checkout.dirty.reason] : null
      if (reason !== null) useMessagesStore().add({
        key: `submodule-checkout:${repoPath}:${path}`,
        identity: { kind: 'submodule-inspection', subject: `${repoPath}:checkout:${path}` },
        severity: 'warning', source: SUBMODULE_COPY.heading, text: reason, detail: path,
      })
      else messages.dismissKey(`submodule-checkout:${repoPath}:${path}`)
      inspectState.value = 'ready'
    } catch (reason: unknown) {
      if (!current()) return
      if (isJobSuperseded(reason)) { inspectState.value = 'idle'; return }
      inspectError.value = submoduleError(reason)
      inspectState.value = 'error'
    } finally {
      finishJob(job)
      if (request === inspectGeneration) inspectJob = null
    }
  }

  async function loadSubtrees(): Promise<void> {
    const path = repository.repoPath
    const context = scope()
    const request = ++subtreeGeneration
    const superseded = subtreeJob
    subtreeJob = null
    void releaseJob(superseded, () => undefined)
    if (path === null) {
      subtrees.value = []
      subtreeError.value = null
      subtreeState.value = 'idle'
      return
    }
    const current = () => !disposed && request === subtreeGeneration && context === scope()
    let job: JobId
    try {
      job = await issueJobId(subtreeQueryKey)
    } catch (reason: unknown) {
      if (current()) {
        if (isJobSuperseded(reason)) { if (subtreeState.value === 'loading') subtreeState.value = 'idle'; return }
        subtreeError.value = submoduleError(reason)
        subtreeState.value = 'error'
      }
      return
    }
    if (!current()) return
    subtreeJob = job
    if (subtreeState.value !== 'ready') {
      subtreeState.value = 'loading'
      subtreeError.value = null
    }
    try {
      const result = await fetchSubtrees(path, job, readOwner)
      if (!current()) return
      if (isSuperseded(result)) { if (subtreeState.value === 'loading') subtreeState.value = 'idle'; return }
      if (result.status === 'error') {
        if (isJobSuperseded(result.error)) { if (subtreeState.value === 'loading') subtreeState.value = 'idle'; return }
        subtreeError.value = result.error
        subtreeState.value = 'error'
        return
      }
      if (!isSubtreeListing(result.data)) {
        subtreeError.value = { code: 'ipc', message: SUBMODULE_COPY.invalid }
        subtreeState.value = 'error'
        return
      }
      subtrees.value = result.data.entries
      subtreeComplete.value = result.data.complete
      subtreeState.value = 'ready'
      messages.dismissKey(`subtree-list:${path}`)
    } catch (reason: unknown) {
      if (!current()) return
      if (isJobSuperseded(reason)) { if (subtreeState.value === 'loading') subtreeState.value = 'idle'; return }
      subtreeError.value = submoduleError(reason)
      subtreeState.value = 'error'
    } finally {
      finishJob(job)
      if (request === subtreeGeneration) subtreeJob = null
    }
  }

  function select(path: string): Promise<void> {
    reloadGeneration += 1
    return inspect(path, false)
  }

  async function reload(): Promise<void> {
    const request = ++reloadGeneration
    const context = scope()
    const path = selectedPath.value
    await Promise.all([load(), loadSubtrees()])
    if (disposed || request !== reloadGeneration || context !== scope()) return
    if (path === null || selectedPath.value !== path) return
    if (!entries.value.some(entry => entry.path === path)) return
    await inspect(path, true)
  }

  async function mutate<T>(
    path: string,
    action: (repoPath: string, submodulePath: string) => Promise<Result<T, IpcError>>,
    onSuccess?: (data: T) => void,
  ): Promise<boolean> {
    const repoPath = repository.repoPath
    if (repoPath === null) {
      actionError.value = { code: 'validation', message: SUBMODULE_COPY.actionNoRepository }
      return false
    }
    if (isActionPending(path)) return false
    const context = scope()
    const current = () => !disposed && context === scope()
    setActionPending(path, true)
    actionError.value = null
    try {
      const result = await action(repoPath, path)
      if (!current()) return false
      if (result.status === 'error') {
        actionError.value = result.error
        return false
      }
      onSuccess?.(result.data)
      await reload()
      return true
    } catch (reason: unknown) {
      if (!current()) return false
      actionError.value = submoduleError(reason)
      return false
    } finally {
      if (current()) setActionPending(path, false)
    }
  }

  function initSubmodule(path: string): Promise<boolean> {
    return mutate(path, commands.initSubmodule)
  }

  function syncSubmoduleUrl(path: string): Promise<boolean> {
    return mutate(path, commands.syncSubmoduleUrl)
  }

  function updateSubmoduleToRecordedCommit(path: string): Promise<boolean> {
    return mutate(path, commands.updateSubmoduleToRecordedCommit)
  }

  function removeSubmodule(path: string): Promise<boolean> {
    return mutate(path, commands.removeSubmodule)
  }

  function mergeSubtreeEntry(next: SubtreeEntry): void {
    subtrees.value = [...subtrees.value.filter(existing => existing.prefix !== next.prefix), next]
  }

  function addSubtree(prefix: string, remoteUrl: string, gitRef: string, squash: boolean): Promise<boolean> {
    return mutate(SUBTREE_ADD_ACTION_KEY, repoPath => commands.addSubtree(repoPath, { prefix, remoteUrl, gitRef, squash }), mergeSubtreeEntry)
  }

  function pullSubtree(prefix: string, remoteUrl: string, gitRef: string, squash: boolean): Promise<boolean> {
    return mutate(`${SUBTREE_PULL_ACTION_KEY_PREFIX}${prefix}`, repoPath => commands.pullSubtree(repoPath, { prefix, remoteUrl, gitRef, squash }), mergeSubtreeEntry)
  }

  watch(() => scope(), (current, previous) => {
    if (current === previous) return
    reset()
  }, { flush: 'sync' })

  onScopeDispose(() => {
    disposed = true
    reset()
  })

  return {
    entries, issues, truncation, listState, listError, load, reload,
    selectedPath, selectedEntry, inspection, inspectState, inspectError, checkout, openable,
    select, clearInspection, issuesFor,
    subtrees, subtreeComplete, subtreeState, subtreeError, loadSubtrees,
    isActionPending, actionError, uncancelledJobs,
    initSubmodule, syncSubmoduleUrl, updateSubmoduleToRecordedCommit, removeSubmodule,
    addSubtree, pullSubtree,
  }
}
