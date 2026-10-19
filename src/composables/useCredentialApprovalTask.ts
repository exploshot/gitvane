import { onScopeDispose, watch } from 'vue'
import { useBackgroundTasksStore, type BackgroundTaskId } from '@/stores/backgroundTasks'

export function useCredentialApprovalTask(waiting: () => boolean, repoPath: () => string | null,
  identityKey: () => string | null = repoPath): void {
  const tasks = useBackgroundTasksStore()
  let pending: BackgroundTaskId | null = null
  const stop = watch(() => [waiting(), repoPath(), identityKey()] as const, ([active, path, identity]) => {
    if (pending !== null) tasks.abandon(pending)
    pending = null
    if (!active) return
    pending = tasks.begin({ kind: 'credential-approval', phase: 'queued', repoPath: path,
      identityKey: identity })
    tasks.reveal(pending)
  }, { immediate: true })
  onScopeDispose(() => {
    stop()
    if (pending !== null) tasks.abandon(pending)
  })
}
