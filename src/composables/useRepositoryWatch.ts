import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { watch } from 'vue'
import type { Ref } from 'vue'

import { errorMessage, ipcErrorCode } from '@/utils/ipcError'
import { commands } from '@/api/ipcCommands'
import { REPOSITORY_REFRESH, REPOSITORY_UNAVAILABLE_ERROR_CODES, REPOSITORY_UNAVAILABLE_REASON_COPY, REPOSITORY_WATCH_COPY, repositoryPollingMessage } from '@/constants/repositoryRefresh'
import { isRepositoryChangeCode } from '@/utils/transientErrors'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useSettingsStore } from '@/stores/settings'
import type { RepositoryWatchStatus } from '@/stores/repository'
import type { TabId } from '@/stores/workspace'

const EVENT_NAME = 'repository-invalidated'
interface Subscription { subscription: number; repoPath: string; generation: number; watchedDirectories: number }
type UnavailableReason = keyof typeof REPOSITORY_UNAVAILABLE_REASON_COPY
interface Invalidation { subscription: number; repoPath: string; generation: number; sequence: number; error: string | null; unavailableReason?: UnavailableReason | null }

function unsigned(value: unknown): value is number { return typeof value === 'number' && Number.isInteger(value) && value >= 0 && value <= 0xffff_ffff }
function subscription(value: unknown): value is Subscription {
  return typeof value === 'object' && value !== null && 'subscription' in value && unsigned(value.subscription)
    && 'repoPath' in value && typeof value.repoPath === 'string' && 'generation' in value && unsigned(value.generation)
    && 'watchedDirectories' in value && unsigned(value.watchedDirectories)
}
function invalidation(value: unknown): value is Invalidation {
  return typeof value === 'object' && value !== null && 'subscription' in value && unsigned(value.subscription)
    && 'repoPath' in value && typeof value.repoPath === 'string' && 'generation' in value && unsigned(value.generation)
    && 'sequence' in value && unsigned(value.sequence) && 'error' in value && (value.error === null || typeof value.error === 'string')
    && (!('unavailableReason' in value) || value.unavailableReason === null
      || (typeof value.unavailableReason === 'string'
        && Object.hasOwn(REPOSITORY_UNAVAILABLE_REASON_COPY, value.unavailableReason)))
}

