import { onScopeDispose, watch } from 'vue'

import { CREDENTIAL_STORE_COPY } from '@/constants/credentialStore'
import {
  REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT, REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS,
  REPOSITORY_PROVIDER_LEASE_RETRY_MS, REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER,
} from '@/constants/savedPrViews'
import { useBackgroundTasksStore, type BackgroundTaskId } from '@/stores/backgroundTasks'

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

  function stop(): void {
    if (timer !== null) clearTimeout(timer)
    timer = null
    if (task !== null) tasks.abandon(task)
    task = null
    attempt = 0
  }
  function schedule(): void {
    timer = setTimeout(() => {
      timer = null
      void Promise.resolve(reload()).finally(() => {
        if (!busy()) return
        attempt += 1
        schedule()
      })
    }, credentialBusyRetryDelayMs(attempt))
  }
  const unwatch = watch(busy, active => {
    stop()
    if (!active) return
    task = tasks.begin({ kind: 'component-progress', phase: 'queued', repoPath: null,
      subject: CREDENTIAL_STORE_COPY.busy, identityKey })
    tasks.reveal(task)
    schedule()
  }, { immediate: true })
  onScopeDispose(() => { unwatch(); stop() })
}
