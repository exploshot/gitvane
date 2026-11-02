import { mount, flushPromises } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcSettingsAgents from '@/components/organisms/GcSettingsAgents.vue'
import GcSettingsSandboxing from '@/components/organisms/GcSettingsSandboxing.vue'
import { AGENT_SETTINGS_COPY } from '@/constants/settings'
import { useSettingsStore } from '@/stores/settings'
import { useMessagesStore } from '@/stores/messages'

const commands = vi.hoisted(() => ({
  getAgentSettingsStatus: vi.fn(), saveAppSettings: vi.fn(),
}))
const userLayers = vi.hoisted(() => ({ status: vi.fn(), build: vi.fn(), activate: vi.fn(), remove: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
vi.mock('@/api/userLayers', () => ({ userLayerApi: userLayers }))

beforeEach(() => {
  vi.resetAllMocks()
  userLayers.status.mockResolvedValue([])
  commands.getAgentSettingsStatus.mockResolvedValue({ status: 'ok', data: {
    codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: 'microVm',
    fallbackReason: null, mcpEndpointEnabled: false, mcpEndpointAddress: null,
  } })
  commands.saveAppSettings.mockResolvedValue({ status: 'ok', data: null })
})

describe('agent runtime settings', () => {
  it('keeps backend status visible when the other CLI probe is unknown', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: null, effectiveBackend: 'microVm',
      fallbackReason: null, mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const agents = mount(GcSettingsAgents, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(settings.agentStatus?.effectiveBackend).toBe('microVm')
    expect(agents.findAll('button[title="Not installed on host"]')).toHaveLength(0)
    expect(agents.findAll('button:disabled').length).toBeGreaterThan(0)
  })

  it('shows CLI installation and persists a concurrency change', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const wrapper = mount(GcSettingsAgents, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.findAll('button[title="Guest layer not installed"]')).toHaveLength(3)
    expect(wrapper.findAll('button[title="Guest layer installed"]')).toHaveLength(3)
    expect(wrapper.findAll('button[title="Not installed on host"]')).toHaveLength(0)
    expect(wrapper.findAll('button:disabled').length).toBeGreaterThan(0)
    expect(wrapper.text()).toContain('No persistent MCP endpoint')
    await wrapper.get('#agent-concurrency').setValue('3')
    await wrapper.get('#agent-concurrency').trigger('keydown.enter')
    await flushPromises()
    expect(settings.settings.agents.maxConcurrentAgents).toBe(3)
    expect(commands.saveAppSettings).toHaveBeenCalled()
  })

  it('saves both CLI model fields on blur', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const wrapper = mount(GcSettingsAgents, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.findAll('input.gc-text-input-settings')).toHaveLength(2)
    const codex = wrapper.get(`input[aria-label="${AGENT_SETTINGS_COPY.codexModel}"]`)
    const claudeCode = wrapper.get(`input[aria-label="${AGENT_SETTINGS_COPY.claudeCodeModel}"]`)

    await codex.setValue('gpt-4.1-mini')
    expect(commands.saveAppSettings).not.toHaveBeenCalled()
    await codex.trigger('blur')
    await flushPromises()
    expect(commands.saveAppSettings).toHaveBeenCalledWith(expect.objectContaining({
      agents: expect.objectContaining({ codexModel: 'gpt-4.1-mini' }),
    }))

    await claudeCode.setValue('claude-sonnet-4')
    expect(commands.saveAppSettings).toHaveBeenCalledTimes(1)
    await claudeCode.trigger('blur')
    await flushPromises()
    expect(commands.saveAppSettings).toHaveBeenCalledTimes(2)
    expect(commands.saveAppSettings).toHaveBeenLastCalledWith(expect.objectContaining({
      agents: expect.objectContaining({ codexModel: 'gpt-4.1-mini', claudeCodeModel: 'claude-sonnet-4' }),
    }))
    expect(settings.settings.agents.codexModel).toBe('gpt-4.1-mini')
    expect(settings.settings.agents.claudeCodeModel).toBe('claude-sonnet-4')
  })

  it('shows the effective backend and persists microVM limits', async () => {
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.text()).toContain('MicroVM')
    await wrapper.get('#cpuCount').setValue('3')
    await wrapper.get('#cpuCount').trigger('blur')
    await flushPromises()
    expect(settings.settings.sandboxing.cpuCount).toBe(3)
    expect(commands.saveAppSettings).toHaveBeenCalled()
  })

  it('reports host executables when the OS sandbox is the effective backend', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: 'osSandbox',
      fallbackReason: 'missingKvm', mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const wrapper = mount(GcSettingsAgents, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.findAll('button[title="Not installed on host"]')).toHaveLength(3)
    expect(wrapper.findAll('button[title="Installed on host"]')).toHaveLength(3)
    expect(wrapper.findAll('button[title^="Guest layer"]')).toHaveLength(0)
  })

  it('enables a role choice backed by an installed guest layer without a host executable', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: false, claudeCodeInstalled: true, effectiveBackend: 'microVm',
      fallbackReason: null, mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const pinia = createPinia()
    const settings = useSettingsStore(pinia)
    settings.loaded = true
    const wrapper = mount(GcSettingsAgents, { global: { plugins: [pinia] } })
    await flushPromises()
    const guestReady = wrapper.findAll('button[title="Guest layer installed"]')
    expect(guestReady).toHaveLength(3)
    expect(guestReady.every(button => button.attributes('disabled') === undefined)).toBe(true)
    const guestMissing = wrapper.findAll('button[title="Guest layer not installed"]')
    expect(guestMissing).toHaveLength(3)
    expect(guestMissing.every(button => button.attributes('disabled') !== undefined)).toBe(true)
  })

  it('shows the typed fallback reason beside the effective backend', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: true, effectiveBackend: 'osSandbox',
      fallbackReason: 'missingKvm', mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const pinia = createPinia()
    const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.text()).toContain('KVM is unavailable on this host · OS sandbox active')
  })

  it('shows a typed probe reason without claiming the OS sandbox is active', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: true, effectiveBackend: null,
      fallbackReason: 'missingEntitlement', mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.get('.bg-elev2.text-tx2').text()).toBe('Unavailable')
    expect(wrapper.text()).toContain('Virtualization entitlement is unavailable on this host.')
    expect(wrapper.text()).not.toContain('OS sandbox active')
  })

  it('sends a missing guest image without a local-task backend to the message centre', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: null,
      fallbackReason: 'missingGuestImage', mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.text()).toContain('Unavailable')
    expect(wrapper.text()).not.toContain('The packaged guest image is unavailable.')
    expect(useMessagesStore().items.some(item =>
      item.text === 'The packaged guest image is unavailable.')).toBe(true)
    expect(wrapper.text()).not.toContain('OS sandbox active')
  })

  it('shows a typed scratch cache refusal without a Debug value', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: true, effectiveBackend: null,
      fallbackReason: { scratchCacheLimit: { requested_bytes: 2, cache_bytes: 1 } },
      mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.text()).toContain('The guest image cache cannot fit the requested scratch space.')
    expect(wrapper.text()).not.toContain('[object Object]')
  })

  it('sends an unreadable CLI refusal to the message centre', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: false, claudeCodeInstalled: false, effectiveBackend: null,
      fallbackReason: { launchExecutableUnreadable: 'notADirectory' },
      mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.text()).toContain('Unavailable')
    expect(wrapper.text()).not.toContain('The selected agent CLI cannot be read.')
    expect(useMessagesStore().items.some(item =>
      item.text === 'The selected agent CLI cannot be read.')).toBe(true)
    expect(wrapper.text()).not.toContain('OS sandbox active')
  })

  it('sends a CLI path discovery failure to the message centre', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: false, claudeCodeInstalled: false, effectiveBackend: null,
      fallbackReason: { launchPathDiscoveryFailed: 'timedOut' },
      mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.text()).toContain('Unavailable')
    expect(wrapper.text()).not.toContain('The selected agent CLI path could not be discovered.')
    expect(useMessagesStore().items.some(item =>
      item.text === 'The selected agent CLI path could not be discovered.')).toBe(true)
    expect(wrapper.text()).not.toContain('OS sandbox active')
  })

  it('shows the missing Linux sidecar reason', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: false, effectiveBackend: 'osSandbox',
      fallbackReason: 'missingSidecar',
      mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.text()).toContain('The packaged Linux microVM sidecar is unavailable · OS sandbox active')
    expect(wrapper.text()).not.toContain('MicroVM isolation is unavailable on this host.')
  })

  it('sends a guest profile CLI mismatch to the message centre', async () => {
    commands.getAgentSettingsStatus.mockResolvedValueOnce({ status: 'ok', data: {
      codexInstalled: true, claudeCodeInstalled: true, effectiveBackend: null,
      fallbackReason: 'invalidGuestProtocol',
      mcpEndpointEnabled: false, mcpEndpointAddress: null,
    } })
    const wrapper = mount(GcSettingsSandboxing, { global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.text()).toContain('Unavailable')
    expect(wrapper.text()).not.toContain('The guest launch profile does not match the selected agent CLI.')
    expect(useMessagesStore().items.some(item =>
      item.text === 'The guest launch profile does not match the selected agent CLI.')).toBe(true)
    expect(wrapper.text()).not.toContain('OS sandbox active')
  })
})
