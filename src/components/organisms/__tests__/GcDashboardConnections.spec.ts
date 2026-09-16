import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcDashboardConnections from '@/components/organisms/GcDashboardConnections.vue'
import { DASHBOARD_CONNECTION_COPY, DASHBOARD_CONNECTIONS, WORKSPACE_COPY } from '@/constants/dashboard'
import { useProvidersStore } from '@/stores/providers'
import { useShellStore } from '@/stores/shell'
import type { ProviderAccountUnavailable, ProviderAccountView } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({ listProviderAccounts: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))

enableAutoUnmount(afterEach)
beforeEach(() => { vi.resetAllMocks() })

const account: ProviderAccountView = {
  connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'octocat',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1',
}
const second: ProviderAccountView = { ...account, connectionId: 'gitlab|account-2', kind: 'gitLab', accountId: '2', login: 'reviewer', providerAccountId: 'provider_account:2' }
const unavailable: ProviderAccountUnavailable = { connectionId: 'github|account-3', detail: 'Permission denied', canDisconnect: true }

function mountConnections() {
  const pinia = createPinia()
  const providers = useProvidersStore(pinia)
  const shell = useShellStore(pinia)
  const wrapper = mount(GcDashboardConnections, { global: { plugins: [pinia] } })
  return { wrapper, providers, shell }
}

describe('GcDashboardConnections', () => {
  it('guides the user to settings and stays non-actionable when no account is connected', () => {
    const { wrapper } = mountConnections()
    const row = wrapper.get('[data-connection-id="reviews"]')
    expect(row.text()).toContain(DASHBOARD_CONNECTION_COPY.connectAccount)
    expect(row.attributes('data-connection-actionable')).toBe('false')
    expect(row.find('button').exists()).toBe(false)
    expect(row.text()).not.toContain(DASHBOARD_CONNECTION_COPY.accountsConnected(1))
  })

  it('shows the live account count and opens the pull requests view', async () => {
    const { wrapper, providers, shell } = mountConnections()
    providers.accounts = [account, second]
    const population = providers.accounts.length
    expect(population).toBeGreaterThan(0)
    await wrapper.vm.$nextTick()

    const row = wrapper.get('[data-connection-id="reviews"]')
    expect(row.text()).toContain(DASHBOARD_CONNECTION_COPY.accountsConnected(population))
    expect(row.attributes('data-connection-actionable')).toBe('true')
    for (const connected of providers.accounts) {
      expect(row.text()).toContain(connected.login)
    }
    await row.get('button').trigger('click')
    expect(shell.activeView).toBe('pullRequests')
  })

  it('surfaces a saved account that could not be restored', async () => {
    const { wrapper, providers } = mountConnections()
    providers.unavailable = [unavailable]
    const population = providers.unavailable.length
    expect(population).toBeGreaterThan(0)
    await wrapper.vm.$nextTick()

    const row = wrapper.get('[data-connection-id="reviews"]')
    expect(row.text()).toContain(DASHBOARD_CONNECTION_COPY.unavailable(population))
    expect(row.attributes('data-connection-actionable')).toBe('false')
  })

  it('keeps the not-available badge on the rows with no live source', () => {
    const { wrapper } = mountConnections()
    const staticConnections = DASHBOARD_CONNECTIONS.filter((connection) => 'detail' in connection)
    expect(staticConnections.length).toBeGreaterThanOrEqual(2)
    for (const connection of staticConnections) {
      expect(wrapper.get(`[data-connection-id="${connection.id}"]`).text()).toContain(WORKSPACE_COPY.notAvailable)
    }
  })
})
