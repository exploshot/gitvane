import { onScopeDispose, shallowRef, watch } from 'vue'

import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import type { JobId } from '@/types/generated/bindings'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskId, BackgroundTaskRetry } from '@/stores/backgroundTasks'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'

interface StatusTaskDetails {
  kind: BackgroundTaskKind
  publishMessage?: boolean
  repoPath?: () => string | null
  subject?: () => string | null
  identityKey?: () => string | null
  retry?: () => BackgroundTaskRetry | null
  job?: () => JobId | null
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
    source.identityKey?.() ?? null, source.job?.() ?? null] as const, ([status, repoPath, subject, identityKey, job]) => {
    const key = JSON.stringify([repoPath, subject, identityKey])
    if (active !== null && active.key !== key) {
      tasks.abandon(active.id)
      active = null
    }
    if (status.state) {
      if (active === null) active = { id: tasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: source.kind, repoPath, subject, identityKey }), key }
      if (job !== null) tasks.submitted(active.id, job)
    } else if (active !== null) {
      if (status.cancelled === true) tasks.abandon(active.id)
      else if (status.error === null) tasks.settle(active.id)
      else tasks.fail(active.id, status.error, source.retry?.() ?? null,
        source.publishMessage !== false, status.code ?? undefined)
      active = null
    }
  }, { immediate: true, flush: 'sync' })
  onScopeDispose(() => {
    if (active !== null) tasks.abandon(active.id)
  })
}

interface StatusRequestSource<T> {
  kind: BackgroundTaskKind
  subject: () => string
  identityKey: () => string
  request: () => Promise<T>
  unavailable: T
  failureMessage: string
}

export function useBackgroundStatusRequest<T>(source: StatusRequestSource<T>) {
  const value = shallowRef<T | null>(null)
  const phase = shallowRef<'loading' | 'ready' | 'unavailable'>('loading')
  const failure = shallowRef<string | null>(null)
  const failureCode = shallowRef<string | null>(null)
  const active = shallowRef(false)
  const cancelled = shallowRef(false)
  let pending = false
  let queued = false
  let disposed = false
  let requestSequence = 0

  function reload(reset = true): void {
    if (disposed) return
    if (pending) {
      if (reset) {
        queued = true
        value.value = null
        phase.value = 'loading'
      }
      return
    }
    void execute(reset)
  }

  function retry(): void {
    if (disposed) return
    if (pending) {
      queued = false
      cancelled.value = true
      active.value = false
      cancelled.value = false
    }
    void execute(true)
  }

  async function execute(reset: boolean): Promise<void> {
    const sequence = ++requestSequence
    const identityKey = source.identityKey()
    pending = true
    failure.value = null
    failureCode.value = null
    if (reset) {
      value.value = null
      phase.value = 'loading'
    }
    active.value = true
    try {
      const result = await source.request()
      if (disposed || sequence !== requestSequence || queued || identityKey !== source.identityKey()) return
      value.value = result
      phase.value = result === source.unavailable ? 'unavailable' : 'ready'
    } catch (reason) {
      if (disposed || sequence !== requestSequence || queued || identityKey !== source.identityKey()) return
      value.value = null
      failure.value = errorMessage(reason, source.failureMessage)
      failureCode.value = ipcErrorCode(reason) ?? null
      phase.value = 'unavailable'
    } finally {
      if (sequence !== requestSequence) return
      pending = false
      if (queued && !disposed) {
        queued = false
        reload()
      } else if (!disposed && identityKey === source.identityKey()) active.value = false
    }
  }

  useBackgroundStatusTask({ kind: source.kind, active: () => active.value,
    subject: source.subject, identityKey: source.identityKey,
    failure: () => failure.value, failureCode: () => failureCode.value,
    cancelled: () => cancelled.value,
    retry: () => {
      const identityKey = source.identityKey()
      return { available: () => !disposed && identityKey === source.identityKey(),
        run: () => { if (!disposed && identityKey === source.identityKey()) retry() } }
    } })
  onScopeDispose(() => { disposed = true })
  return { value, phase, reload, retry }
}
