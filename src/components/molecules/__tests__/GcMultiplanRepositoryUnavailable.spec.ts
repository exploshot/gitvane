import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import GcMultiplanRepositoryUnavailable from '@/components/molecules/GcMultiplanRepositoryUnavailable.vue'
import {
  MULTIPLAN_REPOSITORY_COPY, MULTIPLAN_UNAVAILABLE_KINDS, multiplanUnavailableKind,
} from '@/constants/multiplanRepository'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { RemoteConnectionHealth } from '@/stores/remoteConnections'
import { useShellStore } from '@/stores/shell'
import { multiplanPr } from '@/tests/support/multiplanFixtures'
import type { MultiplanPr, MultiplanRepositoryState } from '@/types/generated/bindings'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

enableAutoUnmount(afterEach)

const openRepositoryMock = vi.hoisted(() => vi.fn())
const openPathMock = vi.hoisted(() => vi.fn())
vi.mock('@/stores/openRepository', () => ({
  useOpenRepositoryStore: () => ({ createSession: () => ({ openRepository: openRepositoryMock, opening: ref(false) }) }),
}))
vi.mock('@/composables/useRepositoryNavigation', () => ({
  useRepositoryNavigation: () => ({ openPath: openPathMock }),
}))

const LOCAL_PATH = '/work/core'
const REMOTE_PATH = 'remote://host-1/work/core'
const DISCONNECTED: RemoteConnectionHealth = { status: 'disconnected', reason: 'transportLost', cause: null }

const CASES = [
  { state: { kind: 'notOpenedLocally' }, label: MULTIPLAN_REPOSITORY_COPY.notOpenedLocally, action: 'clone', actionLabel: MULTIPLAN_REPOSITORY_COPY.clone, hostUnreachable: false },
  { state: { kind: 'unavailable', reason: 'missing' }, label: MULTIPLAN_REPOSITORY_COPY.missing, action: 'open', actionLabel: MULTIPLAN_REPOSITORY_COPY.open, hostUnreachable: false },
  { state: { kind: 'unavailable', reason: 'invalidRepository' }, label: MULTIPLAN_REPOSITORY_COPY.invalidRepository, action: 'open', actionLabel: MULTIPLAN_REPOSITORY_COPY.open, hostUnreachable: false },
  { state: { kind: 'unavailable', reason: 'permissionDenied' }, label: MULTIPLAN_REPOSITORY_COPY.permissionDenied, action: 'open', actionLabel: MULTIPLAN_REPOSITORY_COPY.open, hostUnreachable: false },
  { state: { kind: 'available' }, label: MULTIPLAN_REPOSITORY_COPY.remoteHostUnreachable, action: 'reconnect', actionLabel: MULTIPLAN_REPOSITORY_COPY.reconnect, hostUnreachable: true },
] as const satisfies readonly { state: MultiplanRepositoryState; label: string; action: 'open' | 'clone' | 'reconnect'; actionLabel: string; hostUnreachable: boolean }[]

function prAt(localPath: string | null, state: MultiplanRepositoryState): MultiplanPr {
  return multiplanPr({ repository: { owner: 'acme', name: 'core', localPath }, repositoryState: state })
}

function connect(path: string, health: RemoteConnectionHealth): void {
  useRemoteConnectionsStore().connections[path] = {
    endpoint: path, host: 'host-1', user: null, port: 22, path: '/work/core', label: 'host-1', sessionId: 'session-1',
    incarnation: 'incarnation-1', daemonVersion: '1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health,
  }
}

function render(pr: MultiplanPr) {
  return mount(GcMultiplanRepositoryUnavailable, { props: { pr }, global: { plugins: [createPinia()] } })
}

