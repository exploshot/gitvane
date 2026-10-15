import { flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import GcSettingsUserLayers from '@/components/organisms/GcSettingsUserLayers.vue'
import { useMessagesStore } from '@/stores/messages'

const api = vi.hoisted(() => ({ status: vi.fn(), build: vi.fn(), activate: vi.fn(), remove: vi.fn(), listenProgress: vi.fn() }))
vi.mock('@/api/userLayers', () => ({ userLayerApi: api }))

const layer = {
  name: 'dev-tools', active: false, installed: true, corrupt: false, incompatible: false,
  nixpkgsRevision: 'b'.repeat(40),
  sha256: 'a'.repeat(64), bytes: 100, unverified: true,
}
const PINNED_FLAKE_REF = 'nixpkgs#ripgrep'

beforeEach(() => {
  vi.resetAllMocks()
  api.status.mockResolvedValue([layer])
  api.build.mockResolvedValue({ ...layer, active: true })
  api.activate.mockResolvedValue({ ...layer, active: true })
  api.remove.mockResolvedValue(undefined)
  api.listenProgress.mockResolvedValue(() => undefined)
})

describe('GcSettingsUserLayers', () => {
  it('shows unverified status and activates and removes a local layer', async () => {
    const pinia = createPinia()
    const wrapper = mount(GcSettingsUserLayers, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.text()).toContain('unsupported and unverified')
    expect(wrapper.text()).toContain('dev-tools')
    expect(wrapper.text()).toContain('Unverified')
    expect(wrapper.text()).toContain(layer.sha256)
    expect(wrapper.text()).toContain('100')
    await wrapper.get('[data-ui="user-layer-activate-dev-tools"]').trigger('click')
    await flushPromises()
    expect(api.activate).toHaveBeenCalledWith('dev-tools')
    await wrapper.get('[data-ui="user-layer-remove-dev-tools"]').trigger('click')
    await flushPromises()
    expect(api.remove).toHaveBeenCalledWith('dev-tools')
    expect(wrapper.text()).toContain('No user layers built')
  })

  it('builds from package names and a flake reference', async () => {
    const wrapper = mount(GcSettingsUserLayers, { global: { plugins: [createPinia()] } })
    await flushPromises()
    await wrapper.get('#user-layer-name').setValue('dev-tools')
    await wrapper.get('#user-layer-packages').setValue('ripgrep fd')
    await wrapper.get('[data-ui="user-layer-build"]').trigger('click')
    await flushPromises()
    expect(api.build).toHaveBeenCalledWith({ name: 'dev-tools', packages: ['ripgrep', 'fd'], flakeRef: null })
    await wrapper.get('[data-segment-value="flake"]').trigger('click')
    await wrapper.get('#user-layer-name').setValue('flake-tools')
    await wrapper.get('#user-layer-flake').setValue(PINNED_FLAKE_REF)
    await wrapper.get('[data-ui="user-layer-build"]').trigger('click')
    await flushPromises()
    expect(api.build).toHaveBeenCalledWith({ name: 'flake-tools', packages: [], flakeRef: PINNED_FLAKE_REF })
  })

  it('shows unavailable without rendering an inline error', async () => {
    api.status.mockRejectedValueOnce(new Error('guest path missing'))
    const pinia = createPinia()
    const wrapper = mount(GcSettingsUserLayers, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.text()).toContain('User layers unavailable')
    expect(wrapper.text()).not.toContain('guest path missing')
    expect(useMessagesStore(pinia).items.length).toBeGreaterThan(0)
    expect(useMessagesStore(pinia).items.some(message => message.severity === 'error')).toBe(true)
  })

  it('shows typed unavailable when the builder pin is missing', async () => {
    api.build.mockRejectedValueOnce({
      code: 'microvm_guest_layer_unavailable', message: 'Guest layer unavailable',
    })
    const pinia = createPinia()
    const wrapper = mount(GcSettingsUserLayers, { global: { plugins: [pinia] } })
    await flushPromises()
    await wrapper.get('#user-layer-name').setValue('tools')
    await wrapper.get('#user-layer-packages').setValue('ripgrep')
    await wrapper.get('[data-ui="user-layer-build"]').trigger('click')
    await flushPromises()
    expect(wrapper.text()).toContain('User layers unavailable')
    expect(wrapper.text()).not.toContain('tools · Active')
    const failures = useMessagesStore(pinia).items.filter(message => message.failure?.code === 'microvm_guest_layer_unavailable')
    expect(failures.length).toBe(1)
  })

  it('keeps corrupt or unverified metadata unavailable for activation', async () => {
    api.status.mockResolvedValueOnce([{ ...layer, corrupt: true, unverified: false }])
    const wrapper = mount(GcSettingsUserLayers, { global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.text()).toContain('Unavailable')
    expect(wrapper.find('[data-ui="user-layer-activate-dev-tools"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="user-layer-remove-dev-tools"]').exists()).toBe(true)
  })

  it('labels a base revision mismatch and blocks activation', async () => {
    api.status.mockResolvedValueOnce([{ ...layer, incompatible: true, nixpkgsRevision: 'a'.repeat(40) }])
    const wrapper = mount(GcSettingsUserLayers, { global: { plugins: [createPinia()] } })
    await flushPromises()
    expect(wrapper.text()).toContain('Incompatible with current base image')
    expect(wrapper.text()).toContain('a'.repeat(40))
    expect(wrapper.find('[data-ui="user-layer-activate-dev-tools"]').exists()).toBe(false)
  })

  it('keeps controls disabled while status loads', async () => {
    let finish: (value: typeof layer[]) => void = () => undefined
    api.status.mockReturnValueOnce(new Promise<typeof layer[]>(resolve => { finish = resolve }))
    const wrapper = mount(GcSettingsUserLayers, { global: { plugins: [createPinia()] } })
    expect(wrapper.get('[data-ui="user-layer-build"]').attributes('disabled')).toBeDefined()
    finish([])
    await flushPromises()
    expect(wrapper.get('[data-ui="user-layer-build"]').attributes('disabled')).toBeUndefined()
  })

  it('keeps invalid input in the message centre', async () => {
    const pinia = createPinia()
    const wrapper = mount(GcSettingsUserLayers, { global: { plugins: [pinia] } })
    await flushPromises()
    await wrapper.get('[data-ui="user-layer-build"]').trigger('click')
    await flushPromises()
    expect(api.build).not.toHaveBeenCalled()
    expect(wrapper.text()).not.toContain('Enter a valid layer name')
    expect(useMessagesStore(pinia).items.length).toBeGreaterThan(0)
  })
})
