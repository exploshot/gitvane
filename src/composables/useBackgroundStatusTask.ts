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
}

export function useBackgroundStatusTask(source: StatusTaskSource): void {
  const tasks = useBackgroundTasksStore()
  let active: { id: BackgroundTaskId; key: string } | null = null
  let settlement = 0
  watch(() => [source.active(), source.repoPath?.() ?? null, source.subject?.() ?? null,
    source.identityKey?.() ?? null] as const, ([busy, repoPath, subject, identityKey]) => {
    const key = JSON.stringify([repoPath, subject, identityKey])
    if (active !== null && active.key !== key) {
      settlement += 1
      tasks.abandon(active.id)
      active = null
    }
    if (busy) {
      settlement += 1
      if (active === null) active = { id: tasks.begin({ kind: source.kind, repoPath, subject, identityKey }), key }
    } else if (active !== null) {
      const ending = active
      const version = ++settlement
      void Promise.resolve().then(() => {
        if (active?.id !== ending.id || settlement !== version) return
        const failure = source.failure?.() ?? null
        if (failure === null) tasks.settle(ending.id)
        else tasks.fail(ending.id, failure, null)
        active = null
      })
    }
  }, { immediate: true, flush: 'sync' })
  onScopeDispose(() => {
    settlement += 1
    if (active !== null) tasks.abandon(active.id)
  })
}
