import { PR_DISPLAY_UNAVAILABLE } from '@/constants/pullRequestDashboard'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { defineComponent, h } from 'vue'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { PR_FACT_REFRESH_EVENT, usePullRequestFactRefresh } from '@/composables/usePullRequestFactRefresh'
import { PR_DASHBOARD_COPY } from '@/constants/pullRequestDashboard'
import { useMessagesStore } from '@/stores/messages'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { useToastStore } from '@/stores/toasts'
import { inboxPage, inboxRow } from '@/tests/support/pullRequestInboxFixtures'
import { customView, matchPreview } from '@/tests/support/savedPrViewFixtures'
import type { NormalizedPullRequest } from '@/types/generated/bindings'

const event = vi.hoisted(() => ({ listen: vi.fn(), callback: null as null | ((value: { payload: unknown }) => void) }))
const savedViewApi = vi.hoisted(() => ({ listSavedPrViewMatches: vi.fn(), previewSavedPrViewMatches: vi.fn() }))

vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
vi.mock('@tauri-apps/api/event', () => ({ listen: event.listen }))
vi.mock('@/api/savedPrViews', () => savedViewApi)

const accountId = 'account-1'
const secondAccountId = 'account-2'
const untouchedRepositoryId = '77'
const pullRequest: NormalizedPullRequest = {
  id: 'pr-1', providerRepositoryId: 'repo-untouched', remotePullRequestId: '1', number: 1,
  title: 'Fix checks', state: 'open', headOid: 'a'.repeat(40), fetchedAt: 1_700_000_000,
  baseOid: 'b'.repeat(40), author: 'octocat', labels: [], reviewDecision: null,
  providerUpdatedAt: 1_700_000_000,
  display: PR_DISPLAY_UNAVAILABLE,
}

const Host = defineComponent({
  setup() { usePullRequestFactRefresh(); return () => h('div') },
})

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  event.callback = null
  event.listen.mockImplementation((name: string, callback: (value: { payload: unknown }) => void) => {
    expect(name).toBe(PR_FACT_REFRESH_EVENT)
    event.callback = callback
    return Promise.resolve(() => {})
  })
  savedViewApi.listSavedPrViewMatches.mockResolvedValue({ rows: [], truncated: false })
  savedViewApi.previewSavedPrViewMatches.mockResolvedValue(matchPreview({ matched: 1 }))
})

