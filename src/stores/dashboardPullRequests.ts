import { defineStore } from 'pinia'

import { listPullRequestInbox, sweepPullRequestInbox } from '@/api/pullRequestInbox'
import { DASHBOARD_PR_COPY, DASHBOARD_PR_FILTER, DASHBOARD_PR_LIMIT } from '@/constants/dashboardPullRequests'
import { errorMessage } from '@/utils/ipcError'
import type { PrInboxBucket, PrInboxPage } from '@/types/generated/bindings'

interface DashboardPullRequestsState {
  pages: Record<PrInboxBucket, PrInboxPage | null>
  loading: boolean
  syncing: boolean
  error: string | null
  syncError: string | null
  eventError: string | null
  generation: number
  accountKey: string | null
  initialRefreshKey: string | null
}

export const useDashboardPullRequestsStore = defineStore('dashboardPullRequests', {
  state: (): DashboardPullRequestsState => ({
    pages: { authored: null, reviewRequested: null },
    loading: false,
    syncing: false,
    error: null,
    syncError: null,
    eventError: null,
    generation: 0,
    accountKey: null,
    initialRefreshKey: null,
  }),
  actions: {
    async load(): Promise<void> {
      const generation = ++this.generation
      this.loading = true
      try {
        const [reviewRequested, authored] = await Promise.all([
          listPullRequestInbox({ bucket: 'reviewRequested', filter: DASHBOARD_PR_FILTER, limit: DASHBOARD_PR_LIMIT }),
          listPullRequestInbox({ bucket: 'authored', filter: DASHBOARD_PR_FILTER, limit: DASHBOARD_PR_LIMIT }),
        ])
        if (generation !== this.generation) return
        this.pages = { reviewRequested, authored }
        this.error = null
      } catch (reason: unknown) {
        if (generation === this.generation) this.error = errorMessage(reason, DASHBOARD_PR_COPY.unavailable)
      } finally {
        if (generation === this.generation) this.loading = false
      }
    },
    async initialize(accountKey: string): Promise<void> {
      if (this.accountKey !== accountKey) {
        this.generation += 1
        this.pages = { authored: null, reviewRequested: null }
        this.error = null
        this.syncError = null
        this.accountKey = accountKey
      }
      await this.load()
      if (this.accountKey !== accountKey) return
      const statuses = Object.values(this.pages).flatMap(page => page?.accounts ?? [])
      const needsInitialRefresh = statuses.length === 0 || statuses.some(account => account.lastCompleteAt === null && account.state.kind !== 'reconnectRequired')
      if (this.error === null && needsInitialRefresh && this.initialRefreshKey !== accountKey) {
        if (await this.refresh() && this.accountKey === accountKey) this.initialRefreshKey = accountKey
      }
    },
    async refresh(): Promise<boolean> {
      if (this.syncing) return false
      const accountKey = this.accountKey
      this.syncing = true
      this.syncError = null
      let swept = false
      try {
        await sweepPullRequestInbox()
        swept = true
      } catch (reason: unknown) {
        if (this.accountKey === accountKey) this.syncError = errorMessage(reason, DASHBOARD_PR_COPY.refreshFailed)
      } finally {
        this.syncing = false
      }
      await this.load()
      return swept && this.accountKey === accountKey
    },
  },
})
