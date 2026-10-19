import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcProviderConnectionForm from '@/components/organisms/GcProviderConnectionForm.vue'
import { PROVIDER_COPY as copy, PROVIDER_SIGN_IN_COUNTDOWN_TICK_MS } from '@/constants/providers'
import { useProvidersStore } from '@/stores/providers'
import { useMessagesStore } from '@/stores/messages'
import type { ProviderSignInStatus } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getProviderOauthAvailability: vi.fn(), beginProviderSignIn: vi.fn(),
  cancelProviderSignIn: vi.fn(), openProviderSignInVerification: vi.fn(),
}))
const clipboard = vi.hoisted(() => ({ writeText: vi.fn().mockResolvedValue(undefined) }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@tauri-apps/plugin-clipboard-manager', () => ({ writeText: clipboard.writeText }))
enableAutoUnmount(afterEach)

function mockClipboard(writeText = vi.fn().mockResolvedValue(undefined)) {
  clipboard.writeText.mockImplementation(writeText)
  return writeText
}

function deviceStatus(overrides: Partial<ProviderSignInStatus> = {}): ProviderSignInStatus {
  return { attemptId: 'fixture', kind: 'gitHub', state: 'waiting', verificationUrl: 'https://github.com/login/device',
    userCode: 'ABCD-1234', expiresInSeconds: 60, pollIntervalSeconds: 5, account: null, failure: null, ...overrides }
}

function setup() {
  const pinia = createPinia()
  const store = useProvidersStore(pinia)
  const start = vi.spyOn(store, 'startSignIn').mockResolvedValue()
  const wrapper = mount(GcProviderConnectionForm, { props: { busy: false }, global: { plugins: [pinia] } })
  return { wrapper, store, start, pinia }
}
beforeEach(() => {
  vi.resetAllMocks()
  commands.getProviderOauthAvailability.mockResolvedValue({ status: 'ok', data: { providers: [
    { kind: 'gitHub', configured: true, configurationError: null, clientIdVariable: 'GITVANE_GITHUB_CLIENT_ID', scopes: ['repo', 'read:user'], readOnlyScopes: ['repo', 'read:user'], grant: 'deviceCode' },
    { kind: 'gitLab', configured: true, configurationError: null, clientIdVariable: 'GITVANE_GITLAB_CLIENT_ID', scopes: ['api'], readOnlyScopes: ['read_api'], grant: 'authorizationCodePkce' },
  ] } })
})

describe('provider browser connection form', () => {
  it('publishes a browser sign-in failure once with the full form mounted', async () => {
    commands.beginProviderSignIn.mockRejectedValue(new Error('Sign-in bridge unavailable'))
    const { wrapper, start, pinia } = setup()
    start.mockRestore()
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text() === copy.signInGithub)!.trigger('click')
    await flushPromises()
    expect(useMessagesStore(pinia).items.filter(item => item.key === JSON.stringify(['provider-account', 'sign-in', JSON.stringify(['gitHub', 'full'])]))).toHaveLength(1)
  })
  it('defaults to browser actions with manual credentials collapsed and scopes explicit', async () => {
    const { wrapper, start } = setup()
    await flushPromises()
    const advanced = wrapper.get('details.provider-advanced')
    expect(advanced.attributes('open')).toBeUndefined()
    expect(advanced.get('summary').text()).toBe(copy.advanced)
    await wrapper.get('.provider-scope select').setValue('readOnly')
    await wrapper.findAll('button').find(button => button.text() === copy.signInGithub)!.trigger('click')
    expect(start).toHaveBeenLastCalledWith('gitHub', 'full')
    await wrapper.findAll('button').find(button => button.text() === copy.signInGitlab)!.trigger('click')
    expect(start).toHaveBeenLastCalledWith('gitLab', 'readOnly')
    expect(wrapper.emitted('connect')).toBeUndefined()
  })

  it('explains unavailable registration without presenting token entry as the default', async () => {
    commands.getProviderOauthAvailability.mockResolvedValue({ status: 'ok', data: { providers: [
      { kind: 'gitHub', configured: false, configurationError: 'GitHub client identifier is invalid', clientIdVariable: 'GITVANE_GITHUB_CLIENT_ID', scopes: ['repo', 'read:user'], readOnlyScopes: [], grant: 'deviceCode' },
    ] } })
    const { wrapper, start, pinia } = setup()
    await flushPromises()
    expect(wrapper.text()).not.toContain(copy.signInUnavailable)
    expect(wrapper.text()).not.toContain('GitHub client identifier is invalid')
    expect(useMessagesStore(pinia).items.some(item => item.text === 'GitHub client identifier is invalid')).toBe(true)
    expect(wrapper.get('details.provider-advanced').attributes('open')).toBeUndefined()
    expect(start).not.toHaveBeenCalled()
  })

  it('blocks manual credential submission during an active browser flow and escapes provider text', async () => {
    const { wrapper, store } = setup()
    await flushPromises()
    store.signIn = { attemptId: 'fixture', kind: 'gitHub', state: 'waiting', verificationUrl: 'https://github.com/login/device',
      userCode: '<img src=x onerror=alert(1)>', expiresInSeconds: 60, pollIntervalSeconds: 5, account: null, failure: null }
    await flushPromises()
    expect(wrapper.get('input[type="password"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('.provider-code').text()).toBe('<img src=x onerror=alert(1)>')
    expect(wrapper.find('.provider-code img').exists()).toBe(false)
    await wrapper.get('form').trigger('submit')
    expect(wrapper.emitted('connect')).toBeUndefined()
    commands.cancelProviderSignIn.mockResolvedValue({ status: 'ok', data: { ...store.signIn, state: 'cancelled' } })
  })

  it('copies the device code to the clipboard exactly once per code', async () => {
    const writeText = mockClipboard()
    const { wrapper, store } = setup()
    await flushPromises()
    store.signIn = deviceStatus()
    await flushPromises()
    expect(writeText).toHaveBeenCalledOnce()
    expect(writeText).toHaveBeenCalledWith('ABCD-1234')
    expect(wrapper.get('.provider-code-status').text()).toBe(copy.signInCopied)

    store.signIn = deviceStatus({ expiresInSeconds: 55 })
    await flushPromises()
    expect(writeText).toHaveBeenCalledOnce()

    store.signIn = deviceStatus({ userCode: 'WXYZ-5678', expiresInSeconds: 60 })
    await flushPromises()
    expect(writeText).toHaveBeenCalledTimes(2)
    expect(writeText).toHaveBeenLastCalledWith('WXYZ-5678')
  })

  it('copies the code again from the keyboard-reachable manual copy control', async () => {
    const writeText = mockClipboard()
    const { wrapper, store } = setup()
    await flushPromises()
    store.signIn = deviceStatus()
    await flushPromises()
    expect(writeText).toHaveBeenCalledOnce()
    const copyButton = wrapper.findAll('button').find((button) => button.text() === copy.signInCopyCode)
    expect(copyButton).toBeDefined()
    expect(copyButton!.attributes('type')).toBe('button')
    await copyButton!.trigger('click')
    await flushPromises()
    expect(writeText).toHaveBeenCalledTimes(2)
    expect(writeText).toHaveBeenLastCalledWith('ABCD-1234')
    expect(wrapper.get('.provider-code-status').text()).toBe(copy.signInCopied)
  })

  it('surfaces a failed clipboard copy without touching the sign-in status', async () => {
    const writeText = mockClipboard(vi.fn().mockRejectedValueOnce(new Error('denied')))
    const { wrapper, store, pinia } = setup()
    const copySignInCode = vi.spyOn(store, 'copySignInCode')
    await flushPromises()
    store.signIn = deviceStatus()
    await flushPromises()
    expect(writeText).toHaveBeenCalledOnce()
    expect(copySignInCode).toHaveBeenCalledOnce()
    expect(wrapper.get('.provider-code-status').text()).not.toBe(copy.signInCopyFailed)
    expect(useMessagesStore(pinia).items.filter(item => item.text === copy.signInCopyFailed)).toHaveLength(1)
    expect(store.signIn?.state).toBe('waiting')
  })

  it('counts the expiry down live between poll ticks', async () => {
    mockClipboard()
    vi.useFakeTimers()
    try {
      const { wrapper, store } = setup()
      await flushPromises()
      store.signIn = deviceStatus({ expiresInSeconds: 10 })
      await flushPromises()
      expect(wrapper.get('.provider-expires').text()).toBe(`${copy.signInExpires} 10${copy.signInSeconds}`)
      await vi.advanceTimersByTimeAsync(3000)
      await nextTick()
      expect(wrapper.get('.provider-expires').text()).toBe(`${copy.signInExpires} 7${copy.signInSeconds}`)
    } finally { vi.useRealTimers() }
  })

  it.each(['cancelled', 'expired', 'denied', 'failed'] as const)(
    'clears the countdown interval once the attempt reaches state %s',
    async (state) => {
      mockClipboard()
      vi.useFakeTimers()
      try {
        const { wrapper, store } = setup()
        await flushPromises()
        store.signIn = deviceStatus({ expiresInSeconds: 30 })
        await flushPromises()
        expect(vi.getTimerCount()).toBeGreaterThan(0)
        await vi.advanceTimersByTimeAsync(PROVIDER_SIGN_IN_COUNTDOWN_TICK_MS)
        expect(wrapper.get('.provider-expires').text()).toBe(`${copy.signInExpires} 29${copy.signInSeconds}`)
        store.signIn = deviceStatus({ state, expiresInSeconds: 30 })
        await flushPromises()
        expect(vi.getTimerCount()).toBe(0)
      } finally { vi.useRealTimers() }
    },
  )

  it('offers a keyboard-reachable control that reopens the verification page for the attempt', async () => {
    mockClipboard()
    commands.openProviderSignInVerification.mockResolvedValue({ status: 'ok', data: null })
    const { wrapper, store } = setup()
    await flushPromises()
    store.signIn = deviceStatus()
    await flushPromises()
    const openButton = wrapper.findAll('button').find((button) => button.text() === copy.signInOpenVerification)
    expect(openButton).toBeDefined()
    expect(openButton!.attributes('type')).toBe('button')
    await openButton!.trigger('click')
    await flushPromises()
    expect(commands.openProviderSignInVerification).toHaveBeenCalledWith('fixture')
    expect(wrapper.find('.provider-verification-failed').exists()).toBe(false)
  })

  it('shows the failure text honestly when reopening the verification page is refused', async () => {
    mockClipboard()
    commands.openProviderSignInVerification.mockResolvedValue({
      status: 'error', error: { code: 'validation', message: 'the system browser could not be opened' },
    })
    const { wrapper, store, pinia } = setup()
    await flushPromises()
    store.signIn = deviceStatus()
    await flushPromises()
    const openButton = wrapper.findAll('button').find((button) => button.text() === copy.signInOpenVerification)
    await openButton!.trigger('click')
    await flushPromises()
    expect(useMessagesStore(pinia).items.some(item => item.text === 'the system browser could not be opened')).toBe(true)
  })

  it('starts a fresh device authorization from the sign-in action after expiry', async () => {
    const { wrapper, store, start } = setup()
    await flushPromises()
    store.signIn = deviceStatus({ state: 'expired', failure: { code: 'expired', message: 'The code expired.' } })
    await flushPromises()
    expect(wrapper.find('.provider-expired').exists()).toBe(false)
    expect(wrapper.find('.provider-expires').exists()).toBe(false)
    expect(wrapper.findAll('button').some(button => button.text() === copy.signInRetry)).toBe(false)
    const signIn = wrapper.findAll('button').find(button => button.text() === copy.signInGithub)
    expect(signIn).toBeDefined()
    await signIn!.trigger('click')
    expect(start).toHaveBeenLastCalledWith('gitHub', 'full')
  })

  it('shows the account in use refusal and asks for disconnection', async () => {
    const { wrapper, store } = setup()
    await flushPromises()
    store.signIn = deviceStatus({
      state: 'failed',
      failure: { code: 'accountInUse', message: copy.signInAccountInUse },
    })
    await nextTick()
    expect(wrapper.find('.provider-account-in-use').exists()).toBe(false)
  })
})
