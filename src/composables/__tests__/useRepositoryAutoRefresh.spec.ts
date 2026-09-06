import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick } from 'vue'

import { useRepositoryAutoRefresh } from '@/composables/useRepositoryAutoRefresh'
import { REPOSITORY_REFRESH } from '@/constants/repositoryRefresh'
import { useRepositoryStore } from '@/stores/repository'

const { getToken } = vi.hoisted(() => ({ getToken: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getRepositoryChangeToken: getToken } }))
const TOKEN_A = 'a'.repeat(40)
const TOKEN_B = 'b'.repeat(40)
let wrapper: VueWrapper | undefined
let visibility: 'visible' | 'hidden'
beforeEach(() => {
  vi.useFakeTimers()
  getToken.mockReset().mockResolvedValue({ status: 'ok', data: TOKEN_A })
  visibility = 'visible'
  vi.spyOn(document, 'visibilityState', 'get').mockImplementation(() => visibility)
})
afterEach(() => { wrapper?.unmount(); wrapper = undefined; vi.restoreAllMocks(); vi.useRealTimers() })
function setup() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  store.$patch({ repoPath: '/repo', loadState: 'ready' })
  const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
  wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
  return { store, refresh }
}
describe('automatic repository refresh', () => {
  it('reconciles the initial token and actual changes without reloading unchanged state', async () => {
    const { refresh } = setup()
    await flushPromises()
    expect(getToken).toHaveBeenCalledWith('/repo')
    expect(refresh).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(getToken).toHaveBeenCalledTimes(2)
    expect(refresh).toHaveBeenCalledTimes(1)
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(refresh).toHaveBeenCalledTimes(2)
  })
  it('pauses when hidden and checks immediately on returning to the app', async () => {
    const { refresh } = setup()
    await flushPromises()
    visibility = 'hidden'
    document.dispatchEvent(new Event('visibilitychange'))
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs * 3)
    expect(getToken).toHaveBeenCalledTimes(1)
    visibility = 'visible'
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(2)
    wrapper!.unmount()
    wrapper = undefined
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs * 3)
    expect(getToken).toHaveBeenCalledTimes(2)
  })
  it('coalesces focus bursts and ignores an old repository token', async () => {
    let resolve!: (value: { status: 'ok'; data: string }) => void
    getToken.mockReturnValueOnce(new Promise(done => { resolve = done }))
    const { store, refresh } = setup()
    window.dispatchEvent(new Event('focus'))
    window.dispatchEvent(new Event('focus'))
    expect(getToken).toHaveBeenCalledTimes(1)
    store.repoPath = '/other'
    await nextTick()
    await flushPromises()
    expect(getToken).toHaveBeenCalledTimes(2)
    expect(refresh).toHaveBeenCalledTimes(1)
    resolve({ status: 'ok', data: TOKEN_B })
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
  })
  it('keeps each tab change token so a bare switch never refreshes', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo', loadState: 'ready' })
    store.registerTab('tab-b')
    const parked = store.tabStates['tab-b']
    if (parked === undefined) throw new Error('Missing parked tab-b state')
    expect(parked.loadState).not.toBe('ready')
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)

    store.activateTab('tab-b')
    await flushPromises()
    store.activateTab('tab-a')
    await flushPromises()
    expect(getToken).toHaveBeenCalledTimes(2)
    expect(refresh).toHaveBeenCalledTimes(1)
  })
  it('refreshes each ready tab exactly once across a round trip and skips repeat visits', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo-a', loadState: 'ready' })
    store.registerTab('tab-b')
    const parkedB = store.tabStates['tab-b']
    if (parkedB === undefined) throw new Error('Missing parked tab-b state')
    parkedB.repoPath = '/repo-b'
    parkedB.loadState = 'ready'
    const readyTabCount = Object.keys(store.tabStates).length + 1
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
    await flushPromises()

    store.activateTab('tab-b')
    await flushPromises()
    store.activateTab('tab-a')
    await flushPromises()
    store.activateTab('tab-b')
    await flushPromises()

    expect(refresh).toHaveBeenCalledTimes(readyTabCount)
  })
  it('reports failed checks and retries without accepting a malformed token', async () => {
    getToken.mockResolvedValueOnce({ status: 'ok', data: 'malformed' })
    const { store, refresh } = setup()
    await flushPromises()
    expect(store.refreshError?.code).toBe('validation')
    expect(refresh).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(refresh).toHaveBeenCalledTimes(1)
  })
  it('skips the duplicate open refresh when loadRepository seeded the same change token', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.$patch({ repoPath: '/repo', loadState: 'ready', loadChangeToken: TOKEN_A })
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
    await flushPromises()
    expect(getToken).toHaveBeenCalledWith('/repo')
    expect(refresh).not.toHaveBeenCalled()
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    expect(refresh).toHaveBeenCalledTimes(1)
  })
  it('still refreshes on open when the seeded token no longer matches the live one', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.$patch({ repoPath: '/repo', loadState: 'ready', loadChangeToken: TOKEN_A })
    const refresh = vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    getToken.mockResolvedValue({ status: 'ok', data: TOKEN_B })
    wrapper = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }), { global: { plugins: [pinia] } })
    await flushPromises()
    expect(refresh).toHaveBeenCalledTimes(1)
  })
})
