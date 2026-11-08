import { defineStore } from 'pinia'
import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'

import { errorMessage, ipcErrorCode, isJobSuperseded, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'
import { isCredentialPending, isRetryableTransient, isSchedulerSaturated } from '@/utils/transientErrors'
import { BACKGROUND_HISTORY_PROGRESS_EVENT, BACKGROUND_INDEXING_PHASE_COUNT, BACKGROUND_TASK_COPY, BACKGROUND_TASK_CREDENTIAL_DEADLINE_MS, BACKGROUND_TASK_DEADLINE_MS, BACKGROUND_TASK_EXPIRY_CANCEL_REASON, BACKGROUND_TASK_UNBOUNDED_KINDS, BACKGROUND_TASK_JOB_FAILED_CODE, BACKGROUND_TASK_JOB_NOT_FOUND_CODE, BACKGROUND_TASK_JOB_NOT_FOUND_STREAK_LIMITS, BACKGROUND_TASK_REVEAL_MS, BACKGROUND_TASK_JOB_POLL_MS, BACKGROUND_TASK_JOB_BUSY_MAX_ATTEMPTS, BACKGROUND_TASK_TERMINAL_LIMIT, BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { MessageInput } from '@/stores/messages'
import { MESSAGE_COPY } from '@/constants/messages'
import { REPOSITORY_SESSION_ERROR_CODE } from '@/constants/repositoryRefresh'
import { IPC_JOB_QUEUE_DEADLINE_ERROR_CODE, IPC_JOB_RUN_DEADLINE_ERROR_CODE } from '@/constants/ipcContract'
import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import type { JobId, ProviderAccountView, WorkspaceReview } from '@/types/generated/bindings'
import { commands } from '@/api/ipcCommands'
import { supersededJob } from '@/utils/jobSupersession'
import { LOCAL_CLONE_COPY, LOCAL_CLONE_TASK_SCOPE } from '@/constants/localClone'
import { DIFF_CONTEXT_COPY } from '@/constants/diffContext'
import { STAGING_COPY } from '@/constants/staging'
import { INDEX_ACTIVITY_OPERATION } from '@/constants/indexedHistory'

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

export function canOpenCompletedClone(task: BackgroundTask): task is BackgroundTask & { completedDestination: string } {
  return task.kind === 'clone' && task.outcome === 'finished' && task.completedDestination !== null
    && task.identityKey?.startsWith(`${LOCAL_CLONE_TASK_SCOPE}:`) === true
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
  messageKey: string | null
}

export interface BackgroundTaskRetry {
  available: () => boolean
  run: () => void
  label?: string
}

export type BackgroundTaskOutcome = { kind: 'settled' } | { kind: 'failed'; message: string; code?: string } | { kind: 'abandoned' }

export interface BackgroundTaskTracking<T> {
  outcome?: (value: T) => BackgroundTaskOutcome
  failure?: (reason: unknown) => BackgroundTaskOutcome
  retry?: BackgroundTaskRetry | null
  publishMessage?: boolean
  exhaustedTransient?: boolean
  toast?: boolean
  pollDuringRun?: boolean
  retainCompleted?: boolean
  retryJob?: () => void
}

interface BackgroundStatusDetails {
  kind: BackgroundTaskKind
  repoPath?: () => string | null
  subject?: () => string | null
  identityKey?: () => string | null
  linkedMessageKey?: () => string | null
  retry?: () => BackgroundTaskRetry | null
  publishMessage?: boolean
  toast?: boolean
}

export type BackgroundStatusSource = BackgroundStatusDetails & ({
  job: () => JobId | null
  retryJob: () => void
} | {
  job?: never
  retryJob?: never
}) & ({
  status: () => { state: boolean; error: string | null; code?: string | null; cancelled?: boolean }
  active?: never
  failure?: never
  failureCode?: never
  cancelled?: never
} | {
  status?: never
  active: () => boolean
  failure?: () => string | null
  failureCode?: () => string | null
  cancelled?: () => boolean
})

export interface StatusRequestSource<T> {
  kind: BackgroundTaskKind
  subject: () => string
  identityKey: () => string
  request: (current: () => boolean) => Promise<T>
  unavailable: T
  failureMessage: string
}

export type BackgroundTaskNotice =
  | { kind: 'warning'; start: BackgroundTaskStart; message: string }
  | { kind: 'failure'; start: Omit<BackgroundTaskStart, 'job'>; message: string;
      retry?: BackgroundTaskRetry | null; code?: string; publishMessage?: boolean }
  | { kind: 'message'; input: MessageInput }

export interface BackgroundGapTask {
  key: string
  loading: boolean
  error: string | null
  code?: string | null
  job: JobId | null
  submitted: boolean
  replay: () => void
}

interface HistoryProgress {
  repoPath: string
  snapshot: string
  totalCount: number | null
  activityIndexedCount: number
  lineIndexedCount: number
  activityComplete: boolean
  activityCancelled: boolean
  activityFailure: string | null
  activityFailureCode: string | null
}

function historyProgress(value: unknown): value is HistoryProgress {
  if (typeof value !== 'object' || value === null) return false
  const event = value as Partial<HistoryProgress>
  const count = (number: unknown): number is number => typeof number === 'number' && Number.isSafeInteger(number) && number >= 0
  return typeof event.repoPath === 'string' && event.repoPath.length > 0
    && typeof event.snapshot === 'string' && event.snapshot.length > 0
    && (event.totalCount === null || count(event.totalCount))
    && count(event.activityIndexedCount) && count(event.lineIndexedCount)
    && typeof event.activityComplete === 'boolean'
    && typeof event.activityCancelled === 'boolean'
    && (event.activityFailure === null || typeof event.activityFailure === 'string')
    && (event.activityFailureCode === null || typeof event.activityFailureCode === 'string')
    && (event.totalCount === null || count(event.totalCount)
      && count(event.activityIndexedCount) && count(event.lineIndexedCount)
      && event.activityIndexedCount <= event.totalCount && event.lineIndexedCount <= event.totalCount)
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

type FeedbackIpcResult<T> = { status: 'ok'; data: T } | { status: 'error'; error: { message: string; code?: string } }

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
      if (isNonFailureOperation(result.error)) {
        tasks.abandon(id)
        return { kind: 'superseded' }
      }
      tasks.fail(id, result.error.message, null, false, ipcErrorCode(result.error))
      options.onFailure(result.error.message)
      return { kind: 'failed' }
    }
    tasks.settle(id)
    return { kind: 'completed', value: result.data }
  } catch (reason: unknown) {
    if (!options.isCurrent() || isNonFailureOperation(reason)) {
      tasks.abandon(id)
      return { kind: 'superseded' }
    }
    const message = options.caught()
    tasks.fail(id, message, null, false, ipcErrorCode(reason))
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
  if (left.outcome !== null) return false
  if (left.kind === 'agent-mailbox-refresh' && right.kind === 'agent-mailbox-refresh') {
    return left.identityKey === right.identityKey
  }
  if (left.kind === 'remote-resource-staging' && right.kind === 'remote-resource-staging') {
    return left.identityKey === (right.identityKey ?? null)
  }
  if (left.job !== null || right.job !== undefined) {
    return left.job !== null && right.job !== undefined
      && left.job.queryKey === right.job.queryKey && left.job.sequence === right.job.sequence
  }
  if (left.kind === 'review-analysis' && right.kind === 'review-analysis') {
    return sameSource(left, { kind: right.kind, repoPath: right.repoPath ?? null,
      subject: right.subject ?? null, identityKey: right.identityKey ?? null })
  }
  return sameSource(left, { kind: right.kind, repoPath: right.repoPath ?? null,
    subject: right.subject ?? null, identityKey: right.identityKey ?? null })
    && left.detail === (right.detail ?? null)
}


export const useBackgroundTasksStore = defineStore('backgroundTasks', () => {
  const messages = useMessagesStore()
  const tasks = ref<BackgroundTask[]>([])
  const history = ref<BackgroundTaskFailure[]>([])
  watch(() => messages.items.map(item => item.key), keys => {
    const retained = new Set(keys)
    history.value = history.value.filter(entry => entry.messageKey === null || retained.has(entry.messageKey))
  }, { flush: 'sync' })
  const revealTimers = new Map<BackgroundTaskId, ReturnType<typeof setTimeout>>()
  const jobTimers = new Map<BackgroundTaskId, ReturnType<typeof setInterval>>()
  const deadlineTimers = new Map<BackgroundTaskId, ReturnType<typeof setTimeout>>()
  const busyRetryTimers = new Map<BackgroundTaskId, ReturnType<typeof setTimeout>>()
  const busyRetries = new Map<BackgroundTaskId, () => void>()
  const busyPolls = new Map<BackgroundTaskId, { attempts: number; nextAt: number }>()
  const notFoundStreaks = new Map<BackgroundTaskId, number>()
  const owners = new Map<BackgroundTaskId, { rowId: BackgroundTaskId; cancel: (() => void) | null }>()
  const trackedOwners = new Set<BackgroundTaskId>()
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
    const deadlineTimer = deadlineTimers.get(id)
    if (deadlineTimer !== undefined) clearTimeout(deadlineTimer)
    deadlineTimers.delete(id)
    const jobTimer = jobTimers.get(id)
    if (jobTimer !== undefined) clearInterval(jobTimer)
    jobTimers.delete(id)
    const busyRetryTimer = busyRetryTimers.get(id)
    if (busyRetryTimer !== undefined) clearTimeout(busyRetryTimer)
    busyRetryTimers.delete(id)
    busyRetries.delete(id)
    busyPolls.delete(id)
    notFoundStreaks.delete(id)
    for (const [owner, value] of owners) {
      if (value.rowId === id) {
        owners.delete(owner)
        const timer = jobTimers.get(owner)
        if (timer !== undefined) clearInterval(timer)
        jobTimers.delete(owner)
        const retryTimer = busyRetryTimers.get(owner)
        if (retryTimer !== undefined) clearTimeout(retryTimer)
        busyRetryTimers.delete(owner)
        busyRetries.delete(owner)
        busyPolls.delete(owner)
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
      if (task === undefined || Date.now() < (busyPolls.get(id)?.nextAt ?? 0)) return
      const sequence = ++task.pollSequence
      let result: Awaited<ReturnType<typeof commands.getJobProgress>>
      try {
        result = await commands.getJobProgress(job)
      } catch (reason: unknown) {
        if (ipcErrorCode(reason) === BACKGROUND_TASK_JOB_NOT_FOUND_CODE && trackedOwners.has(id)
          && find(id)?.progress === null) return
        if (!busyJobPoll(id, sequence, job, reason)) failJobPoll(id, sequence, job, reason, ipcErrorCode(reason))
        return
      }
      const current = currentPoll(id, sequence, job)
      if (current === undefined) return
      if (result.status === 'error') {
        if (busyJobPoll(id, sequence, job, result.error)) return
        if (result.error.code === BACKGROUND_TASK_JOB_NOT_FOUND_CODE && trackedOwners.has(id)
          && current.progress === null) return
        if ((current.kind === 'diff' || current.kind === 'review-file-diff'
          || current.kind === 'component-progress' || current.kind === 'guest-layer'
          || current.kind === 'remote-resource-staging')
          && result.error.code === BACKGROUND_TASK_JOB_NOT_FOUND_CODE) {
          if (notFoundTolerated(current)) return
          failJobPoll(id, sequence, job,
            { message: BACKGROUND_TASK_COPY.jobLost(BACKGROUND_TASK_COPY.label(current.kind, current.subject)) },
            BACKGROUND_TASK_JOB_NOT_FOUND_CODE)
          return
        }
        failJobPoll(id, sequence, job, result.error, result.error.code)
        return
      }
      if (result.data.job.queryKey !== job.queryKey || result.data.job.sequence !== job.sequence) return
      if (result.data.phase.kind === 'failed') {
        const code = ipcErrorCode(result.data.phase)
        if (isTransientBusy({ code }) || isCredentialPending({ code })) {
          busyJobPoll(id, sequence, job, { code })
          current.phase = 'queued'
          current.progress = null
          const timer = jobTimers.get(id)
          if (timer !== undefined) clearInterval(timer)
          jobTimers.delete(id)
          const retry = busyRetries.get(current.id)
          if (retry === undefined) return
          if (!busyRetryTimers.has(current.id)) {
            const schedule = (): void => {
              const delay = Math.max(BACKGROUND_TASK_JOB_POLL_MS, (busyPolls.get(id)?.nextAt ?? Date.now()) - Date.now())
              busyRetryTimers.set(current.id, setTimeout(() => {
                busyRetryTimers.delete(current.id)
                const activeJob = find(id)?.job
                if (activeJob === null || activeJob === undefined
                  || activeJob.queryKey !== job.queryKey || activeJob.sequence !== job.sequence) return
                try {
                  retry()
                } catch (reason: unknown) {
                  if (isTransientBusy(reason) || isCredentialPending(reason)) {
                    const attempts = Math.min((busyPolls.get(id)?.attempts ?? 0) + 1, BACKGROUND_TASK_JOB_BUSY_MAX_ATTEMPTS)
                    busyPolls.set(id, { attempts, nextAt: Date.now() + BACKGROUND_TASK_JOB_POLL_MS * 2 ** attempts })
                    schedule()
                    return
                  }
                  fail(id, errorMessage(reason, BACKGROUND_TASK_COPY.unknownFailure), null, true, ipcErrorCode(reason))
                }
              }, delay))
            }
            schedule()
          }
          return
        }
        failJobPoll(id, sequence, job, { message: result.data.phase.detail }, code ?? BACKGROUND_TASK_JOB_FAILED_CODE)
        return
      }
      busyPolls.delete(id)
      notFoundStreaks.delete(id)
      current.appliedPollSequence = sequence
      if (result.data.phase.kind === 'succeeded') {
        if ([...trackedOwners].some(owner => owners.get(owner)?.rowId === current.id)) {
          report(id, result.data.completedUnits, result.data.totalUnits)
          const timer = jobTimers.get(id)
          if (timer !== undefined) clearInterval(timer)
          jobTimers.delete(id)
          return
        }
        const finished = remove(current.id)
        if (finished !== undefined) clearFailures(finished)
        return
      }
      if (result.data.phase.kind === 'cancelled') { remove(current.id); return }
      if (result.data.phase.kind === 'queued' || result.data.phase.kind === 'running') {
        setPhase(id, result.data.phase.kind)
      }
      report(id, result.data.completedUnits, result.data.totalUnits)
    }
    jobTimers.set(id, setInterval(() => { void poll() }, BACKGROUND_TASK_JOB_POLL_MS))
  }

  function busyJobPoll(id: BackgroundTaskId, sequence: number, job: JobId, reason: unknown): boolean {
    if (!isTransientBusy(reason) && !isCredentialPending(reason)) return false
    const task = currentPoll(id, sequence, job)
    if (task === undefined) return true
    const attempts = Math.min((busyPolls.get(id)?.attempts ?? 0) + 1, BACKGROUND_TASK_JOB_BUSY_MAX_ATTEMPTS)
    task.appliedPollSequence = sequence
    if (isCredentialPending(reason)) {
      task.phase = 'queued'
      task.progress = null
    }
    busyPolls.set(id, { attempts, nextAt: Date.now() + BACKGROUND_TASK_JOB_POLL_MS * 2 ** attempts })
    return true
  }

  function currentPoll(id: BackgroundTaskId, sequence: number, job: JobId): BackgroundTask | undefined {
    const task = find(id)
    if (task === undefined || !jobTimers.has(id) || sequence <= task.appliedPollSequence
      || task.job?.queryKey !== job.queryKey || task.job?.sequence !== job.sequence) return undefined
    return task
  }

  function notFoundTolerated(task: BackgroundTask): boolean {
    const limit = BACKGROUND_TASK_JOB_NOT_FOUND_STREAK_LIMITS[task.kind]
    if (limit === undefined) return true
    const streak = (notFoundStreaks.get(task.id) ?? 0) + 1
    notFoundStreaks.set(task.id, streak)
    return streak < limit
  }

  function failJobPoll(id: BackgroundTaskId, sequence: number, job: JobId, reason: unknown, code?: string): void {
    const task = find(id)
    if (task === undefined || currentPoll(id, sequence, job) === undefined) return
    task.appliedPollSequence = sequence
    if (isNonFailureOperation({ code })) { remove(task.id); return }
    remove(task.id)
    publishFailure(task, errorMessage(reason, BACKGROUND_TASK_COPY.unknownFailure), null, true, code)
  }

  function armDeadline(task: BackgroundTask): void {
    const previous = deadlineTimers.get(task.id)
    if (previous !== undefined) clearTimeout(previous)
    deadlineTimers.delete(task.id)
    if (task.outcome !== null || BACKGROUND_TASK_UNBOUNDED_KINDS.includes(task.kind)) return
    deadlineTimers.set(task.id, setTimeout(() => expire(task.id),
      task.kind === 'credential-approval' ? BACKGROUND_TASK_CREDENTIAL_DEADLINE_MS : BACKGROUND_TASK_DEADLINE_MS))
  }

  function cancelExpired(task: BackgroundTask): boolean {
    if (task.cancel !== null) {
      cancel(task.id)
      return true
    }
    if (task.job === null) return false
    void commands.cancelJob({ job: task.job, reason: BACKGROUND_TASK_EXPIRY_CANCEL_REASON }).catch(() => undefined)
    return true
  }

  function expire(id: BackgroundTaskId): void {
    deadlineTimers.delete(id)
    const task = tasks.value.find(row => row.id === id)
    if (task === undefined || task.outcome !== null) return
    const credential = task.kind === 'credential-approval'
    const cancellationRequested = cancelExpired(task)
    remove(task.id)
    const label = BACKGROUND_TASK_COPY.label(task.kind, task.subject)
    publishFailure(task, credential ? BACKGROUND_TASK_COPY.credentialDeadlineExceeded
      : cancellationRequested ? BACKGROUND_TASK_COPY.deadlineCancelled(label)
        : BACKGROUND_TASK_COPY.deadlineExceeded(label), null, true,
    task.phase === 'queued' ? IPC_JOB_QUEUE_DEADLINE_ERROR_CODE : IPC_JOB_RUN_DEADLINE_ERROR_CODE)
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
    const created = find(id)
    if (created !== undefined) armDeadline(created)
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
    armDeadline(task)
  }

  function wait(id: BackgroundTaskId): void {
    const task = find(id)
    if (task === undefined) return
    task.phase = 'queued'
    task.queuedAt = Date.now()
    task.queuedWaitMs = null
    task.progress = null
    armDeadline(task)
    reveal(id)
  }

  function observeStatus(source: BackgroundStatusSource): () => void {
    const store = useBackgroundTasksStore()
    let active: { id: BackgroundTaskId; key: string } | null = null
    const stop = watch(() => [source.status?.() ?? { state: source.active?.() === true, error: source.failure?.() ?? null,
      code: source.failureCode?.() ?? null, cancelled: source.cancelled?.() }, source.repoPath?.() ?? null,
    source.subject?.() ?? null, source.identityKey?.() ?? null, source.job?.() ?? null] as const, ([status, repoPath, subject, identityKey, job]) => {
      const key = JSON.stringify([repoPath, subject, identityKey])
      if (active !== null && active.key !== key) {
        trackedOwners.delete(active.id)
        store.abandon(active.id)
        active = null
      }
      if (status.state) {
        if (active === null) {
          active = { id: store.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE,
            kind: source.kind, repoPath, subject, identityKey }), key }
          trackedOwners.add(active.id)
        }
        if (job !== null && source.job !== undefined) store.submitted(active.id, job, source.retryJob)
      } else if (active !== null) {
        trackedOwners.delete(active.id)
        if (status.cancelled === true) store.abandon(active.id)
        else if (status.error === null) store.settle(active.id)
        else store.fail(active.id, status.error, source.retry?.() ?? null,
          source.publishMessage !== false, status.code ?? undefined, source.toast ?? false,
          source.linkedMessageKey?.() ?? undefined)
        active = null
      }
    }, { immediate: true, flush: 'sync' })
    return () => {
      stop()
      if (active !== null) {
        trackedOwners.delete(active.id)
        store.abandon(active.id)
      }
    }
  }

  function bindStatus(source: BackgroundStatusSource): () => void {
    return observeStatus(source)
  }

  function createStatusRequest<T>(source: StatusRequestSource<T>) {
    const value = shallowRef<T | null>(null)
    const phase = shallowRef<'loading' | 'ready' | 'unavailable'>('loading')
    const failure = shallowRef<string | null>(null)
    const failureCode = shallowRef<string | null>(null)
    const active = shallowRef(false)
    const cancelled = shallowRef(false)
    let pending = false
    let queued = false
    let disposed = false
    let requestSequence = 0

    function reload(reset = true): void {
      if (disposed) return
      if (pending) {
        if (reset) {
          queued = true
          value.value = null
          phase.value = 'loading'
        }
        return
      }
      void execute(reset)
    }

    function retry(): void {
      if (disposed) return
      if (pending) {
        queued = false
        cancelled.value = true
        active.value = false
        cancelled.value = false
      }
      void execute(true)
    }

    async function execute(reset: boolean): Promise<void> {
      const sequence = ++requestSequence
      const identityKey = source.identityKey()
      pending = true
      failure.value = null
      failureCode.value = null
      cancelled.value = false
      if (reset) {
        value.value = null
        phase.value = 'loading'
      }
      active.value = true
      try {
        const result = await source.request(() => !disposed && sequence === requestSequence
          && !queued && identityKey === source.identityKey())
        if (disposed || sequence !== requestSequence || queued || identityKey !== source.identityKey()) return
        value.value = result
        phase.value = result === source.unavailable ? 'unavailable' : 'ready'
      } catch (reason) {
        if (disposed || sequence !== requestSequence || queued || identityKey !== source.identityKey()) return
        if (isJobSuperseded(reason)) { cancelled.value = true; return }
        value.value = null
        failure.value = errorMessage(reason, source.failureMessage)
        failureCode.value = ipcErrorCode(reason) ?? null
        phase.value = 'unavailable'
      } finally {
        if (sequence === requestSequence) {
          pending = false
          if (queued && !disposed) {
            queued = false
            reload()
          } else if (!disposed && identityKey === source.identityKey()) active.value = false
        }
      }
    }

    onScopeDispose(observeStatus({ kind: source.kind, active: () => active.value,
      subject: source.subject, identityKey: source.identityKey,
      failure: () => failure.value, failureCode: () => failureCode.value,
      cancelled: () => cancelled.value,
      publishMessage: false,
      retry: () => {
        const identityKey = source.identityKey()
        return { available: () => !disposed && identityKey === source.identityKey(),
          run: () => { if (!disposed && identityKey === source.identityKey()) retry() } }
      } }))
    onScopeDispose(() => { disposed = true })
    return { value, phase, reload, retry }
  }

  function observeNotices<T>(source: () => T, select: (value: T) => readonly BackgroundTaskNotice[],
    options?: { immediate?: boolean; flush?: 'pre' | 'post' | 'sync' }): void {
    const store = useBackgroundTasksStore()
    const stop = watch(source, value => {
      for (const notice of select(value)) {
        if (notice.kind === 'warning') store.warn(notice.start, notice.message)
        else if (notice.kind === 'failure') store.recordFailure(notice.start, notice.message,
          notice.retry ?? null, notice.publishMessage !== false, notice.code)
        else messages.add(notice.input)
      }
    }, options)
    onScopeDispose(stop)
  }

  function observeGaps(source: () => readonly BackgroundGapTask[]): () => void {
    const store = useBackgroundTasksStore()
    const gapTasks = new Map<string, BackgroundTaskId>()
    const stop = watch(source, gaps => {
      const current = new Map(gaps.map(gap => [gap.key, gap]))
      for (const [key, id] of gapTasks) {
        const gap = current.get(key)
        if (gap?.loading === true) continue
        if (gap === undefined) store.abandon(id)
        else if (gap.error !== null) {
          const transient = isRetryableTransient({ code: gap.code })
          store.fail(id, gap.error, null, true, gap.code ?? undefined, false, undefined, transient)
        }
        else store.settle(id)
        gapTasks.delete(key)
      }
      for (const gap of gaps) {
        if (gap.loading && !gapTasks.has(gap.key)) {
          const task = store.begin({ phase: 'queued',
            job: gap.job ?? undefined, kind: 'component-progress', subject: DIFF_CONTEXT_COPY.loading, identityKey: gap.key })
          gapTasks.set(gap.key, task)
        }
        const task = gapTasks.get(gap.key)
        if (gap.loading && gap.job !== null && task !== undefined) {
          store.setJob(task, gap.job)
          if (gap.submitted) store.submitted(task, gap.job, gap.replay)
        }
      }
    }, { immediate: true, flush: 'sync' })
    return () => {
      stop()
      for (const id of gapTasks.values()) store.abandon(id)
      gapTasks.clear()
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
    if (task.job !== null && (task.job.queryKey !== job.queryKey || task.job.sequence !== job.sequence)) {
      const timer = jobTimers.get(id)
      if (timer !== undefined) clearInterval(timer)
      jobTimers.delete(id)
      const retryTimer = busyRetryTimers.get(task.id)
      if (retryTimer !== undefined) clearTimeout(retryTimer)
      busyRetryTimers.delete(task.id)
      busyRetries.delete(task.id)
      busyPolls.delete(id)
      task.progress = null
      task.phase = 'queued'
      task.queuedAt = Date.now()
      task.queuedWaitMs = null
      armDeadline(task)
    }
    task.job = job
  }

  function submitted(id: BackgroundTaskId, job: JobId, retryBusy: () => void): void {
    const task = find(id)
    if (task === undefined) return
    const sameJob = task.job?.queryKey === job.queryKey && task.job?.sequence === job.sequence
    if (jobTimers.has(id) && sameJob) return
    if (!sameJob) {
      const retryTimer = busyRetryTimers.get(task.id)
      if (retryTimer !== undefined) clearTimeout(retryTimer)
      busyRetryTimers.delete(task.id)
      busyPolls.delete(id)
      task.progress = null
      task.phase = 'queued'
      task.queuedAt = Date.now()
      task.queuedWaitMs = null
      armDeadline(task)
    }
    setJob(id, job)
    busyRetries.set(task.id, retryBusy)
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
    if (task === undefined) return
    const advanced = task.progress?.completed !== completed || task.progress?.total !== total
    task.progress = { completed, total }
    if (advanced) armDeadline(task)
  }

  function setCancelling(id: BackgroundTaskId, cancelling: boolean): void {
    const task = find(id)
    if (task !== undefined) task.cancelling = cancelling
  }

  function describe(id: BackgroundTaskId, detail: string | null): void {
    const task = find(id)
    if (task === undefined) return
    const changed = task.detail !== detail
    task.detail = detail
    if (changed) armDeadline(task)
  }

  function clearFailures(source: { kind: BackgroundTaskKind; repoPath: string | null; subject: string | null; identityKey: string | null }): void {
    messages.dismissOperation(source.kind, source.repoPath, source.subject, source.identityKey)
    if (history.value.some(failure => sameSource(failure, source))) {
      history.value = history.value.filter(failure => !sameSource(failure, source))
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

  function retainOutcome(task: BackgroundTask, outcome: 'finished' | 'cancelled' | 'failed', destination?: string): void {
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

  function settleCancelled(id: BackgroundTaskId): void {
    const task = release(id)
    if (task === undefined) return
    failedRows.delete(task.id)
    tasks.value = [...tasks.value, task]
    retainOutcome(task, 'cancelled')
  }

  function finishClone(id: BackgroundTaskId, outcome: 'finished' | 'cancelled' | 'failed', message?: string,
    destination?: string): void {
    const task = find(id)
    if (task === undefined) return
    if (outcome === 'failed' && message !== undefined) publishFailure(task, message, null)
    if (outcome === 'finished') clearFailures(task)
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
    retainOutcome(task, outcome, destination)
  }

  function abandonOwner(identityKey: string, kinds?: readonly BackgroundTaskKind[]): void {
    const owns = (entry: { identityKey: string | null; kind: BackgroundTaskKind }): boolean =>
      entry.identityKey === identityKey && (kinds === undefined || kinds.includes(entry.kind))
    const owned = tasks.value.filter(owns)
    for (const task of owned) {
      remove(task.id)
      failedRows.delete(task.id)
    }
  }

  function publishFailure(start: Omit<BackgroundTaskStart, 'job'>, message: string, retry: BackgroundTaskRetry | null,
    publishMessage = true, code?: string, toast = true, linkedMessageKey?: string,
    exhaustedTransient = false): BackgroundFailureId {
    if (isNonFailureOperation({ code })) return 0
    const repositoryIndexing = start.kind === 'indexing' && start.repoPath != null && start.subject == null
      && start.identityKey == null
    const sourceKey = repositoryIndexing ? `history-index:${start.repoPath}`
      : JSON.stringify([start.kind, start.repoPath, start.subject, start.identityKey])
    const existing = history.value.find(entry => sameSource(entry, {
      kind: start.kind, repoPath: start.repoPath ?? null, subject: start.subject ?? null,
      identityKey: start.identityKey ?? null,
    }))
    const inheritsRetry = repositoryIndexing && code !== REPOSITORY_SESSION_ERROR_CODE
    const ownedRetry = retry ?? (inheritsRetry ? existing?.retry ?? null : null)
    if (publishMessage) {
      messages.add({ key: sourceKey,
        identity: { kind: start.kind,
          subject: JSON.stringify([start.repoPath ?? null, start.subject ?? null, start.identityKey ?? null]) },
        failure: { kind: start.kind, code, repository: start.repoPath },
        severity: 'error', source: start.kind === 'component-progress' && start.subject !== STAGING_COPY.staging
          && start.subject !== STAGING_COPY.unstaging ? MESSAGE_COPY.operationSource
          : BACKGROUND_TASK_COPY.label(start.kind, start.subject ?? null), text: message,
        detail: start.detail ?? undefined,
        action: ownedRetry === null ? undefined : {
          label: ownedRetry.label ?? BACKGROUND_TASK_COPY.retry,
          identity: sourceKey,
          disabled: () => !ownedRetry.available(),
          run: async () => { ownedRetry.run() },
        } }, { toast, continueExact: repositoryIndexing, exhaustedTransient,
          stable: start.kind === 'remote-resource-staging' })
    }
    const failure: BackgroundTaskFailure = {
      id: existing?.id ?? ++nextId, kind: start.kind, repoPath: start.repoPath ?? null, subject: start.subject ?? null,
      identityKey: start.identityKey ?? null, detail: start.detail ?? null,
      message, failedAt: Date.now(), retry: ownedRetry, messageKey: publishMessage ? sourceKey : linkedMessageKey ?? null,
    }
    history.value = [failure, ...history.value.filter(existing => !sameSource(existing, failure))]
    return failure.id
  }

  function recordIndexingFailure(repoPath: string | null, message: string, code?: string): BackgroundFailureId {
    return publishFailure({ kind: 'indexing', repoPath, identityKey: INDEX_ACTIVITY_OPERATION }, message, null,
      true, code)
  }

  async function subscribeHistoryProgress(isActive: () => boolean): Promise<() => void> {
    if (!isTauri()) return () => {}
    const historyTasks = new Map<string, { id: BackgroundTaskId; repoPath: string }>()
    let active = true
    const handle = (value: unknown): void => {
      if (!historyProgress(value)) return
      const key = JSON.stringify([value.repoPath, value.snapshot])
      for (const [other, task] of historyTasks) {
        if (task.repoPath !== value.repoPath || other === key) continue
        abandon(task.id)
        historyTasks.delete(other)
      }
      const existing = historyTasks.get(key)
      if (value.activityFailure !== null && isRetryableTransient({ code: value.activityFailureCode })) {
        const id = existing?.id ?? begin({ kind: 'indexing', phase: 'queued',
          repoPath: value.repoPath, identityKey: INDEX_ACTIVITY_OPERATION })
        if (existing === undefined) historyTasks.set(key, { id, repoPath: value.repoPath })
        fail(id, value.activityFailure, {
          available: () => active && isActive() && messages.canRetryIndexedHistory(value.repoPath),
          run: () => {
            historyTasks.delete(key)
            abandon(id)
            messages.retryIndexedHistory(value.repoPath, value.activityFailureCode ?? undefined)
          },
        }, true, value.activityFailureCode ?? undefined, false, undefined, false, true)
        return
      }
      if (value.activityComplete || value.activityCancelled || value.activityFailure !== null) {
        if (existing !== undefined) {
          if (value.activityComplete) settle(existing.id)
          else if (value.activityCancelled) abandon(existing.id)
          else if (value.activityFailure !== null) fail(existing.id, value.activityFailure, null,
            true, value.activityFailureCode ?? undefined)
          historyTasks.delete(key)
        } else if (value.activityFailure !== null) recordIndexingFailure(value.repoPath, value.activityFailure,
          value.activityFailureCode ?? undefined)
        else if (value.activityComplete) clearFailures({ kind: 'indexing', repoPath: value.repoPath,
          subject: null, identityKey: INDEX_ACTIVITY_OPERATION })
        return
      }
      const id = existing?.id ?? begin({ kind: 'indexing', phase: 'running',
        repoPath: value.repoPath, identityKey: INDEX_ACTIVITY_OPERATION })
      if (existing === undefined) historyTasks.set(key, { id, repoPath: value.repoPath })
      const total = value.totalCount === null ? null : value.totalCount * BACKGROUND_INDEXING_PHASE_COUNT
      const completed = value.totalCount !== null && value.activityIndexedCount === value.totalCount
        ? value.totalCount + value.lineIndexedCount : value.activityIndexedCount
      report(id, completed, total)
    }
    try {
      const stop = await listen<unknown>(BACKGROUND_HISTORY_PROGRESS_EVENT, event => {
        if (active && isActive()) handle(event.payload)
      })
      return () => {
        active = false
        stop()
        for (const task of historyTasks.values()) abandon(task.id)
        historyTasks.clear()
      }
    } catch (reason: unknown) {
      if (isActive()) recordIndexingFailure(null, String(reason))
      return () => {}
    }
  }

  async function openCompletedClone(id: BackgroundTaskId, openPath: (destination: string) => Promise<unknown>): Promise<void> {
    const task = find(id)
    if (task === undefined || !canOpenCompletedClone(task)) return
    const destination = task.completedDestination
    try {
      await openPath(destination)
    } catch (reason: unknown) {
      publishFailure({ kind: 'clone', subject: destination, identityKey: task.identityKey },
        errorMessage(reason, LOCAL_CLONE_COPY.openFailed), null)
    }
  }

  function warn(start: BackgroundTaskStart, message: string): void {
    const subject = JSON.stringify([start.repoPath ?? null, start.subject ?? null, start.identityKey ?? null])
    const detail = start.detail ?? undefined
    if (messages.items.some(item => item.identity.kind === start.kind && item.identity.subject === subject
      && item.text === message && item.detail === detail)) return
    messages.add({ key: JSON.stringify([start.kind, subject]),
      identity: { kind: start.kind, subject }, severity: 'warning',
      source: BACKGROUND_TASK_COPY.label(start.kind, start.subject ?? null), text: message, detail }, { replace: true })
  }

  function fail(id: BackgroundTaskId, message: string, retry: BackgroundTaskRetry | null,
    publishMessage = true, code?: string, toast = false, linkedMessageKey?: string,
    exhaustedTransient = false, retryTransient = false): BackgroundFailureId | null {
    if (isNonFailureOperation({ code })) { abandon(id); return null }
    const task = find(id)
    if (task === undefined) return null
    if ((isTransientBusy({ code }) || retryTransient && isRetryableTransient({ code })) && !exhaustedTransient) {
      if (isSchedulerSaturated({ code })) {
        const jobTimer = jobTimers.get(id)
        if (jobTimer !== undefined) clearInterval(jobTimer)
        jobTimers.delete(id)
        busyPolls.delete(id)
        task.job = null
      }
      if (retry === null && !jobTimers.has(id) && !busyRetryTimers.has(task.id)) {
        abandon(id)
        return null
      }
      task.phase = 'queued'
      task.queuedAt = Date.now()
      task.queuedWaitMs = null
      task.progress = null
      if (retry !== null && !jobTimers.has(id) && !busyRetryTimers.has(task.id)) {
        const schedule = (): void => {
          busyRetryTimers.set(task.id, setTimeout(() => {
            busyRetryTimers.delete(task.id)
            if (find(id)?.id !== task.id) return
            try {
              if (!retry.available()) { schedule(); return }
              retry.run()
              if (find(id)?.id === task.id && task.job === null) abandon(id)
            } catch (reason: unknown) {
              fail(id, errorMessage(reason, BACKGROUND_TASK_COPY.unknownFailure), retry,
                publishMessage, ipcErrorCode(reason), toast, linkedMessageKey, exhaustedTransient)
            }
          }, BACKGROUND_TASK_JOB_POLL_MS))
        }
        schedule()
      }
      return null
    }
    failedRows.add(task.id)
    if (release(id) !== undefined) failedRows.delete(task.id)
    const failureId = publishFailure(task, message, retry, publishMessage, code, toast, linkedMessageKey,
      exhaustedTransient)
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

  function createTrackingHandle() {
    let activeId: BackgroundTaskId | null = null
    const abandonActive = (id: BackgroundTaskId | null = activeId): void => {
      if (id === null) return
      abandon(id)
      if (activeId === id) activeId = null
    }
    const beginActive = (start: BackgroundTaskStart): BackgroundTaskId => {
      abandonActive()
      activeId = begin(start)
      return activeId
    }
    const settleActive = (id: BackgroundTaskId): void => {
      settle(id)
      if (activeId === id) activeId = null
    }
    const failActive = (id: BackgroundTaskId, message: string, retry: BackgroundTaskRetry | null, code?: string): void => {
      fail(id, message, retry, false, code)
      if (activeId === id) activeId = null
    }
    return { begin: beginActive, settle: settleActive, fail: failActive, abandon: abandonActive }
  }

  function dismiss(id: BackgroundFailureId): void {
    const entry = history.value.find(candidate => candidate.id === id)
    if (entry?.messageKey !== null && entry?.messageKey !== undefined) messages.dismissKey(entry.messageKey)
    history.value = history.value.filter(entry => entry.id !== id)
  }

  function retry(id: BackgroundFailureId): void {
    const entry = history.value.find(candidate => candidate.id === id)
    if (entry === undefined || entry.retry === null || !entry.retry.available()) return
    entry.retry.run()
  }

  function track<T>(start: BackgroundTaskStart & { job: JobId },
    run: (submitJob: (job: JobId, replay: () => void) => void) => Promise<T>,
    tracking: BackgroundTaskTracking<T> & { retryJob: () => void }): Promise<T>
  function track<T>(start: BackgroundTaskStart & { job?: never },
    run: (submitJob: (job: JobId, replay: () => void) => void) => Promise<T>,
    tracking?: BackgroundTaskTracking<T>): Promise<T>
  async function track<T>(start: BackgroundTaskStart,
    run: (submitJob: (job: JobId, replay: () => void) => void) => Promise<T>,
    tracking: BackgroundTaskTracking<T> = {}): Promise<T> {
    const store = useBackgroundTasksStore()
    const id = begin(start)
    trackedOwners.add(id)
    try {
      const pending = run((job, replay) => submitted(id, job, replay))
      if (tracking.pollDuringRun && start.job !== undefined && tracking.retryJob !== undefined) {
        submitted(id, start.job, tracking.retryJob)
      }
      const value = await pending
      const outcome = tracking.outcome?.(value) ?? TASK_SETTLED
      if (outcome.kind === 'settled' && start.job !== undefined && !tracking.pollDuringRun
        && tracking.retryJob !== undefined) {
        submitted(id, start.job, tracking.retryJob)
      }
      if (outcome.kind === 'settled' && tracking.retainCompleted === true) store.finishClone(id, 'finished')
      else if (outcome.kind === 'settled') settle(id)
      else if (outcome.kind === 'failed') fail(id, outcome.message, tracking.retry ?? null,
        tracking.publishMessage !== false, outcome.code, tracking.toast ?? false, undefined,
        tracking.exhaustedTransient)
      else abandon(id)
      return value
    } catch (reason: unknown) {
      const outcome = tracking.failure?.(reason)
      store.fail(id, outcome?.kind === 'failed' ? outcome.message : errorMessage(reason, BACKGROUND_TASK_COPY.unknownFailure),
        tracking.retry ?? null, tracking.publishMessage !== false,
        outcome?.kind === 'failed' ? outcome.code : ipcErrorCode(reason), tracking.toast ?? false, undefined,
        tracking.exhaustedTransient)
      throw reason
    } finally {
      trackedOwners.delete(id)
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

  return { tasks, failures: history, running, queued, completed, begin, reveal, setPhase, wait, observeStatus, bindStatus, createStatusRequest, observeNotices, observeGaps, setJob, submitted, report, setCancelling, describe, settle, settleCancelled, abandon, finishClone, abandonOwner, resolveFailure: clearFailures, fail, warn, recordFailure: publishFailure, recordIndexingFailure, subscribeHistoryProgress, createTrackingHandle, openCompletedClone, cancel, dismiss, retry, track, trackMailboxRefresh, updateMailboxRefreshRevision }
})
