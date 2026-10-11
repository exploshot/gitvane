import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'

import { isRecord as record } from '@/composables/validation'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { cancelSubmoduleJob, fetchSubmoduleInspection, fetchSubmodules, fetchSubtrees } from '@/composables/useRepository'
import {
  SUBMODULE_COPY,
  SUBMODULE_CHECKOUT_LABELS,
  SUBMODULE_DIRTY_LABELS,
  SUBMODULE_DIRTY_UNKNOWN_LABELS,
  SUBMODULE_HEAD_LABELS,
  SUBMODULE_HEAD_PIN_LABELS,
  SUBMODULE_INDEX_PIN_LABELS,
  SUBMODULE_INSPECT_JOB_PREFIX,
  SUBMODULE_ISSUE_LABELS,
  SUBMODULE_LIST_JOB_PREFIX,
  SUBMODULE_MAX_BRANCH_LENGTH,
  SUBMODULE_MAX_ENTRIES,
  SUBMODULE_MAX_ISSUES,
  SUBMODULE_MAX_NAME_LENGTH,
  SUBMODULE_MAX_PATH_LENGTH,
  SUBMODULE_MAX_URL_LENGTH,
  SUBMODULE_OID_PATTERN,
  SUBMODULE_OPENABLE_CHECKOUT,
  SUBMODULE_OPEN_FAILURE_LABELS,
  SUBMODULE_PRESENCE_LABELS,
  SUBMODULE_REFUSAL_LABELS,
  SUBMODULE_TRUNCATION_LABELS,
  SUBMODULE_URL_SCHEME_LABELS,
  SUBTREE_ADD_ACTION_KEY,
  SUBTREE_LIST_JOB_PREFIX,
  SUBTREE_MAX_ENTRIES,
  SUBTREE_MAX_PREFIX_LENGTH,
  SUBTREE_MAX_REMOTE_HINT_LENGTH,
  SUBTREE_PULL_ACTION_KEY_PREFIX,
} from '@/constants/submodules'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import type {
  IpcError,
  JobId,
  Result,
  SubmoduleCheckout,
  SubmoduleDirty,
  SubmoduleEntry,
  SubmoduleHead,
  SubmoduleIndexPin,
  SubmoduleInspection,
  SubmoduleIssue,
  SubmoduleListing,
  SubmoduleMetadata,
  SubmodulePin,
  SubmodulePresence,
  SubmoduleTruncation,
  SubmoduleUrl,
  SubtreeEntry,
  SubtreeListing,
} from '@/types/generated/bindings'
import { issueJobId } from '@/utils/jobId'

export type SubmoduleLoadState = 'idle' | 'loading' | 'ready' | 'error'

export interface SubmoduleCheckoutDetail {
  workdirPath: string
  head: SubmoduleHead
  dirty: SubmoduleDirty
  matchesHeadPin: boolean | null
  matchesIndexPin: boolean | null
}

function bounded(value: unknown, limit: number): value is string {
  return typeof value === 'string' && value.length > 0 && value.length <= limit
}

function oid(value: unknown): value is string {
  return typeof value === 'string' && SUBMODULE_OID_PATTERN.test(value)
}

function nullableOid(value: unknown): value is string | null {
  return value === null || oid(value)
}

function labelled<T extends Record<string, string>>(labels: T, value: unknown): boolean {
  return typeof value === 'string' && Object.hasOwn(labels, value)
}

function isUrl(value: unknown): value is SubmoduleUrl {
  return record(value) && bounded(value.display, SUBMODULE_MAX_URL_LENGTH)
    && labelled(SUBMODULE_URL_SCHEME_LABELS, value.scheme) && typeof value.redacted === 'boolean'
}

function isMetadata(value: unknown): value is SubmoduleMetadata {
  if (!record(value)) return false
  if (value.kind === 'undeclared') return true
  return value.kind === 'configured' && bounded(value.name, SUBMODULE_MAX_NAME_LENGTH)
    && (value.url === null || isUrl(value.url))
}

function isHeadPin(value: unknown): value is SubmodulePin {
  if (!record(value) || !labelled(SUBMODULE_HEAD_PIN_LABELS, value.kind)) return false
  return value.kind !== 'pinned' || oid(value.oid)
}

function isIndexPin(value: unknown): value is SubmoduleIndexPin {
  if (!record(value) || !labelled(SUBMODULE_INDEX_PIN_LABELS, value.kind)) return false
  if (value.kind === 'staged') return oid(value.oid)
  if (value.kind === 'conflicted') return nullableOid(value.base) && nullableOid(value.ours) && nullableOid(value.theirs)
  return true
}

