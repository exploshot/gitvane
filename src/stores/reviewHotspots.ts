import { defineStore } from 'pinia'
import { ref } from 'vue'

import { unwrapIpc } from '@/api/ipcResult'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { REVIEW_ANALYSIS_COPY, REVIEW_HOTSPOT_INDEX_POLL_MS, REVIEW_HOTSPOT_WINDOW_SECONDS } from '@/constants/reviewAnalysis'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { commands, type FileHotspots } from '@/types/generated/bindings'
import { errorMessage, isJobSuperseded } from '@/utils/ipcError'

export const useReviewHotspotsStore = defineStore('reviewHotspots', () => {
  const result = ref<FileHotspots | null>(null)
  const error = ref<string | null>(null)
  const loading = ref(false)
  const cancelled = ref(false)
  const path = ref<string | null>(null)
  let available = false
  let sequence = 0
  let timer: ReturnType<typeof setTimeout> | null = null
  let taskId: BackgroundTaskId | null = null

  function cancel(): void {
    sequence += 1
    if (timer !== null) clearTimeout(timer)
    timer = null
    if (taskId !== null) useBackgroundTasksStore().abandon(taskId)
    taskId = null
    loading.value = false
  }

  async function read(repositoryPath: string, request: number, since: number): Promise<void> {
    const tasks = useBackgroundTasksStore()
    const current = (): boolean => request === sequence
    cancelled.value = false
    error.value = null
    loading.value = true
    const started = tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'component-progress',
      repoPath: repositoryPath, subject: REVIEW_ANALYSIS_COPY.hotspotsUnavailable, identityKey: repositoryPath })
    taskId = started
    try {
      const next = unwrapIpc(await commands.getFileHotspots(repositoryPath, since))
      if (!current()) return
      result.value = next
      if (next.state === 'unavailable') {
        const message = REVIEW_ANALYSIS_COPY.hotspotsUnavailable
        error.value = message
        tasks.fail(started, message, { available: () => path.value === repositoryPath && available,
          run: () => { void load(repositoryPath, true) } })
      } else {
        tasks.settle(started)
        if (next.state === 'indexBuilding' || next.state === 'snapshotReplaced') {
          timer = setTimeout(() => { timer = null; void read(repositoryPath, request, since) }, REVIEW_HOTSPOT_INDEX_POLL_MS)
        }
      }
    } catch (reason: unknown) {
      if (!current()) return
      if (isJobSuperseded(reason)) {
        cancelled.value = true
        tasks.abandon(started)
      } else {
        result.value = null
        const message = errorMessage(reason, REVIEW_ANALYSIS_COPY.hotspotsUnavailable)
        error.value = message
        tasks.fail(started, message, { available: () => path.value === repositoryPath && available,
          run: () => { void load(repositoryPath, true) } })
      }
    } finally {
      if (current()) {
        taskId = null
        loading.value = false
      }
    }
  }

  function load(repositoryPath: string | null | undefined, repositoryAvailable: boolean): void {
    const previousPath = path.value
    const previousAvailable = available
    const previousResult = result.value
    cancel()
    path.value = repositoryPath ?? null
    available = repositoryAvailable
    result.value = repositoryPath === null || repositoryPath === undefined || !repositoryAvailable
      ? { state: 'unavailable', reason: REVIEW_ANALYSIS_COPY.hotspotsRepositoryUnavailable }
      : previousPath === repositoryPath && previousAvailable && previousResult?.state === 'unavailable'
        ? previousResult : null
    if (previousPath !== repositoryPath || !repositoryAvailable) error.value = null
    if (repositoryPath !== null && repositoryPath !== undefined && repositoryAvailable) {
      const since = Math.floor(Date.now() / MILLISECONDS_PER_SECOND) - REVIEW_HOTSPOT_WINDOW_SECONDS
      void read(repositoryPath, sequence, since)
    }
  }

  return { result, error, loading, cancelled, load, cancel }
})
