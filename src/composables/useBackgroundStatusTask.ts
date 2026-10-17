import { onScopeDispose, shallowRef } from 'vue'

import type { BackgroundTaskKind } from '@/constants/backgroundTasks'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundStatusSource } from '@/stores/backgroundTasks'
import { errorMessage, ipcErrorCode, isJobSuperseded } from '@/utils/ipcError'

export function useBackgroundStatusTask(source: BackgroundStatusSource): void {
  onScopeDispose(useBackgroundTasksStore().observeStatus(source))
}

export const useStoreStatusTask = useBackgroundStatusTask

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
    cancelled.value = false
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
      if (isJobSuperseded(reason)) { cancelled.value = true; return }
      value.value = null
      failure.value = errorMessage(reason, source.failureMessage)
      failureCode.value = ipcErrorCode(reason) ?? null
      phase.value = 'unavailable'
    } finally {
      if (sequence === requestSequence) {
        pending = false
        if (queued && !disposed) {
          queued = false
          reload()
        } else if (!disposed && identityKey === source.identityKey()) active.value = false
      }
    }
  }

  useStoreStatusTask({ kind: source.kind, active: () => active.value,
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
