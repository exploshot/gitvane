import { onScopeDispose, watch } from 'vue'

import { CREDENTIAL_BUSY_RETRY_MAX_ATTEMPTS, CREDENTIAL_STORE_COPY } from '@/constants/credentialStore'
import {
  REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT, REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS,
  REPOSITORY_PROVIDER_LEASE_RETRY_MS, REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER,
} from '@/constants/savedPrViews'
import { useBackgroundTasksStore, type BackgroundTaskId } from '@/stores/backgroundTasks'
import { errorMessage, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'

export function credentialBusyRetryDelayMs(attempt: number): number {
  return Math.min(REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS,
    REPOSITORY_PROVIDER_LEASE_RETRY_MS * REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER
      ** Math.min(attempt, REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT))
}

export function useCredentialBusyRetry(busy: () => boolean, reload: () => void | Promise<void>,
  identityKey: string): void {
  const tasks = useBackgroundTasksStore()
  let task: BackgroundTaskId | null = null
  let timer: ReturnType<typeof setTimeout> | null = null
  let attempt = 0
  let inFlight = false
  let disposed = false

  function clearTimer(): void {
    if (timer !== null) clearTimeout(timer)
    timer = null
  }
  function stop(): void {
    clearTimer()
    if (task !== null) tasks.abandon(task)
    task = null
    attempt = 0
  }
  function giveUp(message: string): void {
    clearTimer()
    const current = task
    task = null
    attempt = 0
    if (current !== null) tasks.fail(current, message, null, true, undefined, true)
  }
  function schedule(): void {
    if (disposed || inFlight || timer !== null) return
    timer = setTimeout(() => { void run() }, credentialBusyRetryDelayMs(attempt))
  }
  async function run(): Promise<void> {
    timer = null
    inFlight = true
    let failure: string | null = null
    try {
      await reload()
    } catch (reason: unknown) {
      if (!isNonFailureOperation(reason) && !isTransientBusy(reason)) {
        failure = errorMessage(reason, CREDENTIAL_STORE_COPY.busyExhausted)
      }
    } finally {
      inFlight = false
    }
    if (disposed || task === null || !busy()) return
    if (failure !== null) { giveUp(failure); return }
    attempt += 1
    if (attempt >= CREDENTIAL_BUSY_RETRY_MAX_ATTEMPTS) { giveUp(CREDENTIAL_STORE_COPY.busyExhausted); return }
    schedule()
  }
  const unwatch = watch(busy, active => {
    stop()
    if (!active) return
    task = tasks.begin({ kind: 'component-progress', phase: 'queued', repoPath: null,
      subject: CREDENTIAL_STORE_COPY.busy, identityKey })
    tasks.reveal(task)
    schedule()
  }, { immediate: true })
  onScopeDispose(() => { disposed = true; unwatch(); stop() })
}
