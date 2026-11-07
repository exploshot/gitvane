import { DOMWrapper, enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { createPinia, setActivePinia, type Pinia } from 'pinia'
import { useMessagesStore as createMessagesStore } from '@/stores/messages'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcRemoteConnectDialog from '@/components/organisms/GcRemoteConnectDialog.vue'
import {
  REMOTE_CONNECT_COPY, REMOTE_CONNECT_FAILURE_COPY, REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS, REMOTE_DISCONNECT_COPY,
  SSH_CONFIG_PORT, remoteRecentRepositoryUri,
} from '@/constants/remoteConnect'
import { REMOTE_PROTOCOL_VERSION } from '@/constants/remoteProtocol'
import { REMOTE_CONSENT_COPY } from '@/constants/remoteDeploymentConsent'
import { useRemoteConnectionsStore as createRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRecentRepositories as createRecentRepositories } from '@/stores/recentRepositories'
import { useBackgroundTasksStore as createBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useDashboardRepositoriesStore as createDashboardRepositoriesStore } from '@/stores/dashboardRepositories'
import { useToastStore as createToastStore } from '@/stores/toasts'
import { useWorkspaceStore as createWorkspaceStore } from '@/stores/workspace'
import { expectNoClippingAncestor } from '@/tests/harness/invariants'

const commands = vi.hoisted(() => ({
  registerWindow: vi.fn(), connect: vi.fn(), closeWindow: vi.fn(), listSshConfigHosts: vi.fn(),
  listRemoteDirectory: vi.fn(), prepareRemoteDeploymentConsent: vi.fn(), grantRemoteDeploymentConsent: vi.fn(),
  loadRecentRepositories: vi.fn(), replaceRecentRepositories: vi.fn(), listRepositoryGrants: vi.fn(),
  getJobProgress: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
const navigation = vi.hoisted(() => ({ openPath: vi.fn() }))
vi.mock('@/composables/useRepositoryNavigation', () => ({ useRepositoryNavigation: () => navigation }))

const REMOTE_SESSION_ID = 'session_a_1234567'
const ENDPOINT = `remote://${REMOTE_SESSION_ID.length}-${REMOTE_SESSION_ID}-incarnation_12345/grant_12345678901`

enableAutoUnmount(afterEach)
let testPinia: Pinia
const useMessagesStore = (pinia: Pinia = testPinia) => createMessagesStore(pinia)
const useRemoteConnectionsStore = (pinia: Pinia = testPinia) => createRemoteConnectionsStore(pinia)
const useRecentRepositories = (pinia: Pinia = testPinia) => createRecentRepositories(pinia)
const useBackgroundTasksStore = (pinia: Pinia = testPinia) => createBackgroundTasksStore(pinia)
const useDashboardRepositoriesStore = (pinia: Pinia = testPinia) => createDashboardRepositoriesStore(pinia)
const useToastStore = (pinia: Pinia = testPinia) => createToastStore(pinia)
const useWorkspaceStore = (pinia: Pinia = testPinia) => createWorkspaceStore(pinia)

beforeEach(() => {
  vi.resetAllMocks()
  navigation.openPath.mockResolvedValue(undefined)
  commands.getJobProgress.mockResolvedValue({ status: 'error', error: { code: 'job_not_found', message: 'Job is not registered' } })
  commands.listSshConfigHosts.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, hosts: [] } })
  // see NGG-273: a debounced directory-picker fetch can fire after a test's
  // assertions run - give it a safe default so a background timer never
  // throws on an unmocked call.
  commands.listRemoteDirectory.mockResolvedValue({ status: 'error', error: { code: 'remote_directory', message: 'not fixtured in this suite' } })
  commands.loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [] })
  commands.replaceRecentRepositories.mockResolvedValue({ status: 'ok', data: null })
  commands.listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
})
afterEach(() => { document.body.innerHTML = '' })

