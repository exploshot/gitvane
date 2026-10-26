import { useMessagesStore } from '@/stores/messages'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcDashboardConnections from '@/components/organisms/GcDashboardConnections.vue'
import dashboardConnectionsSource from '@/components/organisms/GcDashboardConnections.vue?raw'
import { DASHBOARD_PR_COPY, DASHBOARD_PR_EVENT_ERROR_KEY } from '@/constants/dashboardPullRequests'
import { DASHBOARD_CARD_ROW_LIMIT } from '@/constants/dashboard'
import { useProvidersStore } from '@/stores/providers'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useShellStore } from '@/stores/shell'
import { inboxAccountStatus, inboxPage, inboxRow } from '@/tests/support/pullRequestInboxFixtures'
import type { ProviderAccountView } from '@/types/generated/bindings'

const event = vi.hoisted(() => ({ listen: vi.fn(), callback: null as null | ((value: { payload: unknown }) => void) }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
vi.mock('@tauri-apps/api/event', () => ({ listen: event.listen }))

enableAutoUnmount(afterEach)
afterEach(() => vi.restoreAllMocks())
beforeEach(() => {
  event.callback = null
  event.listen.mockImplementation(async (_name: string, callback: (value: { payload: unknown }) => void) => {
    event.callback = callback
    return () => {}
  })
})

const account: ProviderAccountView = {
  connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'octocat',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1',
}
const second: ProviderAccountView = { ...account, connectionId: 'gitlab|account-2', kind: 'gitLab', accountId: '2', login: 'reviewer', providerAccountId: 'provider_account:2' }

function mountConnections() {
  const pinia = createPinia()
  const providers = useProvidersStore(pinia)
  providers.accounts = [account, second]
  const inbox = usePullRequestInboxStore(pinia)
  vi.spyOn(inbox, 'initializeDashboard').mockResolvedValue()
  const open = vi.spyOn(inbox, 'openRow').mockImplementation(() => undefined)
  const shell = useShellStore(pinia)
  const wrapper = mount(GcDashboardConnections, { global: { plugins: [pinia] } })
  return { wrapper, store: inbox, inbox, open, shell, providers }
}

describe('GcDashboardConnections', () => {
  it('caps each bucket and keeps the view-all action after complete rows', async () => {
    const { wrapper, store } = mountConnections()
    const sourceRows = Array.from({ length: DASHBOARD_CARD_ROW_LIMIT + 1 }, (_, index) => inboxRow(index + 1))
    expect(sourceRows.length).toBeGreaterThan(DASHBOARD_CARD_ROW_LIMIT)
    store.dashboardPages = {
      reviewRequested: inboxPage('reviewRequested', sourceRows),
      authored: inboxPage('authored', sourceRows),
    }
    await wrapper.vm.$nextTick()
    const buckets = wrapper.findAll('[data-pr-bucket]')
    expect(buckets).toHaveLength(2)
    for (const bucket of buckets) {
      const rows = bucket.findAll('[data-ui="dashboard-pr.row"]')
      expect(rows.length).toBeGreaterThan(0)
      expect(rows).toHaveLength(DASHBOARD_CARD_ROW_LIMIT)
      expect(bucket.find('[role="region"]').exists()).toBe(false)
    }
    expect(wrapper.get('.dashboard-pr-footer').text()).toBe(DASHBOARD_PR_COPY.viewAll)
  })

  it('reloads dashboard status after restoration with unchanged connected accounts', async () => {
    const { store, providers } = mountConnections()
    providers.accounts = []
    await flushPromises()
    const initialize = vi.mocked(store.initializeDashboard)
    const priorCalls = initialize.mock.calls.length
    expect(priorCalls).toBeGreaterThan(0)
    providers.accountRestorationRevision += 1
    await flushPromises()
    expect(initialize).toHaveBeenCalledTimes(priorCalls + 1)
    expect(initialize.mock.lastCall?.[0]).toBe('[]')
    expect(providers.accounts).toHaveLength(0)
  })

  it('keeps unknown results distinct from a completed empty inbox', async () => {
    const { wrapper, store } = mountConnections()
    const buckets = wrapper.findAll('[data-pr-bucket]')
    expect(buckets.length).toBeGreaterThan(0)
    expect(buckets).toHaveLength(2)
    expect(wrapper.text()).not.toContain(DASHBOARD_PR_COPY.empty.authored)
    store.dashboardPages.authored = inboxPage('authored', [], [inboxAccountStatus({ state: { kind: 'complete' }, lastCompleteAt: 1 })])
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-pr-bucket="authored"]').text()).toContain(DASHBOARD_PR_COPY.empty.authored)
  })

  it('wraps the pull request meta row instead of truncating it in a narrow window', async () => {
    const { wrapper, store } = mountConnections()
    store.dashboardPages = { reviewRequested: inboxPage('reviewRequested', [inboxRow(1)]), authored: inboxPage('authored', [inboxRow(2)]) }
    await wrapper.vm.$nextTick()
    const metaRows = wrapper.findAll('.dashboard-pr-meta')
    expect(metaRows.length).toBeGreaterThan(0)
    for (const meta of metaRows) {
      expect(meta.classes()).toContain('flex-wrap')
      expect(meta.findAll('.truncate')).toHaveLength(0)
    }
  })

  it('allows long pull request titles and repository metadata to use every needed line', async () => {
    const { wrapper, store } = mountConnections()
    const title = 'A pull request title with enough words to span more than two lines in the dashboard'
    const repositoryFullPath = 'an-organization-with-a-long-name/a-repository-with-a-long-name'
    store.dashboardPages = {
      reviewRequested: inboxPage('reviewRequested', [inboxRow(1, { repositoryFullPath }, title)]),
      authored: inboxPage('authored', [inboxRow(2, { repositoryFullPath }, title)]),
    }
    await wrapper.vm.$nextTick()
    const rows = wrapper.findAll('[data-ui="dashboard-pr.row"]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(2)
    for (const row of rows) {
      const text = row.get('.flex-col')
      expect(text.element.children.length).toBeGreaterThan(0)
      expect(text.element.children).toHaveLength(2)
      for (const child of text.element.children) {
        expect(child.classList.contains('whitespace-normal')).toBe(true)
        expect(child.classList.contains('break-words')).toBe(true)
        expect(child.classList.contains('overflow-hidden')).toBe(false)
        expect(child.classList.contains('truncate')).toBe(false)
      }
      expect(text.element.children[0]?.textContent).toBe(title)
      expect(row.get('.dashboard-pr-meta').text()).toContain(repositoryFullPath)
    }
    expect(dashboardConnectionsSource).not.toContain('-webkit-line-clamp')
  })

  it('shows actual review work with account identities and opens the selected request', async () => {
    const { wrapper, store, open, shell } = mountConnections()
    const review = inboxRow(1)
    const authored = inboxRow(2, { connectionId: second.connectionId })
    store.dashboardPages = { reviewRequested: inboxPage('reviewRequested', [review]), authored: inboxPage('authored', [authored]) }
    await wrapper.vm.$nextTick()
    const rows = wrapper.findAll('[data-ui="dashboard-pr.row"]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(2)
    expect(rows[0]!.text()).toContain(DASHBOARD_PR_COPY.account(account.login))
    expect(rows[1]!.text()).toContain(DASHBOARD_PR_COPY.account(second.login))
    await rows[0]!.trigger('click')
    expect(open).toHaveBeenCalledTimes(1)
    expect(open).toHaveBeenCalledWith(review)
    const viewAll = wrapper.findAll('button').find(button => button.text() === DASHBOARD_PR_COPY.viewAll)
    expect(viewAll).toBeDefined()
    await viewAll!.trigger('click')
    await flushPromises()
    expect(shell.activeView).toBe('pullRequests')
  })

  it('replaces the saved inbox filter with the dashboard bucket on navigation', async () => {
    const { wrapper, inbox } = mountConnections()
    inbox.restored = true
    inbox.bucket = 'authored'
    inbox.filter = { query: { repoPattern: 'next-git-gui' }, includeDrafts: true }
    wrapper.setProps({ bucket: 'reviewRequested' })
    await wrapper.vm.$nextTick()

    await wrapper.findAll('button').find(button => button.text() === DASHBOARD_PR_COPY.viewAll)!.trigger('click')
    await flushPromises()

    expect(inbox.bucket).toBe('reviewRequested')
    expect(inbox.filter).toEqual({ query: null, includeDrafts: true })
    expect(inbox.savedFilterId).toBeNull()
  })

  it('opens the all-buckets inbox from the dashboard all selection', async () => {
    const { wrapper, inbox, shell } = mountConnections()
    inbox.restored = true
    inbox.bucket = 'authored'
    await wrapper.findAll('button').find(button => button.text() === DASHBOARD_PR_COPY.viewAll)!.trigger('click')
    await flushPromises()
    expect(shell.activeView).toBe('pullRequests')
    expect(inbox.bucket).toBeNull()
  })

  it('surfaces an account requiring reconnection without presenting its cache as complete', async () => {
    const { wrapper, store } = mountConnections()
    store.dashboardPages.authored = inboxPage('authored', [], [inboxAccountStatus({ state: { kind: 'reconnectRequired' } })])
    await wrapper.vm.$nextTick()
    const group = wrapper.get('[data-pr-bucket="authored"]')
    expect(group.text()).not.toContain(DASHBOARD_PR_COPY.reconnect)
    expect(group.text()).not.toContain(DASHBOARD_PR_COPY.empty.authored)
  })

  it('publishes dashboard listener errors once without blocking loaded work', async () => {
    const { wrapper, store, open } = mountConnections()
    const row = inboxRow(3)
    store.dashboardPages.authored = inboxPage('authored', [row])
    await flushPromises()
    expect(typeof store.listenForDashboardChanges).toBe('function')
    event.callback?.({ payload: {} })
    await wrapper.vm.$nextTick()
    expect(store.dashboardError).toBeNull()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(DASHBOARD_PR_COPY.invalidEvent)
    const messages = useMessagesStore().items.filter(item => item.key === DASHBOARD_PR_EVENT_ERROR_KEY)
    expect(messages.length).toBeGreaterThan(0)
    expect(messages).toHaveLength(1)
    await wrapper.get('[data-ui="dashboard-pr.row"]').trigger('click')
    expect(open).toHaveBeenCalledWith(row)
  })
})
