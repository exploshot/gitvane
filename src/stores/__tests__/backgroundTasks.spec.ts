import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { BACKGROUND_TASK_COPY, BACKGROUND_TASK_FAILURE_LIMIT, BACKGROUND_TASK_REVEAL_MS } from '@/constants/backgroundTasks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

const REPO = '/repo'

beforeEach(() => {
  vi.useFakeTimers()
  setActivePinia(createPinia())
})
afterEach(() => {
  vi.useRealTimers()
})

describe('background tasks store', () => {
  it('registers a task, reveals it after the reveal delay and settles it', async () => {
    const tasks = useBackgroundTasksStore()
    const id = tasks.begin({ kind: 'refresh', repoPath: REPO })
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.running).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(BACKGROUND_TASK_REVEAL_MS)
    expect(tasks.running.map(task => task.id)).toEqual([id])
    tasks.report(id, 3, 10)
    expect(tasks.running[0]?.progress).toEqual({ completed: 3, total: 10 })
    tasks.settle(id)
    expect(tasks.tasks).toHaveLength(0)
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
    const retry = vi.fn()
    const failed = tasks.begin({ kind: 'fetch', repoPath: REPO, subject: 'origin' })
    tasks.fail(failed, 'network unreachable', retry)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]).toMatchObject({ kind: 'fetch', repoPath: REPO, subject: 'origin', message: 'network unreachable' })
    tasks.retry(tasks.failures[0]!.id)
    expect(retry).toHaveBeenCalledOnce()
    expect(tasks.failures).toHaveLength(0)
    tasks.fail(tasks.begin({ kind: 'fetch', repoPath: REPO, subject: 'origin' }), 'again', retry)
    tasks.fail(tasks.begin({ kind: 'fetch', repoPath: REPO, subject: 'upstream' }), 'other remote', retry)
    expect(tasks.failures).toHaveLength(2)
    tasks.settle(tasks.begin({ kind: 'fetch', repoPath: REPO, subject: 'origin' }))
    expect(tasks.failures.map(failure => failure.subject)).toEqual(['upstream'])
  })

  it('keeps one failure per source and bounds the recent failures', () => {
    const tasks = useBackgroundTasksStore()
    const sources = BACKGROUND_TASK_FAILURE_LIMIT + 2
    for (let index = 0; index < sources; index += 1) {
      tasks.recordFailure({ kind: 'refresh', repoPath: `/repo-${index}` }, `failure ${index}`, null)
    }
    tasks.recordFailure({ kind: 'refresh', repoPath: `/repo-${sources - 1}` }, 'replaced', null)
    expect(tasks.failures).toHaveLength(BACKGROUND_TASK_FAILURE_LIMIT)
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

  it('tracks an async run, settling on success and failing on a reported failure', async () => {
    const tasks = useBackgroundTasksStore()
    await expect(tasks.track({ kind: 'fetch', repoPath: REPO, subject: 'origin' }, async () => 'ok')).resolves.toBe('ok')
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    const value = await tasks.track({ kind: 'fetch', repoPath: REPO, subject: 'origin' }, async () => ({ status: 'error', message: 'denied' }), {
      failure: result => result.status === 'error' ? result.message : null,
    })
    expect(value.status).toBe('error')
    expect(tasks.failures.map(failure => failure.message)).toEqual(['denied'])
  })

  it('records a thrown task as a failure and rethrows it', async () => {
    const tasks = useBackgroundTasksStore()
    const retry = vi.fn()
    const reason = new Error('bridge closed')
    await expect(tasks.track({ kind: 'push', repoPath: REPO, subject: 'origin' }, async () => { throw reason }, { retry })).rejects.toBe(reason)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]).toMatchObject({ kind: 'push', message: 'bridge closed' })
    expect(tasks.failures[0]?.retry).toBe(retry)
  })

  it('falls back to generic copy when a thrown reason carries no message', async () => {
    const tasks = useBackgroundTasksStore()
    await expect(tasks.track({ kind: 'refresh', repoPath: REPO }, async () => { throw 'opaque' })).rejects.toBe('opaque')
    expect(tasks.failures[0]?.message).toBe(BACKGROUND_TASK_COPY.unknownFailure)
  })
})