function mountDialog() {
  const pinia = createPinia()
  testPinia = pinia
  setActivePinia(pinia)
  return mount(GcRemoteConnectDialog, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
}

async function openDialog(wrapper: ReturnType<typeof mountDialog>) {
  await wrapper.get('[data-ui="remote-connect.trigger"]').trigger('click')
  await flushPromises()
}

async function openManualEntry(wrapper: ReturnType<typeof mountDialog>) {
  await openDialog(wrapper)
  await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
}

async function fillManual(wrapper: ReturnType<typeof mountDialog>, overrides: Partial<Record<'host' | 'user' | 'port' | 'path' | 'label', string | number>> = {}) {
  const fields = { host: 'box-96core', user: '', port: 22, path: '/home/ada/project', label: 'gitvane', ...overrides }
  await wrapper.get('[data-ui="remote-connect.host"]').setValue(fields.host)
  await wrapper.get('[data-ui="remote-connect.user"]').setValue(fields.user)
  await wrapper.get('[data-ui="remote-connect.port"]').setValue(fields.port)
  await wrapper.get('[data-ui="remote-connect.path"]').setValue(fields.path)
  await wrapper.get('[data-ui="remote-connect.label"]').setValue(fields.label)
}

async function openAndFill(wrapper: ReturnType<typeof mountDialog>, overrides: Partial<Record<'host' | 'user' | 'port' | 'path' | 'label', string | number>> = {}) {
  await openManualEntry(wrapper)
  await fillManual(wrapper, overrides)
}

describe('GcRemoteConnectDialog manual entry', () => {
  it('replaces an opaque recent when its dialog connection succeeds', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: {
      schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'Old repo',
        repositoryPath: '/home/ada/project' }],
    } })
    navigation.openPath.mockResolvedValue({ status: 'opened' })
    const wrapper = mountDialog()
    const recent = useRecentRepositories()
    recent.repositories = [{ path: ENDPOINT, openedAt: 1 }]
    wrapper.vm.show({ legacyRecentPath: ENDPOINT, label: 'Old repo' })
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    expect((wrapper.get('[data-ui="remote-connect.label"]').element as HTMLInputElement).value).toBe('Old repo')
    await wrapper.get('[data-ui="remote-connect.host"]').setValue('box-96core')
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/ada/project')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    const replacement = remoteRecentRepositoryUri({ host: 'box-96core', user: '', port: SSH_CONFIG_PORT,
      path: '/home/ada/project', label: 'Old repo' })
    expect(navigation.openPath).toHaveBeenCalledWith(ENDPOINT, null,
      { publishFailure: false, recentPath: ENDPOINT })
    expect(recent.repositories).toHaveLength(1)
    expect(recent.repositories[0]?.path).toBe(replacement)
    expect(commands.replaceRecentRepositories).toHaveBeenCalledWith(expect.anything(), [expect.objectContaining({ path: replacement })])
  })

  it('retires a legacy recent disconnect and its toast after a successful dialog reopen', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    const nextSession = 'session_b_1234567'
    const nextEndpoint = `remote://${nextSession.length}-${nextSession}-incarnation_12345/grant_12345678901`
    const catalog = (sessionId: string, endpoint: string) => ({ status: 'ok', data: {
      schemaVersion: 1, sessionId, incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 }, repositories: [{ endpoint, grantId: 'grant_12345678901',
        label: 'Old repo', repositoryPath: '/home/ada/project' }],
    } })
    commands.connect.mockResolvedValueOnce(catalog(REMOTE_SESSION_ID, ENDPOINT))
      .mockResolvedValueOnce(catalog(nextSession, nextEndpoint))
    const wrapper = mountDialog()
    const connections = useRemoteConnectionsStore()
    await connections.connect({ host: 'box-96core', user: '', port: SSH_CONFIG_PORT,
      path: '/home/ada/project', label: 'Old repo' })
    const workspace = useWorkspaceStore()
    const tab = workspace.openRepositoryTab(ENDPOINT)
    workspace.setRepositoryTabRecentPath(tab, ENDPOINT)
    const revision = workspace.setCommitDraft(tab, {
      repoPath: ENDPOINT, summary: 'Unsent summary', description: 'Unsent details',
      amend: false, amendHeadSha: null, amendStale: false, authorOverride: null,
    })
    expect(revision).not.toBeNull()
    navigation.openPath.mockImplementation(async (endpoint: string) => {
      expect(workspace.repositoryTabFor(endpoint)?.id).toBe(tab)
      return { status: 'opened' }
    })
    connections.applyEvent({ schemaVersion: 1, endpoint: ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    const messages = useMessagesStore()
    const toasts = useToastStore()
    expect(messages.items).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    useRecentRepositories().repositories = [{ path: ENDPOINT, openedAt: 1 }]
    wrapper.vm.show({ legacyRecentPath: ENDPOINT, label: 'Old repo' })
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    await wrapper.get('[data-ui="remote-connect.host"]').setValue('box-96core')
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/ada/project')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(navigation.openPath).toHaveBeenCalledWith(nextEndpoint, null, { publishFailure: false,
      recentPath: ENDPOINT })
    expect(workspace.tabs).toHaveLength(1)
    expect(workspace.tabFor(tab)?.repoPath).toBe(nextEndpoint)
    expect(workspace.commitDraftFor(tab, nextEndpoint)?.revision).toBe(revision)
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)
  })

  it('keeps one retry after a failed legacy recent dialog reconnect', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValueOnce({ status: 'ok', data: {
      schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'Old repo',
        repositoryPath: '/home/ada/project' }],
    } }).mockResolvedValueOnce({ status: 'error', error: {
      code: 'remote_connect', message: 'Host unreachable',
    } })
    const wrapper = mountDialog()
    const connections = useRemoteConnectionsStore()
    await connections.connect({ host: 'box-96core', user: '', port: SSH_CONFIG_PORT,
      path: '/home/ada/project', label: 'Old repo' })
    const workspace = useWorkspaceStore()
    const tab = workspace.openRepositoryTab(ENDPOINT)
    workspace.setRepositoryTabRecentPath(tab, ENDPOINT)
    connections.applyEvent({ schemaVersion: 1, endpoint: ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    useRecentRepositories().repositories = [{ path: ENDPOINT, openedAt: 1 }]
    wrapper.vm.show({ legacyRecentPath: ENDPOINT, label: 'Old repo' })
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    await wrapper.get('[data-ui="remote-connect.host"]').setValue('box-96core')
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/ada/project')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    const messages = useMessagesStore().items
    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.key).toBe(`remote-disconnect:${ENDPOINT}`)
    expect(messages.filter(item => item.action !== undefined)).toHaveLength(1)
    expect(messages[0]?.action?.label).toBe(REMOTE_DISCONNECT_COPY.connectAgain)
    expect(workspace.tabFor(tab)?.repoPath).toBe(ENDPOINT)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
  })

  it.each([
    { host: 'other-host', path: '/home/ada/project' },
    { host: 'box-96core', path: '/home/ada/other' },
  ])('keeps Connect again on the old disconnect when a legacy recent opens $host:$path', async ({ host, path }) => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    const nextSession = 'session_b_1234567'
    const nextEndpoint = `remote://${nextSession.length}-${nextSession}-incarnation_12345/grant_12345678901`
    const recoverySession = 'session_c_1234567'
    const recoveryEndpoint = `remote://${recoverySession.length}-${recoverySession}-incarnation_12345/grant_12345678901`
    const catalog = (sessionId: string, endpoint: string, repositoryPath: string) => ({ status: 'ok', data: {
      schemaVersion: 1, sessionId, incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 }, repositories: [{ endpoint, grantId: 'grant_12345678901',
        label: 'Old repo', repositoryPath }],
    } })
    commands.connect.mockResolvedValueOnce(catalog(REMOTE_SESSION_ID, ENDPOINT, '/home/ada/project'))
      .mockResolvedValueOnce(catalog(nextSession, nextEndpoint, path))
      .mockResolvedValueOnce(catalog(recoverySession, recoveryEndpoint, '/home/ada/project'))
    navigation.openPath.mockResolvedValue({ status: 'opened' })
    const wrapper = mountDialog()
    const connections = useRemoteConnectionsStore()
    await connections.connect({ host: 'box-96core', user: '', port: SSH_CONFIG_PORT,
      path: '/home/ada/project', label: 'Old repo' })
    const workspace = useWorkspaceStore()
    const tab = workspace.openRepositoryTab(ENDPOINT)
    workspace.setRepositoryTabRecentPath(tab, ENDPOINT)
    connections.applyEvent({ schemaVersion: 1, endpoint: ENDPOINT, sessionId: REMOTE_SESSION_ID,
      incarnation: 'incarnation_12345', event: { type: 'disconnected', reason: 'transportLost', cause: null } })
    const messages = useMessagesStore()
    const toasts = useToastStore()
    expect(messages.items).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    const recent = useRecentRepositories()
    recent.repositories = [{ path: ENDPOINT, openedAt: 1 }]
    wrapper.vm.show({ legacyRecentPath: ENDPOINT, label: 'Old repo' })
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    await wrapper.get('[data-ui="remote-connect.host"]').setValue(host)
    await wrapper.get('[data-ui="remote-connect.path"]').setValue(path)
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(navigation.openPath).toHaveBeenCalledWith(nextEndpoint, null, { publishFailure: false,
      recentPath: ENDPOINT })
    expect(connections.recordFor(ENDPOINT)?.health.status).toBe('disconnected')
    expect(workspace.tabFor(tab)?.repoPath).toBe(ENDPOINT)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.key).toBe(`remote-disconnect:${ENDPOINT}`)
    expect(messages.items[0]?.action?.label).toBe(REMOTE_DISCONNECT_COPY.connectAgain)
    expect(toasts.items).toHaveLength(1)
    expect(toasts.items[0]?.key).toBe(`remote-disconnect:${ENDPOINT}`)
    expect(recent.repositories).toEqual([{ path: remoteRecentRepositoryUri({ host, user: '',
      port: SSH_CONFIG_PORT, path, label: 'Old repo' }), openedAt: 1 }])

    const oldDisconnect = messages.items[0]
    if (oldDisconnect === undefined) throw new Error('Old disconnect must keep Connect again')
    await messages.act(oldDisconnect.id)
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledTimes(3)
    expect(commands.connect).toHaveBeenNthCalledWith(3, expect.objectContaining({
      host: 'box-96core', user: null, port: SSH_CONFIG_PORT,
      repository: { label: 'Old repo', path: '/home/ada/project' },
    }))
    expect(navigation.openPath).toHaveBeenLastCalledWith(recoveryEndpoint, null, { publishFailure: false })
    expect(workspace.tabFor(tab)?.repoPath).toBe(recoveryEndpoint)
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)
  })

  it('retains an opaque recent and its retry after a failed open, then upgrades on recovery', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: {
      schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'Old repo',
        repositoryPath: '/home/ada/project' }],
    } })
    navigation.openPath.mockResolvedValueOnce({ status: 'unavailable', error: {
      code: 'repository_not_in_session', message: 'Open failed',
    } }).mockResolvedValueOnce({ status: 'opened' })
    const wrapper = mountDialog()
    const recent = useRecentRepositories()
    recent.repositories = [{ path: ENDPOINT, openedAt: 1 }]
    wrapper.vm.show({ legacyRecentPath: ENDPOINT, label: 'Old repo' })
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    await wrapper.get('[data-ui="remote-connect.host"]').setValue('box-96core')
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/ada/project')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    const replacement = remoteRecentRepositoryUri({ host: 'box-96core', user: '', port: SSH_CONFIG_PORT,
      path: '/home/ada/project', label: 'Old repo' })
    expect(recent.repositories).toEqual([{ path: ENDPOINT, openedAt: 1 }])
    expect(commands.replaceRecentRepositories).not.toHaveBeenCalled()
    expect(useDashboardRepositoriesStore().remoteConnectRequest).toBeNull()
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `remote-reopen:${ENDPOINT}`,
      failure: { kind: 'remote-connect', repository: ENDPOINT }, text: 'Open failed' })
    expect(useBackgroundTasksStore().failures).toMatchObject([{ repoPath: ENDPOINT,
      identityKey: ENDPOINT, message: 'Open failed' }])
    const failure = messages.items[0]
    if (failure === undefined) throw new Error('Failed open must keep a recent retry')
    await messages.act(failure.id)
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(navigation.openPath).toHaveBeenLastCalledWith(ENDPOINT, null,
      { publishFailure: false, recentPath: ENDPOINT })
    expect(recent.repositories).toEqual([{ path: replacement, openedAt: 1 }])
    expect(useDashboardRepositoriesStore().remoteConnectRequest).toBeNull()
    expect(messages.items).toHaveLength(0)
  })

  it('keeps a legacy dialog retry when navigation is pending without a repository load', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: {
      schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'Old repo',
        repositoryPath: '/home/ada/project' }],
    } })
    navigation.openPath.mockResolvedValueOnce({ status: 'pending' }).mockResolvedValueOnce({ status: 'opened' })
    const wrapper = mountDialog()
    const recent = useRecentRepositories()
    recent.repositories = [{ path: ENDPOINT, openedAt: 1 }]
    wrapper.vm.show({ legacyRecentPath: ENDPOINT, label: 'Old repo' })
    await flushPromises()
    const dashboard = useDashboardRepositoriesStore()
    const tasks = useBackgroundTasksStore()
    const draft = { host: 'box-96core', user: '', port: SSH_CONFIG_PORT,
      path: '/home/ada/project', label: 'Old repo' }
    const failedTask = tasks.begin({ phase: 'running', kind: 'component-progress', repoPath: ENDPOINT,
      subject: REMOTE_CONNECT_COPY.connecting, identityKey: ENDPOINT })
    dashboard.reportRemoteReopenFailure(ENDPOINT, 'Earlier failure', failedTask, draft)
    const messages = useMessagesStore()
    const message = messages.items[0]
    if (message === undefined) throw new Error('Legacy dialog retry must be journaled')
    await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    await wrapper.get('[data-ui="remote-connect.host"]').setValue(draft.host)
    await wrapper.get('[data-ui="remote-connect.path"]').setValue(draft.path)
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    expect(recent.repositories).toEqual([{ path: ENDPOINT, openedAt: 1 }])
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(message.id)
    expect(messages.items[0]?.action).toBeDefined()
    expect(tasks.failures).toHaveLength(1)

    await messages.act(message.id)
    await flushPromises()

    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(recent.repositories).toEqual([{ path: remoteRecentRepositoryUri(draft), openedAt: 1 }])
    expect(messages.items).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })

  it('keeps a failed opaque reconnect under one recent identity', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    const rejected = { status: 'error', error: { code: 'remote_connect', message: 'Host unreachable' } }
    commands.connect.mockResolvedValueOnce(rejected).mockResolvedValueOnce(rejected).mockResolvedValueOnce({ status: 'ok', data: {
      schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'Old repo',
        repositoryPath: '/home/ada/project' }],
    } })
    navigation.openPath.mockResolvedValue({ status: 'opened' })
    const wrapper = mountDialog()
    useRecentRepositories().repositories = [{ path: ENDPOINT, openedAt: 1 }]
    wrapper.vm.show({ legacyRecentPath: ENDPOINT, label: 'Old repo' })
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    await wrapper.get('[data-ui="remote-connect.host"]').setValue('box-96core')
    await wrapper.get('[data-ui="remote-connect.user"]').setValue('ada')
    await wrapper.get('[data-ui="remote-connect.port"]').setValue(2222)
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/ada/project')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    const messages = useMessagesStore()
    const tasks = useBackgroundTasksStore()
    expect(commands.connect).toHaveBeenCalledTimes(1)
    expect(navigation.openPath).not.toHaveBeenCalled()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `remote-reopen:${ENDPOINT}`,
      identity: { kind: 'remote-connect', subject: ENDPOINT }, text: 'Host unreachable' })
    expect(wrapper.text()).not.toContain('Host unreachable')
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]).toMatchObject({ repoPath: ENDPOINT, identityKey: ENDPOINT,
      message: 'Host unreachable' })
    const failed = tasks.failures[0]
    if (failed === undefined) throw new Error('Opaque reconnect must have a Background jobs failure')
    tasks.retry(failed.id)
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(commands.connect).toHaveBeenNthCalledWith(2, expect.objectContaining({
      host: 'box-96core', user: 'ada', port: 2222,
      repository: { label: 'Old repo', path: '/home/ada/project' },
    }))
    expect(messages.items).toHaveLength(1)
    expect(tasks.failures).toHaveLength(1)
    expect(useDashboardRepositoriesStore().remoteConnectRequest).toBeNull()
    const failureMessage = messages.items[0]
    if (failureMessage === undefined) throw new Error('Opaque reconnect must have a message')
    await messages.act(failureMessage.id)
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledTimes(3)
    expect(commands.connect).toHaveBeenNthCalledWith(3, expect.objectContaining({
      host: 'box-96core', user: 'ada', port: 2222,
      repository: { label: 'Old repo', path: '/home/ada/project' },
    }))
    expect(navigation.openPath).toHaveBeenCalledWith(ENDPOINT, null,
      { publishFailure: false, recentPath: ENDPOINT })
    expect(useRecentRepositories().repositories).toHaveLength(1)
    expect(useRecentRepositories().repositories[0]?.path).toBe(remoteRecentRepositoryUri({
      host: 'box-96core', user: 'ada', port: 2222, path: '/home/ada/project', label: 'Old repo',
    }))
    expect(useDashboardRepositoriesStore().remoteConnectRequest).toBeNull()
    expect(tasks.failures).toHaveLength(0)
    expect(messages.items).toHaveLength(0)
  })

  it('reviews consent from the opaque recent message and retries the whole reopen', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: {
      schemaVersion: 1, host: 'box-96core', user: null, port: SSH_CONFIG_PORT,
      remoteStagingPath: '~/.gitvane-stage-abcd1234abcd1234abcd1234abcd1234',
      remoteExecutableName: 'gitvane-daemon', remoteRuntimePath: '/tmp/gv-1000',
      artifacts: [{ target: 'x86_64-unknown-linux-gnu', binaryVersion: '0.9.0',
        protocolVersion: REMOTE_PROTOCOL_VERSION, sha256: 'a'.repeat(64), byteLength: 14_088_336 }],
      resources: [], resourceBundleStatus: 'missing', runsAsInvokingSshUser: true,
      stagingRemovedAfterLaunch: true, stagingMayRemainAfterInterruptedUpload: true,
    } })
    commands.grantRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: {
      schemaVersion: 1, host: 'box-96core', user: null, port: SSH_CONFIG_PORT, artifacts: [], grantedAtUnixSeconds: 1_700_000_000,
    } })
    commands.connect.mockResolvedValueOnce({ status: 'error', error: { code: 'remote_connect', message: 'raw',
      remoteConnect: { schemaVersion: 2, code: 'consentMissing', phase: null, exitCode: null,
        cleanupCode: null, stagingPath: null } } }).mockResolvedValueOnce({ status: 'ok', data: {
      schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'Old repo',
        repositoryPath: '/home/ada/project' }],
    } })
    navigation.openPath.mockResolvedValue({ status: 'opened' })
    const wrapper = mountDialog()
    useRecentRepositories().repositories = [{ path: ENDPOINT, openedAt: 1 }]
    wrapper.vm.show({ legacyRecentPath: ENDPOINT, label: 'Old repo' })
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    await wrapper.get('[data-ui="remote-connect.host"]').setValue('box-96core')
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/ada/project')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: `remote-reopen:${ENDPOINT}`,
      identity: { kind: 'remote-connect', subject: ENDPOINT },
      text: REMOTE_CONNECT_FAILURE_COPY.consentMissing,
      action: { label: REMOTE_CONNECT_COPY.reviewApproval } })
    expect(wrapper.find('[data-ui="remote-connect.review-consent"]').exists()).toBe(false)
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(REMOTE_CONNECT_FAILURE_COPY.consentMissing)
    const failure = messages.items[0]
    if (failure === undefined) throw new Error('Consent failure must have a message')
    await messages.act(failure.id)
    await flushPromises()
    expect(commands.prepareRemoteDeploymentConsent).toHaveBeenCalledWith({ schemaVersion: 1,
      host: 'box-96core', user: null, port: SSH_CONFIG_PORT })
    await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(navigation.openPath).toHaveBeenCalledWith(ENDPOINT, null,
      { publishFailure: false, recentPath: ENDPOINT })
    expect(useRecentRepositories().repositories).toHaveLength(1)
    expect(useRecentRepositories().repositories[0]?.path).toBe(remoteRecentRepositoryUri({
      host: 'box-96core', user: '', port: SSH_CONFIG_PORT, path: '/home/ada/project', label: 'Old repo',
    }))
    expect(messages.items).toHaveLength(0)
  })

  it('reports opaque bundle verification under the recent identity alone', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'ok', data: {
      schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345',
      daemonVersion: 'daemon-1', resourceBundleStatus: 'failedVerification', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'Old repo',
        repositoryPath: '/home/ada/project' }],
    } })
    const wrapper = mountDialog()
    wrapper.vm.show({ legacyRecentPath: ENDPOINT, label: 'Old repo' })
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    await wrapper.get('[data-ui="remote-connect.host"]').setValue('box-96core')
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/ada/project')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    const messages = useMessagesStore().items
    const failures = useBackgroundTasksStore().failures
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ key: `remote-reopen:${ENDPOINT}`,
      identity: { kind: 'remote-connect', subject: ENDPOINT },
      text: REMOTE_CONSENT_COPY.containedFailedVerification,
      action: { label: REMOTE_CONNECT_COPY.retry } })
    expect(failures).toHaveLength(1)
    expect(failures[0]?.identityKey).toBe(ENDPOINT)
    expect(navigation.openPath).not.toHaveBeenCalled()
  })

  it('keeps the NGG-272 host focus note within the comment rule', () => {
    const componentPath = resolve(process.cwd(), 'src/components/organisms/GcRemoteConnectDialog.vue')
    const lines = readFileSync(componentPath, 'utf-8').split(/\r?\n/)
    const start = lines.findIndex(line => line.includes('// see NGG-272'))
    expect(start).toBeGreaterThanOrEqual(0)
    let end = start
    while (end < lines.length && lines[end]?.trimStart().startsWith('//')) end++
    const commentLines = lines.slice(start, end)
    expect(commentLines.length).toBeGreaterThanOrEqual(1)
    expect(commentLines.length).toBeLessThanOrEqual(3)
    const overlongLines = commentLines.filter(line => line.length > 80)
    expect(commentLines.length).toBeGreaterThanOrEqual(1)
    expect(overlongLines).toEqual([])
  })

  it('keeps an empty catalog out of the dialog and retries through one host catalog message', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValueOnce({
      status: 'ok',
      data: {
        schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
        repositories: [],
      },
    }).mockResolvedValueOnce({ status: 'ok', data: {
      schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'gitvane' }],
    } })
    const wrapper = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    expect(wrapper.find('[data-ui="remote-connect.catalog-empty"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(REMOTE_CONNECT_COPY.catalogEmpty)
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.path"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="remote-connect.form"]').exists()).toBe(true)
    expect(navigation.openPath).not.toHaveBeenCalled()
    const messages = useMessagesStore()
    const catalogKey = `remote-catalog:${JSON.stringify(['box-96core', '', 22])}`
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ key: catalogKey, text: REMOTE_CONNECT_COPY.catalogEmpty,
      action: { label: REMOTE_CONNECT_COPY.retry } })
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/ada/another-project')
    expect((wrapper.get('[data-ui="remote-connect.path"]').element as HTMLInputElement).value)
      .toBe('/home/ada/another-project')
    const catalogMessage = messages.items[0]
    if (catalogMessage === undefined) throw new Error('Empty catalog must have a message')
    await messages.act(catalogMessage.id)
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(commands.connect).toHaveBeenNthCalledWith(2, expect.objectContaining({
      host: 'box-96core', repository: { label: 'gitvane', path: '/home/ada/project' },
    }))
    expect(navigation.openPath).toHaveBeenCalledWith(ENDPOINT)
    expect(messages.items).toHaveLength(0)
  })

  it('lets a manually entered alias inherit its configured SSH port', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'error', error: { code: 'remote_connect', message: 'fixture' } })
    const wrapper = mountDialog()
    await openManualEntry(wrapper)
    await wrapper.get('[data-ui="remote-connect.host"]').setValue('configured-box')
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/ada/project')
    await wrapper.get('[data-ui="remote-connect.label"]').setValue('gitvane')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledWith(expect.objectContaining({
      host: 'configured-box', user: null, port: SSH_CONFIG_PORT,
    }))
  })

  it('stays reachable as a secondary route once the host list has loaded', async () => {
    commands.listSshConfigHosts.mockResolvedValue({
      status: 'ok', data: { schemaVersion: 1, hosts: [{ alias: 'box', hostname: 'box.example.com', user: 'ada', port: 2222 }] },
    })
    const wrapper = mountDialog()
    await openDialog(wrapper)
    expect(wrapper.find('[data-ui="remote-connect.host-option"]').exists()).toBe(true)
    await wrapper.get('[data-ui="remote-connect.manual-entry"]').trigger('click')
    expect(wrapper.find('[data-ui="remote-connect.host"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="remote-connect.user"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="remote-connect.port"]').exists()).toBe(true)
  })

  it('rejects an oversized host locally and never dispatches connect', async () => {
    const wrapper = mountDialog()
    await openAndFill(wrapper, { host: 'a'.repeat(300) })
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(commands.connect).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="remote-connect.error"]').exists()).toBe(false)
  })

  it('rejects a repository path with a traversal segment locally', async () => {
    const wrapper = mountDialog()
    await openAndFill(wrapper, { path: '/home/ada/../etc' })
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(commands.connect).not.toHaveBeenCalled()
    expect(useMessagesStore().items.at(-1)?.severity).toBe('error')
  })

  it('dispatches connect with a valid draft and opens the returned endpoint as a new tab', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'ok',
      data: {
        schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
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

  it('connects with the submitted path and names it in the failure after an earlier path was probed', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockImplementation(async (request: { repository: { path: string } }) => ({
      status: 'error', error: { code: 'ipc', message: `${request.repository.path} does not exist on box-96core, or is not a directory.` },
    }))
    const submittedPath = '/home/ada/projects/sample-workspace'
    const wrapper = mountDialog()
    await openAndFill(wrapper, { path: '/home/ada/project/x' })
    await wrapper.get('[data-ui="remote-connect.path"]').setValue(submittedPath)
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    await new Promise(resolve => setTimeout(resolve, REMOTE_DIRECTORY_AUTOCOMPLETE_DEBOUNCE_MS + 50))
    await flushPromises()

    expect(commands.connect).toHaveBeenCalledTimes(1)
    expect(commands.connect).toHaveBeenCalledWith(expect.objectContaining({ repository: { label: 'gitvane', path: submittedPath } }))
    expect(commands.listRemoteDirectory).not.toHaveBeenCalledWith(expect.objectContaining({ path: '/home/ada/project' }))
    const errors = useMessagesStore().items.filter(item => item.severity === 'error').map(item => item.text)
    expect(errors).toContain(`${submittedPath} does not exist on box-96core, or is not a directory.`)
    expect(errors.filter(text => text.startsWith('/home/ada/project '))).toHaveLength(0)
  })

  it('surfaces the typed RemoteConnectFailure copy for the failure code, not a generic message', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'error',
      error: { code: 'remote_connect', message: 'raw transport detail', remoteConnect: { schemaVersion: 2, code: 'tunnelFailed', phase: 'launch', exitCode: null, cleanupCode: null, stagingPath: null } },
    })
    const wrapper = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toBe(REMOTE_CONNECT_FAILURE_COPY.tunnelFailed)
    expect(wrapper.find('[data-ui="remote-connect.form"]').exists()).toBe(true)
  })

  it('keeps each wrapped primary failure apart from its cleanup outcome and leftover staging path', async () => {
    const cases = [
      { producer: 'ssh_connect', code: 'hostKeyChanged', phase: 'capability' },
      { producer: 'ssh_staging', code: 'authenticationRefused', phase: 'upload' },
      { producer: 'ssh_launcher', code: 'processExited', phase: 'launch' },
      { producer: 'ssh_bootstrap', code: 'timedOut', phase: 'preparation' },
      { producer: 'ssh_tunnel', code: 'hostKeyUnverified', phase: 'launch' },
      { producer: 'remote_connections', code: 'invalidCatalog', phase: 'catalog' },
    ] as const
    expect(cases).toHaveLength(6)
    for (const { producer, code, phase } of cases) {
      commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
      commands.connect.mockResolvedValue({
        status: 'error',
        error: {
          code: 'remote_connect', message: 'raw SSH diagnostic',
          remoteConnect: {
            schemaVersion: 2, code, phase, exitCode: null, cleanupCode: 'timedOut',
            stagingPath: '/home/fixture/.gitvane-stage-abc',
          },
        },
      })
      const wrapper = mountDialog()
      await openAndFill(wrapper)
      await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
      await flushPromises()
      const entry = useMessagesStore().items.filter(item => item.severity === 'error').at(-1)
      const message = entry?.text ?? ''
      const detail = entry?.detail ?? ''
      expect(message, producer).toBe(REMOTE_CONNECT_FAILURE_COPY[code])
      expect(message, producer).not.toContain(REMOTE_CONNECT_FAILURE_COPY.cleanupFailed)
      expect(message, producer).not.toContain('/home/fixture/.gitvane-stage-abc')
      expect(detail, producer).toContain(REMOTE_CONNECT_FAILURE_COPY.cleanupFailed)
      expect(detail, producer).toContain(REMOTE_CONNECT_FAILURE_COPY.timedOut)
      expect(detail, producer).toContain('/home/fixture/.gitvane-stage-abc')
      expect(message, producer).not.toContain('raw SSH diagnostic')
      wrapper.unmount()
    }
  })

  it('shows platform and artifact guidance for an unsupportedHost connect failure', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'error',
      error: { code: 'remote_connect', message: 'raw capability detail', remoteConnect: { schemaVersion: 2, code: 'unsupportedHost', phase: 'capability', exitCode: null, cleanupCode: null, stagingPath: null } },
    })
    const wrapper = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    const error = (useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')
    expect(error).toBe(REMOTE_CONNECT_FAILURE_COPY.unsupportedHost)
    expect(error).toContain('arm64 macOS')
    expect(error).toContain('matching remote daemon')
    expect(error).not.toContain('only to 64-bit Linux')
  })

  // see NGG-62
  it('disables submit without inline progress while Background jobs tracks connection', async () => {
    const pinia = createPinia()
    const connections = useRemoteConnectionsStore(pinia)
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    let resolveConnect: (value: unknown) => void = () => {}
    commands.connect.mockReturnValue(new Promise((resolve) => { resolveConnect = resolve }))
    const wrapper = mount(GcRemoteConnectDialog, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
    await openAndFill(wrapper)
    const submitted = wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    // see NGG-984: registerWindow's own microtask can outrace a single
    // flushPromises on a contended runner - poll for the busy state instead.
    await vi.waitFor(() => { expect(connections.connecting).toBe(true) })
    const submit = wrapper.get('[data-ui="remote-connect.submit"]')
    await vi.waitFor(() => { expect((submit.element as HTMLButtonElement).disabled).toBe(true) })
    expect(submit.attributes('aria-busy')).toBeUndefined()
    expect(submit.text()).toBe(REMOTE_CONNECT_COPY.connect)
    expect(submit.find('svg').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(REMOTE_CONNECT_COPY.connecting)
    const tasks = useBackgroundTasksStore(pinia)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]).toMatchObject({ phase: 'running', subject: REMOTE_CONNECT_COPY.connecting })
    resolveConnect({
      status: 'ok',
      data: {
        schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
        repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'gitvane' }],
      },
    })
    await submitted
    await vi.waitFor(() => { expect(connections.connecting).toBe(false) })
    expect(tasks.tasks).toHaveLength(0)
  })

  it('clears the busy submit control after a failed connect attempt', async () => {
    const pinia = createPinia()
    const connections = useRemoteConnectionsStore(pinia)
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    let resolveConnect: (value: unknown) => void = () => {}
    commands.connect.mockReturnValue(new Promise((resolve) => { resolveConnect = resolve }))
    const wrapper = mount(GcRemoteConnectDialog, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
    await openAndFill(wrapper)
    const submitted = wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await vi.waitFor(() => { expect(connections.connecting).toBe(true) })
    const pendingSubmit = wrapper.get('[data-ui="remote-connect.submit"]')
    expect((pendingSubmit.element as HTMLButtonElement).disabled).toBe(true)
    expect(pendingSubmit.text()).toBe(REMOTE_CONNECT_COPY.connect)
    expect(pendingSubmit.attributes('aria-busy')).toBeUndefined()
    expect(wrapper.text()).not.toContain(REMOTE_CONNECT_COPY.connecting)
    expect(useBackgroundTasksStore(pinia).tasks).toHaveLength(1)
    resolveConnect({
      status: 'error',
      error: { code: 'remote_connect', message: 'raw transport detail', remoteConnect: { schemaVersion: 2, code: 'tunnelFailed', phase: 'launch', exitCode: null, cleanupCode: null, stagingPath: null } },
    })
    await submitted
    await vi.waitFor(() => { expect(connections.connecting).toBe(false) })
    const submit = wrapper.get('[data-ui="remote-connect.submit"]')
    expect((submit.element as HTMLButtonElement).disabled).toBe(false)
    expect(submit.attributes('aria-busy')).toBeUndefined()
    expect(useBackgroundTasksStore(pinia).tasks).toHaveLength(0)
    expect(useBackgroundTasksStore(pinia).failures).toHaveLength(1)
  })
})