describe('GcMultiplanRepositoryUnavailable', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    openRepositoryMock.mockReset()
    openPathMock.mockReset()
  })

  it('covers every unavailable kind', () => {
    expect(CASES.map(item => multiplanUnavailableKind(item.state, item.hostUnreachable))).toEqual([...MULTIPLAN_UNAVAILABLE_KINDS])
  })

  it.each(CASES)('shows the typed reason and the $action action for $label', ({ state, label, action, actionLabel, hostUnreachable }) => {
    const path = hostUnreachable ? REMOTE_PATH : LOCAL_PATH
    const pinia = createPinia()
    setActivePinia(pinia)
    if (hostUnreachable) connect(path, DISCONNECTED)
    const wrapper = mount(GcMultiplanRepositoryUnavailable, { props: { pr: prAt(path, state) }, global: { plugins: [pinia] } })
    expect(wrapper.get('[data-ui="multiplan.repository-unavailable"]').text()).toBe(label)
    const button = wrapper.get('[data-ui="multiplan.repository-action"]')
    expect(button.text()).toBe(actionLabel)
    expect(button.attributes('data-action')).toBe(action)
  })

  it('opens a known path directly and never shows the picker', async () => {
    const wrapper = render(prAt(LOCAL_PATH, { kind: 'unavailable', reason: 'missing' }))
    await wrapper.get('[data-ui="multiplan.repository-action"]').trigger('click')
    expect(openPathMock).toHaveBeenCalledTimes(1)
    expect(openPathMock).toHaveBeenCalledWith(LOCAL_PATH)
    expect(openRepositoryMock).not.toHaveBeenCalled()
  })

  it('opens the picker only when the path is unknown', async () => {
    const wrapper = render(prAt(null, { kind: 'unavailable', reason: 'missing' }))
    await wrapper.get('[data-ui="multiplan.repository-action"]').trigger('click')
    expect(openRepositoryMock).toHaveBeenCalledTimes(1)
    expect(openPathMock).not.toHaveBeenCalled()
  })

  it('requests the clone dialog for a repository that is not open locally', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const shell = useShellStore()
    const wrapper = mount(GcMultiplanRepositoryUnavailable, { props: { pr: prAt(null, { kind: 'notOpenedLocally' }) }, global: { plugins: [pinia] } })
    await wrapper.get('[data-ui="multiplan.repository-action"]').trigger('click')
    expect(shell.cloneRequestRevision).toBe(1)
    expect(openRepositoryMock).not.toHaveBeenCalled()
    expect(openPathMock).not.toHaveBeenCalled()
  })

  it('reconnects the remote endpoint when its host is unreachable', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    connect(REMOTE_PATH, DISCONNECTED)
    const connections = useRemoteConnectionsStore()
    const reconnect = vi.spyOn(connections, 'reconnectAndOpen').mockResolvedValue()
    const wrapper = mount(GcMultiplanRepositoryUnavailable, { props: { pr: prAt(REMOTE_PATH, { kind: 'available' }) }, global: { plugins: [pinia] } })
    expect(wrapper.get('[data-ui="multiplan.repository-unavailable"]').attributes('data-unavailable-kind')).toBe('remoteHostUnreachable')
    await wrapper.get('[data-ui="multiplan.repository-action"]').trigger('click')
    expect(reconnect).toHaveBeenCalledTimes(1)
    expect(reconnect).toHaveBeenCalledWith(REMOTE_PATH)
    expect(openPathMock).not.toHaveBeenCalled()
    expect(openRepositoryMock).not.toHaveBeenCalled()
  })

  it('does not report a connected remote repository as unreachable', () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    connect(REMOTE_PATH, { status: 'connected' })
    const wrapper = mount(GcMultiplanRepositoryUnavailable, { props: { pr: prAt(REMOTE_PATH, { kind: 'available' }) }, global: { plugins: [pinia] } })
    expect(wrapper.find('[data-ui="multiplan.repository-unavailable"]').exists()).toBe(false)
  })

  it('renders nothing for an available repository', () => {
    expect(render(prAt(LOCAL_PATH, { kind: 'available' })).find('[data-ui="multiplan.repository-unavailable"]').exists()).toBe(false)
  })
})
