import { DOMWrapper, enableAutoUnmount, flushPromises, mount, shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRepoCard from '@/components/molecules/GcRepoCard.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcRecentRepositories from '@/components/organisms/GcRecentRepositories.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import GcTopBar from '@/components/organisms/GcTopBar.vue'
import { rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { useProvidersStore } from '@/stores/providers'
import { WORKSPACE_COPY } from '@/constants/dashboard'
import { REPOSITORY_UNAVAILABLE_REASON_COPY } from '@/constants/repositoryRefresh'
import { DASHBOARD_COPY } from '@/constants/copy'
import { currentRecentRepositoriesKey, currentRecentRepositoriesProfile, RECENT_REPOSITORIES_LIMIT, RECENT_REPOSITORIES_PREVIEW,
  RECENT_REPOSITORY_PATH_MAX_BYTES } from '@/constants/shell'
import { useRepositoryStore } from '@/stores/repository'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { parseRemoteRecentRepositoryUri, remoteRecentRepositoryUri, REMOTE_CONNECT_COPY,
  REMOTE_CONNECT_LIMITS, SSH_CONFIG_PORT } from '@/constants/remoteConnect'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useWorkspaceStore } from '@/stores/workspace'
import { REMOTE_CONSENT_COPY } from '@/constants/remoteDeploymentConsent'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

const { loadRecentRepositories, replaceRecentRepositories, listProviderAccounts, openRepository, canonicalizeRepositoryPath, listRepositoryGrants,
  registerWindow, connect, listSshConfigHosts, listRemoteDirectory, getJobProgress } = vi.hoisted(() => ({
  loadRecentRepositories: vi.fn(),
  replaceRecentRepositories: vi.fn(),
  listProviderAccounts: vi.fn(),
  openRepository: vi.fn(),
  canonicalizeRepositoryPath: vi.fn(),
  listRepositoryGrants: vi.fn(),
  registerWindow: vi.fn(),
  connect: vi.fn(),
  listSshConfigHosts: vi.fn(),
  listRemoteDirectory: vi.fn(),
  getJobProgress: vi.fn(),
}))

vi.mock('@/types/generated/bindings', async (importOriginal) => {
  const original = await importOriginal<typeof import('@/types/generated/bindings')>()
  return { ...original, commands: { ...original.commands, loadRecentRepositories, replaceRecentRepositories,
    listProviderAccounts,
    openRepository, canonicalizeRepositoryPath, listRepositoryGrants, registerWindow, connect, listSshConfigHosts,
    listRemoteDirectory, getJobProgress } }
})

const REMOTE_DRAFT = { host: 'remote-host', user: 'ada', port: 22, path: '/home/ada/repo', label: 'Remote repo' }
const REMOTE_RECENT_URI = remoteRecentRepositoryUri(REMOTE_DRAFT)
const LIVE_DISPLAY_PATH = `${REMOTE_DRAFT.host}:${REMOTE_DRAFT.port}:${REMOTE_DRAFT.path}`
const REMOTE_SESSION_ID = 'session_a_1234567'
const REMOTE_ENDPOINT = `remote://${REMOTE_SESSION_ID.length}-${REMOTE_SESSION_ID}-incarnation_12345/grant_12345678901`
const RECONNECTED_SESSION_ID = 'session_b_1234567'
const RECONNECTED_ENDPOINT = `remote://${RECONNECTED_SESSION_ID.length}-${RECONNECTED_SESSION_ID}-incarnation_12345/grant_12345678901`
const THIRD_SESSION_ID = 'session_c_1234567'
const THIRD_ENDPOINT = `remote://${THIRD_SESSION_ID.length}-${THIRD_SESSION_ID}-incarnation_12345/grant_12345678901`

function remoteCatalog(sessionId: string, endpoint: string) {
  return { status: 'ok', data: { schemaVersion: 1, sessionId,
    incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
    repositories: [{ endpoint, grantId: 'grant_12345678901',
      label: REMOTE_DRAFT.label, repositoryPath: REMOTE_DRAFT.path }] } }
}

enableAutoUnmount(afterEach)
beforeEach(() => {
  localStorage.removeItem(currentRecentRepositoriesKey()!)
  loadRecentRepositories.mockReset().mockResolvedValue({ status: 'ok', data: [] })
  replaceRecentRepositories.mockReset().mockResolvedValue({ status: 'ok', data: null })
  listProviderAccounts.mockReset().mockResolvedValue({ status: 'ok', data: { accounts: [], unavailable: [] } })
  openRepository.mockReset()
  canonicalizeRepositoryPath.mockReset()
  listRepositoryGrants.mockReset().mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
  registerWindow.mockReset().mockResolvedValue({ status: 'ok', data: null })
  connect.mockReset()
  getJobProgress.mockReset().mockResolvedValue({ status: 'error', error: { code: 'job_not_found', message: 'Job is not registered' } })
  listSshConfigHosts.mockReset().mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, hosts: [] } })
  listRemoteDirectory.mockReset().mockResolvedValue({ status: 'error', error: {
    code: 'remote_directory', message: 'Directory listing unavailable in fixture' } })
})
afterEach(() => vi.restoreAllMocks())

function mountRecent() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const recent = useRecentRepositories(pinia)
  const repository = useRepositoryStore(pinia)
  const wrapper = mount(GcRecentRepositories, { global: { plugins: [pinia] } })
  return { wrapper, recent, repository, pinia, toasts: useToastStore(pinia), messages: useMessagesStore(pinia) }
}