describe('GcRemoteConnectDialog host list states', () => {
  it('reopens the dialog when the SSH host failure is retried after close', async () => {
    commands.listSshConfigHosts.mockResolvedValueOnce({ status: 'error', error: { code: 'ssh_config', message: 'Access denied' } })
      .mockResolvedValueOnce({ status: 'ok', data: { schemaVersion: 1,
        hosts: [{ alias: 'recovered-box', hostname: null, user: null, port: null }] } })
    const wrapper = mountDialog()
    await openDialog(wrapper)
    const messages = useMessagesStore()
    await vi.waitFor(() => { expect(messages.items).toHaveLength(1) })
    const retry = messages.items[0]?.action
    expect(retry).toBeDefined()

    await wrapper.get('[data-modal-close]').trigger('click')
    expect(wrapper.find('[data-ui="remote-connect.body"]').exists()).toBe(false)
    expect(messages.items).toHaveLength(1)
    expect(useToastStore().items).toHaveLength(1)
    expect(retry?.disabled?.()).toBe(false)

    await retry?.run()
    await flushPromises()
    expect(commands.listSshConfigHosts).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-ui="remote-connect.host-option"]').text()).toContain('recovered-box')
    expect(messages.items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('keeps the dialog closed through a failed host retry and opens after recovery', async () => {
    commands.listSshConfigHosts.mockResolvedValueOnce({ status: 'error', error: { code: 'ssh_config', message: 'Access denied' } })
    const wrapper = mountDialog()
    await openDialog(wrapper)
    const messages = useMessagesStore()
    expect(commands.listSshConfigHosts).toHaveBeenCalledOnce()
    expect(messages.items).toHaveLength(1)
    await wrapper.get('[data-modal-close]').trigger('click')

    let finishFailedRetry: (value: unknown) => void = () => {}
    commands.listSshConfigHosts.mockReturnValueOnce(new Promise(resolve => { finishFailedRetry = resolve }))
    const failedRetry = messages.items[0]?.action?.run()
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-connect.body"]').exists()).toBe(false)
    finishFailedRetry({ status: 'error', error: { code: 'ssh_config', message: 'Still denied' } })
    await failedRetry
    expect(wrapper.find('[data-ui="remote-connect.body"]').exists()).toBe(false)
    expect(messages.items).toHaveLength(2)
    expect(messages.items.map(item => item.text)).toEqual(['Access denied', 'Still denied'])

    let finishRecovery: (value: unknown) => void = () => {}
    commands.listSshConfigHosts.mockReturnValueOnce(new Promise(resolve => { finishRecovery = resolve }))
    const recovery = messages.items[1]?.action?.run()
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-connect.body"]').exists()).toBe(false)
    finishRecovery({ status: 'ok', data: { schemaVersion: 1,
      hosts: [{ alias: 'recovered-box', hostname: null, user: null, port: null }] } })
    await recovery
    await flushPromises()
    expect(commands.listSshConfigHosts).toHaveBeenCalledTimes(3)
    expect(wrapper.get('[data-ui="remote-connect.host-option"]').text()).toContain('recovered-box')
    expect(messages.items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('lets SSH resolve earlier wildcard user and port directives for a selected alias', async () => {
    commands.listSshConfigHosts.mockResolvedValue({
      status: 'ok', data: { schemaVersion: 1, hosts: [{ alias: 'configured-box', hostname: 'box.example.test', user: 'stanza-user', port: 2222 }] },
    })
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({ status: 'error', error: { code: 'remote_connect', message: 'fixture' } })
    const wrapper = mountDialog()
    await openDialog(wrapper)
    await wrapper.get('[data-ui="remote-connect.host-option"]').trigger('click')
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/ada/project')
    await wrapper.get('[data-ui="remote-connect.label"]').setValue('gitvane')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledWith(expect.objectContaining({
      host: 'configured-box', user: null, port: SSH_CONFIG_PORT,
    }))
  })

  it('gates the host list while the ssh config is being read', async () => {
    let resolveHosts: (value: unknown) => void = () => {}
    commands.listSshConfigHosts.mockReturnValue(new Promise((resolve) => { resolveHosts = resolve }))
    const wrapper = mountDialog()
    await wrapper.get('[data-ui="remote-connect.trigger"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-connect.hosts-loading"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.hosts-empty"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.host-option"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.hosts-error"]').exists()).toBe(false)
    resolveHosts({ status: 'ok', data: { schemaVersion: 1, hosts: [] } })
    await flushPromises()
  })

  it('shows a read-failure state that is visibly distinct from the empty state', async () => {
    commands.listSshConfigHosts.mockResolvedValue({
      status: 'error', error: { code: 'ssh_config', message: 'permission denied reading ~/.ssh/config' },
    })
    const wrapper = mountDialog()
    await openDialog(wrapper)
    expect(wrapper.find('[data-ui="remote-connect.hosts-error"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('permission denied reading ~/.ssh/config')
    expect(wrapper.find('[data-ui="remote-connect.hosts-empty"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.host-option"]').exists()).toBe(false)
  })

  it('shows a readable-but-empty state distinct from the read-failure state', async () => {
    commands.listSshConfigHosts.mockResolvedValue({ status: 'ok', data: { schemaVersion: 1, hosts: [] } })
    const wrapper = mountDialog()
    await openDialog(wrapper)
    const empty = wrapper.get('[data-ui="remote-connect.hosts-empty"]')
    expect(empty.text()).toBe(REMOTE_CONNECT_COPY.hostsEmpty)
    expect(wrapper.find('[data-ui="remote-connect.hosts-error"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.host-option"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.manual-entry"]').exists()).toBe(true)
  })

  it('lists configured hosts and lets arrow/Home/End keys reach every option', async () => {
    commands.listSshConfigHosts.mockResolvedValue({
      status: 'ok',
      data: {
        schemaVersion: 1,
        hosts: [
          { alias: 'alpha', hostname: 'alpha.example.com', user: null, port: null },
          { alias: 'beta', hostname: 'beta.example.com', user: 'ada', port: 2222 },
          { alias: 'gamma', hostname: null, user: null, port: null },
        ],
      },
    })
    const wrapper = mountDialog()
    await openDialog(wrapper)
    const options = wrapper.findAll('[data-ui="remote-connect.host-option"]')
    expect(options).toHaveLength(3)
    expect(options[0]?.classes()).toContain('gc-list-row')
    const elements = options.map(option => option.element as HTMLElement)
    elements[0]?.focus()
    expect(document.activeElement).toBe(elements[0])
    await wrapper.get('[data-ui="remote-connect.host-list"]').trigger('keydown', { key: 'ArrowDown' })
    expect(document.activeElement).toBe(elements[1])
    await wrapper.get('[data-ui="remote-connect.host-list"]').trigger('keydown', { key: 'End' })
    expect(document.activeElement).toBe(elements[2])
    await wrapper.get('[data-ui="remote-connect.host-list"]').trigger('keydown', { key: 'Home' })
    expect(document.activeElement).toBe(elements[0])
  })

  it('connects through the selected SSH alias with SSH resolving its user and port', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'ok',
      data: {
        schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
        repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'gitvane' }],
      },
    })
    commands.listSshConfigHosts.mockResolvedValue({
      status: 'ok', data: { schemaVersion: 1, hosts: [{ alias: 'box', hostname: 'box.example.com', user: 'ada', port: 2222 }] },
    })
    const wrapper = mountDialog()
    await openDialog(wrapper)
    await wrapper.get('[data-ui="remote-connect.host-option"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="remote-connect.selected-host"]').text()).toContain('box')
    expect(wrapper.get('[data-ui="remote-connect.selected-host"]').classes()).toContain('gc-surface--padding-md')
    expect(wrapper.find('[data-ui="remote-connect.host"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.user"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connect.port"]').exists()).toBe(false)
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/srv/project')
    await wrapper.get('[data-ui="remote-connect.label"]').setValue('gitvane')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(commands.connect).toHaveBeenCalledWith(expect.objectContaining({
      host: 'box', user: null, port: SSH_CONFIG_PORT, repository: { label: 'gitvane', path: '/srv/project' },
    }))
  })

  it('lets SSH resolve a selected alias port from wildcard or Match settings', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'ok',
      data: {
        schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
        repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'gitvane' }],
      },
    })
    commands.listSshConfigHosts.mockResolvedValue({
      status: 'ok', data: { schemaVersion: 1, hosts: [{ alias: 'build-host', hostname: 'internal-host.example', user: null, port: null }] },
    })
    const wrapper = mountDialog()
    await openDialog(wrapper)
    await wrapper.get('[data-ui="remote-connect.host-option"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/srv/project')
    await wrapper.get('[data-ui="remote-connect.label"]').setValue('gitvane')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-connect.error"]').exists()).toBe(false)
    expect(commands.connect).toHaveBeenCalledWith(expect.objectContaining({
      host: 'build-host', port: SSH_CONFIG_PORT,
    }))
  })

  it('rejects an over-cap alias carried in by a prefilled host and never dispatches connect', async () => {
    commands.listSshConfigHosts.mockResolvedValue({
      status: 'ok', data: { schemaVersion: 1, hosts: [{ alias: 'a'.repeat(300), hostname: 'host.example.com', user: null, port: null }] },
    })
    const wrapper = mountDialog()
    await openDialog(wrapper)
    await wrapper.get('[data-ui="remote-connect.host-option"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/srv/project')
    await wrapper.get('[data-ui="remote-connect.label"]').setValue('gitvane')
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(commands.connect).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="remote-connect.error"]').exists()).toBe(false)
  })
})

