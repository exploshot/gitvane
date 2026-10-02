import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { onBeforeUnmount, onMounted } from 'vue'

import { PR_DASHBOARD_COPY } from '@/constants/pullRequestDashboard'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useToastStore } from '@/stores/toasts'

export const PR_FACT_REFRESH_EVENT = 'pr-facts-refreshed'
const PR_FACT_REFRESH_ERROR_TOAST_KEY = 'pr-fact-refresh-error'

export interface PrFactRefreshEvent {
  providerAccountId: string
  outcome: 'succeeded' | { syncFailed: { errorCode: string | null } } | 'targetListingFailed'
}

export function isPrFactRefreshEvent(value: unknown): value is PrFactRefreshEvent {
  if (typeof value !== 'object' || value === null) return false
  const event = value as Record<string, unknown>
  const outcome = event.outcome
  const syncFailed = typeof outcome === 'object' && outcome !== null
    ? (outcome as Record<string, unknown>).syncFailed
    : null
  const hasSyncErrorCode = typeof syncFailed === 'object' && syncFailed !== null
    && (syncFailed as Record<string, unknown>).errorCode !== undefined
    && ((syncFailed as Record<string, unknown>).errorCode === null
      || typeof (syncFailed as Record<string, unknown>).errorCode === 'string')
  return typeof event.providerAccountId === 'string' && event.providerAccountId.length > 0
    && (outcome === 'succeeded' || outcome === 'targetListingFailed' || hasSyncErrorCode)
}

export function usePullRequestFactRefresh(): Promise<void> {
  const dashboard = usePullRequestDashboardStore()
  const inbox = usePullRequestInboxStore()
  const views = useSavedPrViewsStore()
  const toasts = useToastStore()
  let alive = true
  let unlisten: (() => void) | undefined
  let listenerReady!: () => void
  const ready = new Promise<void>(resolve => { listenerReady = resolve })

  onMounted(() => {
    if (!isTauri()) { listenerReady(); return }
    void listen<unknown>(PR_FACT_REFRESH_EVENT, event => {
      if (!alive || !isPrFactRefreshEvent(event.payload)) return
      if (event.payload.outcome !== 'succeeded') {
        toasts.show({ key: PR_FACT_REFRESH_ERROR_TOAST_KEY, kind: 'error', message: PR_DASHBOARD_COPY.syncError })
      }
      if (event.payload.outcome === 'succeeded') void inbox.load()
      if (views.providerAccountId === event.payload.providerAccountId) void views.refreshMatchCounts()
      if (dashboard.activeView?.accountId === event.payload.providerAccountId || dashboard.repository !== null) {
        void dashboard.reload()
      }
    }).then(stop => {
      if (!alive) { stop(); listenerReady(); return }
      unlisten = stop
      listenerReady()
    }).catch(() => {
      if (alive) toasts.show({ key: PR_FACT_REFRESH_ERROR_TOAST_KEY, kind: 'error', message: PR_DASHBOARD_COPY.syncError })
      listenerReady()
    })
  })

  onBeforeUnmount(() => { alive = false; unlisten?.() })
  return ready
}
