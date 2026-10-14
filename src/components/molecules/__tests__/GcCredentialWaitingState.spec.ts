import { mount } from '@vue/test-utils'
import { describe, expect, it } from 'vitest'

import GcCredentialWaitingState from '@/components/molecules/GcCredentialWaitingState.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { CREDENTIAL_STORE_COPY } from '@/constants/credentialStore'

describe('GcCredentialWaitingState', () => {
  it('centers the shared copy and emits retry from the primary action', async () => {
    const wrapper = mount(GcCredentialWaitingState)

    expect(wrapper.getComponent(GcEmptyState).props()).toMatchObject({
      icon: 'key', line: CREDENTIAL_STORE_COPY.unavailable,
      detail: CREDENTIAL_STORE_COPY.detail, layout: 'stage',
    })
    expect(wrapper.classes()).toContain('credential-waiting-state')
    expect(wrapper.findAll('button')).toHaveLength(1)
    const retry = wrapper.get('button')
    expect(retry.text()).toBe(CREDENTIAL_STORE_COPY.retryAccounts)
    expect(retry.classes()).toContain('bg-ac')
    await retry.trigger('click')
    expect(wrapper.emitted('retry')).toHaveLength(1)
  })

  it('offers account settings only when requested', async () => {
    const wrapper = mount(GcCredentialWaitingState, { props: { showAccountSettings: true, retryDisabled: true } })

    const buttons = wrapper.findAll('button')
    expect(buttons).toHaveLength(2)
    expect(buttons[0]?.attributes('disabled')).toBeDefined()
    expect(buttons[1]?.text()).toBe(CREDENTIAL_STORE_COPY.openAccountSettings)
    await buttons[1]?.trigger('click')
    expect(wrapper.emitted('openSettings')).toHaveLength(1)
  })

  it('places the waiting status beside cached review content in compact mode', () => {
    const wrapper = mount(GcCredentialWaitingState, { props: { compact: true } })

    expect(wrapper.getComponent(GcEmptyState).props('layout')).toBe('inline')
    expect(wrapper.attributes('role')).toBe('status')
    expect(wrapper.classes()).toContain('credential-waiting-state--compact')
  })
})
