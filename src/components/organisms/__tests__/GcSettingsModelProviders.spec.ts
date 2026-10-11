import { useMessagesStore } from '@/stores/messages'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcSettingsModelProviders from '@/components/organisms/GcSettingsModelProviders.vue'
import { AGENT_RUN_LIFECYCLE_EVENT, MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_LANES, MODEL_PROVIDER_REFRESH_INTERVAL_MS } from '@/constants/settings'

const event = vi.hoisted(() => ({ listen: vi.fn(), unlisten: vi.fn(), callback: null as null | ((value: { payload: unknown }) => void) }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: () => true }))
vi.mock('@tauri-apps/api/event', () => ({ listen: event.listen }))

const commands = vi.hoisted(() => ({
  getModelProviderSnapshot: vi.fn(),
  addModelProviderAccount: vi.fn(),
  removeModelProviderAccount: vi.fn(),
  reorderModelProviderAccounts: vi.fn(),
  setModelProviderAccountEnabled: vi.fn(),
  setModelProviderAccountConcurrency: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const account = {
  id: 'account-1', tool: 'codex', label: 'Work Codex', lane: 'subscription',
  enabled: true, concurrencyCap: 3, modelFamilies: ['codex'], running: 1, cooling: null, availability: 'ready', loginCommand: null,
}
const snapshot = { revision: 'revision-1', accounts: [account], availableCapacity: 2, coolingCapacity: 0 }

function panel() {
  return mount(GcSettingsModelProviders, { global: { plugins: [createPinia()] } })
}

beforeEach(() => {
  vi.resetAllMocks()
  event.callback = null
  event.listen.mockImplementation((name: string, callback: (value: { payload: unknown }) => void) => {
    expect(name).toBe(AGENT_RUN_LIFECYCLE_EVENT)
    event.callback = callback
    return Promise.resolve(event.unlisten)
  })
  vi.stubGlobal('crypto', { randomUUID: () => '11111111-1111-4111-8111-111111111111' })
  commands.getModelProviderSnapshot.mockResolvedValue({ status: 'ok', data: snapshot })
  for (const command of [commands.addModelProviderAccount, commands.removeModelProviderAccount,
    commands.reorderModelProviderAccounts, commands.setModelProviderAccountEnabled,
    commands.setModelProviderAccountConcurrency]) command.mockResolvedValue({ status: 'ok', data: snapshot })
})

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals() })

describe('GcSettingsModelProviders', () => {
  it('refreshes on run events and polling, skips overlapping loads, and cleans up', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    const cooled = { ...snapshot, accounts: [{ ...account, running: 0, cooling: { untilMs: Date.UTC(2026, 9, 6, 12, 30), estimated: false } }], availableCapacity: 0, coolingCapacity: 3 }
    let finishRefresh!: (value: { status: 'ok'; data: typeof cooled }) => void
    commands.getModelProviderSnapshot.mockResolvedValue({ status: 'ok', data: cooled })
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: snapshot })
    commands.getModelProviderSnapshot.mockImplementationOnce(() => new Promise(resolve => { finishRefresh = resolve }))
    const wrapper = panel()
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(1)

    event.callback?.({ payload: { replay: { events: [{}] } } })
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(2)
    await vi.advanceTimersByTimeAsync(MODEL_PROVIDER_REFRESH_INTERVAL_MS)
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(2)

    finishRefresh({ status: 'ok', data: cooled })
    await flushPromises()
    expect(wrapper.get('[data-model-provider-status]').text()).toContain('Cooling down until')
    await vi.advanceTimersByTimeAsync(MODEL_PROVIDER_REFRESH_INTERVAL_MS)
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(3)

    wrapper.unmount()
    expect(event.unlisten).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(MODEL_PROVIDER_REFRESH_INTERVAL_MS)
    event.callback?.({ payload: { replay: { events: [{}] } } })
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(3)
  })

  it('renders real rows by lane and leaves empty lanes empty', async () => {
    const wrapper = panel()
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(1)
    expect(wrapper.findAll('[data-model-provider-account]')).toHaveLength(1)
    expect(wrapper.get('[data-model-provider-account]').text()).toContain(account.label)
    expect(wrapper.get('[data-model-provider-status]').text()).toBe(copy.running(1))
    expect(wrapper.text()).toContain(copy.concurrency(3))
    expect(wrapper.get('[data-model-provider-capacity]').text()).toBe('2')
    expect(wrapper.get('[data-model-provider-cooling-capacity]').text()).toBe('0')
    expect(wrapper.findAll('.gc-settings-group')).toHaveLength(MODEL_PROVIDER_LANES.length + 1)
    expect(wrapper.findAll('[data-model-provider-lane-empty]')).toHaveLength(MODEL_PROVIDER_LANES.length - 1)
  })

  it('explains every lane and offers a retry when the pool snapshot could not be loaded', async () => {
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Pool unreadable' } })
    const wrapper = panel()
    await flushPromises()
    expect(wrapper.text()).not.toContain(copy.laneUnavailable)
    expect(wrapper.findAll('[data-model-provider-lane-retry]')).toHaveLength(MODEL_PROVIDER_LANES.length)
    await wrapper.get('[data-model-provider-lane-retry]').trigger('click')
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-model-provider-lane-unavailable]').exists()).toBe(false)
    expect(wrapper.findAll('[data-model-provider-add-lane]')).toHaveLength(MODEL_PROVIDER_LANES.length)
  })

  it('words an empty lane with its own name and keeps the add action beside it', async () => {
    const wrapper = panel()
    await flushPromises()
    const empty = wrapper.findAll('[data-model-provider-lane-empty]')
    expect(empty).toHaveLength(MODEL_PROVIDER_LANES.length - 1)
    expect(empty.map(entry => entry.text())).toContain(copy.emptyLane('Local'))
    expect(wrapper.find('[data-model-provider-add-lane="local"]').exists()).toBe(true)
  })

  it('distinguishes stated and estimated cooling without exposing credential fields', async () => {
    const untilMs = Date.UTC(2026, 9, 6, 12, 30)
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: { ...snapshot,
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
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: { ...snapshot,
      accounts: [{ ...account, enabled: false }], availableCapacity: 0, coolingCapacity: 0,
    } })
    const wrapper = panel()
    await flushPromises()
    expect(wrapper.get('[data-model-provider-status]').text()).toBe(copy.disabledRunning(1))
    await wrapper.get('[data-model-provider-refresh]').trigger('click')
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-model-provider-status]').text()).toBe(copy.running(1))
  })

  it('clears stale rows on IPC errors and permits retry', async () => {
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'error', error: { code: 'agent_run', message: 'private detail' } })
    const wrapper = panel()
    await flushPromises()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === copy.loadFailed)).toBe(true)
    expect(wrapper.findAll('[data-model-provider-account]')).toHaveLength(0)
    expect(wrapper.text()).not.toContain('private detail')
    await wrapper.get('[data-model-provider-refresh]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-model-provider-account]')).toHaveLength(1)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('shows typed signed-in, signed-out, unreachable, and unavailable states', async () => {
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: { ...snapshot,
      accounts: [
        { ...account, id: 'account-4', running: 0, availability: 'signedIn' },
        { ...account, availability: 'signedOut' },
        { ...account, id: 'account-2', lane: 'local', availability: 'unreachable' },
        { ...account, id: 'account-3', availability: 'unavailable' },
      ],
    } })
    const wrapper = panel()
    await flushPromises()
    const statuses = wrapper.findAll('[data-model-provider-status]')
    expect(statuses).toHaveLength(4)
    expect(statuses.map(status => status.text())).toEqual([
      copy.signedIn,
      copy.signedOut,
      copy.accountStatusUnavailable,
      copy.unreachable,
    ])
  })

  it('shows the isolated terminal login command for a signed-out subscription account', async () => {
    const command = "CODEX_HOME='/tmp/model-provider-profiles/account-1' codex login"
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: { ...snapshot,
      accounts: [{ ...account, availability: 'signedOut', loginCommand: command }],
      availableCapacity: 0,
    } })
    const wrapper = panel()
    await flushPromises()
    expect(wrapper.get('[data-model-provider-status]').text()).toBe(copy.signedOut)
    expect(wrapper.get('[data-model-provider-login-command]').text()).toBe(command)
  })

  it('adds a subscription account without a token field', async () => {
    const wrapper = panel()
    await flushPromises()
    await wrapper.get('[data-model-provider-add-lane="subscription"]').trigger('click')
    expect(wrapper.find('[data-model-provider-add-form] input[type="password"]').exists()).toBe(false)
    expect(wrapper.get('[data-model-provider-add-form]').text()).toContain(copy.subscriptionHelp)
    await wrapper.get('[data-model-provider-label]').setValue('Second Codex')
    await wrapper.get('[data-model-provider-add-form]').trigger('submit')
    await flushPromises()
    expect(commands.addModelProviderAccount).toHaveBeenCalledWith(
      expect.objectContaining({
        id: '11111111-1111-4111-8111-111111111111', label: 'Second Codex',
        credential: { lane: 'subscription_profile' }, concurrencyCap: 1,
      }),
      snapshot.revision,
    )
  })

  it('rejects a local endpoint without HTTPS before IPC', async () => {
    const wrapper = panel()
    await flushPromises()
    await wrapper.get('[data-model-provider-add-lane="local"]').trigger('click')
    await wrapper.get('[data-model-provider-label]').setValue('Local model')
    await wrapper.get('[data-model-provider-endpoint]').setValue('http://localhost:11434')
    await wrapper.get('[data-model-provider-add-form]').trigger('submit')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === copy.invalidEndpoint)).toBe(true)
    expect(commands.addModelProviderAccount).not.toHaveBeenCalled()
  })

  it('sends enable, concurrency and reorder edits with the snapshot revision', async () => {
    const second = { ...account, id: 'account-2', label: 'Second' }
    const twoAccounts = { ...snapshot, accounts: [account, second] }
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: twoAccounts })
    commands.setModelProviderAccountEnabled.mockResolvedValueOnce({ status: 'ok', data: twoAccounts })
    commands.setModelProviderAccountConcurrency.mockResolvedValueOnce({ status: 'ok', data: twoAccounts })
    const wrapper = panel()
    await flushPromises()
    await wrapper.get('[data-model-provider-enabled]').setValue(false)
    await flushPromises()
    expect(commands.setModelProviderAccountEnabled).toHaveBeenCalledWith(account.id, false, snapshot.revision)
    await wrapper.get('[data-model-provider-concurrency]').setValue('4')
    await flushPromises()
    expect(commands.setModelProviderAccountConcurrency).toHaveBeenCalledWith(account.id, 4, snapshot.revision)
    await wrapper.findAll('[data-model-provider-down]')[0]!.trigger('click')
    await flushPromises()
    expect(commands.reorderModelProviderAccounts).toHaveBeenCalledWith([second.id, account.id], snapshot.revision)
  })

  it('explains removal and hides backend refusal detail', async () => {
    commands.removeModelProviderAccount.mockResolvedValueOnce({ status: 'error', error: { code: 'account_registry', message: 'private detail' } })
    const wrapper = panel()
    await flushPromises()
    await wrapper.get('[data-model-provider-remove]').trigger('click')
    expect(wrapper.text()).toContain(copy.removalHelp)
    await wrapper.get('[data-model-provider-confirm-remove]').trigger('click')
    await flushPromises()
    expect(commands.removeModelProviderAccount).toHaveBeenCalledWith(account.id, snapshot.revision)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === copy.invalidChange)).toBe(true)
    expect(wrapper.text()).not.toContain('private detail')
  })
})
