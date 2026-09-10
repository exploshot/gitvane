import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRemoteConnectDialog from '@/components/organisms/GcRemoteConnectDialog.vue'
import { REMOTE_CONNECT_FAILURE_COPY } from '@/constants/remoteConnect'

const commands = vi.hoisted(() => ({ registerWindow: vi.fn(), connect: vi.fn(), closeWindow: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
const navigation = vi.hoisted(() => ({ openPath: vi.fn() }))
vi.mock('@/composables/useRepositoryNavigation', () => ({ useRepositoryNavigation: () => navigation }))

const ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_12345678901'

enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.resetAllMocks()
  navigation.openPath.mockResolvedValue(undefined)
})
afterEach(() => { document.body.innerHTML = '' })

function mountDialog() {
  const pinia = createPinia()
  return mount(GcRemoteConnectDialog, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
}

async function openAndFill(wrapper: ReturnType<typeof mountDialog>, overrides: Partial<Record<'host' | 'user' | 'port' | 'path' | 'label', string | number>> = {}) {
  await wrapper.get('[data-ui="remote-connect.trigger"]').trigger('click')
  const fields = { host: 'box-96core', user: '', port: 22, path: '/home/ada/project', label: 'gitvane', ...overrides }
  await wrapper.get('[data-ui="remote-connect.host"]').setValue(fields.host)
  await wrapper.get('[data-ui="remote-connect.user"]').setValue(fields.user)
  await wrapper.get('[data-ui="remote-connect.port"]').setValue(fields.port)
  await wrapper.get('[data-ui="remote-connect.path"]').setValue(fields.path)
  await wrapper.get('[data-ui="remote-connect.label"]').setValue(fields.label)
}

describe('GcRemoteConnectDialog', () => {
  it('rejects an oversized host locally and never dispatches connect', async () => {
    const wrapper = mountDialog()
    await openAndFill(wrapper, { host: 'a'.repeat(300) })
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(commands.connect).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="remote-connect.error"]').text().length).toBeGreaterThan(0)
  })

  it('rejects a repository path with a traversal segment locally', async () => {
    const wrapper = mountDialog()
    await openAndFill(wrapper, { path: '/home/ada/../etc' })
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(commands.connect).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="remote-connect.error"]').exists()).toBe(true)
  })

  it('dispatches connect with a valid draft and opens the returned endpoint as a new tab', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'ok',
      data: {
        schemaVersion: 1, sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
        repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'gitvane' }],
      },
    })
    const wrapper = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledWith(expect.objectContaining({
      host: 'box-96core', user: null, port: 22, repository: { label: 'gitvane', path: '/home/ada/project' },
    }))
    expect(navigation.openPath).toHaveBeenCalledWith(ENDPOINT)
    expect(wrapper.find('[data-ui="remote-connect.form"]').exists()).toBe(false)
  })

  it('surfaces the typed RemoteConnectFailure copy for the failure code, not a generic message', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'error',
      error: { code: 'remote_connect', message: 'raw transport detail', remoteConnect: { schemaVersion: 1, code: 'tunnelFailed', phase: 'launch' } },
    })
    const wrapper = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-connect.error"]').text()).toBe(REMOTE_CONNECT_FAILURE_COPY.tunnelFailed)
    expect(wrapper.find('[data-ui="remote-connect.form"]').exists()).toBe(true)
  })
})
