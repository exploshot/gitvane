import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, ref } from 'vue'

import { BACKGROUND_TASK_COPY, BACKGROUND_TASK_CREDENTIAL_DEADLINE_MS, BACKGROUND_TASK_DEADLINE_MS, BACKGROUND_TASK_EXPIRY_CANCEL_REASON, BACKGROUND_TASK_REVEAL_MS, BACKGROUND_TASK_JOB_POLL_MS, BACKGROUND_TASK_JOB_BUSY_MAX_ATTEMPTS, BACKGROUND_TASK_JOB_NOT_FOUND_CODE, BACKGROUND_TASK_JOB_NOT_FOUND_STREAK_LIMITS } from '@/constants/backgroundTasks'
import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'
import { retryAlways, TASK_ABANDONED, TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { supersededJob } from '@/utils/jobSupersession'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { LOCAL_CLONE_TASK_SCOPE } from '@/constants/localClone'
import { IPC_JOB_QUEUE_DEADLINE_ERROR_CODE, IPC_JOB_RUN_DEADLINE_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { INDEX_BUSY_ERROR_CODE } from '@/constants/indexedHistory'
import { MESSAGE_COPY, MESSAGE_DEDUPE_WINDOW_MS } from '@/constants/messages'
import { CREDENTIAL_STORE_DENIED_CODE, CREDENTIAL_STORE_LOCKED_CODE, CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'

const REPO = '/repo'
const MAILBOX_RUN = 'mailbox-run'
const getJobProgress = vi.hoisted(() => vi.fn())
const cancelJob = vi.hoisted(() => vi.fn())
const EXPIRING_JOB = { queryKey: 'expiring-read', sequence: 1 }
const FIRST_PROGRESS = 1
const PROGRESS_TOTAL = 5

vi.mock('@/api/ipcCommands', () => ({ commands: { getJobProgress, cancelJob } }))

beforeEach(() => {
  vi.useFakeTimers()
  getJobProgress.mockReset()
  cancelJob.mockReset()
  cancelJob.mockResolvedValue({ status: 'ok', data: null })
  setActivePinia(createPinia())
})
afterEach(() => {
  vi.useRealTimers()
})

describe('background tasks store', () => {
  it('only abandons typed pending approval and publishes keychain refusals', () => {
    const tasks = useBackgroundTasksStore()
    for (const code of [CREDENTIAL_STORE_DENIED_CODE, CREDENTIAL_STORE_LOCKED_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE]) {
      const id = tasks.begin({ kind: 'credential-approval', repoPath: REPO })
      tasks.fail(id, `keychain ${code}`, null, true, code)
    }
    expect(useMessagesStore().items).toHaveLength(3)
    expect(useMessagesStore().items.map(item => item.count)).toEqual([1, 1, 1])
    expect(useMessagesStore().items[2]).toMatchObject({ failure: { code: CREDENTIAL_STORE_UNAVAILABLE_CODE } })
    const pending = tasks.begin({ kind: 'credential-approval', repoPath: REPO })
    tasks.fail(pending, 'waiting for approval', null, true, CREDENTIAL_STORE_PENDING_CODE)
    expect(useMessagesStore().items).toHaveLength(3)
    expect(tasks.tasks).toHaveLength(0)
  })
  it('drops a superseded failure before task history and messages', async () => {
    const tasks = useBackgroundTasksStore()
    const failure = { ipcError: { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older job was superseded' } }
    const run = vi.fn().mockRejectedValue(failure)

    await expect(tasks.track({ kind: 'history-search', repoPath: REPO }, run)).rejects.toBe(failure)
    expect(run).toHaveBeenCalledOnce()
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
    expect(tasks.recordFailure({ kind: 'history-search', repoPath: REPO }, failure.ipcError.message,
      null, true, IPC_JOB_SUPERSEDED_ERROR_CODE)).toBe(0)
    expect(tasks.failures).toHaveLength(0)
  })
  it('owns one failure when opening a finished local clone throws', async () => {
    const tasks = useBackgroundTasksStore()
    const destination = '/srv/cloned'
    const id = tasks.begin({ kind: 'clone', phase: 'running', subject: destination,
      identityKey: `${LOCAL_CLONE_TASK_SCOPE}:job` })
    tasks.finishClone(id, 'finished', undefined, destination)
    const openPath = vi.fn().mockRejectedValue(new Error('Open failed'))
    await tasks.openCompletedClone(id, openPath)
    expect(openPath).toHaveBeenCalledOnce()
    expect(openPath).toHaveBeenCalledWith(destination)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]?.message).toBe('Open failed')
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ text: 'Open failed', count: 1 })
  })

  it('supersedes an active status task when its identity changes', () => {
    const busy = ref(true)
    const identityKey = ref('history:/repo:file.txt:revision')
    const scope = effectScope()
    scope.run(() => useBackgroundStatusTask({ kind: 'component-progress', active: () => busy.value,
      repoPath: () => REPO, subject: () => 'Loading file history', identityKey: () => identityKey.value }))
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks).toHaveLength(1)
    identityKey.value = 'blame:/repo:file.txt:revision'
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.identityKey).toBe(identityKey.value)
    busy.value = false
    expect(tasks.tasks).toHaveLength(0)
    scope.stop()
  })

  it('publishes a status failure once from the store observer', () => {
    const busy = ref(true)
    const failure = ref<string | null>(null)
    const scope = effectScope()
    scope.run(() => useBackgroundStatusTask({ kind: 'component-progress', active: () => busy.value,
      repoPath: () => REPO, failure: () => failure.value }))
    failure.value = 'Inspection failed'
    busy.value = false
    expect(useMessagesStore().items).toMatchObject([{ text: 'Inspection failed', count: 1 }])
    expect(useMessagesStore().items).toHaveLength(1)
    scope.stop()
  })

  it('publishes one message for a watched notice', () => {
    const detail = ref<string | null>(null)
    const tasks = useBackgroundTasksStore()
    const scope = effectScope()
    scope.run(() => tasks.observeNotices(() => detail.value, value => value === null ? [] : [{
      kind: 'failure', start: { kind: 'component-progress', repoPath: REPO }, message: value,
    }], { flush: 'sync' }))
    detail.value = 'Snapshot unavailable'
    expect(useMessagesStore().items).toMatchObject([{ text: 'Snapshot unavailable', count: 1 }])
    expect(useMessagesStore().items).toHaveLength(1)
    scope.stop()
  })

  it.each([
    ['busy', TRANSIENT_ERROR_CODE.schedulerSaturated],
    ['real', 'ipc'],
  ] as const)('keeps a %s stopped gap failure in Background and publishes one typed Message', (_kind, code) => {
    const tasks = useBackgroundTasksStore()
    const gaps = ref([{ key: 'file:0', loading: true, error: null as string | null,
      code: null as string | null, job: null, submitted: false, replay: vi.fn() }])
    const stop = tasks.observeGaps(() => gaps.value)
    expect(tasks.tasks).toHaveLength(1)
    gaps.value = [{ key: 'file:0', loading: false, error: 'Context unavailable',
      code, job: null, submitted: false, replay: vi.fn() }]
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]).toMatchObject({ text: 'Context unavailable', count: 1,
      failure: { code } })
    stop()
  })

  it('keeps a queued mailbox revision in one task until its latest request settles', async () => {
    const tasks = useBackgroundTasksStore()
    let resolveInitial!: (outcome: typeof TASK_SETTLED) => void
    const initial = tasks.trackMailboxRefresh(MAILBOX_RUN, 1,
      () => new Promise<typeof TASK_SETTLED>(resolve => { resolveInitial = resolve }), () => true)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]).toMatchObject({ kind: 'agent-mailbox-refresh', identityKey: MAILBOX_RUN, subject: '1' })
    tasks.updateMailboxRefreshRevision(MAILBOX_RUN, 3)
    tasks.updateMailboxRefreshRevision(MAILBOX_RUN, 2)
    expect(tasks.tasks[0]?.subject).toBe('3')
    const latest = tasks.trackMailboxRefresh(MAILBOX_RUN, 3, async () => TASK_SETTLED, () => true)
    await latest
    expect(tasks.tasks).toHaveLength(1)
    resolveInitial(TASK_SETTLED)
    await initial
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })

  it('shares one run task when polling and revision refreshes overlap', async () => {
    const tasks = useBackgroundTasksStore()
    let resolvePoll!: (outcome: typeof TASK_SETTLED) => void
    let resolveRevision!: (outcome: typeof TASK_SETTLED) => void
    const poll = tasks.trackMailboxRefresh(MAILBOX_RUN, 2,
      () => new Promise<typeof TASK_SETTLED>(resolve => { resolvePoll = resolve }), () => true)
    const revision = tasks.trackMailboxRefresh(MAILBOX_RUN, 4,
      () => new Promise<typeof TASK_SETTLED>(resolve => { resolveRevision = resolve }), () => true)
    await tasks.trackMailboxRefresh(MAILBOX_RUN, 2, async () => TASK_SETTLED, () => true)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]).toMatchObject({ kind: 'agent-mailbox-refresh', identityKey: MAILBOX_RUN, subject: '4' })
    resolvePoll(TASK_SETTLED)
    await poll
    expect(tasks.tasks).toHaveLength(1)
    resolveRevision(TASK_SETTLED)
    await revision
    expect(tasks.tasks).toHaveLength(0)
  })

  it('records mailbox failure without publishing a second message and abandons a switched run', async () => {
    const tasks = useBackgroundTasksStore()
    await tasks.trackMailboxRefresh(MAILBOX_RUN, 1, async () => taskFailed('Mailbox unavailable'), () => true)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toMatchObject([{ kind: 'agent-mailbox-refresh', identityKey: MAILBOX_RUN,
      message: 'Mailbox unavailable' }])
    expect(useMessagesStore().items).toHaveLength(0)
    let resolveLate!: (outcome: typeof TASK_SETTLED) => void
    const late = tasks.trackMailboxRefresh(MAILBOX_RUN, 2,
      () => new Promise<typeof TASK_SETTLED>(resolve => { resolveLate = resolve }), () => true)
    expect(tasks.tasks).toHaveLength(1)
    tasks.abandonOwner(MAILBOX_RUN, ['agent-mailbox-refresh'])
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    resolveLate(TASK_SETTLED)
    await late
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
  })

  it('publishes a vanished-worktree task failure to the message centre', () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'component-progress', repoPath: REPO })
    tasks.fail(id, 'Worktree was removed', null, true, 'worktree_not_a_working_tree')
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(useMessagesStore().items).toContainEqual(expect.objectContaining({
      key: JSON.stringify(['component-progress', REPO, null, null]),
      text: 'Worktree was removed', failure: expect.objectContaining({ code: 'worktree_not_a_working_tree' }),
    }))
    expect(useToastStore().items).toHaveLength(0)
  })

  it('updates one task message within the window and starts a new one at the boundary', () => {
    const tasks = useBackgroundTasksStore()
    const source = { kind: 'component-progress' as const, repoPath: REPO }
    tasks.recordFailure(source, 'Load failed', null, true, 'git')
    tasks.recordFailure(source, 'Load failed', null, true, 'ipc')
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ count: 2, failure: { code: 'ipc' } })
    expect(messages.items[0]?.key).toBe(JSON.stringify(['component-progress', REPO, null, null]))
    const firstFailure = tasks.failures[0]?.id
    const firstMessage = messages.items[0]?.id
    vi.advanceTimersByTime(MESSAGE_DEDUPE_WINDOW_MS)
    const secondFailure = tasks.recordFailure(source, 'Load failed', null, true, 'ipc')
    expect(secondFailure).toBe(firstFailure)
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toHaveLength(2)
    expect(messages.items).toMatchObject([
      { id: firstMessage, count: 2, text: 'Load failed' },
      { count: 1, text: 'Load failed' },
    ])
    expect(messages.items[1]?.id).not.toBe(firstMessage)
    expect(useToastStore().items).toHaveLength(2)
  })

  it.each([INDEX_BUSY_ERROR_CODE, TRANSIENT_ERROR_CODE.schedulerSaturated])('releases transient %s without a retry or poller', async code => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'indexing', phase: 'running', repoPath: REPO })
    tasks.report(id, 1, 2)
    expect(tasks.fail(id, 'workers busy', null, true, code)).toBeNull()
    expect(tasks.tasks).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('retries a queued busy task without recording a failure', async () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'indexing', phase: 'running', repoPath: REPO })
    const rerun = vi.fn(() => { tasks.settle(id) })
    tasks.fail(id, 'workers busy', retryAlways(rerun), true, INDEX_BUSY_ERROR_CODE)
    expect(tasks.tasks[0]?.phase).toBe('queued')
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(rerun).toHaveBeenCalledOnce()
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('uses a failure title instead of a progress label and clears matching messages on success', () => {
    const tasks = useBackgroundTasksStore()
    const source = { kind: 'component-progress' as const, repoPath: REPO,
      subject: 'Inspecting commit-message conventions…', identityKey: 'insights' }
    tasks.recordFailure(source, 'inspection failed', null, true, 'git')
    tasks.recordFailure(source, 'inspection failed', null, true, 'ipc')
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]).toMatchObject({ count: 2, source: MESSAGE_COPY.operationSource,
      failure: { code: 'ipc' } })
    tasks.settle(tasks.begin(source))
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('registers a task, reveals it after the reveal delay and settles it', async () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'refresh', repoPath: REPO })
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.running).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(tasks.queued.map(task => task.id)).toEqual([id])
    tasks.report(id, 3, 10)
    expect(tasks.queued[0]?.progress).toEqual({ completed: 3, total: 10 })
    tasks.settle(id)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })

  it('keeps one visible row until both identical requests settle', async () => {
    const tasks = useBackgroundTasksStore()
    const first = tasks.begin({ kind: 'diff', repoPath: REPO, detail: 'dirty.txt' })
    const second = tasks.begin({ kind: 'diff', repoPath: REPO, detail: 'dirty.txt' })
    expect(second).not.toBe(first)
    expect(tasks.tasks[0]?.id).toBe(first)
    expect(tasks.tasks).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(tasks.queued).toHaveLength(1)
    tasks.settle(first)
    expect(tasks.queued).toHaveLength(1)
    tasks.settle(second)
    expect(tasks.tasks).toHaveLength(0)
  })

  it('keeps queued and running jobs in separate snapshots', async () => {
    const tasks = useBackgroundTasksStore()
    const queued = tasks.begin({ kind: 'diff', repoPath: REPO, phase: 'queued' })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(tasks.queued.map(task => task.id)).toEqual([queued])
    expect(tasks.running).toHaveLength(0)
    tasks.setPhase(queued, 'running')
    expect(tasks.queued).toHaveLength(0)
    expect(tasks.running.map(task => task.id)).toEqual([queued])
    const runningTask = tasks.running[0]!
    expect(runningTask.queuedWaitMs).toBe(BACKGROUND_TASK_REVEAL_MS)
    expect(runningTask.startedAt - runningTask.queuedAt).toBe(BACKGROUND_TASK_REVEAL_MS)
  })

  it('keeps status and diff queued through admission and runs them from their JobId snapshots', async () => {
    const tasks = useBackgroundTasksStore()
    let phase: 'queued' | 'running' = 'queued'
    getJobProgress.mockImplementation(async (job: { queryKey: string; sequence: number }) => ({
      status: 'ok', data: { job, phase: { kind: phase }, completedUnits: 0, totalUnits: null },
    }))
    const status = tasks.begin({ kind: 'refresh', repoPath: REPO,
      job: { queryKey: 'status', sequence: 1 } })
    const diff = tasks.begin({ kind: 'diff', repoPath: REPO,
      job: { queryKey: 'diff', sequence: 2 } })
    tasks.submitted(status, { queryKey: 'status', sequence: 1 }, vi.fn())
    tasks.submitted(diff, { queryKey: 'diff', sequence: 2 }, vi.fn())
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(tasks.queued.map(task => task.id)).toEqual([status, diff])
    expect(tasks.running).toHaveLength(0)
    phase = 'running'
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.queued).toHaveLength(0)
    expect(tasks.running.map(task => task.id)).toEqual([status, diff])
    tasks.settle(status)
    tasks.settle(diff)
  })

  it('tracks each backend job in its own row and phase', async () => {
    const tasks = useBackgroundTasksStore()
    const firstJob = { queryKey: 'first', sequence: 1 }
    const secondJob = { queryKey: 'second', sequence: 2 }
    getJobProgress.mockImplementation(async (job: typeof firstJob) => ({
      status: 'ok', data: {
        job, phase: { kind: job.queryKey === firstJob.queryKey ? 'running' : 'queued' },
        completedUnits: 0, totalUnits: null,
      },
    }))
    const first = tasks.begin({ kind: 'diff', repoPath: REPO, job: firstJob })
    const second = tasks.begin({ kind: 'diff', repoPath: REPO, job: secondJob })
    tasks.submitted(first, firstJob, vi.fn())
    tasks.submitted(second, secondJob, vi.fn())
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(tasks.tasks).toHaveLength(2)
    expect(tasks.running).toHaveLength(1)
    expect(tasks.queued).toHaveLength(1)
    expect(tasks.running[0]?.job).toEqual(firstJob)
    expect(tasks.queued[0]?.job).toEqual(secondJob)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.queued).toHaveLength(1)
    expect(tasks.running).toHaveLength(1)
    tasks.settle(first)
    expect(tasks.queued).toHaveLength(1)
    tasks.settle(second)
  })

  it('starts polling only after the job submission registers the job', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'registered-job', sequence: 1 }
    let registered = false
    getJobProgress.mockImplementation(async () => registered
      ? { status: 'ok', data: { job, phase: { kind: 'running' }, completedUnits: 1, totalUnits: 2 } }
      : { status: 'error', error: { code: 'job_not_found', message: 'Job is not registered' } })
    const id = tasks.begin({ kind: 'diff', repoPath: REPO })
    expect(getJobProgress).not.toHaveBeenCalled()
    tasks.setJob(id, job)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).not.toHaveBeenCalled()
    registered = true
    tasks.submitted(id, job, vi.fn())
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 2)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.progress).toEqual({ completed: 1, total: 2 })
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    tasks.settle(id)
  })

  it('replaces polling when a retried status read receives a fresh job', async () => {
    const tasks = useBackgroundTasksStore()
    const firstJob = { queryKey: 'repository-status', sequence: 1 }
    const secondJob = { queryKey: 'repository-status', sequence: 2 }
    getJobProgress.mockImplementation(async job => ({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null,
    } }))
    const id = tasks.begin({ kind: 'refresh', repoPath: REPO })
    tasks.submitted(id, firstJob, vi.fn())
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledTimes(1)
    tasks.setJob(id, secondJob)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledTimes(1)
    tasks.submitted(id, secondJob, vi.fn())
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledTimes(2)
    expect(getJobProgress).toHaveBeenLastCalledWith(secondJob)
    expect(tasks.tasks).toHaveLength(1)
    tasks.settle(id)
  })

  it('tracks a replacement page job without applying a stale poll', async () => {
    const tasks = useBackgroundTasksStore()
    const firstJob = { queryKey: 'history-page', sequence: 1 }
    const secondJob = { queryKey: 'history-page', sequence: 2 }
    const responses: Array<{ job: typeof firstJob; resolve: (value: unknown) => void }> = []
    getJobProgress.mockImplementation((job: typeof firstJob) => new Promise(resolve => {
      responses.push({ job, resolve })
    }))
    const id = tasks.begin({ kind: 'component-progress', repoPath: REPO, phase: 'running' })
    tasks.reveal(id)
    tasks.submitted(id, firstJob, vi.fn())
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.phase).toBe('queued')
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(1)
    responses[0]?.resolve({ status: 'ok', data: {
      job: firstJob, phase: { kind: 'running' }, completedUnits: 1, totalUnits: 2,
    } })
    await Promise.resolve()
    expect(tasks.running).toHaveLength(1)
    expect(tasks.tasks[0]?.progress).toEqual({ completed: 1, total: 2 })
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(2)
    tasks.submitted(id, secondJob, vi.fn())
    expect(tasks.tasks[0]?.progress).toBeNull()
    responses[1]?.resolve({ status: 'error', error: { code: 'provider', message: 'Old page failed' } })
    await Promise.resolve()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.failures).toHaveLength(0)
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(3)
    expect(responses[2]?.job).toEqual(secondJob)
    responses[2]?.resolve({ status: 'error', error: { code: 'job_not_found', message: 'Pending registration' } })
    await Promise.resolve()
    expect(tasks.tasks).toHaveLength(1)
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(4)
    responses[3]?.resolve({ status: 'ok', data: {
      job: secondJob, phase: { kind: 'queued' }, completedUnits: 0, totalUnits: null,
    } })
    await Promise.resolve()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.queued).toHaveLength(1)
    expect(tasks.running).toHaveLength(0)
    expect(tasks.tasks[0]?.queuedWaitMs).toBeNull()
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(5)
    responses[4]?.resolve({ status: 'ok', data: {
      job: secondJob, phase: { kind: 'running' }, completedUnits: 2, totalUnits: null,
    } })
    await Promise.resolve()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.running).toHaveLength(1)
    expect(tasks.tasks[0]?.job).toEqual(secondJob)
    expect(tasks.tasks[0]?.progress).toEqual({ completed: 2, total: null })
    tasks.settle(id)
  })

  it('keeps a tracked submission unpolled while its IPC promise is pending', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'tracked-submission', sequence: 1 }
    let resolve!: (value: string) => void
    const pending = new Promise<string>(done => { resolve = done })
    const tracked = tasks.track({ kind: 'refresh', repoPath: REPO, job }, () => pending, { retryJob: vi.fn() })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(1)
    expect(getJobProgress).not.toHaveBeenCalled()
    resolve('done')
    await tracked
    expect(getJobProgress).not.toHaveBeenCalled()
    expect(tasks.tasks).toHaveLength(0)
  })

  it('polls a tracked job during a pending long-running command when requested', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'guest-layer-fetch', sequence: 1 }
    getJobProgress.mockResolvedValueOnce({ status: 'error', error: {
      code: BACKGROUND_TASK_JOB_NOT_FOUND_CODE, message: 'Job is not registered',
    } }).mockResolvedValue({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 1, totalUnits: 2,
    } })
    let resolve!: (value: string) => void
    const pending = new Promise<string>(done => { resolve = done })
    const tracked = tasks.track({ kind: 'guest-layer', job }, () => pending,
      { pollDuringRun: true, retryJob: vi.fn() })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledWith(job)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.progress).toEqual({ completed: 1, total: 2 })
    resolve('done')
    await tracked
    expect(tasks.tasks).toHaveLength(0)
  })

  it.each(['fetch', 'pull', 'push'] as const)('retries %s after admission is saturated without publishing a missing job', async kind => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: `${kind}-admission`, sequence: 1 }
    const retryRun = vi.fn()
    let available = false
    const retry = { available: () => available, run: retryRun }
    getJobProgress.mockResolvedValue({ status: 'error', error: {
      code: BACKGROUND_TASK_JOB_NOT_FOUND_CODE, message: 'Job is not registered',
    } })
    let resolve!: (value: { status: 'error'; error: { code: string; message: string } }) => void
    const pending = new Promise<{ status: 'error'; error: { code: string; message: string } }>(done => { resolve = done })
    const tracked = tasks.track({ kind, repoPath: REPO, job }, () => pending,
      { pollDuringRun: true, retryJob: retryRun, retry,
        outcome: result => taskFailed(result.error.message, result.error.code) })

    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledOnce()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)

    resolve({ status: 'error', error: { code: TRANSIENT_ERROR_CODE.schedulerSaturated,
      message: 'Scheduler is busy' } })
    await tracked
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]).toMatchObject({ phase: 'queued', job: null })
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledOnce()
    expect(retryRun).not.toHaveBeenCalled()
    expect(tasks.tasks).toHaveLength(1)
    available = true
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(retryRun).toHaveBeenCalledOnce()
    expect(tasks.tasks).toHaveLength(0)
  })

  it('keeps a tracked task after poll success until a later command rejection publishes once', async () => {
    const tasks = useBackgroundTasksStore()
    const messages = useMessagesStore()
    const job = { queryKey: 'poll-success-command-rejection', sequence: 1 }
    getJobProgress.mockResolvedValue({ status: 'ok', data: {
      job, phase: { kind: 'succeeded' }, completedUnits: 2, totalUnits: 2,
    } })
    let reject!: (reason: Error) => void
    const pending = new Promise<string>((_, fail) => { reject = fail })
    const tracked = tasks.track({ kind: 'guest-layer', repoPath: REPO, job }, () => pending,
      { pollDuringRun: true, retryJob: vi.fn() })

    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledOnce()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.progress).toEqual({ completed: 2, total: 2 })
    expect(messages.items).toHaveLength(0)

    const reason = new Error('command failed after progress')
    reject(reason)
    await expect(tracked).rejects.toBe(reason)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.text).toBe(reason.message)
  })

  it('surfaces an error result and stops polling the failed job', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'failed-result', sequence: 1 }
    getJobProgress.mockResolvedValue({
      status: 'error', error: { code: 'provider', message: 'Progress unavailable' },
    })
    const id = tasks.begin({ kind: 'diff', repoPath: REPO, job })
    tasks.submitted(id, job, vi.fn())
    expect(tasks.tasks).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures.map(failure => failure.message)).toEqual(['Progress unavailable'])
    expect(useMessagesStore().items.map(message => message.text)).toEqual(['Progress unavailable'])
    expect(useMessagesStore().items[0]?.failure?.code).toBe('provider')
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 2)
    expect(getJobProgress).toHaveBeenCalledOnce()
    tasks.settle(id)
  })

  it('keeps a busy job poll running through progress and its real terminal state', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'busy-then-succeeded', sequence: 1 }
    getJobProgress.mockResolvedValueOnce({ status: 'error', error: {
      code: INDEX_BUSY_ERROR_CODE, message: 'Workers busy',
    } }).mockResolvedValueOnce({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 1, totalUnits: 2,
    } }).mockResolvedValueOnce({ status: 'ok', data: {
      job, phase: { kind: 'succeeded' }, completedUnits: 2, totalUnits: 2,
    } })
    const id = tasks.begin({ kind: 'diff', repoPath: REPO, job })
    tasks.submitted(id, job, vi.fn())
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledOnce()
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.progress).toEqual({ completed: 1, total: 2 })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(0)
    expect(getJobProgress).toHaveBeenCalledTimes(3)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('requeues a terminal busy job and resubmits its operation without publishing a failure', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'terminal-busy', sequence: 1 }
    const retriedJob = { queryKey: job.queryKey, sequence: 2 }
    getJobProgress.mockImplementation((current: typeof job) => Promise.resolve({ status: 'ok', data: {
      job: current, phase: current.sequence === job.sequence
        ? { kind: 'failed', detail: 'Workers busy', code: INDEX_BUSY_ERROR_CODE }
        : { kind: 'succeeded' },
      completedUnits: 0, totalUnits: null,
    } }))
    const id = tasks.begin({ kind: 'indexing', repoPath: REPO, job })
    const retry = vi.fn(() => tasks.submitted(id, retriedJob, vi.fn()))
    tasks.submitted(id, job, retry)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledOnce()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.phase).toBe('queued')
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 2)
    expect(retry).toHaveBeenCalledOnce()
    expect(tasks.tasks).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledWith(retriedJob)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps a pending job phase queued until its operation is resubmitted', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'terminal-approval', sequence: 1 }
    const retriedJob = { queryKey: job.queryKey, sequence: 2 }
    getJobProgress.mockImplementation((current: typeof job) => Promise.resolve({ status: 'ok', data: {
      job: current, phase: current.sequence === job.sequence
        ? { kind: 'failed', detail: 'Waiting for approval', code: CREDENTIAL_STORE_PENDING_CODE }
        : { kind: 'succeeded' },
      completedUnits: 0, totalUnits: null,
    } }))
    const id = tasks.begin({ kind: 'issues', repoPath: REPO, job })
    const retry = vi.fn(() => tasks.submitted(id, retriedJob, vi.fn()))
    tasks.submitted(id, job, retry)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toMatchObject([{ phase: 'queued', job }])
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 2)
    expect(retry).toHaveBeenCalledOnce()
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledWith(retriedJob)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps polling a pending progress read until approval clears', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'pending-progress', sequence: 1 }
    getJobProgress.mockResolvedValueOnce({ status: 'error', error: {
      code: CREDENTIAL_STORE_PENDING_CODE, message: 'Waiting for approval',
    } }).mockResolvedValueOnce({ status: 'ok', data: {
      job, phase: { kind: 'succeeded' }, completedUnits: 1, totalUnits: 1,
    } })
    const id = tasks.begin({ kind: 'issues', repoPath: REPO, job })
    tasks.submitted(id, job, vi.fn())
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toMatchObject([{ phase: 'queued', job }])
    expect(tasks.failures).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 2)
    expect(tasks.tasks).toHaveLength(0)
    expect(getJobProgress).toHaveBeenCalledTimes(2)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps a pending job queued when replay still needs approval', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'replay-approval', sequence: 1 }
    const retriedJob = { queryKey: job.queryKey, sequence: 2 }
    getJobProgress.mockImplementation((current: typeof job) => Promise.resolve({ status: 'ok', data: {
      job: current, phase: current.sequence === job.sequence
        ? { kind: 'failed', detail: 'Waiting for approval', code: CREDENTIAL_STORE_PENDING_CODE }
        : { kind: 'succeeded' },
      completedUnits: 0, totalUnits: null,
    } }))
    const id = tasks.begin({ kind: 'issues', repoPath: REPO, job })
    const retry = vi.fn().mockImplementationOnce(() => {
      throw { code: CREDENTIAL_STORE_PENDING_CODE, message: 'Waiting for approval' }
    }).mockImplementationOnce(() => tasks.submitted(id, retriedJob, vi.fn()))
    tasks.submitted(id, job, retry)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 3)
    expect(retry).toHaveBeenCalledOnce()
    expect(tasks.tasks).toMatchObject([{ phase: 'queued', job }])
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 7)
    expect(retry).toHaveBeenCalledTimes(2)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps a busy observed job through replay and until its request settles', async () => {
    const tasks = useBackgroundTasksStore()
    const job = ref({ queryKey: 'terminal-observed-busy', sequence: 1 })
    const active = ref(true)
    const replay = vi.fn(() => { job.value = { queryKey: job.value.queryKey, sequence: 2 } })
    getJobProgress.mockImplementation((current: typeof job.value) => Promise.resolve({ status: 'ok', data: {
      job: current, phase: current.sequence === 1
        ? { kind: 'failed', detail: 'Workers busy', code: INDEX_BUSY_ERROR_CODE } : { kind: 'succeeded' },
      completedUnits: 0, totalUnits: null,
    } }))
    const stop = tasks.observeStatus({ kind: 'diff', repoPath: () => REPO, active: () => active.value,
      job: () => job.value, retryJob: replay })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledOnce()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.phase).toBe('queued')
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 2)
    expect(replay).toHaveBeenCalledOnce()
    expect(tasks.tasks[0]?.job?.sequence).toBe(2)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(getJobProgress).toHaveBeenCalledWith(job.value)
    expect(tasks.tasks).toHaveLength(1)
    active.value = false
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    stop()
  })

  it('retains replay when a fresh job also ends busy', async () => {
    const tasks = useBackgroundTasksStore()
    const job = ref({ queryKey: 'repeated-terminal-busy', sequence: 1 })
    const active = ref(true)
    const replay = vi.fn(() => { job.value = { queryKey: job.value.queryKey, sequence: job.value.sequence + 1 } })
    getJobProgress.mockImplementation((current: typeof job.value) => Promise.resolve({ status: 'ok', data: {
      job: current, phase: current.sequence < 3
        ? { kind: 'failed', detail: 'Workers busy', code: INDEX_BUSY_ERROR_CODE } : { kind: 'succeeded' },
      completedUnits: 0, totalUnits: null,
    } }))
    const stop = tasks.observeStatus({ kind: 'diff', repoPath: () => REPO, active: () => active.value,
      job: () => job.value, retryJob: replay })
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 7)
    expect(replay).toHaveBeenCalledTimes(2)
    expect(job.value.sequence).toBe(3)
    expect(tasks.tasks).toHaveLength(1)
    active.value = false
    expect(tasks.tasks).toHaveLength(0)
    stop()
  })

  it('publishes a terminal job phase with its typed failure code', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'terminal-provider-failure', sequence: 1 }
    getJobProgress.mockResolvedValue({ status: 'ok', data: {
      job, phase: { kind: 'failed', detail: 'Provider unavailable', code: 'provider' },
      completedUnits: 0, totalUnits: null,
    } })
    const id = tasks.begin({ kind: 'diff', repoPath: REPO, job })
    tasks.submitted(id, job, vi.fn())
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      text: 'Provider unavailable', failure: expect.objectContaining({ code: 'provider' }),
    })])
  })

  it('keeps polling after the busy backoff reaches its cap', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'always-busy-poll', sequence: 1 }
    for (let attempt = 0; attempt < BACKGROUND_TASK_JOB_BUSY_MAX_ATTEMPTS; attempt += 1) {
      getJobProgress.mockResolvedValueOnce({ status: 'error', error: {
        code: INDEX_BUSY_ERROR_CODE, message: 'Workers busy',
      } })
    }
    getJobProgress.mockResolvedValue({ status: 'ok', data: {
      job, phase: { kind: 'succeeded' }, completedUnits: 1, totalUnits: 1,
    } })
    const id = tasks.begin({ kind: 'diff', repoPath: REPO, job })
    tasks.submitted(id, job, vi.fn())
    for (let attempt = 0; attempt < BACKGROUND_TASK_JOB_BUSY_MAX_ATTEMPTS; attempt += 1) {
      await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 2 ** attempt)
    }
    expect(getJobProgress).toHaveBeenCalledTimes(BACKGROUND_TASK_JOB_BUSY_MAX_ATTEMPTS)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 2 ** BACKGROUND_TASK_JOB_BUSY_MAX_ATTEMPTS)
    expect(getJobProgress).toHaveBeenCalledTimes(BACKGROUND_TASK_JOB_BUSY_MAX_ATTEMPTS + 1)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('drops a cancelled progress poll without a failure when cancellation was not requested', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'cancelled-poll', sequence: 1 }
    getJobProgress.mockResolvedValue({ status: 'error', error: { code: 'job_cancelled', message: 'Job cancelled' } })
    const id = tasks.begin({ kind: 'diff', repoPath: REPO, job })
    tasks.submitted(id, job, vi.fn())
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.cancelling).toBe(false)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('publishes repository-unavailable polling failures to the message centre', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'unavailable-poll', sequence: 1 }
    getJobProgress.mockResolvedValue({
      status: 'error', error: { code: 'worktree_not_a_working_tree', message: 'Worktree unavailable' },
    })
    const id = tasks.begin({ kind: 'diff', repoPath: REPO })
    expect(getJobProgress).not.toHaveBeenCalled()
    tasks.submitted(id, job, vi.fn())
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures.map(failure => failure.message)).toEqual(['Worktree unavailable'])
    expect(useMessagesStore().items.map(message => message.text)).toEqual(['Worktree unavailable'])
    tasks.settle(id)
  })

  it('surfaces a rejected progress poll and stops polling the failed job', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'rejected-poll', sequence: 1 }
    getJobProgress.mockRejectedValue(new Error('Progress connection lost'))
    const id = tasks.begin({ kind: 'diff', repoPath: REPO, job })
    tasks.submitted(id, job, vi.fn())
    expect(tasks.tasks).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures.map(failure => failure.message)).toEqual(['Progress connection lost'])
    expect(useMessagesStore().items.map(message => message.text)).toEqual(['Progress connection lost'])
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * 2)
    expect(getJobProgress).toHaveBeenCalledOnce()
    tasks.settle(id)
  })

  it('ignores a late queued poll after the running poll', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'ordered-polls', sequence: 1 }
    const responses: Array<(value: unknown) => void> = []
    getJobProgress.mockImplementation(() => new Promise(resolve => { responses.push(resolve) }))
    const id = tasks.begin({ kind: 'diff', repoPath: REPO, job })
    tasks.submitted(id, job, vi.fn())
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(1)
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(2)
    responses[1]?.({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 2, totalUnits: 4,
    } })
    await Promise.resolve()
    const running = tasks.tasks[0]!
    const startedAt = running.startedAt
    const queuedWaitMs = running.queuedWaitMs
    expect(running.phase).toBe('running')
    responses[0]?.({ status: 'ok', data: {
      job, phase: { kind: 'queued' }, completedUnits: 0, totalUnits: null,
    } })
    await Promise.resolve()
    expect(tasks.tasks[0]).toMatchObject({
      phase: 'running', startedAt, queuedWaitMs, progress: { completed: 2, total: 4 },
    })
    tasks.settle(id)
  })

  it('ignores a late rejected poll after a newer poll succeeds', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'ordered-rejections', sequence: 1 }
    const responses: Array<{ resolve: (value: unknown) => void; reject: (reason: unknown) => void }> = []
    getJobProgress.mockImplementation(() => new Promise((resolve, reject) => {
      responses.push({ resolve, reject })
    }))
    const id = tasks.begin({ kind: 'diff', repoPath: REPO, job })
    tasks.submitted(id, job, vi.fn())
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(1)
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(2)
    responses[1]?.resolve({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 2, totalUnits: 4,
    } })
    await Promise.resolve()
    responses[0]?.reject(new Error('Stale poll rejected'))
    await Promise.resolve()
    expect(tasks.tasks[0]).toMatchObject({ phase: 'running', progress: { completed: 2, total: 4 } })
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    tasks.settle(id)
  })

  it('ignores a late error result after a newer poll succeeds', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'ordered-errors', sequence: 1 }
    const responses: Array<(value: unknown) => void> = []
    getJobProgress.mockImplementation(() => new Promise(resolve => { responses.push(resolve) }))
    const id = tasks.begin({ kind: 'diff', repoPath: REPO, job })
    tasks.submitted(id, job, vi.fn())
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(1)
    vi.advanceTimersByTime(BACKGROUND_TASK_JOB_POLL_MS)
    expect(responses).toHaveLength(2)
    responses[1]?.({ status: 'ok', data: {
      job, phase: { kind: 'running' }, completedUnits: 2, totalUnits: 4,
    } })
    await Promise.resolve()
    responses[0]?.({ status: 'error', error: { code: 'provider', message: 'Stale error result' } })
    await Promise.resolve()
    expect(tasks.tasks[0]).toMatchObject({ phase: 'running', progress: { completed: 2, total: 4 } })
    expect(tasks.failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    tasks.settle(id)
  })

  it('keeps one row and one cancel action for callers sharing a JobId', async () => {
    const tasks = useBackgroundTasksStore()
    const job = { queryKey: 'shared-diff', sequence: 1 }
    const firstCancel = vi.fn()
    const secondCancel = vi.fn()
    const first = tasks.begin({ kind: 'diff', repoPath: REPO, job, cancel: firstCancel })
    const second = tasks.begin({ kind: 'diff', repoPath: REPO, job, cancel: secondCancel })
    tasks.submitted(first, job, vi.fn())
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.phase).toBe('queued')
    tasks.setPhase(first, 'running')
    expect(tasks.tasks[0]?.phase).toBe('running')
    tasks.cancel(first)
    expect(firstCancel).toHaveBeenCalledOnce()
    expect(secondCancel).toHaveBeenCalledOnce()
    tasks.settle(first)
    expect(tasks.tasks).toHaveLength(1)
    tasks.settle(second)
    expect(tasks.tasks).toHaveLength(0)
  })

  it('removes the superseded JobId row without a failure', async () => {
    const tasks = useBackgroundTasksStore()
    const firstJob = { queryKey: 'first-diff', sequence: 1 }
    const secondJob = { queryKey: 'second-diff', sequence: 2 }
    const first = tasks.begin({ kind: 'diff', repoPath: REPO, job: firstJob })
    const second = tasks.begin({ kind: 'diff', repoPath: REPO, job: secondJob })
    tasks.submitted(first, firstJob, vi.fn())
    tasks.submitted(second, secondJob, vi.fn())
    supersededJob.value = firstJob
    await Promise.resolve()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.job).toEqual(secondJob)
    expect(tasks.failures).toHaveLength(0)
  })

  it('never reveals a task that settles inside the reveal delay', async () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'refresh', repoPath: REPO })
    tasks.settle(id)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.running).toHaveLength(0)
  })

  it('records a failure with its retry and clears it when the same source later succeeds', () => {
    const tasks = useBackgroundTasksStore()
    const run = vi.fn()
    const retry = retryAlways(run)
    const failed = tasks.begin({ kind: 'fetch', repoPath: REPO, subject: 'origin' })
    tasks.fail(failed, 'network unreachable', retry)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]).toMatchObject({ kind: 'fetch', repoPath: REPO, subject: 'origin', message: 'network unreachable' })
    tasks.retry(tasks.failures[0]!.id)
    expect(run).toHaveBeenCalledOnce()
    expect(tasks.failures).toHaveLength(1)
    const originalId = tasks.failures[0]?.id
    tasks.fail(tasks.begin({ kind: 'fetch', repoPath: REPO, subject: 'origin' }), 'again', retry)
    expect(tasks.failures[0]?.id).toBe(originalId)
    tasks.fail(tasks.begin({ kind: 'fetch', repoPath: REPO, subject: 'upstream' }), 'other remote', retry)
    expect(tasks.failures).toHaveLength(2)
    tasks.settle(tasks.begin({ kind: 'fetch', repoPath: REPO, subject: 'origin' }))
    expect(tasks.failures.map(failure => failure.subject)).toEqual(['upstream'])
    expect(useMessagesStore().items.filter(item => item.text === 'again')).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.text === 'other remote')).toHaveLength(1)
  })

  it('keeps linked background and message failures in sync through retry and dismissal', () => {
    const tasks = useBackgroundTasksStore()
    const messages = useMessagesStore()
    const key = 'review-analysis:page:0'
    const report = (code: string, text: string) => {
      messages.add({ key, identity: { kind: 'review-analysis', subject: key },
        failure: { kind: 'review-analysis', code }, severity: 'error', source: 'Review', text })
      const task = tasks.begin({ kind: 'review-analysis-page', repoPath: REPO, subject: 'page:0' })
      return tasks.fail(task, text, retryAlways(() => {}), false, code, false, key)
    }
    const first = report('store', 'First page failure')
    expect(first).not.toBeNull()
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toHaveLength(1)
    tasks.retry(first!)
    const second = report('transport', 'Second page failure')
    expect(second).toBe(first)
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toMatchObject([
      { count: 1, failure: { code: 'store' }, text: 'First page failure' },
      { count: 1, failure: { code: 'transport' }, text: 'Second page failure' },
    ])
    messages.dismissKey(key)
    expect(tasks.failures).toHaveLength(0)

    const renewed = report('store', 'Third page failure')
    expect(renewed).not.toBeNull()
    tasks.dismiss(renewed!)
    expect(tasks.failures).toHaveLength(0)
    expect(messages.items).toHaveLength(0)
  })

  it('keeps one failure per source without evicting unresolved units', async () => {
    const tasks = useBackgroundTasksStore()
    const sources = 7
    const runs = Array.from({ length: sources }, () => vi.fn())
    for (let index = 0; index < sources; index += 1) {
      tasks.recordFailure({ kind: 'refresh', repoPath: `/repo-${index}` }, `failure ${index}`,
        retryAlways(runs[index]!))
    }
    const messages = useMessagesStore()
    expect(tasks.failures).toHaveLength(sources)
    expect(messages.items).toHaveLength(sources)
    for (let index = 0; index < sources; index += 1) {
      const failure = tasks.failures.find(entry => entry.repoPath === `/repo-${index}`)
      const message = messages.items.find(entry => entry.key === failure?.messageKey)
      expect(failure).toBeDefined()
      expect(message?.action?.disabled?.()).toBe(false)
      await messages.act(message!.id)
      expect(runs[index]).toHaveBeenCalledOnce()
      tasks.retry(failure!.id)
      expect(runs[index]).toHaveBeenCalledTimes(2)
    }
    tasks.recordFailure({ kind: 'refresh', repoPath: `/repo-${sources - 1}` }, 'replaced',
      retryAlways(runs[sources - 1]!))
    expect(tasks.failures).toHaveLength(sources)
    expect(messages.items).toHaveLength(sources + 1)
    expect(tasks.failures[0]?.message).toBe('replaced')
    expect(tasks.failures.filter(failure => failure.repoPath === `/repo-${sources - 1}`)).toHaveLength(1)
  })

  it('abandons a superseded task without recording success or failure', () => {
    const tasks = useBackgroundTasksStore()
    tasks.recordFailure({ kind: 'refresh', repoPath: REPO }, 'stale', null)
    tasks.abandon(tasks.begin({ kind: 'refresh', repoPath: REPO }))
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
  })

  it('cancels a cancellable task once and marks it cancelling', () => {
    const tasks = useBackgroundTasksStore()
    const cancel = vi.fn()
    const id = tasks.begin({ kind: 'pull', repoPath: REPO, subject: 'main', cancel })
    tasks.cancel(id)
    tasks.cancel(id)
    expect(cancel).toHaveBeenCalledOnce()
    expect(tasks.tasks[0]?.cancelling).toBe(true)
  })

  it('cancels every live owner of a deduplicated row and drops finished owners', () => {
    const tasks = useBackgroundTasksStore()
    const finished = vi.fn()
    const active = vi.fn()
    const latest = vi.fn()
    const first = tasks.begin({ kind: 'diff', repoPath: REPO, cancel: active })
    const second = tasks.begin({ kind: 'diff', repoPath: REPO, cancel: finished })
    const third = tasks.begin({ kind: 'diff', repoPath: REPO, cancel: latest })
    expect(tasks.tasks).toHaveLength(1)
    tasks.settle(second)
    tasks.cancel(tasks.tasks[0]!.id)
    expect(finished).not.toHaveBeenCalled()
    expect(active).toHaveBeenCalledOnce()
    expect(latest).toHaveBeenCalledOnce()
    tasks.settle(first)
    tasks.settle(third)
    expect(tasks.tasks).toHaveLength(0)
  })

  it('tracks an async run, settling on success and failing on a reported failure', async () => {
    const tasks = useBackgroundTasksStore()
    await expect(tasks.track({ kind: 'fetch', repoPath: REPO, subject: 'origin' }, async () => 'ok')).resolves.toBe('ok')
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    const value = await tasks.track({ kind: 'fetch', repoPath: REPO, subject: 'origin' }, async () => ({ status: 'error', message: 'denied' }), {
      outcome: result => taskFailed(result.message),
    })
    expect(value.status).toBe('error')
    expect(tasks.failures.map(failure => failure.message)).toEqual(['denied'])
  })

  it('records a thrown task as a failure and rethrows it', async () => {
    const tasks = useBackgroundTasksStore()
    const run = vi.fn()
    const retry = retryAlways(run)
    const reason = new Error('bridge closed')
    await expect(tasks.track({ kind: 'push', repoPath: REPO, subject: 'origin' }, async () => { throw reason }, { retry })).rejects.toBe(reason)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]).toMatchObject({ kind: 'push', message: 'bridge closed' })
    expect(tasks.failures[0]?.retry?.run).toBe(run)
  })

  it('falls back to generic copy when a thrown reason carries no message', async () => {
    const tasks = useBackgroundTasksStore()
    await expect(tasks.track({ kind: 'refresh', repoPath: REPO }, async () => { throw 'opaque' })).rejects.toBe('opaque')
    expect(tasks.failures[0]?.message).toBe(BACKGROUND_TASK_COPY.unknownFailure)
  })

  it('keeps a failure whose retry is unavailable and runs nothing', () => {
    const tasks = useBackgroundTasksStore()
    const run = vi.fn()
    let available = false
    tasks.recordFailure({ kind: 'fetch', repoPath: '/elsewhere', subject: 'origin' }, 'offline', { available: () => available, run })
    const id = tasks.failures[0]!.id
    tasks.retry(id)
    expect(run).not.toHaveBeenCalled()
    expect(tasks.failures.map(failure => failure.id)).toEqual([id])
    available = true
    tasks.retry(id)
    expect(run).toHaveBeenCalledOnce()
    expect(tasks.failures.map(failure => failure.id)).toEqual([id])
  })

  it('surfaces a failed request while an identical request is pending', () => {
    const tasks = useBackgroundTasksStore()
    const toasts = useToastStore()
    const first = tasks.begin({ kind: 'diff', repoPath: REPO, detail: 'dirty.txt' })
    const second = tasks.begin({ kind: 'diff', repoPath: REPO, detail: 'dirty.txt' })
    expect(second).not.toBe(first)
    tasks.fail(first, 'first request failed', null)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.failures.map(failure => failure.message)).toEqual(['first request failed'])
    expect(toasts.items).toEqual([])
    tasks.settle(second)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures.map(failure => failure.message)).toEqual(['first request failed'])
  })

  it('abandons a tracked run whose outcome is abandoned without clearing an earlier failure', async () => {
    const tasks = useBackgroundTasksStore()
    tasks.recordFailure({ kind: 'pull', repoPath: REPO, subject: 'main' }, 'diverged', null)
    await tasks.track({ kind: 'pull', repoPath: REPO, subject: 'main' }, async () => 'cancelled', { outcome: () => TASK_ABANDONED })
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures.map(failure => failure.message)).toEqual(['diverged'])
  })

  it('publishes an unchanged state warning once and a changed one again', () => {
    const tasks = useBackgroundTasksStore()
    const messages = useMessagesStore()
    const start = { kind: 'component-progress' as const, repoPath: REPO, subject: 'attention', identityKey: 'stale' }
    tasks.warn(start, 'stale')
    tasks.warn(start, 'stale')
    expect(messages.items.map(item => [item.text, item.count])).toEqual([['stale', 1]])
    tasks.warn(start, 'unavailable')
    expect(messages.items.map(item => [item.text, item.count])).toEqual([['unavailable', 2]])
  })
})

