import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcSettingsAccounts from '@/components/organisms/GcSettingsAccounts.vue'
import { PROVIDER_CAPABILITY_LABELS, PROVIDER_COPY as copy } from '@/constants/providers'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({
  listProviderAccounts: vi.fn(),
  disconnectProvider: vi.fn(),
  getProviderOauthAvailability: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const account = { connectionId: 'conn-1', kind: 'gitHub', login: 'octocat', webOrigin: 'https://github.com:443' }

beforeEach(() => {
  vi.resetAllMocks()
  commands.getProviderOauthAvailability.mockResolvedValue({ status: 'ok', data: { providers: [] } })
})

function mountAccounts() {
  const pinia = createPinia()
  setActivePinia(pinia)
  return mount(GcSettingsAccounts, { global: { plugins: [pinia] } })
}

describe('GcSettingsAccounts', () => {
  it('records one rejected account load from the store', async () => {
    commands.listProviderAccounts.mockRejectedValueOnce(new Error('account load failed'))
    mountAccounts()
    await flushPromises()
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]?.text).toBe(copy.operationFailed)
    expect(messages[0]?.count).toBe(1)
  })

  it('lists a connected account with a disconnect control fed by real IPC data', async () => {
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
    const wrapper = mountAccounts()
    await flushPromises()
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(1)
    const rows = wrapper.findAll('[data-settings-accounts-account]')
    expect(rows).toHaveLength(1)
    expect(rows[0]!.text()).toContain(account.login)
    expect(rows[0]!.text()).toContain('https://github.com')
    expect(rows[0]!.text()).not.toContain(':443')
    expect(rows[0]!.find('[aria-label="GitHub"]').exists()).toBe(true)
    commands.disconnectProvider.mockResolvedValue({ status: 'ok', data: null })
    await rows[0]!.get('button').trigger('click')
    await flushPromises()
    expect(commands.disconnectProvider).toHaveBeenCalledWith(account.connectionId)
  })

  it('preserves a self-hosted account path while removing its default port', async () => {
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [
      { ...account, kind: 'gitLab', webOrigin: 'https://gitlab.example:443/forge/' },
    ], unavailable: [] } })
    const wrapper = mountAccounts()
    await flushPromises()
    const row = wrapper.get('[data-settings-accounts-account]')

    expect(row.text()).toContain('https://gitlab.example/forge')
    expect(row.text()).not.toContain(':443')
    expect(row.find('[aria-label="GitLab"]').exists()).toBe(true)
  })

  it('shows the compatibility verdict and the unavailable capabilities of an account', async () => {
    const compatibility = {
      verdict: 'compatible', minimumVersion: '18.0', serverVersion: '18.2.0',
      unavailableCapabilities: ['reviewSummaries', 'checkRuns'],
    }
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [
      { ...account, kind: 'gitLab', compatibility },
      { ...account, connectionId: 'conn-2' },
    ], unavailable: [] } })
    const wrapper = mountAccounts()
    await flushPromises()

    const rows = wrapper.findAll('[data-settings-accounts-account]')
    expect(rows).toHaveLength(2)
    expect(rows[0]!.get('[data-settings-accounts-compatibility]').text()).toBe(copy.compatibilityVerdict.compatible('18.0'))
    expect(rows[0]!.find('[data-settings-accounts-unavailable-capabilities]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text.includes(PROVIDER_CAPABILITY_LABELS.reviewSummaries))).toBe(true)
    expect(useMessagesStore().items.some(item => item.text.includes(PROVIDER_CAPABILITY_LABELS.checkRuns))).toBe(true)
    expect(rows[1]!.find('[data-settings-accounts-compatibility]').exists()).toBe(false)
  })

  it('shows the connection form directly when no account is connected yet', async () => {
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [], unavailable: [] } })
    const wrapper = mountAccounts()
    await flushPromises()
    expect(wrapper.find('[data-settings-accounts-account]').exists()).toBe(false)
    expect(wrapper.text()).toContain(copy.noAccounts)
    expect(wrapper.find('.provider-connect').exists()).toBe(true)
  })

  it('closes the initial connection form when no account is connected', async () => {
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [], unavailable: [] } })
    const wrapper = mountAccounts()
    await flushPromises()

    const toggle = wrapper.get('[data-settings-accounts-toggle]')
    expect(toggle.text()).toBe(copy.closeConnect)
    await toggle.trigger('click')

    expect(wrapper.find('.provider-connect').exists()).toBe(false)
    expect(toggle.text()).toBe(copy.addAccount)
  })

  it('toggles the connection form for an account holder who wants to add another', async () => {
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
    const wrapper = mountAccounts()
    await flushPromises()
    expect(wrapper.find('.provider-connect').exists()).toBe(false)
    await wrapper.get('[data-settings-accounts-toggle]').trigger('click')
    expect(wrapper.get('[data-settings-accounts-toggle]').text()).toBe(copy.closeConnect)
    expect(wrapper.find('.provider-connect').exists()).toBe(true)
  })
})
