import { enableAutoUnmount, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import GcProgrammeRepositoryUnavailable from '@/components/molecules/GcProgrammeRepositoryUnavailable.vue'
import {
  PROGRAMME_REPOSITORY_COPY, PROGRAMME_UNAVAILABLE_KINDS, programmeUnavailableKind,
} from '@/constants/programmeRepository'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import type { RemoteConnectionHealth } from '@/stores/remoteConnections'
import { useShellStore } from '@/stores/shell'
import { programmePr } from '@/tests/support/programmeFixtures'
import type { ProgrammePr, ProgrammeRepositoryState } from '@/types/generated/bindings'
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
  { state: { kind: 'notOpenedLocally' }, label: PROGRAMME_REPOSITORY_COPY.notOpenedLocally, action: 'clone', actionLabel: PROGRAMME_REPOSITORY_COPY.clone, hostUnreachable: false },
  { state: { kind: 'unavailable', reason: 'missing' }, label: PROGRAMME_REPOSITORY_COPY.missing, action: 'open', actionLabel: PROGRAMME_REPOSITORY_COPY.open, hostUnreachable: false },
  { state: { kind: 'unavailable', reason: 'invalidRepository' }, label: PROGRAMME_REPOSITORY_COPY.invalidRepository, action: 'open', actionLabel: PROGRAMME_REPOSITORY_COPY.open, hostUnreachable: false },
  { state: { kind: 'unavailable', reason: 'permissionDenied' }, label: PROGRAMME_REPOSITORY_COPY.permissionDenied, action: 'open', actionLabel: PROGRAMME_REPOSITORY_COPY.open, hostUnreachable: false },
  { state: { kind: 'available' }, label: PROGRAMME_REPOSITORY_COPY.remoteHostUnreachable, action: 'reconnect', actionLabel: PROGRAMME_REPOSITORY_COPY.reconnect, hostUnreachable: true },
] as const satisfies readonly { state: ProgrammeRepositoryState; label: string; action: 'open' | 'clone' | 'reconnect'; actionLabel: string; hostUnreachable: boolean }[]

function prAt(localPath: string | null, state: ProgrammeRepositoryState): ProgrammePr {
  return programmePr({ repository: { owner: 'acme', name: 'core', localPath }, repositoryState: state })
}

function connect(path: string, health: RemoteConnectionHealth): void {
  useRemoteConnectionsStore().connections[path] = {
    endpoint: path, host: 'host-1', user: null, port: 22, path: '/work/core', label: 'host-1', sessionId: 'session-1',
    incarnation: 'incarnation-1', daemonVersion: '1', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health,
  }
}

function render(pr: ProgrammePr) {
  return mount(GcProgrammeRepositoryUnavailable, { props: { pr }, global: { plugins: [createPinia()] } })
}

describe('GcProgrammeRepositoryUnavailable', () => {
  beforeEach(() => {
    setActivePinia(createPinia())
    openRepositoryMock.mockReset()
    openPathMock.mockReset()
  })

  it('covers every unavailable kind', () => {
    expect(CASES.map(item => programmeUnavailableKind(item.state, item.hostUnreachable))).toEqual([...PROGRAMME_UNAVAILABLE_KINDS])
  })

  it.each(CASES)('shows the typed reason and the $action action for $label', ({ state, label, action, actionLabel, hostUnreachable }) => {
    const path = hostUnreachable ? REMOTE_PATH : LOCAL_PATH
    const pinia = createPinia()
    setActivePinia(pinia)
    if (hostUnreachable) connect(path, DISCONNECTED)
    const wrapper = mount(GcProgrammeRepositoryUnavailable, { props: { pr: prAt(path, state) }, global: { plugins: [pinia] } })
    expect(wrapper.get('[data-ui="programme.repository-unavailable"]').text()).toBe(label)
    const button = wrapper.get('[data-ui="programme.repository-action"]')
    expect(button.text()).toBe(actionLabel)
    expect(button.attributes('data-action')).toBe(action)
  })

  it('opens a known path directly and never shows the picker', async () => {
    const wrapper = render(prAt(LOCAL_PATH, { kind: 'unavailable', reason: 'missing' }))
    await wrapper.get('[data-ui="programme.repository-action"]').trigger('click')
    expect(openPathMock).toHaveBeenCalledTimes(1)
    expect(openPathMock).toHaveBeenCalledWith(LOCAL_PATH)
    expect(openRepositoryMock).not.toHaveBeenCalled()
  })

  it('opens the picker only when the path is unknown', async () => {
    const wrapper = render(prAt(null, { kind: 'unavailable', reason: 'missing' }))
    await wrapper.get('[data-ui="programme.repository-action"]').trigger('click')
    expect(openRepositoryMock).toHaveBeenCalledTimes(1)
    expect(openPathMock).not.toHaveBeenCalled()
  })

  it('requests the clone dialog for a repository that is not open locally', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const shell = useShellStore()
    const wrapper = mount(GcProgrammeRepositoryUnavailable, { props: { pr: prAt(null, { kind: 'notOpenedLocally' }) }, global: { plugins: [pinia] } })
    await wrapper.get('[data-ui="programme.repository-action"]').trigger('click')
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
    const wrapper = mount(GcProgrammeRepositoryUnavailable, { props: { pr: prAt(REMOTE_PATH, { kind: 'available' }) }, global: { plugins: [pinia] } })
    expect(wrapper.get('[data-ui="programme.repository-unavailable"]').attributes('data-unavailable-kind')).toBe('remoteHostUnreachable')
    await wrapper.get('[data-ui="programme.repository-action"]').trigger('click')
    expect(reconnect).toHaveBeenCalledTimes(1)
    expect(reconnect).toHaveBeenCalledWith(REMOTE_PATH)
    expect(openPathMock).not.toHaveBeenCalled()
    expect(openRepositoryMock).not.toHaveBeenCalled()
  })

  it('does not report a connected remote repository as unreachable', () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    connect(REMOTE_PATH, { status: 'connected' })
    const wrapper = mount(GcProgrammeRepositoryUnavailable, { props: { pr: prAt(REMOTE_PATH, { kind: 'available' }) }, global: { plugins: [pinia] } })
    expect(wrapper.find('[data-ui="programme.repository-unavailable"]').exists()).toBe(false)
  })

  it('renders nothing for an available repository', () => {
    expect(render(prAt(LOCAL_PATH, { kind: 'available' })).find('[data-ui="programme.repository-unavailable"]').exists()).toBe(false)
  })
})
