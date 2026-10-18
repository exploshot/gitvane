import { isTauri } from '@tauri-apps/api/core'
import { listen } from '@tauri-apps/api/event'
import { onBeforeUnmount, onMounted } from 'vue'

import { PR_DASHBOARD_COPY } from '@/constants/pullRequestDashboard'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useMessagesStore } from '@/stores/messages'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'

export const PR_FACT_REFRESH_EVENT = 'pr-facts-refreshed'
const PR_FACT_REFRESH_ERROR_KEY = 'pr-fact-refresh-error'
const PR_FACT_REFRESH_LISTENER_SUBJECT = 'listener'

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
  const messages = useMessagesStore()
  const reportFailure = (subject: string, outcome: 'syncFailed' | 'targetListingFailed' | 'listener', errorCode?: string): void => {
    const failureSubject = JSON.stringify([subject, outcome, errorCode ?? null])
    messages.add({ key: `${PR_FACT_REFRESH_ERROR_KEY}:${failureSubject}`,
      identity: { kind: 'pr-fact-refresh', subject: failureSubject },
      failure: { kind: 'pr-fact-refresh', code: errorCode,
        provider: outcome === 'listener' ? undefined : subject },
      severity: 'error', source: PR_DASHBOARD_COPY.heading, text: PR_DASHBOARD_COPY.syncError }, { toast: false })
  }
  let alive = true
  let unlisten: (() => void) | undefined
  let listenerReady!: () => void
  const ready = new Promise<void>(resolve => { listenerReady = resolve })

  onMounted(() => {
    if (!isTauri()) { listenerReady(); return }
    void listen<unknown>(PR_FACT_REFRESH_EVENT, event => {
      if (!alive || !isPrFactRefreshEvent(event.payload)) return
      if (event.payload.outcome !== 'succeeded') {
        const errorCode = typeof event.payload.outcome === 'object'
          ? event.payload.outcome.syncFailed.errorCode ?? undefined : undefined
        reportFailure(event.payload.providerAccountId,
          typeof event.payload.outcome === 'object' ? 'syncFailed' : 'targetListingFailed', errorCode)
      }
      if (event.payload.outcome === 'succeeded') {
        for (const item of messages.items) {
          if (item.identity.kind === 'pr-fact-refresh'
            && item.failure?.provider === event.payload.providerAccountId) messages.dismiss(item.id)
        }
        void inbox.load()
      }
      if (views.providerAccountId === event.payload.providerAccountId) void views.refreshMatchCounts()
      if (dashboard.activeView?.accountId === event.payload.providerAccountId || dashboard.repository !== null) {
        void dashboard.reload()
      }
    }).then(stop => {
      if (!alive) { stop(); listenerReady(); return }
      unlisten = stop
      messages.dismissKey(`${PR_FACT_REFRESH_ERROR_KEY}:${JSON.stringify([PR_FACT_REFRESH_LISTENER_SUBJECT, 'listener', null])}`)
      listenerReady()
    }).catch(() => {
      if (alive) reportFailure(PR_FACT_REFRESH_LISTENER_SUBJECT, 'listener')
      listenerReady()
    })
  })

  onBeforeUnmount(() => { alive = false; unlisten?.() })
  return ready
}
