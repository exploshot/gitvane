import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId, BackgroundTaskRetry, BackgroundTaskStart } from '@/stores/backgroundTasks'

export function useBackgroundTaskHandle() {
  const tasks = useBackgroundTasksStore()
  let activeId: BackgroundTaskId | null = null

  function abandon(id: BackgroundTaskId | null = activeId): void {
    if (id === null) return
    tasks.abandon(id)
    if (activeId === id) activeId = null
  }

  function begin(start: BackgroundTaskStart): BackgroundTaskId {
    abandon()
    activeId = tasks.begin(start)
    return activeId
  }

  function settle(id: BackgroundTaskId): void {
    tasks.settle(id)
    if (activeId === id) activeId = null
  }

  function fail(id: BackgroundTaskId, message: string, retry: BackgroundTaskRetry | null, code?: string,
    publishMessage = true): void {
    tasks.fail(id, message, retry, publishMessage, code)
    if (activeId === id) activeId = null
  }

  return { begin, settle, fail, abandon }
}
