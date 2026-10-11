import { onScopeDispose, watch } from 'vue'

import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'

interface StatusTaskDetails {
  kind: BackgroundTaskKind
  repoPath?: () => string | null
  subject?: () => string | null
  identityKey?: () => string | null
}

type StatusTaskSource = StatusTaskDetails & ({
  status: () => { state: boolean; error: string | null; code?: string | null; cancelled?: boolean }
  active?: never
  failure?: never
  failureCode?: never
  cancelled?: never
} | {
  status?: never
  active: () => boolean
  failure?: () => string | null
  failureCode?: () => string | null
  cancelled?: () => boolean
})

export function useBackgroundStatusTask(source: StatusTaskSource): void {
  const tasks = useBackgroundTasksStore()
  let active: { id: BackgroundTaskId; key: string } | null = null
  watch(() => [source.status?.() ?? { state: source.active?.() === true, error: source.failure?.() ?? null,
    code: source.failureCode?.() ?? null,
    cancelled: source.cancelled?.() }, source.repoPath?.() ?? null, source.subject?.() ?? null,
    source.identityKey?.() ?? null] as const, ([status, repoPath, subject, identityKey]) => {
    const key = JSON.stringify([repoPath, subject, identityKey])
    if (active !== null && active.key !== key) {
      tasks.abandon(active.id)
      active = null
    }
    if (status.state) {
      if (active === null) active = { id: tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: source.kind, repoPath, subject, identityKey }), key }
    } else if (active !== null) {
      if (status.cancelled === true || status.code !== undefined && status.code !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(status.code)) tasks.abandon(active.id)
      else if (status.error === null) tasks.settle(active.id)
      else tasks.fail(active.id, status.error, null, true, status.code ?? undefined)
      active = null
    }
  }, { immediate: true, flush: 'sync' })
  onScopeDispose(() => {
    if (active !== null) tasks.abandon(active.id)
  })
}