describe('GcRemoteConnectDialog label auto-fill', () => {
  it('derives an untouched label from the path and updates it as the path changes', async () => {
    const wrapper = mountDialog()
    await openManualEntry(wrapper)
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/dev/projects/sample-workspace')
    expect((wrapper.get('[data-ui="remote-connect.label"]').element as HTMLInputElement).value).toBe('sample-workspace')

    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/dev/projects/other-repo')
    expect((wrapper.get('[data-ui="remote-connect.label"]').element as HTMLInputElement).value).toBe('other-repo')
  })

  it('never clobbers a label the user typed, even after the path changes again', async () => {
    const wrapper = mountDialog()
    await openManualEntry(wrapper)
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/dev/projects/sample-workspace')
    await wrapper.get('[data-ui="remote-connect.label"]').setValue('my custom name')
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/dev/projects/other-repo')
    expect((wrapper.get('[data-ui="remote-connect.label"]').element as HTMLInputElement).value).toBe('my custom name')
  })

  it('resumes auto-fill once the label is cleared back to empty', async () => {
    const wrapper = mountDialog()
    await openManualEntry(wrapper)
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/dev/projects/sample-workspace')
    await wrapper.get('[data-ui="remote-connect.label"]').setValue('my custom name')
    await wrapper.get('[data-ui="remote-connect.label"]').setValue('')
    await wrapper.get('[data-ui="remote-connect.path"]').setValue('/home/dev/projects/other-repo')
    expect((wrapper.get('[data-ui="remote-connect.label"]').element as HTMLInputElement).value).toBe('other-repo')
  })
})

