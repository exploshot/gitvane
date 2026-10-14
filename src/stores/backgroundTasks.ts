import { defineStore } from 'pinia'
import { computed, ref, watch } from 'vue'

import { errorMessage, ipcErrorCode } from '@/utils/ipcError'
import { BACKGROUND_TASK_COPY, BACKGROUND_TASK_FAILURE_LIMIT, BACKGROUND_TASK_REVEAL_MS, BACKGROUND_TASK_JOB_POLL_MS, BACKGROUND_TASK_TERMINAL_LIMIT } from '@/constants/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import type { JobId, ProviderAccountView, WorkspaceReview } from '@/types/generated/bindings'
import { commands } from '@/api/ipcCommands'
import { supersededJob } from '@/utils/jobSupersession'

export type BackgroundTaskId = number
export type BackgroundFailureId = number

export interface BackgroundTaskStart {
  phase?: 'queued' | 'running'
  job?: JobId
  kind: BackgroundTaskKind
  repoPath?: string | null
  subject?: string | null
  identityKey?: string | null
  detail?: string | null
  cancel?: (() => void) | null
}

export interface BackgroundTaskProgress {
  completed: number
  total: number | null
}

export interface BackgroundTask {
  phase: 'queued' | 'running'
  job: JobId | null
  id: BackgroundTaskId
  kind: BackgroundTaskKind
  repoPath: string | null
  subject: string | null
  identityKey: string | null
  detail: string | null
  startedAt: number
  queuedAt: number
  queuedWaitMs: number | null
  revealed: boolean
  progress: BackgroundTaskProgress | null
  cancel: (() => void) | null
  cancelling: boolean
  pollSequence: number
  appliedPollSequence: number
  outcome: 'finished' | 'cancelled' | 'failed' | null
  completedAt: number | null
  completionSequence: number
  completedDestination: string | null
}

export interface BackgroundTaskFailure {
  id: BackgroundFailureId
  kind: BackgroundTaskKind
  repoPath: string | null
  subject: string | null
  identityKey: string | null
  detail: string | null
  message: string
  failedAt: number
  retry: BackgroundTaskRetry | null
}

export interface BackgroundTaskRetry {
  available: () => boolean
  run: () => void
}

export type BackgroundTaskOutcome = { kind: 'settled' } | { kind: 'failed'; message: string; code?: string } | { kind: 'abandoned' }

export interface BackgroundTaskTracking<T> {
  outcome?: (value: T) => BackgroundTaskOutcome
  retry?: BackgroundTaskRetry | null
  publishMessage?: boolean
  pollDuringRun?: boolean
}

export function retryAlways(run: () => void): BackgroundTaskRetry {
  return { available: () => true, run }
}

export const TASK_SETTLED: BackgroundTaskOutcome = { kind: 'settled' }
export const TASK_ABANDONED: BackgroundTaskOutcome = { kind: 'abandoned' }

export function taskFailed(message: string, code?: string): BackgroundTaskOutcome {
  return { kind: 'failed', message, code }
}

type FeedbackTaskResult<T> =
  | { kind: 'completed'; value: T }
  | { kind: 'failed' }
  | { kind: 'superseded' }

interface FeedbackTaskOptions {
  isCurrent: () => boolean
  caught: () => string
  onFailure: (message: string) => void
}

type FeedbackIpcResult<T> = { status: 'ok'; data: T } | { status: 'error'; error: { message: string } }

export async function trackFeedbackTask<T>(tasks: ReturnType<typeof useBackgroundTasksStore>, start: BackgroundTaskStart,
  run: () => Promise<FeedbackIpcResult<T>>, options: FeedbackTaskOptions): Promise<FeedbackTaskResult<T>> {
  const id = tasks.begin(start)
  try {
    const result = await run()
    if (!options.isCurrent()) {
      tasks.abandon(id)
      return { kind: 'superseded' }
    }
    if (result.status === 'error') {
      tasks.fail(id, result.error.message, null, false)
      options.onFailure(result.error.message)
      return { kind: 'failed' }
    }
    tasks.settle(id)
    return { kind: 'completed', value: result.data }
  } catch {
    if (!options.isCurrent()) {
      tasks.abandon(id)
      return { kind: 'superseded' }
    }
    const message = options.caught()
    tasks.fail(id, message, null, false)
    options.onFailure(message)
    return { kind: 'failed' }
  }
}

