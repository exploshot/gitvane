import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRemoteDiscoveryOperationsStore } from '@/stores/remoteDiscoveryOperations'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick, ref } from 'vue'

import GcRemoteDirectoryPathField from '@/components/organisms/GcRemoteDirectoryPathField.vue'
import type { RemoteHostCoordinates } from '@/composables/useRemoteDirectoryBrowser'
import { REMOTE_CONNECT_COPY, REMOTE_CONNECT_MESSAGE_PREFIX, REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS } from '@/constants/remoteConnect'
import { expectNoClippingAncestor, expectSurfaceStaysMountedAfterActivation } from '@/tests/harness/invariants'

const mockCommands = vi.hoisted(() => ({ listRemoteDirectory: vi.fn() }))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands({ listRemoteDirectory: mockCommands.listRemoteDirectory }) }
})

enableAutoUnmount(afterEach)
beforeEach(() => { setActivePinia(createPinia()); mockCommands.listRemoteDirectory.mockReset() })
afterEach(() => { vi.useRealTimers() })

const COORDS: RemoteHostCoordinates = { host: 'box-96core', user: null, port: 22 }

function mountField(coordinates: RemoteHostCoordinates | null = COORDS, initial = '') {
  const Host = defineComponent({
    components: { GcRemoteDirectoryPathField },
    setup() {
      return { value: ref(initial), coordinates: ref(coordinates) }
    },
    template: '<GcRemoteDirectoryPathField v-model="value" data-ui="remote-connect.path" :coordinates="coordinates" />',
  })
  return mount(Host, { attachTo: document.body })
}

function ok(path: string, entries: Array<{ name: string, kind: 'directory' | 'file' | 'symlink', isGitRepository: boolean }>, truncated = false) {
  return { status: 'ok' as const, data: { schemaVersion: 1, path, truncated, entries } }
}

