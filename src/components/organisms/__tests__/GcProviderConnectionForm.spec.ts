import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcProviderConnectionForm from '@/components/organisms/GcProviderConnectionForm.vue'
import { PROVIDER_COPY as copy } from '@/constants/providers'
import { useProvidersStore } from '@/stores/providers'

const commands = vi.hoisted(() => ({ getProviderOauthAvailability: vi.fn(), cancelProviderSignIn: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
enableAutoUnmount(afterEach)
function setup() {
  const pinia = createPinia()
  const store = useProvidersStore(pinia)
  const start = vi.spyOn(store, 'startSignIn').mockResolvedValue()
  const wrapper = mount(GcProviderConnectionForm, { props: { busy: false }, global: { plugins: [pinia] } })
  return { wrapper, store, start }
}
beforeEach(() => {
  vi.resetAllMocks()
  commands.getProviderOauthAvailability.mockResolvedValue({ status: 'ok', data: { providers: [
    { kind: 'gitHub', configured: true, configurationError: null, clientIdVariable: 'GITVANE_GITHUB_CLIENT_ID', scopes: ['repo', 'read:user'], readOnlyScopes: ['repo', 'read:user'], grant: 'deviceCode' },
    { kind: 'gitLab', configured: true, configurationError: null, clientIdVariable: 'GITVANE_GITLAB_CLIENT_ID', scopes: ['api'], readOnlyScopes: ['read_api'], grant: 'authorizationCodePkce' },
  ] } })
})

describe('provider browser connection form', () => {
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
    const { wrapper, start } = setup()
    await flushPromises()
    expect(wrapper.text()).toContain(copy.signInUnavailable)
    expect(wrapper.text()).toContain('GitHub client identifier is invalid')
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
})
