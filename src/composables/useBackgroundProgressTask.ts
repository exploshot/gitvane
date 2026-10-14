import { onScopeDispose, watch } from 'vue'

import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId, BackgroundTaskProgress } from '@/stores/backgroundTasks'

interface ProgressTaskSource {
  kind: BackgroundTaskKind
  active: () => boolean
  progress: () => BackgroundTaskProgress
  repoPath?: () => string | null
  subject?: () => string | null
  identityKey?: () => string | null
}

export function useBackgroundProgressTask(source: ProgressTaskSource): void {
  const tasks = useBackgroundTasksStore()
  let active: { id: BackgroundTaskId; key: string } | null = null
  watch(() => [source.active(), source.progress(), source.repoPath?.() ?? null,
    source.subject?.() ?? null, source.identityKey?.() ?? null] as const,
  ([running, progress, repoPath, subject, identityKey]) => {
    const key = JSON.stringify([repoPath, subject, identityKey])
    if (active !== null && active.key !== key) {
      tasks.abandon(active.id)
      active = null
    }
    if (running) {
      if (active === null) active = { id: tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE,
        kind: source.kind, repoPath, subject, identityKey }), key }
      tasks.report(active.id, progress.completed, progress.total)
    } else if (active !== null) {
      tasks.settle(active.id)
      active = null
    }
  }, { immediate: true, flush: 'sync' })
  onScopeDispose(() => {
    if (active !== null) tasks.abandon(active.id)
  })
}
