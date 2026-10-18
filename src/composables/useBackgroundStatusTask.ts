import { onScopeDispose } from 'vue'

import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundStatusSource, StatusRequestSource } from '@/stores/backgroundTasks'

export function useBackgroundStatusTask(source: BackgroundStatusSource): void {
  onScopeDispose(useBackgroundTasksStore().bindStatus(source))
}

export const useStoreStatusTask = useBackgroundStatusTask

export function useBackgroundStatusRequest<T>(source: StatusRequestSource<T>) {
  return useBackgroundTasksStore().createStatusRequest(source)
}