// see NGG-273: stubbed teleport was observed remounting the path field
// (losing its open picker) mid-click - mount with real Teleport instead
// and query the live document, matching GcTopBar.spec.ts's convention.
describe('GcRemoteConnectDialog directory picker wiring', () => {
  function mountDialogTeleported() {
    const pinia = createPinia()
    return mount(GcRemoteConnectDialog, { attachTo: document.body, global: { plugins: [pinia] } })
  }

  function teleported<T extends Element = Element>(selector: string): DOMWrapper<T> {
    return new DOMWrapper<T>(document.querySelector<T>(selector))
  }

  async function openManualEntryTeleported(wrapper: ReturnType<typeof mountDialogTeleported>): Promise<void> {
    await wrapper.get('[data-ui="remote-connect.trigger"]').trigger('click')
    await flushPromises()
    await teleported('[data-ui="remote-connect.manual-entry"]').trigger('click')
  }

  it('reaches the browse picker from the manual path step, disabled until a host is typed', async () => {
    const wrapper = mountDialogTeleported()
    await openManualEntryTeleported(wrapper)
    expect(teleported<HTMLButtonElement>('[data-ui="remote-connect.directory-browse"]').element.disabled).toBe(true)
    await teleported('[data-ui="remote-connect.host"]').setValue('box-96core')
    await flushPromises()
    expect(teleported<HTMLButtonElement>('[data-ui="remote-connect.directory-browse"]').element.disabled).toBe(false)
    commands.listRemoteDirectory.mockResolvedValueOnce({
      status: 'ok', data: { schemaVersion: 1, path: '/home/ada', truncated: false, entries: [] },
    })
    await teleported('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()
    expect(commands.listRemoteDirectory).toHaveBeenCalledWith(expect.objectContaining({ host: 'box-96core', path: '~' }))
  })

  it('reaches the browse picker from the selected-host details step using that host', async () => {
    commands.listSshConfigHosts.mockResolvedValue({
      status: 'ok', data: { schemaVersion: 1, hosts: [{ alias: 'box', hostname: 'box.example.com', user: 'ada', port: 2222 }] },
    })
    const wrapper = mountDialogTeleported()
    await wrapper.get('[data-ui="remote-connect.trigger"]').trigger('click')
    await flushPromises()
    await teleported('[data-ui="remote-connect.host-option"]').trigger('click')
    await flushPromises()
    commands.listRemoteDirectory.mockResolvedValueOnce({
      status: 'ok', data: { schemaVersion: 1, path: '/home/ada', truncated: false, entries: [] },
    })
    await teleported('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()
    expect(commands.listRemoteDirectory).toHaveBeenCalledWith(expect.objectContaining({ host: 'box', user: null, port: SSH_CONFIG_PORT, path: '~' }))
  })

  it('opens the picker inside the real modal chrome without any overflow-hidden ancestor clipping it', async () => {
    const wrapper = mountDialogTeleported()
    await openManualEntryTeleported(wrapper)
    await teleported('[data-ui="remote-connect.host"]').setValue('box-96core')
    await flushPromises()
    commands.listRemoteDirectory.mockResolvedValueOnce({
      status: 'ok', data: { schemaVersion: 1, path: '/home/ada', truncated: false, entries: [] },
    })
    await teleported('[data-ui="remote-connect.directory-browse"]').trigger('click')
    await flushPromises()
    const picker = document.querySelector('[data-ui="remote-connect.directory-picker"]')
    if (picker === null) throw new Error('picker is not rendered')
    expectNoClippingAncestor(picker, document.body)
  })
})

// see NGG-277: the approval modal this dialog opens on consentMissing /
// consentArtifactUnapproved, wired end to end through the real store.
describe('GcRemoteConnectDialog consent recovery', () => {
  const CONSENT_REQUEST = {
    schemaVersion: 1, host: 'box-96core', user: null, port: 22,
    remoteStagingPath: '~/.gitvane-stage-abcd1234abcd1234abcd1234abcd1234',
    remoteExecutableName: 'gitvane-daemon', remoteRuntimePath: '/tmp/gv-1000',
    artifacts: [{ target: 'x86_64-unknown-linux-gnu', binaryVersion: '0.9.0', protocolVersion: REMOTE_PROTOCOL_VERSION, sha256: 'a'.repeat(64), byteLength: 14_088_336 }],
    resources: [], resourceBundleStatus: 'missing',
    runsAsInvokingSshUser: true, stagingRemovedAfterLaunch: true, stagingMayRemainAfterInterruptedUpload: true,
  }
  const SUCCESS_CATALOG = {
    status: 'ok' as const,
    data: {
      schemaVersion: 1, sessionId: REMOTE_SESSION_ID, incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'missing', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 },
      repositories: [{ endpoint: ENDPOINT, grantId: 'grant_12345678901', label: 'gitvane' }],
    },
  }

  it.each(['consentMissing', 'consentArtifactUnapproved'] as const)(
    'reviews %s from automatic reopen and resumes the same recent', async code => {
      commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
      commands.prepareRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: CONSENT_REQUEST })
      commands.grantRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: {
        schemaVersion: 1, host: 'box-96core', user: null, port: SSH_CONFIG_PORT,
        artifacts: CONSENT_REQUEST.artifacts, grantedAtUnixSeconds: 1_700_000_000,
      } })
      commands.connect.mockResolvedValueOnce({ status: 'error', error: {
        code: 'remote_connect', message: 'raw', remoteConnect: {
          schemaVersion: 2, code, phase: null, exitCode: null, cleanupCode: null, stagingPath: null,
        },
      } }).mockResolvedValueOnce(SUCCESS_CATALOG)
      navigation.openPath.mockResolvedValue({ status: 'opened' })
      const wrapper = mountDialog()
      const recentPath = remoteRecentRepositoryUri({ host: 'box-96core', user: '', port: SSH_CONFIG_PORT,
        path: '/home/ada/project', label: 'gitvane' })
      useRecentRepositories().repositories = [{ path: recentPath, openedAt: 1 }]

      await useDashboardRepositoriesStore().openRecentRepository(recentPath)
      const messages = useMessagesStore()
      expect(messages.items).toHaveLength(1)
      expect(messages.items[0]).toMatchObject({ key: `remote-reopen:${recentPath}`,
        identity: { kind: 'remote-connect', subject: recentPath },
        action: { label: REMOTE_CONNECT_COPY.reviewApproval } })
      const failure = messages.items[0]
      if (failure === undefined) throw new Error('Automatic reopen must publish consent recovery')
      await messages.act(failure.id)
      await flushPromises()
      expect(commands.prepareRemoteDeploymentConsent).toHaveBeenCalledWith({
        schemaVersion: 1, host: 'box-96core', user: null, port: SSH_CONFIG_PORT,
      })
      expect(wrapper.get('[data-ui="remote-consent.intro"]').text()).toBe(code === 'consentMissing'
        ? REMOTE_CONSENT_COPY.firstApprovalIntro : REMOTE_CONSENT_COPY.reapprovalIntro)
      await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
      await flushPromises()
      expect(commands.grantRemoteDeploymentConsent).toHaveBeenCalledWith(CONSENT_REQUEST)
      expect(commands.connect).toHaveBeenCalledTimes(2)
      expect(navigation.openPath).toHaveBeenCalledWith(ENDPOINT, null, { publishFailure: false, recentPath })
      expect(messages.items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(useRecentRepositories().repositories).toEqual([{ path: recentPath, openedAt: 1 }])
      expect(useDashboardRepositoriesStore().remoteConsentRequest).toBeNull()
    })

  async function failWithConsentCode(wrapper: ReturnType<typeof mountDialog>, code: 'consentMissing' | 'consentArtifactUnapproved') {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValueOnce({
      status: 'error',
      error: { code: 'remote_connect', message: 'raw transport detail', remoteConnect: { schemaVersion: 2, code, phase: null, exitCode: null, cleanupCode: null, stagingPath: null } },
    })
    await openAndFill(wrapper, { host: 'box-96core' })
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
  }

  async function reviewConsentMessage(): Promise<void> {
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    const message = messages.items[0]
    if (message === undefined) throw new Error('Consent failure must have a message')
    expect(message.action?.label).toBe(REMOTE_CONNECT_COPY.reviewApproval)
    await messages.act(message.id)
    await flushPromises()
  }

  it('retires a manual consent failure and its toast after a successful connection', async () => {
    const wrapper = mountDialog()
    await failWithConsentCode(wrapper, 'consentMissing')
    const messages = useMessagesStore()
    const toasts = useToastStore()
    expect(messages.items).toHaveLength(1)
    expect(toasts.items).toHaveLength(1)
    const failure = messages.items[0]
    if (failure === undefined) throw new Error('Manual consent failure must have a message')
    expect(failure.action?.label).toBe(REMOTE_CONNECT_COPY.reviewApproval)

    commands.connect.mockResolvedValueOnce(SUCCESS_CATALOG)
    navigation.openPath.mockResolvedValue({ status: 'opened' })
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()

    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(navigation.openPath).toHaveBeenCalledWith(ENDPOINT)
    expect(messages.items).toHaveLength(0)
    expect(toasts.items).toHaveLength(0)
    await messages.act(failure.id)
    expect(commands.prepareRemoteDeploymentConsent).not.toHaveBeenCalled()
    expect(useDashboardRepositoriesStore().remoteConsentRequest).toBeNull()
  })

  it('offers approval on the failure message without an inline control', async () => {
    const wrapper = mountDialog()
    await failWithConsentCode(wrapper, 'consentMissing')
    expect(wrapper.find('[data-ui="remote-connect.error"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === REMOTE_CONNECT_FAILURE_COPY.consentMissing)).toBe(true)
    expect(wrapper.find('[data-ui="remote-connect.review-consent"]').exists()).toBe(false)
    expect(useMessagesStore().items[0]?.action?.label).toBe(REMOTE_CONNECT_COPY.reviewApproval)
  })

  it('does not offer an approval action for a failure code consent cannot resolve', async () => {
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    commands.connect.mockResolvedValue({
      status: 'error',
      error: { code: 'remote_connect', message: 'raw', remoteConnect: { schemaVersion: 2, code: 'tunnelFailed', phase: 'launch', exitCode: null, cleanupCode: null, stagingPath: null } },
    })
    const wrapper = mountDialog()
    await openAndFill(wrapper)
    await wrapper.get('[data-ui="remote-connect.form"]').trigger('submit')
    await flushPromises()
    expect(wrapper.find('[data-ui="remote-connect.review-consent"]').exists()).toBe(false)
  })

  it('renders the DTO in the modal and distinguishes consentArtifactUnapproved from a first-time consentMissing', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: CONSENT_REQUEST })
    const wrapper = mountDialog()
    await failWithConsentCode(wrapper, 'consentArtifactUnapproved')
    await reviewConsentMessage()
    expect(commands.prepareRemoteDeploymentConsent).toHaveBeenCalledWith({ schemaVersion: 1, host: 'box-96core', user: null, port: 22 })
    expect(wrapper.get('[data-ui="remote-consent.host"]').text()).toBe('box-96core')
    expect(wrapper.get('[data-ui="remote-consent.intro"]').text()).toBe(REMOTE_CONSENT_COPY.reapprovalIntro)
    expect(wrapper.get('[data-ui="remote-consent.intro"]').text()).not.toBe(REMOTE_CONSENT_COPY.firstApprovalIntro)
  })

  it('approving grants consent for the exact failed target, then retries connect in the same flow', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: CONSENT_REQUEST })
    commands.grantRemoteDeploymentConsent.mockResolvedValue({
      status: 'ok', data: { schemaVersion: 1, host: 'box-96core', user: null, port: 22, artifacts: CONSENT_REQUEST.artifacts, grantedAtUnixSeconds: 1_700_000_000 },
    })
    const wrapper = mountDialog()
    await failWithConsentCode(wrapper, 'consentMissing')
    commands.connect.mockResolvedValueOnce(SUCCESS_CATALOG)
    await reviewConsentMessage()
    await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
    await flushPromises()
    expect(commands.grantRemoteDeploymentConsent).toHaveBeenCalledWith(CONSENT_REQUEST)
    expect(commands.connect).toHaveBeenCalledTimes(2)
    expect(useRemoteConnectionsStore().recordFor(ENDPOINT)?.resourceBundleStatus).toBe('missing')
    expect(navigation.openPath).toHaveBeenCalledWith(ENDPOINT)
    expect(wrapper.find('[data-ui="remote-connect.form"]').exists()).toBe(false)
  })

  it('grants the resolved SSH destination shown in the approval dialog', async () => {
    const resolved = { ...CONSENT_REQUEST, host: 'server-a.example.test', user: 'operator', port: 2222 }
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: resolved })
    commands.grantRemoteDeploymentConsent.mockResolvedValue({
      status: 'ok', data: {
        schemaVersion: 1, host: resolved.host, user: resolved.user, port: resolved.port,
        artifacts: resolved.artifacts, grantedAtUnixSeconds: 1_700_000_000,
      },
    })
    const wrapper = mountDialog()
    await failWithConsentCode(wrapper, 'consentMissing')
    commands.connect.mockResolvedValueOnce(SUCCESS_CATALOG)
    await reviewConsentMessage()
    expect(wrapper.get('[data-ui="remote-consent.host"]').text()).toBe(resolved.host)
    await wrapper.get('[data-ui="remote-consent.approve"]').trigger('click')
    await flushPromises()
    expect(commands.grantRemoteDeploymentConsent).toHaveBeenCalledWith(resolved)
  })

  it('declining calls no grant, connects nothing further and returns to the dialog', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: CONSENT_REQUEST })
    const wrapper = mountDialog()
    await failWithConsentCode(wrapper, 'consentMissing')
    await reviewConsentMessage()
    await wrapper.get('[data-ui="remote-consent.decline"]').trigger('click')
    await flushPromises()
    expect(commands.grantRemoteDeploymentConsent).not.toHaveBeenCalled()
    expect(commands.connect).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-ui="remote-connect.form"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="remote-connect.error"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === REMOTE_CONNECT_FAILURE_COPY.consentMissing)).toBe(true)
  })

  it('Escape declines the consent modal without approving or connecting', async () => {
    commands.prepareRemoteDeploymentConsent.mockResolvedValue({ status: 'ok', data: CONSENT_REQUEST })
    const wrapper = mountDialog()
    await failWithConsentCode(wrapper, 'consentMissing')
    await reviewConsentMessage()
    const consentDialog = wrapper.find('[role="alertdialog"]')
    expect(consentDialog.exists()).toBe(true)
    await consentDialog.trigger('keydown', { key: 'Escape' })
    await flushPromises()
    expect(commands.grantRemoteDeploymentConsent).not.toHaveBeenCalled()
    expect(commands.connect).toHaveBeenCalledTimes(1)
  })
})
