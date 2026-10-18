import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

export function useBackgroundTaskHandle() {
  return useBackgroundTasksStore().createTrackingHandle()
}