// NGG-240
export function useRepositoryWatch(tabId: TabId, repoPath: Ref<string | null>, revision: Ref<number>, onInvalidation: () => void) {
  const store = useRepositoryStore()
  const settings = useSettingsStore()
  let active = true
  let epoch = 0
  let current: Subscription | null = null
  let lastSequence = 0
  let stopListening: (() => void) | undefined
  let reportedFallback = false
  let reportedPath = repoPath.value
  let invalidationTimer: ReturnType<typeof setTimeout> | undefined
  let retryTimer: ReturnType<typeof setTimeout> | undefined
  let retryDelay: number = REPOSITORY_REFRESH.watchRetryInitialMs

  function setStatus(status: RepositoryWatchStatus): void {
    store.setTabWatchStatus(tabId, status)
  }

  function pollingMessage(): string {
    return repositoryPollingMessage(settings.settings.performance.refreshIntervalMs)
  }

  function unavailable(reason: unknown): void {
    const detail = typeof reason === 'object' && reason !== null && 'message' in reason && typeof reason.message === 'string'
      ? reason.message : errorMessage(reason, String(reason))
    setStatus({ kind: 'polling', message: `${pollingMessage()} ${detail}` })
    reportFallbackOnce(detail)
  }

  function reportFallbackOnce(detail: string): void {
    if (reportedFallback) return
    reportedFallback = true
    useBackgroundTasksStore().warn({ kind: 'component-progress', repoPath: repoPath.value,
      subject: REPOSITORY_WATCH_COPY.subject, identityKey: tabId, detail }, pollingMessage())
  }

  function markRepositoryUnavailable(reason: UnavailableReason | null = null, detail: string | null = null): void {
    const message = detail ?? (reason === null ? REPOSITORY_WATCH_COPY.unavailable : REPOSITORY_UNAVAILABLE_REASON_COPY[reason])
    const tab = store.resolveTab(tabId)
    if (tab !== null) {
      tab.state.refreshError = { code: 'repository_path_unavailable', message }
      tab.state.refreshState = 'error'
    }
    unavailable(new Error(message))
  }

  async function remove(value: Subscription | null, requestEpoch: number): Promise<void> {
    if (value === null) return
    try {
      const result = await commands.unwatchRepository(value.subscription, tabId)
      if (result.status === 'error' && active && requestEpoch === epoch) unavailable(result.error)
    } catch (reason: unknown) {
      if (active && requestEpoch === epoch) unavailable(reason)
    }
  }

  function retry(): void {
    if (retryTimer !== undefined) clearTimeout(retryTimer)
    retryTimer = setTimeout(() => {
      retryTimer = undefined
      void restart(true)
    }, retryDelay)
    retryDelay = Math.min(REPOSITORY_REFRESH.watchRetryMaxMs,
      retryDelay * REPOSITORY_REFRESH.watchRetryMultiplier)
  }

  async function restart(retrying = false): Promise<void> {
    if (invalidationTimer !== undefined) clearTimeout(invalidationTimer)
    invalidationTimer = undefined
    if (retryTimer !== undefined) clearTimeout(retryTimer)
    retryTimer = undefined
    if (!retrying) retryDelay = REPOSITORY_REFRESH.watchRetryInitialMs
    const requestEpoch = ++epoch
    const previous = current
    current = null
    lastSequence = 0
    await remove(previous, requestEpoch)
    if (!active || requestEpoch !== epoch || repoPath.value === null || stopListening === undefined) return
    const tab = store.resolveTab(tabId)
    if (tab !== null && (tab.state.loadState === 'error' && tab.state.error !== null
      && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(tab.state.error.code)
      || tab.state.refreshError !== null && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(tab.state.refreshError.code))) return
    const path = repoPath.value
    const generation = revision.value
    setStatus({ kind: 'starting', message: REPOSITORY_WATCH_COPY.starting })
    try {
      const result = await commands.watchRepository(path, generation, tabId)
      if (result.status === 'error') {
        if (active && requestEpoch === epoch) {
          if (isRepositoryChangeCode(result.error.code)) retry()
          else if (REPOSITORY_UNAVAILABLE_ERROR_CODES.has(result.error.code)) markRepositoryUnavailable(null, result.error.message)
          else unavailable(result.error)
        }
        return
      }
      if (!subscription(result.data)) throw new Error(REPOSITORY_WATCH_COPY.invalidSubscription)
      if (!active || requestEpoch !== epoch || path !== repoPath.value || generation !== revision.value) {
        await remove(result.data, requestEpoch)
        return
      }
      if (result.data.repoPath !== path || result.data.generation !== generation) {
        await remove(result.data, requestEpoch)
        throw new Error(REPOSITORY_WATCH_COPY.mismatchedSubscription)
      }
      current = result.data
      retryDelay = REPOSITORY_REFRESH.watchRetryInitialMs
      setStatus({ kind: 'active', message: REPOSITORY_WATCH_COPY.active })
    } catch (reason: unknown) {
      if (active && requestEpoch === epoch) {
        if (isRepositoryChangeCode(ipcErrorCode(reason))) retry()
        else unavailable(reason)
      }
    }
  }

  function start(): void {
    if (!isTauri()) {
      setStatus({ kind: 'polling', message: pollingMessage() })
      return
    }
    void listen<unknown>(EVENT_NAME, event => {
      if (!invalidation(event.payload)) { unavailable(new Error(REPOSITORY_WATCH_COPY.invalidEvent)); return }
      const value = event.payload
      if (!active || current === null || value.subscription !== current.subscription
        || value.repoPath !== repoPath.value || value.generation !== revision.value || value.sequence <= lastSequence) return
      lastSequence = value.sequence
      if (value.unavailableReason !== undefined && value.unavailableReason !== null) {
        markRepositoryUnavailable(value.unavailableReason)
        return
      }
      if (value.error !== null) {
        unavailable(new Error(value.error))
        onInvalidation()
        return
      }
      if (invalidationTimer !== undefined) clearTimeout(invalidationTimer)
      invalidationTimer = setTimeout(() => {
        invalidationTimer = undefined
        if (active && current?.subscription === value.subscription
          && repoPath.value === value.repoPath && revision.value === value.generation) onInvalidation()
      }, REPOSITORY_REFRESH.refBurstSettleMs)
    }).then(unlisten => {
      if (!active) { unlisten(); return }
      stopListening = unlisten
      void restart()
    }).catch((reason: unknown) => { if (active) unavailable(reason) })
  }

  const stopWatchingInputs = watch([repoPath, revision], ([path]) => {
    if (path !== reportedPath) {
      reportedPath = path
      reportedFallback = false
    }
    void restart()
  })

  function stop(): void {
    if (invalidationTimer !== undefined) clearTimeout(invalidationTimer)
    invalidationTimer = undefined
    if (retryTimer !== undefined) clearTimeout(retryTimer)
    retryTimer = undefined
    active = false
    epoch += 1
    stopWatchingInputs()
    stopListening?.()
    stopListening = undefined
    const previous = current
    current = null
    void remove(previous, epoch)
    setStatus({ kind: 'idle', message: '' })
  }

  start()

  return { rebuild: restart, stop }
}
