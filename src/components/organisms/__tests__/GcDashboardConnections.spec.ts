import { useMessagesStore } from '@/stores/messages'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, describe, expect, it, vi } from 'vitest'

import GcDashboardConnections from '@/components/organisms/GcDashboardConnections.vue'
import { DASHBOARD_PR_COPY, DASHBOARD_PR_EVENT_ERROR_KEY } from '@/constants/dashboardPullRequests'
import { useProvidersStore } from '@/stores/providers'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useShellStore } from '@/stores/shell'
import { inboxAccountStatus, inboxPage, inboxRow } from '@/tests/support/pullRequestInboxFixtures'
import type { ProviderAccountView } from '@/types/generated/bindings'

enableAutoUnmount(afterEach)
afterEach(() => vi.restoreAllMocks())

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
  return { wrapper, store: inbox, inbox, open, shell }
}

describe('GcDashboardConnections', () => {
  it('keeps a wrapped PR card tall enough for its scrollable inbox without a viewport media query', () => {
    const source = readFileSync(resolve(process.cwd(), 'src/components/organisms/GcDashboardConnections.vue'), 'utf8')
    expect(source).toMatch(/\.dashboard-pr-card\s*\{[^}]*min-height:\s*var\(--dashboard-pr-fallback-min-height\)/)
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
    store.reportDashboardEventError('Provider unavailable')
    await wrapper.vm.$nextTick()
    expect(store.dashboardError).toBeNull()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Provider unavailable')
    const messages = useMessagesStore().items.filter(item => item.key === DASHBOARD_PR_EVENT_ERROR_KEY)
    expect(messages.length).toBeGreaterThan(0)
    expect(messages).toHaveLength(1)
    await wrapper.get('[data-ui="dashboard-pr.row"]').trigger('click')
    expect(open).toHaveBeenCalledWith(row)
  })
})