export function providerReviewTaskKey(review: WorkspaceReview, account: ProviderAccountView | null): string {
  return JSON.stringify([
    account?.kind ?? null,
    account?.webOrigin ?? null,
    [review.connectionId, account?.accountId ?? null],
    review.remoteId,
    review.fullPath,
    review.number,
  ])
}

function sameSource(left: { kind: BackgroundTaskKind; repoPath: string | null; subject: string | null; identityKey: string | null }, right: { kind: BackgroundTaskKind; repoPath: string | null; subject: string | null; identityKey: string | null }): boolean {
  return left.kind === right.kind && left.repoPath === right.repoPath && left.subject === right.subject
    && left.identityKey === right.identityKey
}

function sameTask(left: BackgroundTask, right: BackgroundTaskStart): boolean {
  if (left.kind === 'agent-mailbox-refresh' && right.kind === 'agent-mailbox-refresh') {
    return left.outcome === null && left.identityKey === right.identityKey
  }
  if (left.job !== null || right.job !== undefined) {
    return left.job !== null && right.job !== undefined
      && left.job.queryKey === right.job.queryKey && left.job.sequence === right.job.sequence
  }
  return sameSource(left, { kind: right.kind, repoPath: right.repoPath ?? null,
    subject: right.subject ?? null, identityKey: right.identityKey ?? null })
    && left.detail === (right.detail ?? null)
}