describe('PR fact refresh completion', () => {
  it('resolves readiness when unmounted while listener registration is pending', async () => {
    let resolveListener!: (stop: () => void) => void
    let ready: Promise<void> | undefined
    const stop = vi.fn()
    event.listen.mockImplementation(() => new Promise(resolve => { resolveListener = resolve }))
    const host = mount(defineComponent({
      setup() { ready = usePullRequestFactRefresh(); return () => h('div') },
    }))
    let settled = false
    void ready?.then(() => { settled = true })

    host.unmount()
    resolveListener(stop)
    await flushPromises()

    expect(settled).toBe(true)
    expect(stop).toHaveBeenCalledTimes(1)
  })

  it('reloads a visible inbox row after GitLab change size is backfilled', async () => {
    const inbox = usePullRequestInboxStore()
    const row = inboxRow(1, { providerKind: 'gitLab', additions: null, deletions: null })
    inbox.pages.authored = inboxPage('authored', [row])
    const load = vi.spyOn(inbox, 'load').mockImplementation(async () => {
      inbox.pages.authored = inboxPage('authored', [{ ...row, additions: 12, deletions: 3 }])
    })
    const host = mount(Host)
    await flushPromises()
    expect(inbox.rows[0]?.additions).toBeNull()

    event.callback?.({ payload: { providerAccountId: accountId, outcome: 'succeeded' } })
    await flushPromises()

    expect(load).toHaveBeenCalledTimes(1)
    expect(inbox.rows[0]).toMatchObject({ additions: 12, deletions: 3 })
    host.unmount()
  })

  it('reloads a selected view from an untouched repository before the dashboard mounts', async () => {
    const dashboard = usePullRequestDashboardStore()
    const views = useSavedPrViewsStore()
    vi.spyOn(usePullRequestInboxStore(), 'load').mockResolvedValue(undefined)
    views.providerAccountId = accountId
    views.views = [customView({ filter: { assignee: 'octocat' } })]
    dashboard.setSavedView(accountId, views.views[0]!.filter)
    await flushPromises()
    expect(dashboard.items).toHaveLength(0)
    expect(dashboard.repository).toBeNull()
    const host = mount(Host)
    await flushPromises()
    savedViewApi.listSavedPrViewMatches.mockResolvedValue({
      rows: [{ pullRequest, repositoryRemoteId: untouchedRepositoryId, repositoryFullPath: 'team/untouched' }],
      truncated: false,
    })
    event.callback?.({ payload: { providerAccountId: accountId, outcome: 'succeeded' } })
    await flushPromises()
    expect(dashboard.items).toHaveLength(1)
    expect(dashboard.viewRows[0]?.repositoryRemoteId).toBe(untouchedRepositoryId)
    expect(views.matchCounts[views.views[0]!.id]?.matched).toBe(dashboard.items.length)
    host.unmount()
  })

  it('journals repeated refresh failures per account with the stable error code', async () => {
    const host = mount(Host)
    await flushPromises()
    event.callback?.({ payload: { providerAccountId: accountId, outcome: { syncFailed: { errorCode: 'provider_response' } } } })
    event.callback?.({ payload: { providerAccountId: accountId, outcome: { syncFailed: { errorCode: 'provider_response' } } } })
    await flushPromises()
    const failureSubject = JSON.stringify([accountId, 'syncFailed', 'provider_response'])
    expect(useMessagesStore().items).toMatchObject([{ key: `pr-fact-refresh-error:${failureSubject}`,
      identity: { kind: 'pr-fact-refresh', subject: failureSubject },
      failure: { kind: 'pr-fact-refresh', code: 'provider_response' },
      source: PR_DASHBOARD_COPY.heading, severity: 'error', text: PR_DASHBOARD_COPY.syncError, count: 2 }])
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useToastStore().items).toHaveLength(0)
    host.unmount()
  })

  it('keeps distinct passive failures for the same account without a toast', async () => {
    const host = mount(Host)
    await flushPromises()
    event.callback?.({ payload: { providerAccountId: accountId, outcome: { syncFailed: { errorCode: 'provider_response' } } } })
    event.callback?.({ payload: { providerAccountId: accountId, outcome: { syncFailed: { errorCode: 'transport' } } } })
    event.callback?.({ payload: { providerAccountId: accountId, outcome: 'targetListingFailed' } })
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(3)
    expect(useMessagesStore().items.map(message => message.failure?.code)).toEqual(['provider_response', 'transport', undefined])
    expect(useToastStore().items).toHaveLength(0)
    host.unmount()
  })

  it('journals target-listing failures separately for each account', async () => {
    const host = mount(Host)
    await flushPromises()
    event.callback?.({ payload: { providerAccountId: accountId, outcome: 'targetListingFailed' } })
    event.callback?.({ payload: { providerAccountId: secondAccountId, outcome: 'targetListingFailed' } })
    await flushPromises()
    expect(useMessagesStore().items.map(message => message.identity.subject)).toEqual([
      JSON.stringify([accountId, 'targetListingFailed', null]),
      JSON.stringify([secondAccountId, 'targetListingFailed', null]),
    ])
    expect(useToastStore().items).toHaveLength(0)
    host.unmount()
  })

  it('journals listener registration failures', async () => {
    event.listen.mockRejectedValue(new Error('listener unavailable'))
    const host = mount(Host)
    await flushPromises()
    const failureSubject = JSON.stringify(['listener', 'listener', null])
    expect(useMessagesStore().items).toMatchObject([{ key: `pr-fact-refresh-error:${failureSubject}`,
      identity: { kind: 'pr-fact-refresh', subject: failureSubject },
      severity: 'error', text: PR_DASHBOARD_COPY.syncError }])
    expect(useToastStore().items).toHaveLength(0)
    host.unmount()
  })

  it('dismisses a successful account refresh without clearing a failed sibling', async () => {
    const host = mount(Host)
    await flushPromises()
    event.callback?.({ payload: { providerAccountId: accountId, outcome: 'targetListingFailed' } })
    event.callback?.({ payload: { providerAccountId: accountId, outcome: { syncFailed: { errorCode: 'transport' } } } })
    event.callback?.({ payload: { providerAccountId: secondAccountId, outcome: 'targetListingFailed' } })
    expect(useMessagesStore().items).toHaveLength(3)

    event.callback?.({ payload: { providerAccountId: accountId, outcome: 'succeeded' } })
    await flushPromises()

    const refreshMessages = useMessagesStore().items.filter(item => item.identity.kind === 'pr-fact-refresh')
    expect(refreshMessages).toHaveLength(1)
    expect(refreshMessages[0]?.identity).toEqual({ kind: 'pr-fact-refresh',
      subject: JSON.stringify([secondAccountId, 'targetListingFailed', null]) })
    host.unmount()
  })
})
