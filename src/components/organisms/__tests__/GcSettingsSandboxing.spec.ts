import { mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { expect, it, vi } from 'vitest'

import GcSettingsSandboxing from '@/components/organisms/GcSettingsSandboxing.vue'
import { NUMERIC_SETTING_COPY, SETTINGS_VALIDATION_MESSAGE_IDENTITY } from '@/constants/settings'
import { useGuestLayersStore } from '@/stores/guestLayers'
import { useMessagesStore } from '@/stores/messages'
import { useSettingsStore } from '@/stores/settings'
import { useUserLayersStore } from '@/stores/userLayers'

it('publishes invalid sandbox input once through settings', async () => {
  const pinia = createPinia()
  const settings = useSettingsStore(pinia)
  settings.loaded = true
  settings.agentStatus = { codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: 'microVm',
    fallbackReason: null, mcpEndpointEnabled: false, mcpEndpointAddress: null }
  vi.spyOn(settings, 'loadAgentStatus').mockResolvedValue(undefined)
  vi.spyOn(useGuestLayersStore(pinia), 'load').mockResolvedValue(undefined)
  vi.spyOn(useUserLayersStore(pinia), 'load').mockResolvedValue(undefined)
  const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [pinia] } })
  const input = wrapper.get('#runtimeSeconds')
  await input.setValue('bad')
  await input.trigger('blur')
  expect(useMessagesStore(pinia).items).toHaveLength(1)
  expect(useMessagesStore(pinia).items[0]).toMatchObject({
    key: SETTINGS_VALIDATION_MESSAGE_IDENTITY.numeric('sandboxing', 'runtimeSeconds'),
    severity: 'error', text: NUMERIC_SETTING_COPY.invalid, count: 1,
  })
  wrapper.unmount()
})
