import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'

import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import { transientRetryDelayMs } from '@/utils/ipcError'
import type { IpcError, WorktreeState } from '@/types/generated/bindings'

const REPO_PATH = '/repo'
const LEASE_IDENTITY = '/repo/worktree'
const LEASE_BUSY: IpcError = { code: 'worktree_occupied_by_agent', message: 'Agent owns the worktree' }
const WORKTREE_STATE: WorktreeState = {
  worktree: { path: LEASE_IDENTITY, branchName: 'feature', headOid: null, locked: false,
    lockReason: null, prunable: false },
  cleanupRecovery: [], isCurrent: false,
  status: { head: 'feature', headSha: null, detached: false, entries: [] },
}

beforeEach(() => {
  setActivePinia(createPinia())
  const store = useRepositoryStore()
  store.registerTab('worktree-action-test')
  store.repoPath = REPO_PATH
})

afterEach(() => vi.useRealTimers())

it.each(['result', 'rejection'] as const)('retries a busy worktree open from a %s until navigation succeeds', async kind => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const busyResponses = TRANSIENT_READ_RETRY.attempts * 2
  const open = vi.fn().mockImplementation(async () => {
    if (open.mock.calls.length > busyResponses) return null
    if (kind === 'rejection') throw LEASE_BUSY
    return LEASE_BUSY
  })
  const pending = useRepositoryStore().openWorktreeWithNavigation(REPO_PATH, LEASE_IDENTITY, open)
  await flushPromises()
  expect(open).toHaveBeenCalledOnce()
  expect(useBackgroundTasksStore().tasks).toMatchObject([{ phase: 'queued' }])
  for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
    expect(open).toHaveBeenCalledTimes(attempt + 1)
    expect(useBackgroundTasksStore().tasks).toHaveLength(attempt < busyResponses ? 1 : 0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  }
  expect(await pending).toBeNull()
})

it('abandons a queued worktree open when its repository scope changes', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const open = vi.fn().mockResolvedValue(LEASE_BUSY)
  const store = useRepositoryStore()
  const pending = store.openWorktreeWithNavigation(REPO_PATH, LEASE_IDENTITY, open)
  await flushPromises()
  store.repoPath = '/another-repo'
  await vi.advanceTimersByTimeAsync(transientRetryDelayMs(1))
  expect(await pending).toBeNull()
  expect(open).toHaveBeenCalledOnce()
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it('keeps a worktree lease refusal queued until the action succeeds', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const operation = vi.fn().mockResolvedValueOnce({ status: 'error', error: LEASE_BUSY })
    .mockResolvedValueOnce({ status: 'ok', data: WORKTREE_STATE })
  const pending = useRepositoryStore().performWorktreeAction(REPO_PATH, LEASE_IDENTITY, operation)
  await flushPromises()
  expect(operation).toHaveBeenCalledTimes(1)
  expect(useBackgroundTasksStore().tasks).toMatchObject([{ phase: 'queued' }])
  expect(useMessagesStore().items).toHaveLength(0)
  await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
  expect(await pending).toEqual({ status: 'ok', data: WORKTREE_STATE })
  expect(operation).toHaveBeenCalledTimes(2)
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it.each(['result', 'rejection'] as const)('keeps a typed %s lease refusal queued beyond the old retry budget', async kind => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const busyResponses = TRANSIENT_READ_RETRY.attempts * 4
  const operation = vi.fn().mockImplementation(async () => {
    if (operation.mock.calls.length > busyResponses) return { status: 'ok', data: WORKTREE_STATE }
    if (kind === 'rejection') throw LEASE_BUSY
    return { status: 'error', error: LEASE_BUSY }
  })
  const pending = useRepositoryStore().performWorktreeAction(REPO_PATH, LEASE_IDENTITY, operation)
  await flushPromises()
  expect(operation).toHaveBeenCalledTimes(1)
  expect(useMessagesStore().items).toHaveLength(0)
  for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
    expect(operation).toHaveBeenCalledTimes(attempt + 1)
    expect(useBackgroundTasksStore().tasks).toHaveLength(attempt < busyResponses ? 1 : 0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  }
  expect(await pending).toEqual({ status: 'ok', data: WORKTREE_STATE })
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it('abandons a queued lease wait when its repository scope changes', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const operation = vi.fn().mockResolvedValue({ status: 'error', error: LEASE_BUSY })
  const store = useRepositoryStore()
  const pending = store.performWorktreeAction(REPO_PATH, LEASE_IDENTITY, operation)
  await flushPromises()
  store.repoPath = '/another-repo'
  await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
  expect((await pending).status).toBe('error')
  expect(operation).toHaveBeenCalledOnce()
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})

it('settles a cancelled lease wait as cancelled without publishing a failure', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const operation = vi.fn().mockResolvedValue({ status: 'error', error: LEASE_BUSY })
  const pending = useRepositoryStore().performWorktreeAction(REPO_PATH, LEASE_IDENTITY, operation)
  await flushPromises()
  const tasks = useBackgroundTasksStore()
  expect(tasks.tasks).toHaveLength(1)
  tasks.cancel(tasks.tasks[0]!.id)
  await vi.advanceTimersByTimeAsync(transientRetryDelayMs(1))
  expect((await pending).status).toBe('error')
  expect(operation).toHaveBeenCalledOnce()
  expect(tasks.tasks).toMatchObject([{ outcome: 'cancelled' }])
  expect(tasks.failures).toHaveLength(0)
  expect(useMessagesStore().items).toHaveLength(0)
})