function isPresence(value: unknown): value is SubmodulePresence {
  if (!record(value) || !labelled(SUBMODULE_PRESENCE_LABELS, value.kind)) return false
  return value.kind !== 'refused' || labelled(SUBMODULE_REFUSAL_LABELS, value.reason)
}

function isEntry(value: unknown): value is SubmoduleEntry {
  return record(value) && bounded(value.path, SUBMODULE_MAX_PATH_LENGTH) && isMetadata(value.metadata)
    && isHeadPin(value.headPin) && isIndexPin(value.indexPin) && isPresence(value.presence)
}

function isIssue(value: unknown): value is SubmoduleIssue {
  return record(value) && labelled(SUBMODULE_ISSUE_LABELS, value.reason)
    && (value.path === null || bounded(value.path, SUBMODULE_MAX_PATH_LENGTH))
}

function isTruncation(value: unknown): value is SubmoduleTruncation | null {
  return value === null || labelled(SUBMODULE_TRUNCATION_LABELS, value)
}

export function isSubmoduleListing(value: unknown): value is SubmoduleListing {
  if (!record(value) || !Array.isArray(value.entries) || !Array.isArray(value.issues)) return false
  if (value.entries.length > SUBMODULE_MAX_ENTRIES || value.issues.length > SUBMODULE_MAX_ISSUES) return false
  if (!isTruncation(value.truncation) || !value.entries.every(isEntry) || !value.issues.every(isIssue)) return false
  return new Set(value.entries.map(entry => entry.path)).size === value.entries.length
}

function isChildHead(value: unknown): value is SubmoduleHead {
  if (!record(value) || !labelled(SUBMODULE_HEAD_LABELS, value.kind)) return false
  if (value.kind === 'detached') return oid(value.oid)
  return value.kind !== 'branch' || oid(value.oid) && bounded(value.name, SUBMODULE_MAX_BRANCH_LENGTH)
}

function isDirty(value: unknown): value is SubmoduleDirty {
  if (!record(value) || !labelled(SUBMODULE_DIRTY_LABELS, value.kind)) return false
  if (value.kind === 'unknown') return labelled(SUBMODULE_DIRTY_UNKNOWN_LABELS, value.reason)
  if (value.kind !== 'dirty') return true
  return [value.modified, value.staged, value.untracked].every(count => typeof count === 'number' && Number.isSafeInteger(count) && count >= 0)
    && typeof value.truncated === 'boolean'
}

function nullableFlag(value: unknown): value is boolean | null {
  return value === null || typeof value === 'boolean'
}

function isCheckout(value: unknown): value is SubmoduleCheckout {
  if (!record(value) || !labelled(SUBMODULE_CHECKOUT_LABELS, value.kind)) return false
  if (value.kind === 'refused') return labelled(SUBMODULE_REFUSAL_LABELS, value.reason)
  if (value.kind === 'unreadable') return labelled(SUBMODULE_OPEN_FAILURE_LABELS, value.reason)
  if (value.kind !== SUBMODULE_OPENABLE_CHECKOUT) return true
  return bounded(value.workdirPath, SUBMODULE_MAX_PATH_LENGTH) && isChildHead(value.head) && isDirty(value.dirty)
    && nullableFlag(value.matchesHeadPin) && nullableFlag(value.matchesIndexPin)
}

export function isSubmoduleInspection(value: unknown): value is SubmoduleInspection {
  return record(value) && isEntry(value.entry) && isCheckout(value.checkout)
}

function isSubtreeEntry(value: unknown): value is SubtreeEntry {
  return record(value) && bounded(value.prefix, SUBTREE_MAX_PREFIX_LENGTH)
    && nullableOid(value.splitCommit) && nullableOid(value.mainlineCommit) && oid(value.lastSyncCommit)
    && (value.remoteHint === null || bounded(value.remoteHint, SUBTREE_MAX_REMOTE_HINT_LENGTH))
}

export function isSubtreeListing(value: unknown): value is SubtreeListing {
  if (!record(value) || !Array.isArray(value.entries) || typeof value.complete !== 'boolean'
    || typeof value.malformedCount !== 'number' || !Number.isSafeInteger(value.malformedCount)
    || value.malformedCount < 0 || (value.malformedCount > 0 && value.complete)) return false
  if (value.entries.length > SUBTREE_MAX_ENTRIES) return false
  return value.entries.every(isSubtreeEntry)
}

export function isValidSubtreePrefix(prefix: string): boolean {
  if (prefix.length === 0 || prefix.startsWith('/')) return false
  return prefix.split('/').every(component => component !== '..')
}

export function validateSubtreeRemoteUrl(remoteUrl: string): string | null {
  return remoteUrl.length === 0 ? SUBMODULE_COPY.addSubtreeUrlRequired : null
}

