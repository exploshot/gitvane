import { onScopeDispose, watch } from 'vue'

import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'

interface StatusTaskSource {
  kind: BackgroundTaskKind
  active: () => boolean
  repoPath?: () => string | null
  subject?: () => string | null
  identityKey?: () => string | null
  failure?: () => string | null
  cancelled?: () => boolean
}

export function useBackgroundStatusTask(source: StatusTaskSource): void {
  const tasks = useBackgroundTasksStore()
  let active: { id: BackgroundTaskId; key: string } | null = null
  watch(() => [source.active(), source.repoPath?.() ?? null, source.subject?.() ?? null,
    source.identityKey?.() ?? null] as const, ([busy, repoPath, subject, identityKey]) => {
    const key = JSON.stringify([repoPath, subject, identityKey])
    if (active !== null && active.key !== key) {
      tasks.abandon(active.id)
      active = null
    }
    if (busy) {
      if (active === null) active = { id: tasks.begin({ kind: source.kind, repoPath, subject, identityKey }), key }
    } else if (active !== null) {
      const failure = source.failure?.() ?? null
      if (source.cancelled?.() === true) tasks.abandon(active.id)
      else if (failure === null) tasks.settle(active.id)
      else tasks.fail(active.id, failure, null)
      active = null
    }
  }, { immediate: true, flush: 'sync' })
  onScopeDispose(() => {
    if (active !== null) tasks.abandon(active.id)
  })
}
