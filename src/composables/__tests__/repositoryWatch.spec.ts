import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent } from 'vue'

import { useRepositoryAutoRefresh } from '@/composables/useRepositoryAutoRefresh'
import { useRepositoryStore } from '@/stores/repository'

const TOKEN = 'c'.repeat(40)

const mocks = vi.hoisted(() => ({
  listen: vi.fn(),
  watchRepository: vi.fn(),
  unwatchRepository: vi.fn(),
  getRepositoryChangeToken: vi.fn(),
  native: vi.fn(),
  windowListen: vi.fn(),
}))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: mocks.native }))
vi.mock('@tauri-apps/api/event', () => ({ listen: mocks.listen }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ listen: mocks.windowListen }) }))
vi.mock('@/types/generated/bindings', () => ({
  commands: {
    watchRepository: mocks.watchRepository,
    unwatchRepository: mocks.unwatchRepository,
    getRepositoryChangeToken: mocks.getRepositoryChangeToken,
  },
}))

let wrapper: VueWrapper | undefined
let subscriptionId: number
const subscriptionsByTab = new Map<string, number>()

beforeEach(() => {
  vi.useFakeTimers()
  vi.resetAllMocks()
  subscriptionId = 0
  subscriptionsByTab.clear()
  mocks.native.mockReturnValue(true)
  mocks.listen.mockImplementation(() => Promise.resolve(vi.fn()))
  mocks.windowListen.mockImplementation(() => Promise.resolve(vi.fn()))
  mocks.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: TOKEN })
  mocks.watchRepository.mockImplementation((repoPath: string, generation: number, tabId: string) => {
    const id = ++subscriptionId
    subscriptionsByTab.set(tabId, id)
    return Promise.resolve({ status: 'ok', data: { subscription: id, repoPath, generation, watchedDirectories: 1 } })
  })
  mocks.unwatchRepository.mockResolvedValue({ status: 'ok', data: null })
})
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.useRealTimers() })

function watchCallsFor(tabId: string) {
  return mocks.watchRepository.mock.calls.filter((call) => call[2] === tabId)
}

function mountTwoReadyTabs(): { store: ReturnType<typeof useRepositoryStore> } {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  store.registerTab('tab-a')
  store.$patch({ repoPath: '/repo-a', loadState: 'ready' })
  store.registerTab('tab-b')
  const tabB = store.tabStates['tab-b']
  if (tabB === undefined) throw new Error('Expected tab-b to be parked in tabStates')
  tabB.repoPath = '/repo-b'
  tabB.loadState = 'ready'
  vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
  wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
  return { store }
}

describe('per-tab watch subsystem isolation (NGG-240)', () => {
  it('gives two tabs their own watch status object that never cross-contaminates', async () => {
    mocks.watchRepository.mockImplementation((repoPath: string, generation: number, tabId: string) => {
      if (tabId === 'tab-b') return Promise.resolve({ status: 'error', error: { code: 'ipc', message: 'Directory budget exceeded.' } })
      const id = ++subscriptionId
      subscriptionsByTab.set(tabId, id)
      return Promise.resolve({ status: 'ok', data: { subscription: id, repoPath, generation, watchedDirectories: 1 } })
    })
    const { store } = mountTwoReadyTabs()
    await flushPromises()

    expect(watchCallsFor('tab-a')).toHaveLength(1)
    expect(watchCallsFor('tab-b')).toHaveLength(1)

    const tabA = store.resolveTab('tab-a')
    const tabB = store.resolveTab('tab-b')
    if (tabA === null || tabB === null) throw new Error('Expected both tabs to resolve')

    expect(tabA.state.watchStatus.kind).toBe('active')
    expect(tabB.state.watchStatus.kind).toBe('polling')
    expect(tabB.state.watchStatus.message).toContain('Directory budget exceeded.')
    expect(tabA.state.watchStatus).not.toBe(tabB.state.watchStatus)
    expect(tabA.state.watchStatus.kind).not.toBe(tabB.state.watchStatus.kind)
  })

  it('does not restart or tear down the other tab watch when switching the active tab', async () => {
    const { store } = mountTwoReadyTabs()
    await flushPromises()

    expect(watchCallsFor('tab-a')).toHaveLength(1)
    expect(watchCallsFor('tab-b')).toHaveLength(1)
    expect(mocks.watchRepository).toHaveBeenCalledTimes(2)

    store.activateTab('tab-b')
    await flushPromises()
    store.activateTab('tab-a')
    await flushPromises()
    store.activateTab('tab-b')
    await flushPromises()

    expect(mocks.watchRepository).toHaveBeenCalledTimes(2)
    expect(watchCallsFor('tab-a')).toHaveLength(1)
    expect(watchCallsFor('tab-b')).toHaveLength(1)
    expect(mocks.unwatchRepository).not.toHaveBeenCalled()
  })

  it('keeps a tab watch active after that tab becomes inactive', async () => {
    const { store } = mountTwoReadyTabs()
    await flushPromises()

    const initialTabA = store.resolveTab('tab-a')
    const initialTabB = store.resolveTab('tab-b')
    if (initialTabA === null || initialTabB === null) throw new Error('Expected both tabs to resolve before switching')
    expect(initialTabA.state.watchStatus.kind).toBe('active')
    expect(initialTabB.state.watchStatus.kind).toBe('active')

    store.activateTab('tab-b')
    await flushPromises()
    const backgroundedTabA = store.resolveTab('tab-a')
    if (backgroundedTabA === null) throw new Error('Expected tab-a to still resolve while parked')
    expect(backgroundedTabA.state.watchStatus.kind).toBe('active')

    store.activateTab('tab-a')
    await flushPromises()
    const backgroundedTabB = store.resolveTab('tab-b')
    if (backgroundedTabB === null) throw new Error('Expected tab-b to still resolve while parked')
    expect(backgroundedTabB.state.watchStatus.kind).toBe('active')

    expect(mocks.unwatchRepository).not.toHaveBeenCalled()
    expect(mocks.watchRepository).toHaveBeenCalledTimes(2)
  })
})
