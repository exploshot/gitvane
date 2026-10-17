import { onScopeDispose, type WatchSource } from 'vue';
import { useBackgroundTasksStore } from '@/stores/backgroundTasks';
import type { ComponentFailureTarget } from '@/stores/backgroundTasks';
import type { IpcError } from '@/types/generated/bindings';


type BackgroundTasks = ReturnType<typeof useBackgroundTasksStore>

export function schedulerFailureMessage(error: IpcError | null): string | null {
  return error?.message ?? null
}

export function useComponentErrorRouting(
  source: WatchSource<string | null>,
  tasks: BackgroundTasks,
  target: () => ComponentFailureTarget,
): void {
  onScopeDispose(tasks.observeComponentFailure(source, target))
}
