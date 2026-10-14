import { useMessagesStore } from '@/stores/messages'
import { flushPromises, enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { IpcError, RepositoryEndpoint, Result } from '@/types/generated/bindings'

const { openRepository, canonicalizeRepositoryPath, listRepositoryGrants } = vi.hoisted(() => ({
  openRepository: vi.fn(), canonicalizeRepositoryPath: vi.fn(), listRepositoryGrants: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async (importOriginal) => {
  const actual = await importOriginal<typeof import('@/types/generated/bindings')>()
  return { ...actual, commands: { ...actual.commands, openRepository, canonicalizeRepositoryPath, listRepositoryGrants } }
})

const { default: GcTopBar } = await import('@/components/organisms/GcTopBar.vue')
const { useRepositoryStore } = await import('@/stores/repository')
const { useShellStore } = await import('@/stores/shell')

const OPEN_BUTTON = '[data-ui="repo-source.open"]'

function ok(data: RepositoryEndpoint | null): Result<RepositoryEndpoint | null, IpcError> {
  return { status: 'ok', data }
}

function mountDashboard() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const repository = useRepositoryStore(pinia)
  const shell = useShellStore(pinia)
  const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (path) => {
    repository.$patch({ repoPath: path, loadState: 'ready' })
    return { status: 'ready' }
  })
  const wrapper = mount(GcTopBar, { global: { plugins: [pinia] } })
  return { wrapper, load, shell }
}

enableAutoUnmount(afterEach)
beforeEach(() => {
  openRepository.mockReset()
  canonicalizeRepositoryPath.mockReset()
  listRepositoryGrants.mockReset().mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
})
afterEach(() => { vi.restoreAllMocks() })

describe('Dashboard central Open repository action', () => {
  it('marks Open successful only after the selected repository is handled', async () => {
    const path = '/repositories/picked'
    let completePick: (value: Result<RepositoryEndpoint | null, IpcError>) => void = () => { throw new Error('Picker did not start') }
    openRepository.mockImplementationOnce(() => new Promise<Result<RepositoryEndpoint | null, IpcError>>((resolve) => { completePick = resolve }))
    const { wrapper } = mountDashboard()
    const button = wrapper.get(OPEN_BUTTON)

    await button.trigger('click')
    expect(button.attributes('data-open-result')).toBe('pending')
    completePick(ok({ kind: 'local', path }))
    await flushPromises()
    expect(button.attributes('data-open-result')).toBe('opened')

    openRepository.mockResolvedValueOnce({ status: 'error', error: { code: 'validation', message: 'Open failed' } })
    await button.trigger('click')
    await flushPromises()
    expect(button.attributes('data-open-result')).toBe('failed')

    openRepository.mockResolvedValueOnce(ok(null))
    await button.trigger('click')
    await flushPromises()
    expect(button.attributes('data-open-result')).toBe('cancelled')
  })

  it('opens the picked repository without treating the click event as an expected path', async () => {
    const path = '/repositories/picked'
    openRepository.mockResolvedValue(ok({ kind: 'local', path }))
    const { wrapper, load, shell } = mountDashboard()

    await wrapper.get(OPEN_BUTTON).trigger('click')
    await flushPromises()

    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(openRepository.mock.calls[0]).toEqual([])
    expect(canonicalizeRepositoryPath).toHaveBeenCalledTimes(0)
    expect(load).toHaveBeenCalledTimes(1)
    expect(load.mock.calls[0]?.[0]).toBe(path)
    expect(shell.activeView).toBe('repository')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })

  it('shows the picker refusal and loads nothing', async () => {
    const refusal: IpcError = { code: 'validation', message: 'No repository was selected.' }
    openRepository.mockResolvedValue({ status: 'error', error: refusal })
    const { wrapper, load } = mountDashboard()

    await wrapper.get(OPEN_BUTTON).trigger('click')
    await flushPromises()

    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(canonicalizeRepositoryPath).toHaveBeenCalledTimes(0)
    expect(load).toHaveBeenCalledTimes(0)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === refusal.message)).toBe(true)
  })

  it('leaves the dashboard unchanged when the picker is cancelled', async () => {
    openRepository.mockResolvedValue(ok(null))
    const { wrapper, load, shell } = mountDashboard()
    const viewBefore = shell.activeView

    await wrapper.get(OPEN_BUTTON).trigger('click')
    await flushPromises()

    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledTimes(0)
    expect(shell.activeView).toBe(viewBefore)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.get(OPEN_BUTTON).attributes('disabled')).toBeUndefined()
  })
})