describe('background task deadlines', () => {
  it('fails a stuck keychain approval row into the message centre so it cannot starve other rows', () => {
    const tasks = useBackgroundTasksStore()
    const stuck = tasks.begin({ kind: 'credential-approval', repoPath: REPO })
    const read = tasks.begin({ kind: 'issues', repoPath: REPO, subject: 'Issue trackers' })
    expect(tasks.tasks).toHaveLength(2)

    vi.advanceTimersByTime(BACKGROUND_TASK_CREDENTIAL_DEADLINE_MS)

    expect(tasks.tasks.map(task => task.id)).toEqual([read])
    expect(tasks.tasks.some(task => task.id === stuck)).toBe(false)
    const items = useMessagesStore().items
    expect(items).toHaveLength(1)
    expect(items[0]).toMatchObject({ text: BACKGROUND_TASK_COPY.credentialDeadlineExceeded,
      failure: { code: IPC_JOB_QUEUE_DEADLINE_ERROR_CODE } })
  })

  it('fails a read row that never completes with the run deadline code', () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'refresh', repoPath: REPO, phase: 'running' })

    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS - 1)
    expect(tasks.tasks.map(task => task.id)).toEqual([id])
    expect(useMessagesStore().items).toHaveLength(0)

    vi.advanceTimersByTime(1)
    expect(tasks.tasks).toHaveLength(0)
    const items = useMessagesStore().items
    expect(items).toHaveLength(1)
    expect(items[0]).toMatchObject({ failure: { code: IPC_JOB_RUN_DEADLINE_ERROR_CODE } })
    expect(items[0]?.text).toBe(BACKGROUND_TASK_COPY.deadlineExceeded(BACKGROUND_TASK_COPY.label('refresh', null)))
  })

  it('fails a queued read row with the queue deadline code', () => {
    const tasks = useBackgroundTasksStore()
    tasks.begin({ kind: 'localPullRequests', repoPath: REPO, phase: 'queued' })

    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS)

    expect(tasks.tasks).toHaveLength(0)
    expect(useMessagesStore().items.map(item => item.failure?.code)).toEqual([IPC_JOB_QUEUE_DEADLINE_ERROR_CODE])
  })

  it('does not fail a row that settled before its deadline', () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'refresh', repoPath: REPO, phase: 'running' })
    tasks.settle(id)

    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS * 2)

    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('leaves long-running mutations without a deadline', () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'fetch', repoPath: REPO, phase: 'running' })

    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS * 4)

    expect(tasks.tasks.map(task => task.id)).toEqual([id])
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('restarts the deadline when progress advances but not when a poll repeats it', () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'component-progress', repoPath: REPO, phase: 'running' })

    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS - 1)
    tasks.report(id, FIRST_PROGRESS, PROGRESS_TOTAL)
    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS - 1)
    expect(tasks.tasks.map(task => task.id)).toEqual([id])
    tasks.report(id, FIRST_PROGRESS, PROGRESS_TOTAL)
    vi.advanceTimersByTime(1)

    expect(tasks.tasks).toHaveLength(0)
    expect(useMessagesStore().items.map(item => item.failure?.code)).toEqual([IPC_JOB_RUN_DEADLINE_ERROR_CODE])
  })

  it('keeps a progressing row alive across several deadline windows', () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'repository-load', repoPath: REPO, phase: 'running' })

    for (let step = 0; step < 4; step += 1) {
      vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS - 1)
      tasks.report(id, step + 1, null)
    }

    expect(tasks.tasks.map(task => task.id)).toEqual([id])
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('restarts the deadline when a queued row starts running', () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'refresh', repoPath: REPO, phase: 'queued' })

    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS - 1)
    tasks.setPhase(id, 'running')
    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS - 1)
    expect(tasks.tasks.map(task => task.id)).toEqual([id])

    vi.advanceTimersByTime(1)
    expect(tasks.tasks).toHaveLength(0)
    expect(useMessagesStore().items.map(item => item.failure?.code)).toEqual([IPC_JOB_RUN_DEADLINE_ERROR_CODE])
  })

  it('cancels the backend job of an expired row and says cancellation was requested', () => {
    const tasks = useBackgroundTasksStore()
    tasks.begin({ kind: 'refresh', repoPath: REPO, phase: 'running', job: EXPIRING_JOB })

    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS)

    expect(cancelJob).toHaveBeenCalledOnce()
    expect(cancelJob).toHaveBeenCalledWith({ job: EXPIRING_JOB, reason: BACKGROUND_TASK_EXPIRY_CANCEL_REASON })
    expect(useMessagesStore().items[0]?.text)
      .toBe(BACKGROUND_TASK_COPY.deadlineCancelled(BACKGROUND_TASK_COPY.label('refresh', null)))
  })

  it('runs the owner cancel callback of an expired row instead of cancelling the job twice', () => {
    const tasks = useBackgroundTasksStore()
    const cancelOwner = vi.fn()
    tasks.begin({ kind: 'component-progress', repoPath: REPO, phase: 'running', job: EXPIRING_JOB, cancel: cancelOwner })

    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS)

    expect(cancelOwner).toHaveBeenCalledOnce()
    expect(cancelJob).not.toHaveBeenCalled()
  })

  it('does not claim a cancellation for an expired row that has nothing to cancel', () => {
    const tasks = useBackgroundTasksStore()
    tasks.begin({ kind: 'refresh', repoPath: REPO, phase: 'running' })

    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS)

    expect(cancelJob).not.toHaveBeenCalled()
    expect(useMessagesStore().items[0]?.text)
      .toBe(BACKGROUND_TASK_COPY.deadlineExceeded(BACKGROUND_TASK_COPY.label('refresh', null)))
  })

  it('shares one row between identical in-flight reads and expires it once', () => {
    const tasks = useBackgroundTasksStore()
    const owners = Array.from({ length: 6 }, () => tasks.begin({ kind: 'issues', repoPath: REPO, subject: 'Issue trackers' }))
    expect(new Set(owners).size).toBe(6)
    expect(tasks.tasks).toHaveLength(1)

    vi.advanceTimersByTime(BACKGROUND_TASK_DEADLINE_MS)

    expect(tasks.tasks).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it('settles a remote staging row as failed once after a bounded job_not_found streak', async () => {
    const tasks = useBackgroundTasksStore()
    const messages = useMessagesStore()
    const limit = BACKGROUND_TASK_JOB_NOT_FOUND_STREAK_LIMITS['remote-resource-staging']
    if (limit === undefined) throw new Error('remote-resource-staging has no not-found streak limit')
    expect(limit).toBeGreaterThan(1)
    getJobProgress.mockResolvedValue({ status: 'error', error: {
      code: BACKGROUND_TASK_JOB_NOT_FOUND_CODE, message: 'Job is not registered',
    } })
    const id = tasks.begin({ phase: 'running', kind: 'remote-resource-staging', job: REMOTE_STAGING_JOB_FIXTURE,
      subject: REMOTE_CONNECT_COPY.stagingResources, identityKey: 'fixture-host' })
    tasks.submitted(id, REMOTE_STAGING_JOB_FIXTURE, () => undefined)

    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * (limit - 1))
    expect(getJobProgress).toHaveBeenCalledTimes(limit - 1)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.kind).toBe('remote-resource-staging')
    expect(messages.items).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]).toMatchObject({ kind: 'remote-resource-staging',
      message: BACKGROUND_TASK_COPY.jobLost(REMOTE_CONNECT_COPY.stagingResources) })
    expect(messages.items).toHaveLength(1)

    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * limit)
    expect(getJobProgress).toHaveBeenCalledTimes(limit)
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toHaveLength(1)
  })

  it('keeps tolerating job_not_found for a guest-layer row', async () => {
    const tasks = useBackgroundTasksStore()
    const limit = BACKGROUND_TASK_JOB_NOT_FOUND_STREAK_LIMITS['remote-resource-staging']
    if (limit === undefined) throw new Error('remote-resource-staging has no not-found streak limit')
    expect(BACKGROUND_TASK_JOB_NOT_FOUND_STREAK_LIMITS['guest-layer']).toBeUndefined()
    const job = { queryKey: 'guest-layer-not-found', sequence: 1 }
    getJobProgress.mockResolvedValue({ status: 'error', error: {
      code: BACKGROUND_TASK_JOB_NOT_FOUND_CODE, message: 'Job is not registered',
    } })
    const id = tasks.begin({ phase: 'running', kind: 'guest-layer', job })
    tasks.submitted(id, job, () => undefined)

    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_JOB_POLL_MS * limit * 2)
    expect(getJobProgress).toHaveBeenCalledTimes(limit * 2)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.failures).toHaveLength(0)
  })
})
