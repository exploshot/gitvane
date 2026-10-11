import { watch, type WatchSource } from 'vue';
import { isSchedulerSaturated } from '@/utils/ipcError';
import { useBackgroundTasksStore } from '@/stores/backgroundTasks';
import type { IpcError } from '@/types/generated/bindings';


type BackgroundTasks = ReturnType<typeof useBackgroundTasksStore>

export interface ComponentFailureTarget {
  repoPath?: string | null
  subject: string
  identityKey: string
}

export function schedulerFailureMessage(error: IpcError | null): string | null {
  const message = error?.message ?? null
  return isSchedulerSaturated(error) ? null : message
}

export function reportComponentFailure(tasks: BackgroundTasks, target: ComponentFailureTarget, message: string): void {
  tasks.recordFailure({ kind: 'component-progress', ...target }, message, null)
}

export function useComponentErrorRouting(
  source: WatchSource<string | null>,
  tasks: BackgroundTasks,
  target: () => ComponentFailureTarget,
): void {
  watch(source, message => {
    if (message !== null) reportComponentFailure(tasks, target(), message)
  })
}