export const useBackgroundTasksStore = defineStore('backgroundTasks', () => {
  const tasks = ref<BackgroundTask[]>([])
  const failures = ref<BackgroundTaskFailure[]>([])
  const revealTimers = new Map<BackgroundTaskId, ReturnType<typeof setTimeout>>()
  const jobTimers = new Map<BackgroundTaskId, ReturnType<typeof setInterval>>()
  const owners = new Map<BackgroundTaskId, { rowId: BackgroundTaskId; cancel: (() => void) | null }>()
  const failedRows = new Set<BackgroundTaskId>()
  let nextId = 0
  let nextCompletionSequence = 0

  const running = computed(() => tasks.value.filter(task => task.revealed && task.outcome === null && task.phase === 'running'))
  const queued = computed(() => tasks.value.filter(task => task.revealed && task.outcome === null && task.phase === 'queued'))
  const completed = computed(() => tasks.value
    .filter(task => task.revealed && task.outcome !== null)
    .sort((left, right) => left.completionSequence - right.completionSequence))

  watch(supersededJob, job => {
    if (job === null) return
    for (const task of tasks.value.filter(task => task.job?.queryKey === job.queryKey && task.job.sequence === job.sequence)) {
      remove(task.id)
    }
  }, { flush: 'sync' })

  function find(id: BackgroundTaskId): BackgroundTask | undefined {
    const rowId = owners.get(id)?.rowId ?? id
    return tasks.value.find(task => task.id === rowId)
  }

  function remove(id: BackgroundTaskId): BackgroundTask | undefined {
    const timer = revealTimers.get(id)
    if (timer !== undefined) clearTimeout(timer)
    revealTimers.delete(id)
    const jobTimer = jobTimers.get(id)
    if (jobTimer !== undefined) clearInterval(jobTimer)
    jobTimers.delete(id)
    for (const [owner, value] of owners) {
      if (value.rowId === id) {
        owners.delete(owner)
        const timer = jobTimers.get(owner)
        if (timer !== undefined) clearInterval(timer)
        jobTimers.delete(owner)
      }
    }
    const task = find(id)
    if (task !== undefined) tasks.value = tasks.value.filter(candidate => candidate.id !== id)
    return task
  }

  function watchJob(id: BackgroundTaskId, job: JobId): void {
    if (!owners.has(id)) return
    const previous = jobTimers.get(id)
    if (previous !== undefined) clearInterval(previous)
    const poll = async (): Promise<void> => {
      const task = find(id)
      if (task === undefined) return
      const sequence = ++task.pollSequence
      let result: Awaited<ReturnType<typeof commands.getJobProgress>>
      try {
        result = await commands.getJobProgress(job)
      } catch (reason: unknown) {
        failJobPoll(id, sequence, job, reason, ipcErrorCode(reason))
        return
      }
      const current = currentPoll(id, sequence, job)
      if (current === undefined) return
      if (result.status === 'error') {
        if ((current.kind === 'diff' || current.kind === 'review-file-diff'
          || current.kind === 'component-progress' || current.kind === 'guest-layer')
          && result.error.code === 'job_not_found') return
        failJobPoll(id, sequence, job, result.error, result.error.code)
        return
      }
      if (result.data.job.queryKey !== job.queryKey || result.data.job.sequence !== job.sequence) return
      current.appliedPollSequence = sequence
      if (result.data.phase.kind === 'queued' || result.data.phase.kind === 'running') {
        setPhase(id, result.data.phase.kind)
      }
      report(id, result.data.completedUnits, result.data.totalUnits)
    }
    jobTimers.set(id, setInterval(() => { void poll() }, BACKGROUND_TASK_JOB_POLL_MS))
  }

  function currentPoll(id: BackgroundTaskId, sequence: number, job: JobId): BackgroundTask | undefined {
    const task = find(id)
    if (task === undefined || !jobTimers.has(id) || sequence <= task.appliedPollSequence
      || task.job?.queryKey !== job.queryKey || task.job?.sequence !== job.sequence) return undefined
    return task
  }

  function failJobPoll(id: BackgroundTaskId, sequence: number, job: JobId, reason: unknown, code?: string): void {
    const task = find(id)
    if (task === undefined || currentPoll(id, sequence, job) === undefined) return
    task.appliedPollSequence = sequence
    remove(task.id)
    recordFailure(task, errorMessage(reason, BACKGROUND_TASK_COPY.unknownFailure), null, true, code)
  }

  function begin(start: BackgroundTaskStart): BackgroundTaskId {
    const existing = tasks.value.find(task => sameTask(task, start))
    if (existing !== undefined) {
      const id = ++nextId
      owners.set(id, { rowId: existing.id, cancel: start.cancel ?? null })
      if (existing.cancel === null) existing.cancel = start.cancel ?? null
      return id
    }
    const id = ++nextId
    owners.set(id, { rowId: id, cancel: start.cancel ?? null })
    const queuedAt = Date.now()
    tasks.value = [...tasks.value, {
      id, phase: start.phase ?? 'queued', job: start.job ?? null, kind: start.kind, repoPath: start.repoPath ?? null, subject: start.subject ?? null,
      identityKey: start.identityKey ?? null, detail: start.detail ?? null,
      startedAt: queuedAt, queuedAt, queuedWaitMs: null,
      revealed: false, progress: null, cancel: start.cancel ?? null, cancelling: false,
      pollSequence: 0, appliedPollSequence: 0,
      outcome: null,
      completedAt: null, completionSequence: 0, completedDestination: null,
    }]
    revealTimers.set(id, setTimeout(() => {
      revealTimers.delete(id)
      const task = find(id)
      if (task !== undefined) task.revealed = true
    }, BACKGROUND_TASK_REVEAL_MS))
    return id
  }

  function setPhase(id: BackgroundTaskId, phase: 'queued' | 'running'): void {
    const task = find(id)
    if (task === undefined || task.phase === phase || task.phase === 'running') return
    task.phase = phase
    if (phase === 'running') {
      task.startedAt = Date.now()
      task.queuedWaitMs = task.startedAt - task.queuedAt
    }
  }

  function reveal(id: BackgroundTaskId): void {
    const timer = revealTimers.get(id)
    if (timer !== undefined) clearTimeout(timer)
    revealTimers.delete(id)
    const task = find(id)
    if (task !== undefined) task.revealed = true
  }

  function setJob(id: BackgroundTaskId, job: JobId): void {
    const task = find(id)
    if (task === undefined) return
    task.job = job
  }

  function submitted(id: BackgroundTaskId, job: JobId): void {
    const task = find(id)
    if (task === undefined) return
    const sameJob = task.job?.queryKey === job.queryKey && task.job?.sequence === job.sequence
    if (jobTimers.has(id) && sameJob) return
    if (!sameJob) {
      task.progress = null
      task.phase = 'queued'
      task.queuedAt = Date.now()
      task.queuedWaitMs = null
    }
    setJob(id, job)
    watchJob(id, job)
  }

  function release(id: BackgroundTaskId): BackgroundTask | undefined {
    const owner = owners.get(id)
    if (owner === undefined) return undefined
    owners.delete(id)
    const remaining = [...owners.values()].filter(value => value.rowId === owner.rowId)
    if (remaining.length > 0) {
      const task = find(owner.rowId)
      if (task !== undefined) task.cancel = remaining.find(value => value.cancel !== null)?.cancel ?? null
      return undefined
    }
    return remove(owner.rowId)
  }

  function report(id: BackgroundTaskId, completed: number, total: number | null): void {
    const task = find(id)
    if (task !== undefined) task.progress = { completed, total }
  }

  function setCancelling(id: BackgroundTaskId, cancelling: boolean): void {
    const task = find(id)
    if (task !== undefined) task.cancelling = cancelling
  }

  function describe(id: BackgroundTaskId, detail: string | null): void {
    const task = find(id)
    if (task !== undefined) task.detail = detail
  }

  function clearFailures(source: { kind: BackgroundTaskKind; repoPath: string | null; subject: string | null; identityKey: string | null }): void {
    if (failures.value.some(failure => sameSource(failure, source))) {
      failures.value = failures.value.filter(failure => !sameSource(failure, source))
    }
  }

  function settle(id: BackgroundTaskId): void {
    const task = release(id)
    if (task !== undefined && !failedRows.delete(task.id)) clearFailures(task)
  }

  function abandon(id: BackgroundTaskId): void {
    const task = release(id)
    if (task !== undefined) failedRows.delete(task.id)
  }

  function finishClone(id: BackgroundTaskId, outcome: 'finished' | 'cancelled' | 'failed', message?: string,
    destination?: string): void {
    const task = find(id)
    if (task === undefined) return
    if (outcome === 'failed' && message !== undefined) recordFailure(task, message, null)
    const owner = owners.get(id)
    if (owner !== undefined) {
      for (const [ownerId, value] of owners) {
        if (value.rowId === owner.rowId) owners.delete(ownerId)
      }
      const timer = revealTimers.get(owner.rowId)
      if (timer !== undefined) clearTimeout(timer)
      revealTimers.delete(owner.rowId)
      const jobTimer = jobTimers.get(owner.rowId)
      if (jobTimer !== undefined) clearInterval(jobTimer)
      jobTimers.delete(owner.rowId)
    }
    task.outcome = outcome
    task.completedAt = Date.now()
    task.completionSequence = ++nextCompletionSequence
    task.completedDestination = outcome === 'finished' ? destination ?? null : null
    task.cancel = null
    task.cancelling = false
    task.revealed = true
    const terminalTasks = tasks.value.filter(candidate => candidate.outcome !== null)
      .sort((left, right) => left.completionSequence - right.completionSequence)
    while (terminalTasks.length > BACKGROUND_TASK_TERMINAL_LIMIT) {
      const oldest = terminalTasks.shift()
      if (oldest !== undefined) tasks.value = tasks.value.filter(candidate => candidate.id !== oldest.id)
    }
  }

  function abandonOwner(identityKey: string, kinds?: readonly BackgroundTaskKind[], clearFailures = true): void {
    const owns = (entry: { identityKey: string | null; kind: BackgroundTaskKind }): boolean =>
      entry.identityKey === identityKey && (kinds === undefined || kinds.includes(entry.kind))
    const owned = tasks.value.filter(owns)
    for (const task of owned) {
      remove(task.id)
      failedRows.delete(task.id)
    }
    if (clearFailures) failures.value = failures.value.filter(failure => !owns(failure))
  }

  function recordFailure(start: Omit<BackgroundTaskStart, 'job'>, message: string, retry: BackgroundTaskRetry | null,
    publishMessage = true, code?: string): BackgroundFailureId {
    if (publishMessage) {
      const messages = useMessagesStore()
      const sourceKey = JSON.stringify([start.kind, start.repoPath, start.subject, start.identityKey])
      const key = messages.items.some(item => item.key === sourceKey && item.failure?.code !== code)
        ? JSON.stringify([start.kind, start.repoPath, start.subject, start.identityKey, code ?? null]) : sourceKey
      messages.add({ key,
        identity: { kind: start.kind,
          subject: JSON.stringify([start.repoPath ?? null, start.subject ?? null, start.identityKey ?? null, code ?? null]) },
        failure: { kind: start.kind, code, repository: start.repoPath },
        severity: 'error', source: BACKGROUND_TASK_COPY.label(start.kind, start.subject ?? null), text: message,
        detail: start.detail ?? undefined,
        action: retry === null ? undefined : {
          label: BACKGROUND_TASK_COPY.retry,
          disabled: () => !retry.available(),
          run: async () => { retry.run() },
        } })
    }
    const failure: BackgroundTaskFailure = {
      id: ++nextId, kind: start.kind, repoPath: start.repoPath ?? null, subject: start.subject ?? null,
      identityKey: start.identityKey ?? null, detail: start.detail ?? null,
      message, failedAt: Date.now(), retry,
    }
    failures.value = [failure, ...failures.value.filter(existing => !sameSource(existing, failure))]
      .slice(0, BACKGROUND_TASK_FAILURE_LIMIT)
    return failure.id
  }

  function warn(start: BackgroundTaskStart, message: string): void {
    const subject = JSON.stringify([start.repoPath ?? null, start.subject ?? null, start.identityKey ?? null])
    const messages = useMessagesStore()
    const detail = start.detail ?? undefined
    if (messages.items.some(item => item.identity.kind === start.kind && item.identity.subject === subject
      && item.text === message && item.detail === detail)) return
    messages.add({ key: JSON.stringify([start.kind, subject]),
      identity: { kind: start.kind, subject }, severity: 'warning',
      source: BACKGROUND_TASK_COPY.label(start.kind, start.subject ?? null), text: message, detail })
  }

  function fail(id: BackgroundTaskId, message: string, retry: BackgroundTaskRetry | null,
    publishMessage = true, code?: string): BackgroundFailureId | null {
    const task = find(id)
    if (task === undefined) return null
    failedRows.add(task.id)
    if (release(id) !== undefined) failedRows.delete(task.id)
    const failureId = recordFailure(task, message, retry, publishMessage, code)
    return failureId
  }

  function cancel(id: BackgroundTaskId): void {
    const task = find(id)
    if (task === undefined || task.cancel === null || task.cancelling) return
    task.cancelling = true
    const callbacks = [...owners.values()].filter(owner => owner.rowId === task.id)
      .flatMap(owner => owner.cancel === null ? [] : [owner.cancel])
    for (const callback of callbacks) callback()
  }

  function dismiss(id: BackgroundFailureId): void {
    failures.value = failures.value.filter(failure => failure.id !== id)
  }

  function retry(id: BackgroundFailureId): void {
    const failure = failures.value.find(candidate => candidate.id === id)
    if (failure === undefined || failure.retry === null || !failure.retry.available()) return
    failure.retry.run()
    dismiss(id)
  }

  async function track<T>(start: BackgroundTaskStart, run: (submitJob: (job: JobId) => void) => Promise<T>, tracking: BackgroundTaskTracking<T> = {}): Promise<T> {
    const id = begin(start)
    try {
      const pending = run(job => submitted(id, job))
      if (tracking.pollDuringRun && start.job !== undefined) submitted(id, start.job)
      const value = await pending
      const outcome = tracking.outcome?.(value) ?? TASK_SETTLED
      if (outcome.kind === 'settled' && start.job !== undefined && !tracking.pollDuringRun) submitted(id, start.job)
      if (outcome.kind === 'settled') settle(id)
      else if (outcome.kind === 'failed') fail(id, outcome.message, tracking.retry ?? null, tracking.publishMessage !== false, outcome.code)
      else abandon(id)
      return value
    } catch (reason: unknown) {
      const code = typeof reason === 'object' && reason !== null && 'code' in reason && typeof reason.code === 'string'
        ? reason.code : undefined
      fail(id, errorMessage(reason, BACKGROUND_TASK_COPY.unknownFailure), tracking.retry ?? null, tracking.publishMessage !== false, code)
      throw reason
    }
  }

  async function trackMailboxRefresh(runId: string, revision: number,
    run: () => Promise<BackgroundTaskOutcome>, isCurrent: () => boolean): Promise<void> {
    const tracked = track({ kind: 'agent-mailbox-refresh', phase: 'running', subject: String(revision), identityKey: runId },
      run, { outcome: outcome => isCurrent() ? outcome : TASK_ABANDONED, publishMessage: false })
    updateMailboxRefreshRevision(runId, revision)
    await tracked
  }

  function updateMailboxRefreshRevision(runId: string, revision: number): void {
    const task = tasks.value.find(candidate => candidate.kind === 'agent-mailbox-refresh'
      && candidate.identityKey === runId && candidate.outcome === null)
    if (task !== undefined && (task.subject === null || Number(task.subject) < revision)) task.subject = String(revision)
  }

  return { tasks, failures, running, queued, completed, begin, reveal, setPhase, setJob, submitted, report, setCancelling, describe, settle, abandon, finishClone, abandonOwner, fail, warn, recordFailure, cancel, dismiss, retry, track, trackMailboxRefresh, updateMailboxRefreshRevision }
})