describe('GcRecentRepositories', () => {
  it('shows loading then renders cached repositories while account approval is unresolved', async () => {
    let completeRead: ((value: { status: 'ok'; data: { path: string; openedAt: number }[] }) => void) | undefined
    loadRecentRepositories.mockImplementationOnce(() => new Promise(resolve => { completeRead = resolve }))
    listProviderAccounts.mockImplementationOnce(() => new Promise(() => {}))
    const { wrapper, recent, pinia } = mountRecent()
    const providers = useProvidersStore(pinia)
    void providers.loadAccounts()
    expect(listProviderAccounts).toHaveBeenCalledOnce()
    expect(providers.accountsLoading).toBe(true)
    expect(wrapper.get('[role="status"]').text()).toContain(WORKSPACE_COPY.checking)
    expect(wrapper.text()).not.toContain(DASHBOARD_COPY.noRecent)
    const entries = Array.from({ length: RECENT_REPOSITORIES_PREVIEW }, (_, index) => ({
      path: `/repos/cached-${index}`, openedAt: index + 1,
    }))
    const population = entries.length
    expect(population).toBeGreaterThanOrEqual(2)
    const loading = recent.load()
    if (completeRead === undefined) throw new Error('Recent repository read did not start')
    completeRead({ status: 'ok', data: entries })
    await loading
    await flushPromises()
    expect(recent.repositories).toHaveLength(population)
    expect(wrapper.findAllComponents(GcRepoCard)).toHaveLength(population)
    expect(providers.accountsLoading).toBe(true)
  })
  it('reconnects a saved remote URI and opens the returned endpoint without a local picker', async () => {
    const { wrapper, recent, repository } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: REMOTE_ENDPOINT, grantId: 'grant_12345678901',
        label: REMOTE_DRAFT.label, repositoryPath: REMOTE_DRAFT.path }] } })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'ready' })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()

    const card = wrapper.getComponent(GcRepoCard)
    expect(card.props('regrant')).toBe(false)
    expect(card.get('.repo-open').text()).toBe(WORKSPACE_COPY.openRecent)
    expect(card.text()).toContain(REMOTE_DRAFT.label)
    expect(card.text()).toContain(`${REMOTE_DRAFT.host}:${REMOTE_DRAFT.path}`)
    expect(card.get('.repo-identity').text().replace(/\s+/g, ''))
      .toBe(`${REMOTE_DRAFT.label}${REMOTE_DRAFT.host}:${REMOTE_DRAFT.path}`.replace(/\s+/g, ''))
    expect(card.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="repository-unavailable-badge"]').exists()).toBe(false)
    await card.get('.repo-open').trigger('click')
    await flushPromises()

    expect(openRepository).not.toHaveBeenCalled()
    expect(connect).toHaveBeenCalledWith(expect.objectContaining({ host: REMOTE_DRAFT.host,
      user: REMOTE_DRAFT.user, port: REMOTE_DRAFT.port,
      repository: { label: REMOTE_DRAFT.label, path: REMOTE_DRAFT.path } }))
    expect(load).toHaveBeenCalledWith(REMOTE_ENDPOINT, expect.any(String), false, false)
    expect(useRemoteConnectionsStore().recordFor(REMOTE_ENDPOINT)).not.toBeNull()
  })

  it('reopens a parameterless recent as one canonical durable entry', async () => {
    const shorthand = 'remote://remote-host/home/ada/repo'
    const canonical = remoteRecentRepositoryUri({ host: REMOTE_DRAFT.host, user: '', port: SSH_CONFIG_PORT,
      path: REMOTE_DRAFT.path, label: 'repo' })
    const { wrapper, recent, repository, messages } = mountRecent()
    recent.repositories = [{ path: shorthand, openedAt: 1 }]
    connect.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: REMOTE_ENDPOINT, grantId: 'grant_12345678901',
        label: 'repo', repositoryPath: REMOTE_DRAFT.path }] } })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      repository.$patch({ repoPath, loadState: 'ready' })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()

    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    expect(connect).toHaveBeenCalledWith(expect.objectContaining({ host: REMOTE_DRAFT.host, user: null,
      port: SSH_CONFIG_PORT, repository: { label: 'repo', path: REMOTE_DRAFT.path } }))
    expect(recent.repositories).toEqual([{ path: canonical, openedAt: 1 }])
    expect(replaceRecentRepositories).toHaveBeenCalledWith(expect.anything(), [{ path: canonical, openedAt: 1 }])
    expect(messages.items).toHaveLength(0)
  })

  it('automatically reconnects a recent whose valid host resembles a session endpoint', async () => {
    const draft = { ...REMOTE_DRAFT, host: '16-abcdefghijklmnop-abcdefghijklmnop', path: '/abcdefghijklmnop' }
    const uri = remoteRecentRepositoryUri(draft)
    const { wrapper, recent, repository, pinia } = mountRecent()
    recent.repositories = [{ path: uri, openedAt: 1 }]
    connect.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: REMOTE_ENDPOINT, grantId: 'grant_12345678901',
        label: draft.label, repositoryPath: draft.path }] } })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'ready' })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()

    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    expect(connect).toHaveBeenCalledWith(expect.objectContaining({ host: draft.host,
      repository: { label: draft.label, path: draft.path } }))
    expect(load).toHaveBeenCalledWith(REMOTE_ENDPOINT, expect.any(String), false, false)
    expect(openRepository).not.toHaveBeenCalled()
    expect(useDashboardRepositoriesStore(pinia).remoteConnectRequest).toBeNull()
  })

  it('records and reopens a remote with the longest accepted path, host, and user', async () => {
    const draft = { host: 'h'.repeat(REMOTE_CONNECT_LIMITS.hostBytes),
      user: 'u'.repeat(REMOTE_CONNECT_LIMITS.userBytes), port: 65535,
      path: `/${'p'.repeat(REMOTE_CONNECT_LIMITS.pathBytes - 1)}`, label: 'Long remote' }
    const { wrapper, recent, repository, messages } = mountRecent()
    useRemoteConnectionsStore().connections[REMOTE_ENDPOINT] = {
      ...draft, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    recent.recordRepository(REMOTE_ENDPOINT, 1)
    await recent.flush()
    const uri = remoteRecentRepositoryUri(draft)
    expect(new TextEncoder().encode(draft.path)).toHaveLength(REMOTE_CONNECT_LIMITS.pathBytes)
    expect(new TextEncoder().encode(uri).length).toBeGreaterThan(REMOTE_CONNECT_LIMITS.pathBytes)
    expect(new TextEncoder().encode(uri).length).toBeLessThanOrEqual(RECENT_REPOSITORY_PATH_MAX_BYTES)
    expect(recent.repositories).toEqual([{ path: uri, openedAt: 1 }])
    expect(replaceRecentRepositories).toHaveBeenCalledWith(expect.anything(), [{ path: uri, openedAt: 1 }])
    expect(parseRemoteRecentRepositoryUri(uri)).toEqual(draft)
    connect.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: REMOTE_ENDPOINT, grantId: 'grant_12345678901',
        label: draft.label, repositoryPath: draft.path }] } })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      repository.$patch({ repoPath, loadState: 'ready' })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()
    expect(openRepository).not.toHaveBeenCalled()
    expect(connect).toHaveBeenCalledWith(expect.objectContaining({ host: draft.host,
      user: draft.user, port: draft.port,
      repository: { label: draft.label, path: draft.path } }))
    expect(messages.items).toHaveLength(0)
  })

  it('sends a failed remote reconnect to one message with a retry and no inline error', async () => {
    const { wrapper, recent, messages, toasts } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValue({ status: 'error', error: { code: 'remote_connect', message: 'Host unreachable' } })
    await wrapper.vm.$nextTick()

    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    expect(openRepository).not.toHaveBeenCalled()
    expect(connect).toHaveBeenCalledTimes(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `remote-reopen:${REMOTE_RECENT_URI}`,
      identity: { kind: 'remote-connect', subject: REMOTE_RECENT_URI }, text: 'Host unreachable',
      action: { label: REMOTE_CONNECT_COPY.retry } })
    expect(toasts.items).toHaveLength(0)
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]).toMatchObject({ repoPath: REMOTE_RECENT_URI, identityKey: REMOTE_RECENT_URI,
      message: 'Host unreachable' })
    expect(wrapper.text()).not.toContain('Host unreachable')
    const message = messages.items[0]
    if (message === undefined) throw new Error('Remote failure must have a message')
    await messages.act(message.id)
    await flushPromises()
    expect(connect).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(1)
  })

  it('keeps an early disconnect under one recent failure whose retry reconnects and opens', async () => {
    const { wrapper, recent, repository, messages, pinia } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    const catalog = { schemaVersion: 1, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: REMOTE_ENDPOINT, grantId: 'grant_12345678901',
        label: REMOTE_DRAFT.label, repositoryPath: REMOTE_DRAFT.path }] }
    let finishConnect!: (result: { status: 'ok'; data: typeof catalog }) => void
    connect.mockImplementationOnce(() => new Promise<{ status: 'ok'; data: typeof catalog }>(resolve => {
      finishConnect = resolve
    })).mockResolvedValue({ status: 'ok', data: catalog })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'ready' })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()

    await wrapper.get('.repo-open').trigger('click')
    await vi.waitFor(() => expect(connect).toHaveBeenCalledTimes(1))
    const connections = useRemoteConnectionsStore(pinia)
    connections.applyEvent({ schemaVersion: 1, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: catalog.incarnation, event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    finishConnect({ status: 'ok', data: catalog })
    await flushPromises()

    const tasks = useBackgroundTasksStore(pinia)
    expect(connections.recordFor(REMOTE_ENDPOINT)?.health.status).toBe('disconnected')
    expect(load).not.toHaveBeenCalled()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `remote-reopen:${REMOTE_RECENT_URI}`,
      identity: { kind: 'remote-connect', subject: REMOTE_RECENT_URI },
      action: { label: REMOTE_CONNECT_COPY.retry } })
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]?.identityKey).toBe(REMOTE_RECENT_URI)
    const failure = messages.items[0]
    if (failure === undefined) throw new Error('Early disconnect must have a recent failure')
    await messages.act(failure.id)
    await flushPromises()

    expect(connect).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenCalledWith(REMOTE_ENDPOINT, expect.any(String), false, false)
    expect(messages.items).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })

  it('keeps a retained remote status and error out of a closed row', async () => {
    const { wrapper, recent, repository } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    useRemoteConnectionsStore().connections[REMOTE_ENDPOINT] = {
      ...REMOTE_DRAFT, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    useWorkspaceStore().openRepositoryTab(REMOTE_ENDPOINT)
    repository.$patch({ repoPath: REMOTE_ENDPOINT, loadState: 'error',
      status: { head: 'main', headSha: null, detached: false, entries: [] },
      error: { code: 'ipc', message: 'Retained remote error' } })
    await wrapper.vm.$nextTick()

    expect(useDashboardRepositoriesStore().rows).toHaveLength(1)
    expect(useDashboardRepositoriesStore().rows[0]?.phase).toBe('remoteClosed')
    const card = wrapper.getComponent(GcRepoCard)
    expect(card.find('[role="status"]').exists()).toBe(false)
    expect(card.text()).not.toContain('Retained remote error')
    expect(card.text()).not.toContain(WORKSPACE_COPY.stale)
    expect(wrapper.find('[data-ui="repository-unavailable-badge"]').exists()).toBe(false)
  })

  it('shows the host label and remote path from the typed descriptor of a remote recent', async () => {
    const { wrapper, recent } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1,
      remote: { host: REMOTE_DRAFT.host, remotePath: REMOTE_DRAFT.path, label: REMOTE_DRAFT.label } }]
    await wrapper.vm.$nextTick()

    const rows = useDashboardRepositoriesStore().rows
    const expectedRows = 1
    expect(rows).toHaveLength(expectedRows)
    expect(rows[0]?.displayName).toBe(REMOTE_DRAFT.label)
    expect(rows[0]?.displayPath).toBe(`${REMOTE_DRAFT.host}:${REMOTE_DRAFT.path}`)
    expect(rows[0]?.phase).toBe('remoteClosed')
    const card = wrapper.getComponent(GcRepoCard)
    expect(card.text()).toContain(REMOTE_DRAFT.label)
    expect(card.text()).toContain(`${REMOTE_DRAFT.host}:${REMOTE_DRAFT.path}`)
    expect(card.text()).not.toContain('remote://')
    expect(wrapper.find('[data-ui="repository-unavailable-badge"]').exists()).toBe(false)
  })

  it('shows a typed unavailable state for a remote recent whose session ended', async () => {
    const { wrapper, recent } = mountRecent()
    recent.repositories = [{ path: REMOTE_ENDPOINT, openedAt: 1, availability: 'remoteSessionExpired' }]
    await wrapper.vm.$nextTick()

    const rows = useDashboardRepositoriesStore().rows
    const expectedRows = 1
    expect(rows).toHaveLength(expectedRows)
    expect(rows[0]?.phase).toBe('unavailable')
    expect(rows[0]?.displayPath).toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.remoteSessionExpired)
    const card = wrapper.getComponent(GcRepoCard)
    expect(card.text()).not.toContain(REMOTE_SESSION_ID)
    expect(card.text()).toContain(WORKSPACE_COPY.remoteSessionExpiredName)
    expect(wrapper.find('[data-ui="repository-unavailable-badge"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="remote-unavailable-reason"]').exists()).toBe(false)
  })

  it('shows the recorded port in the remote display path', async () => {
    const { wrapper, recent } = mountRecent()
    const port = 2222
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1,
      remote: { host: REMOTE_DRAFT.host, port, remotePath: REMOTE_DRAFT.path, label: REMOTE_DRAFT.label } }]
    await wrapper.vm.$nextTick()

    const rows = useDashboardRepositoriesStore().rows
    const expectedRows = 1
    expect(rows).toHaveLength(expectedRows)
    expect(rows[0]?.displayPath).toBe(`${REMOTE_DRAFT.host}:${port}:${REMOTE_DRAFT.path}`)
  })

  it('shows a typed unavailable state for a named host whose connection was lost', async () => {
    const { wrapper, recent } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    useRemoteConnectionsStore().connections[REMOTE_ENDPOINT] = {
      ...REMOTE_DRAFT, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'disconnected', reason: 'transportLost', cause: null },
    }
    await wrapper.vm.$nextTick()

    const rows = useDashboardRepositoriesStore().rows
    const expectedRows = 1
    expect(rows).toHaveLength(expectedRows)
    expect(rows[0]?.phase).toBe('unavailable')
    expect(rows[0]?.message).toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.remoteHostUnreachable)
    expect(wrapper.find('[data-ui="repository-unavailable-badge"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="remote-unavailable-reason"]').exists()).toBe(false)
  })

  it('prefers a live session over stale expired availability', async () => {
    const { wrapper, recent, repository } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1, availability: 'remoteSessionExpired' }]
    useRemoteConnectionsStore().connections[REMOTE_ENDPOINT] = {
      ...REMOTE_DRAFT, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    useWorkspaceStore().openRepositoryTab(REMOTE_ENDPOINT)
    repository.$patch({ repoPath: REMOTE_ENDPOINT, loadState: 'ready',
      status: { head: 'main', headSha: null, detached: false, entries: [] } })
    await wrapper.vm.$nextTick()

    const rows = useDashboardRepositoriesStore().rows
    const expectedRows = 1
    expect(rows).toHaveLength(expectedRows)
    expect(rows[0]?.phase).not.toBe('unavailable')
    expect(rows[0]?.message).not.toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.remoteSessionExpired)
    expect(rows[0]?.displayPath).toBe(LIVE_DISPLAY_PATH)
    expect(rows[0]?.displayName).toBe(REMOTE_DRAFT.label)
  })

  it('shows the host and path of a live legacy session endpoint instead of its session id', async () => {
    const { wrapper, recent, repository } = mountRecent()
    recent.repositories = [{ path: REMOTE_ENDPOINT, openedAt: 1 }]
    useRemoteConnectionsStore().connections[REMOTE_ENDPOINT] = {
      ...REMOTE_DRAFT, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    useWorkspaceStore().openRepositoryTab(REMOTE_ENDPOINT)
    repository.$patch({ repoPath: REMOTE_ENDPOINT, loadState: 'ready',
      status: { head: 'main', headSha: null, detached: false, entries: [] } })
    await wrapper.vm.$nextTick()

    const rows = useDashboardRepositoriesStore().rows
    const expectedRows = 1
    expect(rows).toHaveLength(expectedRows)
    expect(rows[0]?.displayPath).toBe(LIVE_DISPLAY_PATH)
    expect(rows[0]?.displayName).toBe(REMOTE_DRAFT.label)
    expect(wrapper.getComponent(GcRepoCard).text()).not.toContain(REMOTE_SESSION_ID)
  })

  it('shows the typed unreachable state the backend reports for a named host', async () => {
    const { wrapper, recent } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1, availability: 'remoteHostUnreachable',
      remote: { host: REMOTE_DRAFT.host, remotePath: REMOTE_DRAFT.path, label: REMOTE_DRAFT.label } }]
    await wrapper.vm.$nextTick()

    const rows = useDashboardRepositoriesStore().rows
    const expectedRows = 1
    expect(rows).toHaveLength(expectedRows)
    expect(rows[0]?.phase).toBe('unavailable')
    expect(rows[0]?.message).toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.remoteHostUnreachable)
    expect(rows[0]?.displayName).toBe(REMOTE_DRAFT.label)
    expect(rows[0]?.displayPath).toBe(`${REMOTE_DRAFT.host}:${REMOTE_DRAFT.path}`)
    expect(wrapper.find('[data-ui="repository-unavailable-badge"]').exists()).toBe(true)
  })

  it('prefers a live session over backend unreachable availability', async () => {
    const { wrapper, recent, repository } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1, availability: 'remoteHostUnreachable' }]
    useRemoteConnectionsStore().connections[REMOTE_ENDPOINT] = {
      ...REMOTE_DRAFT, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    useWorkspaceStore().openRepositoryTab(REMOTE_ENDPOINT)
    repository.$patch({ repoPath: REMOTE_ENDPOINT, loadState: 'ready',
      status: { head: 'main', headSha: null, detached: false, entries: [] } })
    await wrapper.vm.$nextTick()

    const rows = useDashboardRepositoriesStore().rows
    expect(rows[0]?.phase).not.toBe('unavailable')
    expect(rows[0]?.message).not.toBe(REPOSITORY_UNAVAILABLE_REASON_COPY.remoteHostUnreachable)
  })

  it('keeps a failed bundle verification under the recent URI alone', async () => {
    const { wrapper, recent, messages } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'failedVerification', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: REMOTE_ENDPOINT, grantId: 'grant_12345678901',
        label: REMOTE_DRAFT.label, repositoryPath: REMOTE_DRAFT.path }] } })
    await wrapper.vm.$nextTick()

    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `remote-reopen:${REMOTE_RECENT_URI}`,
      identity: { kind: 'remote-connect', subject: REMOTE_RECENT_URI },
      text: REMOTE_CONSENT_COPY.containedFailedVerification,
      action: { label: REMOTE_CONNECT_COPY.retry } })
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useBackgroundTasksStore().failures[0]?.identityKey).toBe(REMOTE_RECENT_URI)
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(openRepository).not.toHaveBeenCalled()
  })

  it('keeps a failed remotes listing under the recent identity and retries reconnect plus open', async () => {
    const { wrapper, recent, repository, messages } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: REMOTE_ENDPOINT, grantId: 'grant_12345678901',
        label: REMOTE_DRAFT.label, repositoryPath: REMOTE_DRAFT.path }] } })
    const failure = { code: 'ipc' as const, message: 'Remote config unavailable' }
    const load = vi.spyOn(repository, 'loadRepository').mockResolvedValue({ status: 'unavailable', error: failure })
    await wrapper.vm.$nextTick()

    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    const tasks = useBackgroundTasksStore()
    expect(connect).toHaveBeenCalledTimes(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `remote-reopen:${REMOTE_RECENT_URI}`,
      identity: { kind: 'remote-connect', subject: REMOTE_RECENT_URI }, text: failure.message })
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]).toMatchObject({ repoPath: REMOTE_RECENT_URI,
      identityKey: REMOTE_RECENT_URI, message: failure.message,
      messageKey: `remote-reopen:${REMOTE_RECENT_URI}` })
    const failed = tasks.failures[0]
    if (failed === undefined) throw new Error('Remote reopen must have a Background jobs failure')
    tasks.retry(failed.id)
    await flushPromises()
    expect(connect).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(1)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]?.messageKey).toBe(`remote-reopen:${REMOTE_RECENT_URI}`)
    const message = messages.items[0]
    if (message === undefined) throw new Error('Remote reopen must have a message')
    await messages.act(message.id)
    await flushPromises()
    expect(connect).toHaveBeenCalledTimes(3)
    expect(load).toHaveBeenCalledTimes(3)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.key).toBe(`remote-reopen:${REMOTE_RECENT_URI}`)
    expect(messages.items.some(item => item.key === `repository-remotes:${REMOTE_ENDPOINT}`)).toBe(false)
  })

  it('keeps a failed repository load under the recent URI and routes Connect again through its retry', async () => {
    const { wrapper, recent, repository, messages, pinia } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: REMOTE_ENDPOINT, grantId: 'grant_12345678901',
        label: REMOTE_DRAFT.label, repositoryPath: REMOTE_DRAFT.path }] } })
    const refused = { code: 'repository_not_in_session' as const, message: 'Remote session closed' }
    const load = vi.spyOn(repository, 'loadRepository').mockImplementationOnce(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'error', error: refused })
      return { status: 'unavailable', error: refused }
    }).mockImplementationOnce(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'ready', error: null })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()

    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    const tab = useWorkspaceStore(pinia).repositoryTabFor(REMOTE_ENDPOINT)
    expect(tab?.kind).toBe('repository')
    if (tab?.kind !== 'repository') throw new Error('Recent reopen must have a repository tab')
    expect(tab.recentPath).toBe(REMOTE_RECENT_URI)
    expect(recent.repositories).toEqual([{ path: REMOTE_RECENT_URI, openedAt: 1 }])
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `remote-reopen:${REMOTE_RECENT_URI}`,
      failure: { kind: 'remote-connect', repository: REMOTE_RECENT_URI }, text: refused.message })
    const view = shallowMount(GcRepositoryView, { global: { plugins: [pinia] } })
    expect(view.find('[data-ui="repo.unavailable"]').exists()).toBe(true)
    expect(view.findComponent({ name: 'GcRemoteConnectionBanner' }).exists()).toBe(false)
    expect(view.find('[data-ui="remote-connection.connect-again"]').exists()).toBe(false)
    await flushPromises()
    view.unmount()
    const retryKey = `remote-reopen:${REMOTE_RECENT_URI}`
    const tasks = useBackgroundTasksStore(pinia)
    const retryMessages = messages.items.filter(item => item.key === retryKey)
    expect(retryMessages).toHaveLength(1)
    expect(tasks.failures.some(failure => failure.messageKey === retryKey)).toBe(true)
    const otherMessages = messages.items.filter(item => item.key !== retryKey)
    const connections = useRemoteConnectionsStore(pinia)
    const endpointOnlyRetry = vi.spyOn(connections, 'connectAgain')
    const retry = retryMessages[0]?.action
    expect(retry).toBeDefined()
    await retry?.run()
    await flushPromises()

    expect(endpointOnlyRetry).not.toHaveBeenCalled()
    expect(connect).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenCalledTimes(2)
    expect(recent.repositories).toEqual([{ path: REMOTE_RECENT_URI, openedAt: 1 }])
    expect(messages.items).toEqual(otherMessages)
    expect(tasks.failures.some(failure => failure.messageKey === retryKey)).toBe(false)
  })

  it('reconnects a disconnected recent tab from its message even when cached repository data is ready', async () => {
    const { wrapper, recent, repository, messages, toasts, pinia } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValueOnce(remoteCatalog(REMOTE_SESSION_ID, REMOTE_ENDPOINT))
      .mockResolvedValueOnce(remoteCatalog(RECONNECTED_SESSION_ID, RECONNECTED_ENDPOINT))
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      repository.$patch({ repoPath, loadState: 'ready', error: null })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()
    expect(messages.items).toHaveLength(0)
    const workspace = useWorkspaceStore(pinia)
    const originalTab = workspace.repositoryTabFor(REMOTE_ENDPOINT)?.id
    if (originalTab === undefined) throw new Error('Recent reopen must retain its repository tab')

    const connections = useRemoteConnectionsStore(pinia)
    connections.applyEvent({ schemaVersion: 1, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    expect(messages.items).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    expect(messages.items[0]?.action).toBeDefined()
    await messages.items[0]?.action?.run()
    await flushPromises()

    expect(connect).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenLastCalledWith(RECONNECTED_ENDPOINT, expect.any(String), false, false)
    expect(workspace.tabs).toHaveLength(1)
    expect(workspace.tabFor(originalTab)?.repoPath).toBe(RECONNECTED_ENDPOINT)
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)
  })

  it('keeps disconnect recovery when the new session starts reconnecting during its repository load', async () => {
    const { wrapper, recent, repository, messages, toasts, pinia } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValueOnce(remoteCatalog(REMOTE_SESSION_ID, REMOTE_ENDPOINT))
      .mockResolvedValueOnce(remoteCatalog(RECONNECTED_SESSION_ID, RECONNECTED_ENDPOINT))
    let finishLoad!: () => void
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      if (repoPath === RECONNECTED_ENDPOINT) await new Promise<void>(resolve => { finishLoad = resolve })
      repository.$patch({ repoPath, loadState: 'ready', error: null })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()
    const workspace = useWorkspaceStore(pinia)
    const originalTab = workspace.repositoryTabFor(REMOTE_ENDPOINT)?.id
    if (originalTab === undefined) throw new Error('Recent reopen must retain its repository tab')

    const connections = useRemoteConnectionsStore(pinia)
    connections.applyEvent({ schemaVersion: 1, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    const retry = messages.items[0]?.action?.run()
    await vi.waitFor(() => expect(load).toHaveBeenCalledTimes(2))
    connections.applyEvent({ schemaVersion: 1, endpoint: RECONNECTED_ENDPOINT, sessionId: RECONNECTED_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'reconnecting' } })
    expect(connections.recordFor(RECONNECTED_ENDPOINT)?.health.status).toBe('reconnecting')
    finishLoad()
    await retry
    await flushPromises()

    expect(workspace.tabFor(originalTab)?.repoPath).toBe(REMOTE_ENDPOINT)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.key).toBe(`remote-disconnect:${REMOTE_ENDPOINT}`)
    expect(messages.items[0]?.action).toBeDefined()
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.key).toBe(`remote-disconnect:${REMOTE_ENDPOINT}`)
    const tasks = useBackgroundTasksStore(pinia)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
  })

  it('renews one disconnect recovery when a recent-tab reconnect fails', async () => {
    const { wrapper, recent, repository, messages, toasts, pinia } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValueOnce(remoteCatalog(REMOTE_SESSION_ID, REMOTE_ENDPOINT))
      .mockResolvedValueOnce({ status: 'error', error: { code: 'remote_connect', message: 'Connection refused' } })
      .mockResolvedValueOnce(remoteCatalog(RECONNECTED_SESSION_ID, RECONNECTED_ENDPOINT))
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      repository.$patch({ repoPath, loadState: 'ready', error: null })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()
    const workspace = useWorkspaceStore(pinia)
    const originalTab = workspace.repositoryTabFor(REMOTE_ENDPOINT)?.id
    if (originalTab === undefined) throw new Error('Recent reopen must retain its repository tab')

    const connections = useRemoteConnectionsStore(pinia)
    connections.applyEvent({ schemaVersion: 1, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    expect(messages.items).toHaveLength(1)
    const disconnect = messages.items[0]
    expect(disconnect?.action).toBeDefined()
    const disconnectId = disconnect?.id
    await disconnect?.action?.run()
    await flushPromises()

    expect(connect).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenCalledTimes(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.key).toBe(`remote-disconnect:${REMOTE_ENDPOINT}`)
    expect(messages.items[0]).toMatchObject({ id: disconnectId, count: 2, text: 'Connection refused' })
    expect(messages.items[0]?.action).toBeDefined()
    expect(toasts.items).toHaveLength(1)
    expect(workspace.tabs).toHaveLength(1)
    expect(workspace.tabFor(originalTab)?.repoPath).toBe(REMOTE_ENDPOINT)
    await messages.items[0]?.action?.run()
    await flushPromises()

    expect(connect).toHaveBeenCalledTimes(3)
    expect(load).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenLastCalledWith(RECONNECTED_ENDPOINT, expect.any(String), false, false)
    expect(workspace.tabs).toHaveLength(1)
    expect(workspace.tabFor(originalTab)?.repoPath).toBe(RECONNECTED_ENDPOINT)
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)
  })

  it('renews one disconnect recovery when the recent-tab repository load fails', async () => {
    const { wrapper, recent, repository, messages, toasts, pinia } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValueOnce(remoteCatalog(REMOTE_SESSION_ID, REMOTE_ENDPOINT))
      .mockResolvedValueOnce(remoteCatalog(RECONNECTED_SESSION_ID, RECONNECTED_ENDPOINT))
      .mockResolvedValueOnce(remoteCatalog(THIRD_SESSION_ID, THIRD_ENDPOINT))
    const refused = { code: 'repository_not_in_session' as const, message: 'Remote repository unavailable' }
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      if (repoPath === RECONNECTED_ENDPOINT) {
        repository.$patch({ repoPath, loadState: 'error', error: refused, commitGraph: [], selectedSha: null })
        return { status: 'unavailable', error: refused }
      }
      repository.$patch({ repoPath, loadState: 'ready', error: null })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()
    const workspace = useWorkspaceStore(pinia)
    const originalTab = workspace.repositoryTabFor(REMOTE_ENDPOINT)?.id
    if (originalTab === undefined) throw new Error('Recent reopen must retain its repository tab')
    repository.$patch({ commitGraph: [rootCommit], selectedSha: rootCommit.sha })

    const connections = useRemoteConnectionsStore(pinia)
    connections.applyEvent({ schemaVersion: 1, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    expect(messages.items).toHaveLength(1)
    const disconnectId = messages.items[0]?.id
    await messages.items[0]?.action?.run()
    await flushPromises()

    expect(connect).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.key).toBe(`remote-disconnect:${REMOTE_ENDPOINT}`)
    expect(messages.items[0]).toMatchObject({ id: disconnectId, count: 2, text: refused.message })
    expect(messages.items[0]?.action).toBeDefined()
    expect(toasts.items).toHaveLength(1)
    expect(workspace.tabs).toHaveLength(1)
    expect(workspace.tabFor(originalTab)?.repoPath).toBe(REMOTE_ENDPOINT)
    expect(repository.resolveTab(originalTab)?.state).toMatchObject({
      repoPath: REMOTE_ENDPOINT, loadState: 'ready', error: null,
      commitGraph: [rootCommit], selectedSha: rootCommit.sha,
    })
    await messages.items[0]?.action?.run()
    await flushPromises()

    expect(connect).toHaveBeenCalledTimes(3)
    expect(load).toHaveBeenCalledTimes(3)
    expect(load).toHaveBeenLastCalledWith(THIRD_ENDPOINT, expect.any(String), false, false)
    expect(workspace.tabs).toHaveLength(1)
    expect(workspace.tabFor(originalTab)?.repoPath).toBe(THIRD_ENDPOINT)
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)
  })

  it('keeps disconnect recovery while reopening, then retires only the recovered session', async () => {
    const { wrapper, recent, repository, messages, toasts, pinia } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValueOnce(remoteCatalog(REMOTE_SESSION_ID, REMOTE_ENDPOINT))
      .mockResolvedValueOnce(remoteCatalog(RECONNECTED_SESSION_ID, RECONNECTED_ENDPOINT))
      .mockResolvedValueOnce(remoteCatalog(THIRD_SESSION_ID, THIRD_ENDPOINT))
    let finishLoad: () => void = () => {}
    let loads = 0
    vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      loads += 1
      if (loads === 2) await new Promise<void>(resolve => { finishLoad = resolve })
      repository.$patch({ repoPath, loadState: 'ready', error: null })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    const connections = useRemoteConnectionsStore(pinia)
    connections.applyEvent({ schemaVersion: 1, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    expect(messages.items).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)

    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()
    expect(connect).toHaveBeenCalledTimes(2)
    expect(loads).toBe(2)
    await messages.items[0]?.action?.run()

    expect(messages.items).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    expect(connect).toHaveBeenCalledTimes(2)

    finishLoad()
    await flushPromises()
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)
    expect(connect).toHaveBeenCalledTimes(2)

    connections.applyEvent({ schemaVersion: 1, endpoint: RECONNECTED_ENDPOINT, sessionId: RECONNECTED_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    expect(messages.items).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    expect(await connections.connect(REMOTE_DRAFT)).not.toBeNull()
    const workspace = useWorkspaceStore(pinia)
    const connectedTab = workspace.openRepositoryTab(THIRD_ENDPOINT)
    workspace.setRepositoryTabRecentPath(connectedTab, REMOTE_RECENT_URI)
    repository.$patch({ repoPath: THIRD_ENDPOINT, loadState: 'ready', error: null })
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    expect(connect).toHaveBeenCalledTimes(3)
    expect(loads).toBe(2)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.key).toBe(`remote-disconnect:${RECONNECTED_ENDPOINT}`)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.key).toBe(`remote-disconnect:${RECONNECTED_ENDPOINT}`)
  })

  it('dismisses only the recovered session when two disconnected tabs share a recent URI', async () => {
    const { wrapper, recent, repository, messages, toasts, pinia } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValueOnce(remoteCatalog(REMOTE_SESSION_ID, REMOTE_ENDPOINT))
      .mockResolvedValueOnce(remoteCatalog(RECONNECTED_SESSION_ID, RECONNECTED_ENDPOINT))
      .mockResolvedValueOnce(remoteCatalog(THIRD_SESSION_ID, THIRD_ENDPOINT))
    vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      repository.$patch({ repoPath, loadState: 'ready', error: null })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    const connections = useRemoteConnectionsStore(pinia)
    const workspace = useWorkspaceStore(pinia)
    expect(await connections.connect(REMOTE_DRAFT)).not.toBeNull()
    const otherTab = workspace.openRepositoryTab(RECONNECTED_ENDPOINT)
    workspace.setRepositoryTabRecentPath(otherTab, REMOTE_RECENT_URI)
    connections.applyEvent({ schemaVersion: 1, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    connections.applyEvent({ schemaVersion: 1, endpoint: RECONNECTED_ENDPOINT, sessionId: RECONNECTED_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    expect(messages.items).toHaveLength(2)
    expect(toasts.items).toHaveLength(2)

    const recovering = messages.items.find(item => item.key === `remote-disconnect:${REMOTE_ENDPOINT}`)
    expect(recovering?.action).toBeDefined()
    await recovering?.action?.run()
    await flushPromises()

    expect(connect).toHaveBeenCalledTimes(3)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.key).toBe(`remote-disconnect:${RECONNECTED_ENDPOINT}`)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.key).toBe(`remote-disconnect:${RECONNECTED_ENDPOINT}`)
    expect(workspace.tabFor(otherTab)?.repoPath).toBe(RECONNECTED_ENDPOINT)
    expect(connections.recordFor(RECONNECTED_ENDPOINT)?.health.status).toBe('disconnected')
  })

  it('retires the disconnect toast when recent reconnect needs approval', async () => {
    const { wrapper, recent, repository, messages, toasts, pinia } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    connect.mockResolvedValueOnce(remoteCatalog(REMOTE_SESSION_ID, REMOTE_ENDPOINT))
      .mockResolvedValueOnce({ status: 'error', error: { code: 'remote_connect', message: 'raw',
        remoteConnect: { schemaVersion: 2, code: 'consentMissing', phase: null, exitCode: null,
          cleanupCode: null, stagingPath: null } } })
    vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      repository.$patch({ repoPath, loadState: 'ready', error: null })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    const connections = useRemoteConnectionsStore(pinia)
    connections.applyEvent({ schemaVersion: 1, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    expect(messages.items).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.action?.label).not.toBe(REMOTE_CONNECT_COPY.reviewApproval)
    await messages.items[0]?.action?.run()
    await flushPromises()

    expect(connect).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `remote-disconnect:${REMOTE_ENDPOINT}`,
      failure: { code: 'consentMissing' }, action: { label: REMOTE_CONNECT_COPY.reviewApproval } })
    expect(toasts.items).toHaveLength(0)
    await messages.items[0]?.action?.run()
    expect(useDashboardRepositoriesStore(pinia).remoteConsentRequest?.code).toBe('consentMissing')
    expect(connect).toHaveBeenCalledTimes(2)
  })

  it('shows remote reconnect progress only in Background jobs', async () => {
    const { wrapper, recent, messages, pinia } = mountRecent()
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 1 }]
    let finishConnect!: (result: { status: 'error'; error: { code: string; message: string } }) => void
    connect.mockReturnValue(new Promise(resolve => { finishConnect = resolve }))
    await wrapper.vm.$nextTick()

    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    const tasks = useBackgroundTasksStore(pinia)
    expect(connect).toHaveBeenCalledTimes(1)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]).toMatchObject({ identityKey: REMOTE_RECENT_URI, phase: 'running' })
    expect(messages.items).toHaveLength(0)
    expect(wrapper.text()).not.toContain(REMOTE_CONNECT_COPY.connecting)
    expect(wrapper.getComponent(GcRepoCard).props('disabled')).toBe(true)
    expect(wrapper.find('[data-ui="repository-unavailable-badge"]').exists()).toBe(false)

    finishConnect({ status: 'error', error: { code: 'remote_connect', message: 'Host unreachable' } })
    await flushPromises()
    expect(tasks.tasks).toHaveLength(0)
  })

  it('disables every remote Open while a connection runs and ignores a forced second Open', async () => {
    const { wrapper, recent, messages, toasts, pinia } = mountRecent()
    const other = remoteRecentRepositoryUri({ ...REMOTE_DRAFT, path: '/home/ada/other', label: 'Other repo' })
    recent.repositories = [{ path: REMOTE_RECENT_URI, openedAt: 2 }, { path: other, openedAt: 1 }]
    let finishConnect!: (result: { status: 'error'; error: { code: string; message: string } }) => void
    connect.mockReturnValue(new Promise(resolve => { finishConnect = resolve }))
    await wrapper.vm.$nextTick()

    await wrapper.findAll('.repo-open')[0]?.trigger('click')
    await flushPromises()

    const cards = wrapper.findAllComponents(GcRepoCard)
    expect(cards).toHaveLength(2)
    for (const card of cards) {
      expect(card.props('disabled')).toBe(true)
      expect((card.get('.repo-open').element as HTMLButtonElement).disabled).toBe(true)
      expect(card.get('.repo-open').text()).toBe(WORKSPACE_COPY.openRecent)
      expect(card.get('.repo-open').find('svg').exists()).toBe(false)
    }
    expect(wrapper.text()).not.toContain(REMOTE_CONNECT_COPY.connecting)
    const tasks = useBackgroundTasksStore(pinia)
    expect(tasks.tasks).toHaveLength(1)
    await useDashboardRepositoriesStore(pinia).openRecentRepository(other)
    expect(connect).toHaveBeenCalledTimes(1)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.failures).toHaveLength(0)
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)

    finishConnect({ status: 'error', error: { code: 'remote_connect', message: 'Host unreachable' } })
    await flushPromises()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.key).toBe(`remote-reopen:${REMOTE_RECENT_URI}`)
    expect(tasks.failures).toHaveLength(1)
    expect(wrapper.findAllComponents(GcRepoCard)[1]?.props('disabled')).toBe(false)
  })

  it('opens the remote connection dialog for an opaque recent without using the local picker', async () => {
    const { wrapper, recent, repository, messages, pinia } = mountRecent()
    const newEndpoint = `remote://${REMOTE_SESSION_ID.length}-${REMOTE_SESSION_ID}-incarnation_67890/grant_12345678901`
    connect.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_67890', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: newEndpoint, grantId: 'grant_12345678901',
        label: REMOTE_DRAFT.label, repositoryPath: REMOTE_DRAFT.path }] } })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'ready' })
      return { status: 'ready' }
    })
    const topbar = mount(GcTopBar, { attachTo: document.body, global: { plugins: [pinia], stubs: {
      GcWorkspaceTabs: true, GcGlobalSearch: true, GcCloneModal: true,
      GcWindowControls: true, GcNavigationHistory: true,
    } } })
    recent.repositories = [{ path: REMOTE_ENDPOINT, openedAt: 1 }]
    await wrapper.vm.$nextTick()

    expect(wrapper.getComponent(GcRepoCard).props('regrant')).toBe(false)
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    expect(openRepository).not.toHaveBeenCalled()
    expect(connect).not.toHaveBeenCalled()
    expect(messages.items).toHaveLength(0)
    expect(document.body.querySelector('[data-ui="remote-connect.body"]')).not.toBeNull()
    expect(topbar.findComponent({ name: 'GcRemoteConnectDialog' }).exists()).toBe(true)
    const body = new DOMWrapper(document.body)
    await body.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    await body.get('[data-ui="remote-connect.host"]').setValue(REMOTE_DRAFT.host)
    await body.get('[data-ui="remote-connect.user"]').setValue(REMOTE_DRAFT.user)
    await body.get('[data-ui="remote-connect.port"]').setValue(REMOTE_DRAFT.port)
    await body.get('[data-ui="remote-connect.path"]').setValue(REMOTE_DRAFT.path)
    await body.get('[data-ui="remote-connect.label"]').setValue(REMOTE_DRAFT.label)
    await body.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    expect(openRepository).not.toHaveBeenCalled()
    expect(connect).toHaveBeenCalledTimes(1)
    expect(recent.repositories).toHaveLength(1)
    expect(recent.repositories[0]?.path).toBe(REMOTE_RECENT_URI)
    expect(replaceRecentRepositories).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledWith(newEndpoint, expect.any(String), false, false)
    expect(document.body.querySelector('[data-ui="remote-connect.body"]')).toBeNull()
  })

  it('reopens a live opaque endpoint and replaces its recent entry', async () => {
    const { wrapper, recent, repository, messages, pinia } = mountRecent()
    mount(GcTopBar, { attachTo: document.body, global: { plugins: [pinia], stubs: {
      GcWorkspaceTabs: true, GcGlobalSearch: true, GcCloneModal: true,
      GcWindowControls: true, GcNavigationHistory: true,
    } } })
    recent.repositories = [{ path: REMOTE_ENDPOINT, openedAt: 1 }]
    useRemoteConnectionsStore().connections[REMOTE_ENDPOINT] = {
      ...REMOTE_DRAFT, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'ready' })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()

    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    expect(openRepository).not.toHaveBeenCalled()
    expect(connect).not.toHaveBeenCalled()
    expect(document.body.querySelector('[data-ui="remote-connect.body"]')).toBeNull()
    expect(useDashboardRepositoriesStore(pinia).remoteConnectRequest).toBeNull()
    expect(load).toHaveBeenCalledWith(REMOTE_ENDPOINT, expect.any(String), false, false)
    expect(recent.repositories).toHaveLength(1)
    expect(recent.repositories[0]?.path).toBe(REMOTE_RECENT_URI)
    expect(replaceRecentRepositories).toHaveBeenCalledTimes(1)
    expect(messages.items).toHaveLength(0)
  })

  it('keeps the recent failure while a live opaque tab is still loading', async () => {
    const { wrapper, recent, repository, messages } = mountRecent()
    recent.repositories = [{ path: REMOTE_ENDPOINT, openedAt: 1 }]
    useRemoteConnectionsStore().connections[REMOTE_ENDPOINT] = {
      ...REMOTE_DRAFT, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    const tabId = useWorkspaceStore().openRepositoryTab(REMOTE_ENDPOINT)
    const tab = repository.resolveTab(tabId)
    if (tab === null) throw new Error('Live remote must have a repository tab')
    tab.state.repoPath = REMOTE_ENDPOINT
    tab.state.loadState = 'loading'
    const load = vi.spyOn(repository, 'loadRepository')
    const dashboard = useDashboardRepositoriesStore()
    const tasks = useBackgroundTasksStore()
    const failedTask = tasks.begin({ phase: 'running', kind: 'component-progress', repoPath: REMOTE_ENDPOINT,
      subject: REMOTE_CONNECT_COPY.connecting, identityKey: REMOTE_ENDPOINT })
    dashboard.reportRemoteReopenFailure(REMOTE_ENDPOINT, WORKSPACE_COPY.remoteReopenFailed, failedTask, REMOTE_DRAFT)
    const failure = tasks.failures[0]
    const message = messages.items[0]
    if (failure === undefined || message === undefined) throw new Error('Recent reopen failure must be journaled')
    await wrapper.vm.$nextTick()

    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()

    expect(connect).not.toHaveBeenCalled()
    expect(load).not.toHaveBeenCalled()
    expect(repository.loadState).toBe('loading')
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]?.id).toBe(failure.id)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(message.id)
    expect(recent.repositories).toEqual([{ path: REMOTE_ENDPOINT, openedAt: 1 }])
  })

  it('keeps a legacy recent retry during branch checkout and upgrades it after reopening', async () => {
    const { recent, repository, messages, pinia } = mountRecent()
    const legacyPath = 'remote://remote-host/home/ada/repo'
    const draft = { host: REMOTE_DRAFT.host, user: '', port: SSH_CONFIG_PORT,
      path: REMOTE_DRAFT.path, label: 'repo' }
    recent.repositories = [{ path: legacyPath, openedAt: 1 }]
    useRemoteConnectionsStore(pinia).connections[REMOTE_ENDPOINT] = {
      ...draft, endpoint: REMOTE_ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    }
    connect.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: REMOTE_ENDPOINT, grantId: 'grant_12345678901',
        label: draft.label, repositoryPath: draft.path }] } })
    const workspace = useWorkspaceStore(pinia)
    const tabId = workspace.openRepositoryTab(REMOTE_ENDPOINT)
    const tab = repository.resolveTab(tabId)
    if (tab === null) throw new Error('Live remote must have a repository tab')
    tab.state.repoPath = REMOTE_ENDPOINT
    tab.state.loadState = 'error'
    tab.state.error = { code: 'repository_not_in_session', message: 'Remote session closed' }
    tab.state.branchCheckoutPending = true
    workspace.setRepositoryTabRecentPath(tabId, legacyPath)
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async repoPath => {
      repository.$patch({ repoPath, loadState: 'ready', error: null })
      return { status: 'ready' }
    })
    const dashboard = useDashboardRepositoriesStore(pinia)
    const tasks = useBackgroundTasksStore(pinia)
    const failedTask = tasks.begin({ phase: 'running', kind: 'component-progress', repoPath: legacyPath,
      subject: REMOTE_CONNECT_COPY.connecting, identityKey: legacyPath })
    dashboard.reportRemoteReopenFailure(legacyPath, WORKSPACE_COPY.remoteReopenFailed, failedTask, draft)
    const message = messages.items[0]
    if (message === undefined) throw new Error('Legacy recent retry must be journaled')

    await messages.act(message.id)
    await flushPromises()

    expect(load).not.toHaveBeenCalled()
    expect(connect).toHaveBeenCalledTimes(1)
    expect(tasks.tasks).toHaveLength(0)
    expect(tasks.failures).toHaveLength(1)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(message.id)
    expect(messages.items[0]?.action).toBeDefined()
    expect(recent.repositories).toEqual([{ path: legacyPath, openedAt: 1 }])

    tab.state.branchCheckoutPending = false
    await messages.act(message.id)
    await flushPromises()

    expect(recent.repositories).toEqual([{ path: remoteRecentRepositoryUri(draft), openedAt: 1 }])
    expect(connect).toHaveBeenCalledTimes(2)
    expect(load).toHaveBeenCalledTimes(1)
    expect(workspace.tabFor(tabId)?.repoPath).toBe(REMOTE_ENDPOINT)
    expect(messages.items).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })

  it('keeps local unavailable Open on the grant picker path', async () => {
    const path = '/work/missing'
    const { wrapper, recent } = mountRecent()
    recent.repositories = [{ path, openedAt: 2, availability: 'missing' },
      { path: REMOTE_RECENT_URI, openedAt: 1 }]
    openRepository.mockResolvedValue({ status: 'ok', data: null })
    connect.mockResolvedValue({ status: 'error', error: { code: 'remote_connect', message: 'Host unreachable' } })
    await wrapper.vm.$nextTick()

    const cards = wrapper.findAllComponents(GcRepoCard)
    expect(cards).toHaveLength(2)
    expect(cards[0]!.props('regrant')).toBe(true)
    await cards[0]!.get('.repo-open').trigger('click')
    await flushPromises()

    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(connect).not.toHaveBeenCalled()
    await cards[1]!.get('.repo-open').trigger('click')
    await flushPromises()
    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(connect).toHaveBeenCalledTimes(1)
  })

  it('regrants an identity-changed card, reloads grants, then opens the repository', async () => {
    const path = '/work/replaced'
    const { wrapper, recent, repository } = mountRecent()
    recent.repositories = [{ path, openedAt: 1, availability: 'identityChanged' }]
    openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path } })
    canonicalizeRepositoryPath.mockResolvedValue({ status: 'ok', data: path })
    const load = vi.spyOn(repository, 'loadRepository').mockImplementation(async (repoPath) => {
      repository.$patch({ repoPath, loadState: 'ready' })
      return { status: 'ready' }
    })
    await wrapper.vm.$nextTick()
    await wrapper.get('.repo-open').trigger('click')
    await flushPromises()
    expect(openRepository).toHaveBeenCalledTimes(1)
    expect(canonicalizeRepositoryPath).toHaveBeenCalledWith(path)
    expect(listRepositoryGrants).toHaveBeenCalledTimes(1)
    expect(load).toHaveBeenCalledWith(path, expect.any(String), true)
    expect(openRepository.mock.invocationCallOrder[0]).toBeLessThan(listRepositoryGrants.mock.invocationCallOrder[0]!)
    expect(listRepositoryGrants.mock.invocationCallOrder[0]).toBeLessThan(load.mock.invocationCallOrder[0]!)
  })
  async function removeFromMenu(wrapper: ReturnType<typeof mountRecent>['wrapper'], name: string): Promise<void> {
    const trigger = wrapper.get(`[aria-label="Repository actions: ${name}"]`)
    await trigger.trigger('click')
    const remove = document.body.querySelector<HTMLButtonElement>(`[aria-label="Remove from recents: ${name}"]`)
    expect(remove).not.toBeNull()
    remove?.click()
  }

  it('shows the complete bounded recent list and filters it by name or path', async () => {
    const { wrapper, recent } = mountRecent()
    expect(wrapper.getComponent(GcSectionHeader).props('variant')).toBe('panel')
    const paths = Array.from({ length: RECENT_REPOSITORIES_LIMIT }, (_, index) => `/work/repo-${index}`)
    paths.forEach((path, index) => recent.recordRepository(path, index))
    const population = recent.repositories.length
    expect(population).toBeGreaterThan(0)
    await wrapper.vm.$nextTick()

    expect(wrapper.findAllComponents(GcRepoCard)).toHaveLength(RECENT_REPOSITORIES_PREVIEW)
    const matchingPath = paths[0]
    if (matchingPath === undefined) throw new Error('Fixture must seed a recent path')

    await wrapper.get('input[type="search"]').setValue('repo-0')

    const matches = wrapper.findAllComponents(GcRepoCard)
    expect(matches).toHaveLength(1)
    expect(matches[0]!.text()).toContain('repo-0')
    expect(matches[0]!.text()).toContain(matchingPath)
  })

  it('shows a no-match empty state for a query outside the saved set', async () => {
    const { wrapper, recent } = mountRecent()
    recent.recordRepository('/work/alpha', 1)
    recent.recordRepository('/work/beta', 2)
    await wrapper.vm.$nextTick()

    await wrapper.get('input[type="search"]').setValue('does-not-exist')

    expect(wrapper.findAllComponents(GcRepoCard)).toHaveLength(0)
    expect(wrapper.text()).toContain(WORKSPACE_COPY.noMatches)
  })

  it('labels a missing repository path with its unavailable state', async () => {
    const { wrapper, recent } = mountRecent()
    recent.recordRepository('/work/missing', 1)
    const entry = recent.repositories[0]
    expect(entry).toBeDefined()
    if (entry === undefined) return
    entry.availability = 'missing'
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-ui="repository-unavailable-badge"]').text()).toBe(WORKSPACE_COPY.attentionBadge)
    expect(wrapper.text()).not.toContain(WORKSPACE_COPY.missingPath)
    expect(wrapper.get('.repo-open').text()).toBe(WORKSPACE_COPY.reopenRecent)
  })

  it('removes a repository from recents and offers an undo toast action', async () => {
    const { wrapper, recent, toasts } = mountRecent()
    recent.recordRepository('/work/alpha', 1)
    recent.recordRepository('/work/beta', 2)
    expect(recent.repositories.length).toBeGreaterThan(0)
    await wrapper.vm.$nextTick()

    await removeFromMenu(wrapper, 'beta')
    await recent.flush()
    await flushPromises()

    expect(recent.repositories.map(entry => entry.path)).toEqual(['/work/alpha'])
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.message).toBe('Repository removed from recents.')
    const toast = toasts.items[0]
    if (toast === undefined) throw new Error('Removing a seeded repository must show a toast')
    await toasts.act(toast.id)
    expect(recent.repositories.map(entry => entry.path)).toEqual(['/work/beta', '/work/alpha'])
  })

  it('keeps the recent and publishes one store failure when storage rejects removal', async () => {
    const { wrapper, recent, toasts, messages } = mountRecent()
    recent.recordRepository('/work/beta', 2)
    expect(recent.repositories.length).toBeGreaterThan(0)
    await wrapper.vm.$nextTick()
    await recent.flush()
    replaceRecentRepositories.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Storage blocked' } })

    await removeFromMenu(wrapper, 'beta')
    await flushPromises()

    expect(recent.repositories.map(entry => entry.path)).toEqual(['/work/beta'])
    expect(recent.storageUnavailable).toBe(true)
    expect(replaceRecentRepositories.mock.calls.length).toBeGreaterThan(0)
    expect(messages.items.length).toBeGreaterThan(0)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: JSON.stringify(['recent-repository', currentRecentRepositoriesProfile(), 'persist']), text: 'Storage blocked', count: 1 })
    expect(toasts.items.length).toBeGreaterThan(0)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.kind).toBe('error')
    expect(toasts.items[0]?.message).toBe('Storage blocked')
  })

  it('keeps a removed repository removed and publishes one store failure when Undo cannot persist', async () => {
    const { wrapper, recent, toasts, messages } = mountRecent()
    recent.recordRepository('/work/beta', 2)
    expect(recent.repositories.length).toBeGreaterThan(0)
    await wrapper.vm.$nextTick()
    await recent.flush()
    await removeFromMenu(wrapper, 'beta')
    await flushPromises()
    const undo = toasts.items[0]
    if (undo === undefined) throw new Error('Removing a seeded repository must show a toast')
    replaceRecentRepositories.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Storage blocked' } })

    await toasts.act(undo.id)
    await flushPromises()

    expect(recent.repositories).toHaveLength(0)
    expect(recent.storageUnavailable).toBe(true)
    expect(replaceRecentRepositories.mock.calls.length).toBeGreaterThan(0)
    expect(messages.items.length).toBeGreaterThan(0)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: JSON.stringify(['recent-repository', currentRecentRepositoriesProfile(), 'persist']), text: 'Storage blocked', count: 1 })
    expect(toasts.items.length).toBeGreaterThan(0)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.kind).toBe('error')
    expect(toasts.items[0]?.message).toBe('Storage blocked')
  })

  it('exposes a labeled, keyboard-operable search field and repository cards', async () => {
    const { wrapper, recent } = mountRecent()
    recent.recordRepository('/work/alpha', 1)
    recent.recordRepository('/work/beta', 2)
    await wrapper.vm.$nextTick()

    const search = wrapper.get('input[type="search"]')
    expect(search.attributes('aria-label')).toBe(WORKSPACE_COPY.filter)

    const cards = wrapper.findAllComponents(GcRepoCard)
    expect(cards.length).toBeGreaterThan(0)
    for (const card of cards) {
      const button = card.get('button')
      expect(button.element.tagName).toBe('BUTTON')
      expect(button.attributes('type')).toBe('button')
      expect(button.attributes('aria-label')).toMatch(/^(Open repository|Resume): /)
      expect(button.attributes('disabled')).toBeUndefined()
    }
  })

  it('opens from the visible Open control and from row metrics', async () => {
    const { wrapper, recent, repository } = mountRecent()
    recent.recordRepository('/work/beta', 2)
    await wrapper.vm.$nextTick()
    const card = wrapper.getComponent(GcRepoCard)

    await card.get('.repo-open').trigger('click')
    expect(card.emitted('open')).toHaveLength(1)
    repository.$patch({ loadState: 'ready' })
    await wrapper.vm.$nextTick()
    await card.trigger('click')
    expect(card.emitted('open')).toHaveLength(2)
  })

  it('disables repository cards while a load is in flight to prevent a racing second open', async () => {
    const { wrapper, recent, repository } = mountRecent()
    recent.recordRepository('/work/alpha', 1)
    await wrapper.vm.$nextTick()
    repository.$patch({ loadState: 'loading' })
    await wrapper.vm.$nextTick()

    const button = wrapper.getComponent(GcRepoCard).get('button')
    expect(button.attributes('disabled')).toBeDefined()
    expect(wrapper.get('[aria-label="Repository actions: alpha"]').attributes('disabled')).toBeDefined()
    expect(recent.repositories.map(entry => entry.path)).toEqual(['/work/alpha'])
  })

  it('shows bidi controls as escapes in repository names, paths, and labels', async () => {
    const { wrapper, recent } = mountRecent()
    const controls = ['\u061c', '\u200e', '\u200f', '\u202a', '\u202b', '\u202c', '\u202d', '\u202e', '\u2066', '\u2067', '\u2068', '\u2069']
    const path = `/qa/<img src=x onerror=alert(1)>/${controls.join('')}evil`
    recent.recordRepository(path, 1)
    await wrapper.vm.$nextTick()

    const card = wrapper.getComponent(GcRepoCard)
    const button = card.get('button')
    const escapedControls = '\\u061C\\u200E\\u200F\\u202A\\u202B\\u202C\\u202D\\u202E\\u2066\\u2067\\u2068\\u2069'
    const displayedPath = `/qa/<img src=x onerror=alert(1)>/${escapedControls}evil`

    expect(card.props('path')).toBe(displayedPath)
    expect(recent.repositories[0]?.path).toBe(path)
    expect(card.text()).toContain(displayedPath)
    expect(button.attributes('title')).toBe(displayedPath)
    expect(button.attributes('aria-label')).toContain(`${escapedControls}evil`)
    expect(card.find('img').exists()).toBe(false)
    for (const control of controls) {
      expect(card.text()).not.toContain(control)
      expect(button.attributes('title')).not.toContain(control)
      expect(button.attributes('aria-label')).not.toContain(control)
    }
  })
})
