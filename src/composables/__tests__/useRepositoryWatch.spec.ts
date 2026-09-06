import { flushPromises, mount } from '@vue/test-utils'
import type { VueWrapper } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, ref } from 'vue'

import { repositoryWatchStatus, useRepositoryWatch } from '@/composables/useRepositoryWatch'
import { REPOSITORY_REFRESH } from '@/constants/repositoryRefresh'

const mocks = vi.hoisted(() => ({ listen: vi.fn(), watch: vi.fn(), unwatch: vi.fn(), native: vi.fn(), stop: vi.fn() }))
vi.mock('@tauri-apps/api/core', () => ({ isTauri: mocks.native }))
vi.mock('@tauri-apps/api/event', () => ({ listen: mocks.listen }))
vi.mock('@/types/generated/bindings', () => ({ commands: { watchRepository: mocks.watch, unwatchRepository: mocks.unwatch } }))
let wrapper: VueWrapper | undefined
let receive: (event: { payload: unknown }) => void
let subscriptionId: number
beforeEach(() => {
  vi.resetAllMocks()
  subscriptionId = 0
  mocks.native.mockReturnValue(true)
  mocks.listen.mockImplementation((_event: string, callback: typeof receive) => { receive = callback; return Promise.resolve(mocks.stop) })
  mocks.watch.mockImplementation((repoPath: string, generation: number) => Promise.resolve({ status: 'ok', data: { subscription: ++subscriptionId, repoPath, generation, watchedDirectories: 3 } }))
  mocks.unwatch.mockResolvedValue({ status: 'ok', data: null })
})
afterEach(() => { wrapper?.unmount(); wrapper = undefined })
function setup() {
  const path = ref<string | null>('/repo')
  const generation = ref(1)
  const changed = vi.fn()
  wrapper = mount(defineComponent({ setup() { useRepositoryWatch(path, generation, changed); return () => null } }))
  return { path, generation, changed }
}
function event(overrides: Record<string, unknown> = {}) {
  receive({ payload: { subscription: 1, repoPath: '/repo', generation: 1, sequence: 1, error: null, ...overrides } })
}

describe('native repository invalidations', () => {
  it('accepts only the current subscription, repository, generation and newer sequence', async () => {
    const { changed } = setup()
    await flushPromises()
    expect(mocks.listen).toHaveBeenCalledWith('repository-invalidated', expect.any(Function))
    expect(mocks.watch).toHaveBeenCalledWith('/repo', 1)
    expect(repositoryWatchStatus.value.kind).toBe('active')
    event({ generation: 0 }); event({ repoPath: '/other' }); event({ subscription: 50 })
    expect(changed).not.toHaveBeenCalled()
    event(); event(); event({ sequence: 2 })
    expect(changed).toHaveBeenCalledTimes(2)
  })
  it('drops a stale subscription response and unregisters it after switching repositories', async () => {
    let resolve!: (result: unknown) => void
    mocks.watch.mockReturnValueOnce(new Promise(done => { resolve = done }))
    const { path, generation, changed } = setup()
    await flushPromises()
    path.value = '/other'; generation.value = 2
    await flushPromises()
    resolve({ status: 'ok', data: { subscription: 99, repoPath: '/repo', generation: 1, watchedDirectories: 3 } })
    await flushPromises()
    expect(mocks.unwatch).toHaveBeenCalledWith(99)
    event({ subscription: 99 })
    expect(changed).not.toHaveBeenCalled()
    event({ subscription: 1, repoPath: '/other', generation: 2 })
    expect(changed).toHaveBeenCalledTimes(1)
  })
  it('reports watcher failures while retaining the polling fallback and cleans up listeners', async () => {
    const { changed } = setup()
    await flushPromises()
    event({ error: 'Native watch limit reached.' })
    expect(repositoryWatchStatus.value.kind).toBe('polling')
    expect(repositoryWatchStatus.value.message).toContain(`every ${REPOSITORY_REFRESH.intervalMs / 1000} seconds`)
    expect(changed).toHaveBeenCalledTimes(1)
    wrapper?.unmount(); wrapper = undefined
    await flushPromises()
    expect(mocks.stop).toHaveBeenCalledTimes(1)
    expect(mocks.unwatch).toHaveBeenCalledWith(1)
    event({ sequence: 2 })
    expect(changed).toHaveBeenCalledTimes(1)
  })
  it('uses explicit polling mode outside Tauri or when native registration fails', async () => {
    mocks.native.mockReturnValue(false)
    setup()
    await flushPromises()
    expect(mocks.listen).not.toHaveBeenCalled()
    expect(repositoryWatchStatus.value.kind).toBe('polling')
    wrapper?.unmount(); wrapper = undefined
    mocks.native.mockReturnValue(true)
    mocks.watch.mockResolvedValue({ status: 'error', error: { code: 'ipc', message: 'Directory budget exceeded.' } })
    setup()
    await flushPromises()
    expect(repositoryWatchStatus.value.message).toContain('Directory budget exceeded.')
  })
})
