import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRemoteConnectionBanner from '@/components/molecules/GcRemoteConnectionBanner.vue'
import type { RemoteConnectionHealth, RemoteConnectionRecord } from '@/stores/remoteConnections'

const commands = vi.hoisted(() => ({ registerWindow: vi.fn(), connect: vi.fn(), closeWindow: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands }))
const navigation = vi.hoisted(() => ({ openPath: vi.fn() }))
vi.mock('@/composables/useRepositoryNavigation', () => ({ useRepositoryNavigation: () => navigation }))

const { useRemoteConnectionsStore } = await import('@/stores/remoteConnections')

const ENDPOINT = 'remote://16-session_a_1234567-incarnation_12345/grant_12345678901'
const HOST = 'box-96core'

enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.resetAllMocks()
  navigation.openPath.mockResolvedValue(undefined)
})

function record(health: RemoteConnectionHealth): RemoteConnectionRecord {
  return {
    endpoint: ENDPOINT, host: HOST, user: 'ada', port: 22, path: '/home/ada/project', label: 'gitvane',
    sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', health,
  }
}

function mountBanner(repoPath: string | null, health?: RemoteConnectionHealth) {
  const pinia = createPinia()
  const store = useRemoteConnectionsStore(pinia)
  if (health !== undefined) store.$patch({ connections: { [ENDPOINT]: record(health) } })
  const wrapper = mount(GcRemoteConnectionBanner, { props: { repoPath }, global: { plugins: [pinia] } })
  return { store, wrapper }
}

const BANNER_SELECTOR = '[data-ui="remote-connection.banner"]'
const ACTION_SELECTOR = '[data-ui="remote-connection.connect-again"]'

describe('GcRemoteConnectionBanner', () => {
  it('renders nothing for a null, local, connected or syncing repository path', () => {
    expect(mountBanner(null).wrapper.find(BANNER_SELECTOR).exists()).toBe(false)
    expect(mountBanner('/home/ada/local-repo').wrapper.find(BANNER_SELECTOR).exists()).toBe(false)
    expect(mountBanner(ENDPOINT, { status: 'connected' }).wrapper.find(BANNER_SELECTOR).exists()).toBe(false)
    expect(mountBanner(ENDPOINT, { status: 'invalidated', kind: 'changed' }).wrapper.find(BANNER_SELECTOR).exists()).toBe(false)
  })

  it('shows a non-blocking status banner on a terminal transport-lost disconnect, without any blocking dialog markup', () => {
    const { wrapper } = mountBanner(ENDPOINT, { status: 'disconnected', reason: 'transportLost' })
    const banner = wrapper.get(BANNER_SELECTOR)
    expect(banner.attributes('role')).toBe('status')
    expect(banner.text()).toContain(HOST)
    expect(banner.text().toLowerCase()).toContain('lost connection')
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(wrapper.find('[aria-modal]').exists()).toBe(false)
    expect(wrapper.get(ACTION_SELECTOR).text().length).toBeGreaterThan(0)
  })

  it('shows a distinct message for a deliberate, requested disconnect - still non-blocking', () => {
    const { wrapper } = mountBanner(ENDPOINT, { status: 'disconnected', reason: 'requested' })
    const banner = wrapper.get(BANNER_SELECTOR)
    expect(banner.attributes('role')).toBe('status')
    expect(banner.text()).toContain(`Disconnected from ${HOST}`)
    expect(banner.text().toLowerCase()).not.toContain('lost connection')
  })

  it('shows reconnecting without offering a duplicate manual connect', () => {
    const { wrapper } = mountBanner(ENDPOINT, { status: 'reconnecting' })
    expect(wrapper.text()).toContain(`Reconnecting to ${HOST}`)
    expect(wrapper.find(ACTION_SELECTOR).exists()).toBe(false)
  })

  it('opens a new session on "Connect again" and navigates to the new endpoint', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'ok',
      data: {
        schemaVersion: 1, sessionId: 'session_b_1234567', incarnation: 'incarnation_67890', daemonVersion: 'daemon-1',
        repositories: [{ endpoint: 'remote://16-session_b_1234567-incarnation_67890/grant_12345678901', grantId: 'grant_12345678901', label: 'gitvane' }],
      },
    })
    const { wrapper } = mountBanner(ENDPOINT, { status: 'disconnected', reason: 'transportLost' })
    await wrapper.get(ACTION_SELECTOR).trigger('click')
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledWith(expect.objectContaining({ host: HOST }))
    expect(navigation.openPath).toHaveBeenCalledWith('remote://16-session_b_1234567-incarnation_67890/grant_12345678901')
  })
})
