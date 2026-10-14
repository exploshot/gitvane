import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcSettingsModelProviders from '@/components/organisms/GcSettingsModelProviders.vue'
import { useModelProvidersStore } from '@/stores/modelProviders'
import { AGENT_RUN_LIFECYCLE_EVENT, MODEL_PROVIDER_COPY as copy, MODEL_PROVIDER_REFRESH_INTERVAL_MS } from '@/constants/settings'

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
  beginModelProviderLogin: vi.fn(),
  pollModelProviderLogin: vi.fn(),
  cancelModelProviderLogin: vi.fn(),
  renameModelProviderAccount: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)

const account = {
  id: 'account-1', tool: 'codex', label: 'Work Codex', lane: 'subscription',
  enabled: true, concurrencyCap: 3, modelFamilies: ['codex'], running: 0, cooling: null, availability: 'signedIn', loginCommand: "CODEX_HOME='/tmp/profile' codex login",
}
const snapshot = { revision: 'revision-1', accounts: [account], availableCapacity: 3, coolingCapacity: 0,
  claudeAvailable: true, codexAvailable: true }

function panel() {
  return mount(GcSettingsModelProviders, { global: { plugins: [createPinia()] } })
}

async function openMenu(wrapper: ReturnType<typeof panel>, index = 0): Promise<void> {
  await wrapper.findAll('[data-model-provider-menu] [data-ui="menu-button.trigger"]')[index]!.trigger('click')
  await flushPromises()
}

function menuItem(selector: string): HTMLButtonElement {
  const item = document.querySelector<HTMLButtonElement>(selector)
  expect(item).not.toBeNull()
  return item!
}

function input(selector: string, value: string): void {
  const element = document.querySelector<HTMLInputElement>(selector)
  expect(element).not.toBeNull()
  element!.value = value
  element!.dispatchEvent(new Event('input', { bubbles: true }))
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
    commands.setModelProviderAccountConcurrency, commands.renameModelProviderAccount]) command.mockResolvedValue({ status: 'ok', data: snapshot })
  commands.beginModelProviderLogin.mockResolvedValue({ status: 'ok', data: { accountId: 'connected-id', phase: 'running', code: null, terminalCommand: null } })
  commands.pollModelProviderLogin.mockResolvedValue({ status: 'ok', data: { accountId: 'connected-id', phase: 'signedIn', code: null, terminalCommand: null } })
  commands.cancelModelProviderLogin.mockResolvedValue({ status: 'ok', data: { accountId: 'connected-id', phase: 'running', code: null, terminalCommand: null } })
})

afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals() })

