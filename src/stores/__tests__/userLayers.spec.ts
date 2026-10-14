import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { useUserLayersStore } from '@/stores/userLayers'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'

const api = vi.hoisted(() => ({ status: vi.fn(), build: vi.fn(), activate: vi.fn(), remove: vi.fn(), listenProgress: vi.fn() }))
vi.mock('@/api/userLayers', () => ({ userLayerApi: api }))

const built = {
  name: 'dev-tools', active: true, installed: true, corrupt: false, incompatible: false,
  nixpkgsRevision: 'b'.repeat(40),
  sha256: 'a'.repeat(64), bytes: 100, unverified: true,
}
const PINNED_FLAKE_REF = 'nixpkgs#ripgrep'

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
  api.status.mockResolvedValue([built])
  api.build.mockResolvedValue(built)
  api.activate.mockResolvedValue(built)
  api.remove.mockResolvedValue(undefined)
  api.listenProgress.mockResolvedValue(() => undefined)
})

describe('user layers', () => {
  it('loads installed layers and an independent empty state', async () => {
    const store = useUserLayersStore()
    await store.load()
    expect(store.phase).toBe('ready')
    expect(store.layers).toEqual([built])
    api.status.mockResolvedValueOnce([])
    await store.load()
    expect(store.phase).toBe('ready')
    expect(store.layers).toEqual([])
  })

  it('shows unavailable and publishes load failures to the message centre', async () => {
    api.status.mockRejectedValueOnce(new Error('guest path missing'))
    const store = useUserLayersStore()
    await store.load()
    expect(store.phase).toBe('unavailable')
    expect(useMessagesStore().items.length).toBeGreaterThan(0)
    expect(useMessagesStore().items.some(message => message.severity === 'error')).toBe(true)
  })

  it('builds a package layer and a flake layer through the same action', async () => {
    const store = useUserLayersStore()
    expect(await store.build({ name: 'dev-tools', packages: ['ripgrep'], flakeRef: null })).toBe(true)
    expect(api.build).toHaveBeenCalledWith({ name: 'dev-tools', packages: ['ripgrep'], flakeRef: null })
    expect(store.layers).toEqual([built])
    expect(await store.build({ name: 'dev-tools', packages: [], flakeRef: PINNED_FLAKE_REF })).toBe(true)
    expect(api.build).toHaveBeenCalledWith({ name: 'dev-tools', packages: [], flakeRef: PINNED_FLAKE_REF })
  })

  it('clears the previously active layer when a build activates another name', async () => {
    const store = useUserLayersStore()
    store.layers = [built]
    const replacement = { ...built, name: 'new-tools', sha256: 'b'.repeat(64) }
    api.build.mockResolvedValueOnce(replacement)
    expect(await store.build({ name: 'new-tools', packages: ['fd'], flakeRef: null })).toBe(true)
    expect(store.layers).toHaveLength(2)
    expect(store.layers.filter(layer => layer.active)).toEqual([replacement])
  })

  it('reports build stages to the background task', async () => {
    const store = useUserLayersStore()
    const unlisten = vi.fn()
    let completeBuild: ((status: typeof built) => void) | undefined
    api.build.mockImplementationOnce(() => new Promise<typeof built>(resolve => { completeBuild = resolve }))
    api.listenProgress.mockImplementationOnce(async (handler: (progress: { name: string, stage: string, completedUnits: number, totalUnits: number }) => void) => {
      handler({ name: 'dev-tools', stage: 'building', completedUnits: 2, totalUnits: 5 })
      return unlisten
    })
    const building = store.build({ name: 'dev-tools', packages: ['ripgrep'], flakeRef: null })
    await Promise.resolve()
    const tasks = useBackgroundTasksStore().tasks
    expect(tasks.length).toBeGreaterThan(0)
    expect(tasks[0]?.detail).toBe('Building guest layer')
    expect(tasks[0]?.progress).toEqual({ completed: 2, total: 5 })
    expect(completeBuild).toBeDefined()
    completeBuild?.(built)
    await building
    expect(unlisten).toHaveBeenCalledOnce()
  })

  it('rejects a missing package source in the message centre', async () => {
    const store = useUserLayersStore()
    expect(await store.build({ name: 'dev-tools', packages: [], flakeRef: null })).toBe(false)
    expect(await store.build({ name: 'dev-tools', packages: [], flakeRef: '' })).toBe(false)
    expect(api.build).not.toHaveBeenCalled()
    expect(useMessagesStore().items[0]?.text).toContain('exactly one package source')
  })

  it('activates and removes a layer', async () => {
    const store = useUserLayersStore()
    store.layers = [{ ...built, active: false }]
    expect(await store.activate('dev-tools')).toBe(true)
    expect(store.layers[0]?.active).toBe(true)
    expect(await store.remove('dev-tools')).toBe(true)
    expect(store.layers).toEqual([])
  })

  it('keeps failed actions in the message centre', async () => {
    const store = useUserLayersStore()
    store.layers = [built]
    api.build.mockRejectedValueOnce(new Error('builder unavailable'))
    api.activate.mockRejectedValueOnce(new Error('activation unavailable'))
    api.remove.mockRejectedValueOnce(new Error('removal unavailable'))
    expect(await store.build({ name: 'new-tools', packages: ['fd'], flakeRef: null })).toBe(false)
    expect(await store.activate('dev-tools')).toBe(false)
    expect(await store.remove('dev-tools')).toBe(false)
    expect(store.layers[0]).toEqual(built)
    expect(useMessagesStore().items.length).toBeGreaterThanOrEqual(3)
    expect(useMessagesStore().items.filter(message => message.severity === 'error').length).toBeGreaterThanOrEqual(3)
  })

  it('shows a missing builder pin as typed unavailable without activating a layer', async () => {
    const store = useUserLayersStore()
    store.layers = [built]
    api.build.mockRejectedValueOnce({
      code: 'microvm_guest_layer_unavailable', message: 'Guest layer unavailable',
    })
    expect(await store.build({ name: 'new-tools', packages: ['fd'], flakeRef: null })).toBe(false)
    expect(store.phase).toBe('unavailable')
    expect(store.layers).toEqual([built])
    const failures = useMessagesStore().items.filter(message => message.failure?.code === 'microvm_guest_layer_unavailable')
    expect(failures.length).toBe(1)
  })
})