export function validateAddSubtreeInput(prefix: string, remoteUrl: string): string | null {
  if (prefix.length === 0) return SUBMODULE_COPY.addSubtreePrefixRequired
  if (!isValidSubtreePrefix(prefix)) return SUBMODULE_COPY.addSubtreePrefixInvalid
  return validateSubtreeRemoteUrl(remoteUrl)
}

export function submoduleCheckoutDetail(checkout: SubmoduleCheckout): SubmoduleCheckoutDetail | null {
  if (checkout.kind !== SUBMODULE_OPENABLE_CHECKOUT) return null
  return {
    workdirPath: checkout.workdirPath,
    head: checkout.head,
    dirty: checkout.dirty,
    matchesHeadPin: checkout.matchesHeadPin,
    matchesIndexPin: checkout.matchesIndexPin,
  }
}

export function submoduleError(reason: unknown): IpcError {
  if (record(reason) && typeof reason.message === 'string' && reason.message.length > 0) {
    if (typeof reason.code === 'string' && isIpcErrorCode(reason.code)) {
      return { code: reason.code, message: reason.message }
    }
    return { code: 'ipc', message: reason.message }
  }
  return { code: 'ipc', message: SUBMODULE_COPY.failed }
}

export function useSubmodules() {
  const repository = useRepositoryStore()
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
  watch(subtreeError, error => {
    const path = repository.repoPath
    if (error !== null && path !== null) useMessagesStore().add({ key: `subtree-list:${path}`,
      identity: { kind: 'submodule-inspection', subject: `${path}:subtree-list` },
      severity: 'error', source: SUBMODULE_COPY.subtreesHeading, text: error.message })
  })
  watch(subtreeComplete, complete => {
    const path = repository.repoPath
    if (!complete && path !== null) useMessagesStore().add({ key: `subtree-incomplete:${path}`,
      identity: { kind: 'submodule-inspection', subject: `${path}:subtree-incomplete` },
      severity: 'warning', source: SUBMODULE_COPY.subtreesHeading, text: SUBMODULE_COPY.subtreesIncomplete })
  })

  const listQueryKey = `${SUBMODULE_LIST_JOB_PREFIX}${crypto.randomUUID()}`
  const readOwner = {}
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
      if (result.status === 'error' && result.error.code !== 'job_not_found') {
        trackJob(job)
        report(result.error)
      }
    } catch (reason: unknown) {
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
    void releaseJob(superseded, () => undefined)
    if (path === null) {
      entries.value = []
      issues.value = []
      truncation.value = null
      listError.value = null
      listState.value = 'idle'
      listRefreshing.value = false
      return
    }
    const current = () => !disposed && request === listGeneration && context === scope()
    let job: JobId
    try {
      job = await issueJobId(listQueryKey)
    } catch (reason: unknown) {
      if (current()) {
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
      for (const issue of result.data.issues) useMessagesStore().add({
        key: `submodule-issue:${path}:${issue.path ?? ''}:${issue.reason}`,
        identity: { kind: 'submodule-inspection', subject: `${path}:issue:${issue.path ?? ''}:${issue.reason}` },
        severity: 'warning', source: SUBMODULE_COPY.heading, text: SUBMODULE_ISSUE_LABELS[issue.reason],
        detail: issue.path ?? undefined,
      })
      for (const entry of result.data.entries) if (entry.presence.kind === 'refused') useMessagesStore().add({
        key: `submodule-presence:${path}:${entry.path}`,
        identity: { kind: 'submodule-inspection', subject: `${path}:presence:${entry.path}` },
        severity: 'warning', source: SUBMODULE_COPY.heading, text: SUBMODULE_REFUSAL_LABELS[entry.presence.reason],
        detail: entry.path,
      })
      truncation.value = result.data.truncation
      if (result.data.truncation !== null) useMessagesStore().add({
        key: `submodule-truncation:${path}`,
        identity: { kind: 'submodule-inspection', subject: `${path}:truncation` },
        severity: 'warning', source: SUBMODULE_COPY.heading,
        text: SUBMODULE_TRUNCATION_LABELS[result.data.truncation],
      })
      if (listError.value === null) listState.value = 'ready'
      if (selectedPath.value !== null && !result.data.entries.some(entry => entry.path === selectedPath.value)) clearInspection()
    } catch (reason: unknown) {
      if (!current()) return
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
      inspectState.value = 'ready'
    } catch (reason: unknown) {
      if (!current()) return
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
    } catch (reason: unknown) {
      if (!current()) return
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
    subtrees, subtreeComplete, subtreeState, subtreeError,
    isActionPending, actionError, uncancelledJobs,
    initSubmodule, syncSubmoduleUrl, updateSubmoduleToRecordedCommit, removeSubmodule,
    addSubtree, pullSubtree,
  }
}