describe('GcSettingsModelProviders', () => {
  it('publishes a rejected event subscription from the model provider store', async () => {
    event.listen.mockRejectedValueOnce(new Error('Private event detail'))
    const wrapper = panel()
    await flushPromises()
    const entries = useMessagesStore().items.filter(item => item.text === copy.eventsUnavailable)
    expect(event.listen.mock.calls.length).toBeGreaterThan(0)
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
    expect(wrapper.text()).not.toContain('Private event detail')
  })

  it('owns event subscription failure publication in the store action', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const providers = useModelProvidersStore(pinia)
    event.listen.mockRejectedValueOnce(new Error('Private event detail'))
    const stop = await providers.subscribeRunEvents(vi.fn(), () => true)
    const entries = useMessagesStore().items.filter(item => item.text === copy.eventsUnavailable)
    expect(event.listen.mock.calls.length).toBeGreaterThan(0)
    expect(stop).toBeNull()
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
  })

  it('publishes a rejected copy from the model provider store', async () => {
    const writeText = vi.fn().mockRejectedValue(new Error('Private clipboard detail'))
    vi.stubGlobal('navigator', { clipboard: { writeText } })
    const pinia = createPinia()
    setActivePinia(pinia)
    const providers = useModelProvidersStore(pinia)
    await providers.copyCommand(copy.claudeInstallCommand)
    const entries = useMessagesStore().items.filter(item => item.text === copy.copyFailed)
    expect(writeText.mock.calls.length).toBeGreaterThan(0)
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
  })
  it('refreshes on run events and stops polling after unmount', async () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval'] })
    const wrapper = panel()
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(1)
    event.callback?.({ payload: { replay: { events: [{}] } } })
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(2)
    wrapper.unmount()
    expect(event.unlisten).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(MODEL_PROVIDER_REFRESH_INTERVAL_MS)
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(2)
  })

  it('tracks model-provider loading and failures only in Background jobs', async () => {
    let resolveSnapshot!: (value: unknown) => void
    commands.getModelProviderSnapshot.mockReturnValueOnce(new Promise(resolve => { resolveSnapshot = resolve }))
    const wrapper = panel()
    await flushPromises()
    const listingTasks = () => useBackgroundTasksStore().tasks.filter(task =>
      task.kind === 'component-progress' && task.subject === copy.load)
    expect(listingTasks()).toHaveLength(1)
    expect(wrapper.text()).not.toContain(copy.load)

    resolveSnapshot({ status: 'ok', data: snapshot })
    await flushPromises()
    expect(listingTasks()).toHaveLength(0)

    commands.getModelProviderSnapshot.mockResolvedValueOnce({
      status: 'error', error: { code: 'store', message: 'private detail' },
    })
    event.callback?.({ payload: { replay: { events: [{}] } } })
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === copy.loadFailed)).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect(wrapper.text()).not.toContain(copy.loadFailed)
    expect(wrapper.text()).not.toContain('private detail')
  })

  it('shows two equal connect tiles and a single connected account list', async () => {
    const second = { ...account, id: 'account-2', lane: 'apiKey', label: 'API account' }
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: { ...snapshot, accounts: [account, second] } })
    const wrapper = panel()
    await flushPromises()
    expect(wrapper.findAll('[data-model-provider-tile]')).toHaveLength(2)
    expect(wrapper.findAll('[data-model-provider-account]')).toHaveLength(2)
    expect(wrapper.findAll('.gc-settings-group')).toHaveLength(3)
    expect(wrapper.text()).toContain(copy.connectDescriptionClaude)
    expect(wrapper.text()).toContain(copy.connectDescriptionCodex)
    expect(wrapper.get('[data-model-provider-account]').text()).toContain('Subscription · Codex')
    expect(wrapper.text()).not.toContain('Pool status reflects the last refresh.')
  })

  it('shows missing CLI guidance as a state and disables only that connect button', async () => {
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: { ...snapshot, claudeAvailable: false,
      accounts: [{ ...account, tool: 'claude_code', availability: 'unavailable' }] } })
    const wrapper = panel()
    await flushPromises()
    expect(wrapper.get('[data-model-provider-unavailable="claude_code"]').text()).toContain(copy.cliMissing(copy.toolClaude))
    expect(wrapper.text()).toContain(copy.claudeInstallCommand)
    expect(wrapper.get('[data-model-provider-connect="claude_code"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-model-provider-connect="codex"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.get('[data-model-provider-status]').text()).toBe(copy.cliMissingStatus)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('shows the shared empty state and sends load errors to the message centre', async () => {
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: { ...snapshot, accounts: [] } })
    const wrapper = panel()
    await flushPromises()
    expect(wrapper.get('[data-model-provider-empty]').text()).toContain(copy.noAccounts)
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'private detail' } })
    event.callback?.({ payload: { replay: { events: [{}] } } })
    await flushPromises()
    expect(wrapper.findAll('[data-model-provider-account]')).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.text === copy.loadFailed)).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect(useBackgroundTasksStore().failures.some(item => item.message === copy.loadFailed)).toBe(true)
    expect(wrapper.text()).not.toContain(copy.loadFailed)
    expect(wrapper.text()).not.toContain('private detail')
    expect(wrapper.get('[data-model-provider-refresh]').text()).toBe(copy.retry)
    expect(wrapper.get('[data-model-provider-refresh]').attributes('disabled')).toBeUndefined()
    expect(wrapper.get('[data-model-provider-add-other]').attributes('disabled')).toBeDefined()
    await wrapper.get('[data-model-provider-refresh]').trigger('click')
    await flushPromises()
    expect(commands.getModelProviderSnapshot).toHaveBeenCalledTimes(3)
  })

  it('renames inline with Enter and cancels with Escape', async () => {
    const wrapper = panel()
    await flushPromises()
    await wrapper.get('[data-model-provider-rename]').trigger('click')
    await wrapper.get('[data-model-provider-rename-input]').setValue('New label')
    await wrapper.get('[data-model-provider-rename-input]').trigger('keyup', { key: 'Enter' })
    await flushPromises()
    expect(commands.renameModelProviderAccount).toHaveBeenCalledWith(account.id, 'New label', snapshot.revision)
    await wrapper.get('[data-model-provider-rename]').trigger('click')
    await wrapper.get('[data-model-provider-rename-input]').setValue('Discarded')
    await wrapper.get('[data-model-provider-rename-input]').trigger('keyup', { key: 'Escape' })
    expect(commands.renameModelProviderAccount).toHaveBeenCalledTimes(1)
  })

  it('groups terminal, concurrency, reorder, and removal actions in the overflow menu', async () => {
    const second = { ...account, id: 'account-2', label: 'Second' }
    const both = { ...snapshot, accounts: [account, second] }
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: both })
    commands.setModelProviderAccountConcurrency.mockResolvedValueOnce({ status: 'ok', data: both })
    const wrapper = panel()
    await flushPromises()
    await openMenu(wrapper)
    menuItem('[data-model-provider-terminal]').click()
    await flushPromises()
    expect(wrapper.get('[data-model-provider-login-command]').text()).toBe(account.loginCommand)
    await openMenu(wrapper)
    menuItem('[data-model-provider-concurrency-action]').click()
    await flushPromises()
    await wrapper.get('[data-model-provider-concurrency]').setValue('4')
    await wrapper.get('[data-model-provider-concurrency-save]').trigger('click')
    await flushPromises()
    expect(commands.setModelProviderAccountConcurrency).toHaveBeenCalledWith(account.id, 4, snapshot.revision)
    await openMenu(wrapper)
    menuItem('[data-model-provider-down]').click()
    await flushPromises()
    expect(commands.reorderModelProviderAccounts).toHaveBeenCalledWith([second.id, account.id], snapshot.revision)
    await openMenu(wrapper)
    menuItem('[data-model-provider-remove]').click()
    await flushPromises()
    expect(commands.removeModelProviderAccount).not.toHaveBeenCalled()
    await wrapper.get('[data-model-provider-confirm-remove]').trigger('click')
    await flushPromises()
    expect(commands.removeModelProviderAccount).toHaveBeenCalledWith(account.id, snapshot.revision)
  })

  it('offers a signed-out row action and a labelled enabled switch', async () => {
    commands.getModelProviderSnapshot.mockResolvedValueOnce({ status: 'ok', data: { ...snapshot, accounts: [{ ...account, availability: 'signedOut' }] } })
    const wrapper = panel()
    await flushPromises()
    expect(wrapper.get('[data-model-provider-status]').text()).toBe(copy.signedOut)
    expect(wrapper.get('[data-model-provider-sign-in]').text()).toBe(copy.signIn)
    expect(wrapper.text()).toContain(copy.enabledLabel)
    await wrapper.get('[data-model-provider-enabled]').setValue(false)
    await flushPromises()
    expect(commands.setModelProviderAccountEnabled).toHaveBeenCalledWith(account.id, false, snapshot.revision)
  })

  it('offers sign in again from the account menu', async () => {
    commands.beginModelProviderLogin.mockResolvedValueOnce({ status: 'error', error: { code: 'model_provider_login_failed' } })
    const wrapper = panel()
    await flushPromises()
    await openMenu(wrapper)
    menuItem('[data-model-provider-sign-in-again]').click()
    await flushPromises()
    expect(commands.beginModelProviderLogin).toHaveBeenCalledWith('codex', account.id)
    expect(useMessagesStore().items.some(item => item.text === copy.loginFailed)).toBe(true)
  })

  it('opens the add form in a modal with visible field labels and validates local endpoints', async () => {
    const wrapper = panel()
    await flushPromises()
    await wrapper.get('[data-model-provider-add-other]').trigger('click')
    await flushPromises()
    expect(document.querySelector('[role="dialog"]')).not.toBeNull()
    expect(document.body.textContent).toContain(copy.accountLabel)
    const type = document.querySelector<HTMLSelectElement>('.model-provider-add-type select')!
    type.value = 'local'
    type.dispatchEvent(new Event('change', { bubbles: true }))
    await flushPromises()
    input('[data-model-provider-label]', 'Local model')
    input('[data-model-provider-endpoint]', 'http://localhost:11434')
    document.querySelector<HTMLButtonElement>('[data-model-provider-submit]')!.click()
    await flushPromises()
    expect(commands.addModelProviderAccount).not.toHaveBeenCalled()
    expect(useMessagesStore().items.some(item => item.text === copy.invalidEndpoint)).toBe(true)
  })

  it('adds an API key account from the modal and closes it', async () => {
    const wrapper = panel()
    await flushPromises()
    await wrapper.get('[data-model-provider-add-other]').trigger('click')
    await flushPromises()
    input('[data-model-provider-label]', 'Work key')
    input('[data-model-provider-reference]', 'keychain:work')
    document.querySelector<HTMLButtonElement>('[data-model-provider-submit]')!.click()
    await flushPromises()
    expect(commands.addModelProviderAccount).toHaveBeenCalledWith(expect.objectContaining({
      label: 'Work key', credential: { lane: 'api_key', handle: 'keychain:work' },
    }), snapshot.revision)
    expect(document.querySelector('[role="dialog"]')).toBeNull()
  })

  it('shows the login spinner and cancels the active browser sign-in', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    commands.pollModelProviderLogin.mockImplementation(() => new Promise(() => {}))
    const wrapper = panel()
    await flushPromises()
    await wrapper.get('[data-model-provider-connect="claude_code"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-model-provider-connect="claude_code"]').text()).toContain(copy.waitingForBrowser)
    expect(useBackgroundTasksStore().tasks).toHaveLength(1)
    await wrapper.get('[data-model-provider-cancel-login]').trigger('click')
    await flushPromises()
    expect(commands.cancelModelProviderLogin).toHaveBeenCalledWith('connected-id')
  })
})
