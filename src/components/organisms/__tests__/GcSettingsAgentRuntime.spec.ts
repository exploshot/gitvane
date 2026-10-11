import { mount, flushPromises } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcSettingsAgents from '@/components/organisms/GcSettingsAgents.vue'
import GcSettingsSandboxing from '@/components/organisms/GcSettingsSandboxing.vue'
import { useSettingsStore } from '@/stores/settings'

const commands = vi.hoisted(() => ({
  getAgentSettingsStatus: vi.fn(), saveAppSettings: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

beforeEach(() => {
  vi.resetAllMocks()
  commands.getAgentSettingsStatus.mockResolvedValue({ status: 'ok', data: {
    codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: 'microVm',
    fallbackReason: null, mcpEndpointEnabled: false, mcpEndpointAddress: null,
  } })
  commands.saveAppSettings.mockResolvedValue({ status: 'ok', data: null })
})

describe('agent runtime settings', () => {
  it('shows CLI installation and persists a concurrency change', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const wrapper = mount(GcSettingsAgents, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.text()).toContain('Not installed')
    expect(wrapper.text()).toContain('No persistent MCP endpoint')
    await wrapper.get('input[type="number"]').setValue('3')
    await wrapper.findAll('button').find(button => button.text() === 'Apply')?.trigger('click')
    await flushPromises()
    expect(settings.settings.agents.maxConcurrentAgents).toBe(3)
    expect(commands.saveAppSettings).toHaveBeenCalled()
  })

  it('shows the effective backend and persists microVM limits', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.text()).toContain('MicroVM')
    await wrapper.get('input[type="number"]').setValue('3')
    await wrapper.findAll('button').find(button => button.text() === 'Apply')?.trigger('click')
    await flushPromises()
    expect(settings.settings.sandboxing.cpuCount).toBe(3)
    expect(commands.saveAppSettings).toHaveBeenCalled()
  })
})
