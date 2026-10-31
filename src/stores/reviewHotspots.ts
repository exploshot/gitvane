import { defineStore } from 'pinia'
import { reactive } from 'vue'

import { unwrapIpc } from '@/api/ipcResult'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { REVIEW_ANALYSIS_COPY, REVIEW_HOTSPOT_INDEX_POLL_MS, REVIEW_HOTSPOT_WINDOW_SECONDS, REVIEW_READ_BUSY_MAX_ATTEMPTS, REVIEW_READ_BUSY_BACKOFF_MS, REVIEW_READ_BUSY_RETRY_MULTIPLIER } from '@/constants/reviewAnalysis'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { commands, type FileHotspots } from '@/types/generated/bindings'
import { errorMessage, ipcErrorCode, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'

function createSession() {
  const state = reactive({
    result: null as FileHotspots | null,
    error: null as string | null,
    loading: false,
    cancelled: false,
    path: null as string | null,
  })
  let available = false
  let sequence = 0
  let timer: ReturnType<typeof setTimeout> | null = null
  let cancelDelay: (() => void) | null = null
  let taskId: BackgroundTaskId | null = null

  function cancel(): void {
    sequence += 1
    available = false
    if (timer !== null) clearTimeout(timer)
    timer = null
    cancelDelay?.()
    cancelDelay = null
    if (taskId !== null) useBackgroundTasksStore().abandon(taskId)
    taskId = null
    state.loading = false
  }

  async function read(repositoryPath: string, request: number, since: number): Promise<void> {
    const tasks = useBackgroundTasksStore()
    const current = (): boolean => request === sequence
    state.cancelled = false
    state.error = null
    state.loading = true
    const started = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'component-progress',
      repoPath: repositoryPath, subject: REVIEW_ANALYSIS_COPY.hotspotsUnavailable, identityKey: repositoryPath })
    taskId = started
    try {
      let next: FileHotspots | null = null
      for (let attempt = 1; ; attempt += 1) {
        try {
          next = unwrapIpc(await commands.getFileHotspots(repositoryPath, since))
          break
        } catch (reason: unknown) {
          if (!current()) return
          if (!isTransientBusy(reason)) throw reason
          await new Promise<void>(resolve => {
            cancelDelay = resolve
            timer = setTimeout(() => { timer = null; cancelDelay = null; resolve() },
              REVIEW_READ_BUSY_BACKOFF_MS * REVIEW_READ_BUSY_RETRY_MULTIPLIER
                ** (Math.min(attempt, REVIEW_READ_BUSY_MAX_ATTEMPTS) - 1))
          })
          if (!current()) return
        }
      }
      if (!current()) return
      if (next === null) return
      state.result = next
      if (next.state === 'unavailable') {
        const message = REVIEW_ANALYSIS_COPY.hotspotsUnavailable
        state.error = message
        tasks.fail(started, message, { available: () => state.path === repositoryPath && available,
          run: () => { load(repositoryPath, true) } })
      } else {
        tasks.settle(started)
        if (next.state === 'indexBuilding' || next.state === 'snapshotReplaced') {
          timer = setTimeout(() => { timer = null; void read(repositoryPath, request, since) }, REVIEW_HOTSPOT_INDEX_POLL_MS)
        }
      }
    } catch (reason: unknown) {
      if (!current()) return
      if (isNonFailureOperation(reason)) {
        state.cancelled = true
        tasks.abandon(started)
      } else {
        state.result = null
        const message = errorMessage(reason, REVIEW_ANALYSIS_COPY.hotspotsUnavailable)
        state.error = message
        tasks.fail(started, message, { available: () => state.path === repositoryPath && available,
          run: () => { load(repositoryPath, true) } }, true, ipcErrorCode(reason),
          false, undefined, isTransientBusy(reason))
      }
    } finally {
      if (current()) {
        taskId = null
        state.loading = false
      }
    }
  }

  function load(repositoryPath: string | null | undefined, repositoryAvailable: boolean): void {
    const previousPath = state.path
    const previousAvailable = available
    const previousResult = state.result
    cancel()
    state.path = repositoryPath ?? null
    available = repositoryAvailable
    state.result = repositoryPath === null || repositoryPath === undefined || !repositoryAvailable
      ? { state: 'unavailable', reason: REVIEW_ANALYSIS_COPY.hotspotsRepositoryUnavailable }
      : previousPath === repositoryPath && previousAvailable && previousResult?.state === 'unavailable'
        ? previousResult : null
    if (previousPath !== repositoryPath || !repositoryAvailable) state.error = null
    if (repositoryPath !== null && repositoryPath !== undefined && repositoryAvailable) {
      const since = Math.floor(Date.now() / MILLISECONDS_PER_SECOND) - REVIEW_HOTSPOT_WINDOW_SECONDS
      void read(repositoryPath, sequence, since)
    }
  }

  return { state, load, cancel }
}

export const useReviewHotspotsStore = defineStore('reviewHotspots', () => ({ createSession }))