describe('GcRemoteDirectoryPathField browsing', () => {
  it('gates directory results while a listing is pending', async () => {
    mockCommands.listRemoteDirectory.mockReturnValue(new Promise(() => {}))
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-ui="remote-connect.directory-loading"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.directory-list"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.directory-empty"]').exists()).toBe(false)
    expect((wrapper.get('[data-ui="remote-connect.directory-up"]').element as HTMLButtonElement).disabled).toBe(true)
  })

  it('starts at ~, lists directories only, and hides files and symlinks', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home/ada', [
      { name: 'project', kind: 'directory', isGitRepository: false },
      { name: 'notes.txt', kind: 'file', isGitRepository: false },
      { name: 'linked', kind: 'symlink', isGitRepository: false },
    ]))
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledWith(expect.objectContaining({ path: '~', host: 'box-96core' }))
    const entries = wrapper.findAll('[data-ui="remote-connect.directory-entry"]')
    expect(entries).toHaveLength(1)
    expect(entries[0]?.attributes('role')).toBe('option')
    expect(entries[0]?.text()).toContain('project')
    expect(wrapper.get('[data-ui="remote-connect.directory-current-path"]').text()).toContain('/home/ada')
  })

  it('descends into a plain directory and shows the new current path', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home/ada', [
      { name: 'project', kind: 'directory', isGitRepository: false },
    ]))
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()

    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home/ada/project', [
      { name: 'sub', kind: 'directory', isGitRepository: false },
    ]))
    await wrapper.get('[data-ui="remote-connect.directory-entry"]').trigger('click')
    await flushPromises()

    expect(mockCommands.listRemoteDirectory).toHaveBeenLastCalledWith(expect.objectContaining({ path: '/home/ada/project' }))
    expect(wrapper.get('[data-ui="remote-connect.directory-current-path"]').text()).toContain('/home/ada/project')
    expect((wrapper.get('input').element as HTMLInputElement).value).toBe('/home/ada/project/')
  })

  it('goes back up to the parent directory from a cache hit, without a second ssh round trip', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home/ada', [
      { name: 'project', kind: 'directory', isGitRepository: false },
    ]))
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()

    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home/ada/project', []))
    await wrapper.get('[data-ui="remote-connect.directory-entry"]').trigger('click')
    await flushPromises()
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(2)

    await wrapper.get('[data-ui="remote-connect.directory-up"]').trigger('click')
    await flushPromises()
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-ui="remote-connect.directory-current-path"]').text()).toContain('/home/ada')
  })

  it('a git-repository entry is directly selectable and closes the picker with the resolved path', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home/ada', [
      { name: 'gitvane', kind: 'directory', isGitRepository: true },
    ]))
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()

    await wrapper.get('[data-ui="remote-connect.directory-entry"]').trigger('click')
    await flushPromises()

    expect((wrapper.get('input').element as HTMLInputElement).value).toBe('/home/ada/gitvane')
    expect(wrapper.find('[data-ui="remote-connect.directory-picker"]').exists()).toBe(false)
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(1)
  })

  it('refreshes the root listing when browsing again', async () => {
    mockCommands.listRemoteDirectory
      .mockResolvedValueOnce(ok('/home/ada', [
        { name: 'existing', kind: 'directory', isGitRepository: true },
      ]))
      .mockResolvedValueOnce(ok('/home/ada', [
        { name: 'existing', kind: 'directory', isGitRepository: true },
        { name: 'added-remotely', kind: 'directory', isGitRepository: true },
      ]))
    const wrapper = mountField()

    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.directory-entry"]').trigger('click')
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()

    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(2)
    expect(wrapper.text()).toContain('added-remotely')
  })

  it('surfaces truncation instead of silently showing a short list', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home/ada', [
      { name: 'project', kind: 'directory', isGitRepository: false },
    ], true))
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-connect.directory-truncated"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === REMOTE_CONNECT_COPY.pickerTruncated)).toBe(true)
  })

  it('renders two different typed failures with distinct text', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValueOnce({ status: 'error', error: { code: 'remote_directory', message: 'permission denied' } })
    const permissionDenied = mountField()
    await permissionDenied.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()
    const first = (useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')

    mockCommands.listRemoteDirectory.mockResolvedValueOnce({ status: 'error', error: { code: 'remote_directory', message: 'host is unreachable' } })
    const unreachable = mountField()
    await unreachable.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()
    const second = (useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')

    expect(first).not.toBe(second)
    expect(first).toContain('permission denied')
    expect(second).toContain('host is unreachable')
  })

  it('publishes one directory failure from the owning store with the full field mounted', async () => {
    const listDirectory = vi.spyOn(useRemoteDiscoveryOperationsStore(), 'listDirectory')
    mockCommands.listRemoteDirectory.mockResolvedValueOnce({ status: 'error', error: {
      code: 'remote_directory', message: 'directory denied',
    } })
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()
    const key = JSON.stringify([REMOTE_CONNECT_MESSAGE_PREFIX, COORDS.host, COORDS.user, COORDS.port, '~'])
    expect(listDirectory).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      key, identity: { kind: 'remote-connect', subject: key }, severity: 'error',
      text: 'directory denied', count: 1,
    })])
    expect(useBackgroundTasksStore().failures).toMatchObject([{ message: 'directory denied' }])
  })

  it('supports arrow-key navigation and Enter to descend', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home/ada', [
      { name: 'alpha', kind: 'directory', isGitRepository: false },
      { name: 'beta', kind: 'directory', isGitRepository: false },
    ]))
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()

    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home/ada/beta', []))
    const input = wrapper.get('input')
    await input.trigger('keydown', { key: 'ArrowDown' })
    await input.trigger('keydown', { key: 'Enter' })
    await flushPromises()

    expect(mockCommands.listRemoteDirectory).toHaveBeenLastCalledWith(expect.objectContaining({ path: '/home/ada/beta' }))
  })

  it('cannot select an old directory after a typed path fails to list', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home', [
      { name: 'alpha', kind: 'directory', isGitRepository: true },
    ]))
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()

    vi.useFakeTimers()
    const input = wrapper.get('input')
    await input.setValue('/srv/')
    expect(wrapper.find('[data-ui="remote-connect.directory-entry"]').exists()).toBe(false)
    await input.trigger('keydown', { key: 'Enter' })
    expect((input.element as HTMLInputElement).value).toBe('/srv/')
    mockCommands.listRemoteDirectory.mockResolvedValueOnce({
      status: 'error', error: { code: 'remote_directory', message: 'permission denied' },
    })
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)
    await nextTick()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toContain('permission denied')

    await input.trigger('keydown', { key: 'Enter' })
    await nextTick()
    expect((input.element as HTMLInputElement).value).toBe('/srv/')
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(2)
  })

  it('opens the picker on activation and keeps it mounted, unclipped by any overflow-hidden ancestor', async () => {
    mockCommands.listRemoteDirectory.mockResolvedValueOnce(ok('/home/ada', [
      { name: 'project', kind: 'directory', isGitRepository: false },
    ]))
    const wrapper = mountField()
    const panel = await expectSurfaceStaysMountedAfterActivation({
      activate: () => wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click'),
      locate: () => {
        const found = wrapper.find('[data-ui="remote-connect.directory-picker"]')
        return found.exists() ? found.element : null
      },
      settle: async () => { await flushPromises() },
    })
    expectNoClippingAncestor(panel, document.body)
    expect(panel.classList.contains('gc-surface--padding-sm')).toBe(true)
  })

  it('debounces typed keystrokes into a single ssh round trip per pause', async () => {
    vi.useFakeTimers()
    mockCommands.listRemoteDirectory.mockResolvedValue(ok('/home', [{ name: 'ada', kind: 'directory', isGitRepository: false }]))
    const wrapper = mountField(COORDS)
    const input = wrapper.get('input')
    await input.setValue('/home')
    await input.setValue('/home/')
    await input.setValue('/home/a')
    expect(mockCommands.listRemoteDirectory).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(1)
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledWith(expect.objectContaining({ path: '/home' }))
  })

  it('keeps the Browse listing when a typed path was queued before Browse', async () => {
    vi.useFakeTimers()
    mockCommands.listRemoteDirectory
      .mockResolvedValueOnce(ok('/home/ada', [{ name: 'home-project', kind: 'directory', isGitRepository: false }]))
      .mockResolvedValueOnce(ok('/srv', [{ name: 'srv-project', kind: 'directory', isGitRepository: false }]))
    const wrapper = mountField()
    await wrapper.get('input').setValue('/srv/')
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await vi.advanceTimersByTimeAsync(0)
    await nextTick()

    expect(wrapper.get('[data-ui="remote-connect.directory-current-path"]').text()).toContain('/home/ada')
    expect(wrapper.get('[data-ui="remote-connect.directory-entry"]').text()).toContain('home-project')
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)

    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(1)
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledWith(expect.objectContaining({ path: '~' }))
    expect(wrapper.get('[data-ui="remote-connect.directory-current-path"]').text()).toContain('/home/ada')
    expect(wrapper.get('[data-ui="remote-connect.directory-entry"]').text()).toContain('home-project')
    expect(wrapper.text()).not.toContain('srv-project')
  })

  it('cancels a different parent queued before returning to a cached parent', async () => {
    vi.useFakeTimers()
    mockCommands.listRemoteDirectory
      .mockResolvedValueOnce(ok('/home', [{ name: 'alpha', kind: 'directory', isGitRepository: true }]))
      .mockResolvedValueOnce(ok('/srv', [{ name: 'a', kind: 'directory', isGitRepository: true }]))
    const wrapper = mountField()
    const input = wrapper.get('input')
    await input.setValue('/home/')
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)
    expect(wrapper.get('[data-ui="remote-connect.directory-entry"]').text()).toContain('alpha')

    await input.setValue('/srv/')
    await input.setValue('/home/a')
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)

    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-ui="remote-connect.directory-current-path"]').text()).toContain('/home')
    expect(wrapper.get('[data-ui="remote-connect.directory-entry"]').text()).toContain('alpha')
    await input.trigger('keydown', { key: 'Enter' })
    await nextTick()
    expect((input.element as HTMLInputElement).value).toBe('/home/alpha')
  })

  it('shows only the new host listing when the previous host responds late', async () => {
    let resolveOldHost: (value: unknown) => void = () => {}
    mockCommands.listRemoteDirectory
      .mockImplementationOnce(() => new Promise(resolve => { resolveOldHost = resolve }))
      .mockResolvedValueOnce(ok('/home/new', [{ name: 'new-project', kind: 'directory', isGitRepository: false }]))
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')

    wrapper.vm.coordinates = { ...COORDS, host: 'new-host' }
    await nextTick()
    await flushPromises()
    resolveOldHost(ok('/home/old', [{ name: 'old-project', kind: 'directory', isGitRepository: false }]))
    await flushPromises()

    expect(mockCommands.listRemoteDirectory).toHaveBeenLastCalledWith(expect.objectContaining({ host: 'new-host', path: '~' }))
    expect(wrapper.get('[data-ui="remote-connect.directory-entry"]').text()).toContain('new-project')
    expect(wrapper.text()).not.toContain('old-project')
  })

  it('keeps the new host keyboard selection when the previous host responds late', async () => {
    let resolveOldHost: (value: unknown) => void = () => {}
    mockCommands.listRemoteDirectory
      .mockImplementationOnce(() => new Promise(resolve => { resolveOldHost = resolve }))
      .mockResolvedValueOnce(ok('/home/new', [
        { name: 'alpha', kind: 'directory', isGitRepository: true },
        { name: 'beta', kind: 'directory', isGitRepository: true },
      ]))
    const wrapper = mountField()
    await wrapper.get('[data-ui="remote-connect.directory-browse"]').trigger('click')

    wrapper.vm.coordinates = { ...COORDS, host: 'new-host' }
    await nextTick()
    await flushPromises()

    const input = wrapper.get('input')
    await input.trigger('keydown', { key: 'ArrowDown' })
    expect(wrapper.findAll('[data-ui="remote-connect.directory-entry"]')[1]?.attributes('data-highlighted')).toBe('true')

    resolveOldHost(ok('/home/old', [{ name: 'old-project', kind: 'directory', isGitRepository: true }]))
    await flushPromises()

    expect(wrapper.findAll('[data-ui="remote-connect.directory-entry"]')[1]?.attributes('data-highlighted')).toBe('true')
    await input.trigger('keydown', { key: 'Enter' })
    await flushPromises()
    expect((input.element as HTMLInputElement).value).toBe('/home/new/beta')
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(2)
  })

  it('cancels a queued old-host browse and displays a rejected new-host browse', async () => {
    vi.useFakeTimers()
    mockCommands.listRemoteDirectory.mockRejectedValueOnce(new Error('new host unavailable'))
    const wrapper = mountField()
    await wrapper.get('input').setValue('/home/')
    wrapper.vm.coordinates = { ...COORDS, host: 'new-host' }
    await nextTick()
    await flushPromises()

    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toContain('new host unavailable')
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(1)
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledWith(expect.objectContaining({ host: 'new-host', path: '/home' }))
  })

  it('ignores a stale probe result once the field changes to a path that is not browsable', async () => {
    vi.useFakeTimers()
    let resolveStale: (value: unknown) => void = () => {}
    mockCommands.listRemoteDirectory.mockImplementationOnce(() => new Promise(resolve => { resolveStale = resolve }))
    const wrapper = mountField()
    const input = wrapper.get('input')
    await input.setValue('/home/ada/project/')
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)
    expect(mockCommands.listRemoteDirectory).toHaveBeenCalledTimes(1)

    await input.setValue('sample-workspace')
    resolveStale({ status: 'error', error: { code: 'remote_directory', message: '/home/ada/project does not exist' } })
    await vi.advanceTimersByTimeAsync(0)
    await nextTick()

    expect(useMessagesStore().items.filter(item => item.severity === 'error')).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(wrapper.find('[data-ui="remote-connect.directory-picker"]').exists()).toBe(false)
  })

  it('cancels a queued probe when the field changes to a path that is not browsable', async () => {
    vi.useFakeTimers()
    const wrapper = mountField()
    const input = wrapper.get('input')
    await input.setValue('/home/ada/project/')
    await input.setValue('sample-workspace')
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS * 2)

    expect(mockCommands.listRemoteDirectory).not.toHaveBeenCalled()
  })

  it('ignores a stale probe result once the field changes to another browsable parent', async () => {
    vi.useFakeTimers()
    let resolveStale: (value: unknown) => void = () => {}
    mockCommands.listRemoteDirectory.mockImplementationOnce(() => new Promise(resolve => { resolveStale = resolve }))
    const wrapper = mountField()
    const input = wrapper.get('input')
    await input.setValue('/home/ada/project/')
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)

    await input.setValue('/home/ada/projects/sample-workspace')
    resolveStale({ status: 'error', error: { code: 'remote_directory', message: '/home/ada/project does not exist' } })
    await vi.advanceTimersByTimeAsync(0)

    expect(useMessagesStore().items.filter(item => item.severity === 'error')).toHaveLength(0)
  })

  it('withdraws a settled failure when the field changes and names the submitted path in the next one', async () => {
    vi.useFakeTimers()
    mockCommands.listRemoteDirectory.mockImplementation(async (request: { path: string }) => ({
      status: 'error', error: { code: 'remote_directory', message: `${request.path} does not exist on box-96core, or is not a directory.` },
    }))
    const wrapper = mountField()
    const input = wrapper.get('input')
    await input.setValue('/home/ada/project/')
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)
    const messages = useMessagesStore()
    expect(messages.items.filter(item => item.severity === 'error').map(item => item.text))
      .toEqual(['/home/ada/project does not exist on box-96core, or is not a directory.'])

    await input.setValue('/home/ada/projects/')
    expect(messages.items.filter(item => item.severity === 'error')).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS)

    expect(messages.items.filter(item => item.severity === 'error').map(item => item.text))
      .toEqual(['/home/ada/projects does not exist on box-96core, or is not a directory.'])
  })
})
