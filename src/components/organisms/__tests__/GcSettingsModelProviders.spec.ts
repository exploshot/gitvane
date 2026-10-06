import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcSettingsModelProviders from '@/components/organisms/GcSettingsModelProviders.vue'
import { MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_LANES } from '@/constants/settings'

const commands = vi.hoisted(() => ({ getModelProviderSnapshot: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const account = {
  id: 'account-1', tool: 'codex', label: 'Work Codex', lane: 'subscription',
  enabled: true, concurrencyCap: 3, modelFamilies: ['codex'], running: 1, cooling: null,
}

function panel() {
  return mount(GcSettingsModelProviders, { global: { plugins: [createPinia()] } })
}

beforeEach(() => {
  vi.resetAllMocks()
  commands.getModelProviderSnapshot.mockResolvedValue({ status: 'ok', data: {
    accounts: [account], availableCapacity: 2, coolingCapacity: 0,
  } })
})

describe('GcSettingsModelProviders', () => {
  it('renders real rows by lane and leaves empty lanes empty', async () => {
    const wrapper = panel()
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(1)
    expect(wrapper.findAll('[data-model-provider-account]')).toHaveLength(1)
    expect(wrapper.get('[data-model-provider-account]').text()).toContain(account.label)
    expect(wrapper.get('[data-model-provider-status]').text()).toBe(copy.running(1))
    expect(wrapper.text()).toContain(copy.concurrency(3))
    expect(wrapper.findAll('.gc-settings-group')).toHaveLength(MODEL_PROVIDER_LANES.length + 1)
    expect(wrapper.text().split(copy.empty)).toHaveLength(3)
  })

  it('distinguishes stated and estimated cooling without exposing credential fields', async () => {
    const untilMs = Date.UTC(2026, 9, 6, 12, 30)
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [
        { ...account, cooling: { untilMs, estimated: false } },
        { ...account, id: 'account-2', lane: 'apiKey', label: 'API', cooling: { untilMs, estimated: true } },
      ], availableCapacity: 0, coolingCapacity: 6,
    } })
    const wrapper = panel()
    await flushPromises()
    const rows = wrapper.findAll('[data-model-provider-account]')
    expect(rows).toHaveLength(2)
    expect(rows[0]!.text()).toContain('Cooling down until')
    expect(rows[1]!.text()).toContain('estimated reset')
    expect(wrapper.text()).not.toContain('credential')
  })

  it('shows disabled running work and refreshes status', async () => {
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: {
      accounts: [{ ...account, enabled: false }], availableCapacity: 0, coolingCapacity: 0,
    } })
    const wrapper = panel()
    await flushPromises()
    expect(wrapper.get('[data-model-provider-status]').text()).toBe(copy.disabledRunning(1))
    await wrapper.get('button').trigger('click')
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-model-provider-status]').text()).toBe(copy.running(1))
  })

  it('clears stale rows on IPC errors and permits retry', async () => {
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'error', error: { code: 'agent_run', message: 'private detail' } })
    const wrapper = panel()
    await flushPromises()
    expect(wrapper.get('[role="alert"]').text()).toBe(copy.loadFailed)
    expect(wrapper.findAll('[data-model-provider-account]')).toHaveLength(0)
    expect(wrapper.text()).not.toContain('private detail')
    await wrapper.get('button').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-model-provider-account]')).toHaveLength(1)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })
})
