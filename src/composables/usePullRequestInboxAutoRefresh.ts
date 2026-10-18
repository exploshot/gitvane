import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { onBeforeUnmount, onMounted, watch } from 'vue'

import { isPrInboxChangedEvent, pollPullRequestInbox, PR_INBOX_CHANGED_EVENT } from '@/api/pullRequestInbox'
import { PR_INBOX_COPY, PR_INBOX_POLL } from '@/constants/pullRequestInbox'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import type { PrInboxChangedRepository } from '@/types/generated/bindings'

function pollDelayMs(nextPollAfterSeconds: number): number {
  return Math.max(nextPollAfterSeconds * MILLISECONDS_PER_SECOND, PR_INBOX_POLL.floorMs)
}

export function usePullRequestInboxAutoRefresh(): void {
  const store = usePullRequestInboxStore()
  const dashboard = usePullRequestDashboardStore()
  const views = useSavedPrViewsStore()
  let alive = false
  let timer: ReturnType<typeof setTimeout> | undefined
  let unlisten: (() => void) | undefined
  let reloadPromise: Promise<void> | undefined
  let reloadAgain = false
  const pendingRepositories = new Set<string>()
  const pollEventKeys = new Set<string>()
  let pendingOutcomeKey: string | undefined

  function visible(): boolean { return document.visibilityState !== 'hidden' }
  function clearTimer(): void { if (timer !== undefined) { clearTimeout(timer); timer = undefined } }
  function changeKey(connectionIds: string[], repositories: PrInboxChangedRepository[]): string {
    return JSON.stringify([repositories.length === 0 ? connectionIds.slice().sort() : [],
      repositories.map(repository => JSON.stringify([repository.connectionId, repository.remoteId])).sort()])
  }
  function reloadChangedCache(changedRepositories: PrInboxChangedRepository[]): Promise<void> {
    for (const repository of changedRepositories) {
      pendingRepositories.add(JSON.stringify([repository.connectionId, repository.remoteId]))
    }
    if (reloadPromise !== undefined) {
      reloadAgain = true
      return reloadPromise
    }
    const reload = (async (): Promise<void> => {
      do {
        reloadAgain = false
        const repository = dashboard.activeView === null ? dashboard.repository : null
        const changed = repository !== null
          && pendingRepositories.has(JSON.stringify([repository.connectionId, repository.remoteId]))
        pendingRepositories.clear()
        const updates = [store.load()]
        if (views.providerAccountId !== null) updates.push(views.refreshMatchCounts())
        if (dashboard.activeView !== null || dashboard.repository !== null) updates.push(dashboard.reload())
        const settled = await Promise.allSettled(updates)
        const failed = settled.find((result) => result.status === 'rejected')
        if (failed?.status === 'rejected' && (!reloadAgain || !alive)) throw failed.reason
        const currentRepository = dashboard.repository
        if (repository !== null && currentRepository !== null
          && currentRepository.connectionId === repository.connectionId
          && currentRepository.remoteId === repository.remoteId && dashboard.activeView === null
          && dashboard.loadState === 'ready' && changed) {
          void dashboard.triggerRefresh()
        }
      } while (reloadAgain && alive)
    })()
    reloadPromise = reload
    void reload.then(
      () => { if (reloadPromise === reload) reloadPromise = undefined },
      () => { if (reloadPromise === reload) reloadPromise = undefined },
    )
    return reload
  }
  function schedule(): void {
    clearTimer()
    if (!alive || !visible() || store.polling) return
    timer = setTimeout(() => { void poll() }, Math.max(store.nextPollAt - Date.now(), PR_INBOX_POLL.minimumDelayMs))
  }

  async function poll(): Promise<void> {
    // see NGG-336
    timer = undefined
    if (!alive || !visible() || store.polling) return
    store.polling = true
    pollEventKeys.clear()
    pendingOutcomeKey = undefined
    const startedAt = Date.now()
    let delayMs: number = PR_INBOX_POLL.backoffMs
    try {
      const outcome = await pollPullRequestInbox()
      delayMs = pollDelayMs(outcome.nextPollAfterSeconds)
      store.pollIntervalMs = delayMs
      for (const interval of outcome.accountPollIntervals) {
        dashboard.setProviderPollIntervalMs(interval.connectionId, pollDelayMs(interval.seconds))
      }
      if (alive && outcome.changed) {
        const key = changeKey(outcome.changedConnectionIds, outcome.changedRepositories)
        if (!pollEventKeys.has(key)) {
          pollEventKeys.add(key)
          pendingOutcomeKey = key
          await reloadChangedCache(outcome.changedRepositories)
        }
      } else if (alive) {
        await store.refreshPolledAccountStatuses()
      }
    } catch {
      if (alive) store.error = PR_INBOX_COPY.pollFailed
    } finally {
      store.nextPollAt = startedAt + delayMs
      store.polling = false
    }
  }

  watch(() => [store.polling, store.nextPollAt], schedule, { flush: 'sync' })

  function onVisibility(): void {
    if (visible()) schedule()
    else clearTimer()
  }

  onMounted(() => {
    alive = true
    if (isTauri()) {
      void listen<unknown>(PR_INBOX_CHANGED_EVENT, (event) => {
        if (!alive) return
        if (!isPrInboxChangedEvent(event.payload)) { store.error = PR_INBOX_COPY.invalidPayload; return }
        const key = changeKey(event.payload.connectionIds, event.payload.repositories)
        if (store.polling) {
          if (pollEventKeys.has(key)) {
            if (pendingOutcomeKey === key) pendingOutcomeKey = undefined
            return
          }
          pollEventKeys.add(key)
        } else if (pendingOutcomeKey === key) {
          pendingOutcomeKey = undefined
          return
        }
        void reloadChangedCache(event.payload.repositories).catch(() => {
          if (alive) store.error = PR_INBOX_COPY.pollFailed
        })
      }).then((stop) => {
        if (!alive) { stop(); return }
        unlisten = stop
      }).catch(() => {
        if (alive) store.error = PR_INBOX_COPY.eventsUnavailable
      })
    }
    document.addEventListener('visibilitychange', onVisibility)
    schedule()
  })

  onBeforeUnmount(() => {
    alive = false
    clearTimer()
    unlisten?.()
    document.removeEventListener('visibilitychange', onVisibility)
  })
}
