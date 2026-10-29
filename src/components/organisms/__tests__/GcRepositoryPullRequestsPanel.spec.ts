import { PR_DISPLAY_UNAVAILABLE } from '@/constants/pullRequestDashboard'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h } from 'vue'

import { bootstrapProviderAccounts, resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import { useRecentRepositories } from '@/stores/recentRepositories'
import {
  cachedProviderMapping, invalidateProviderMapping, providerMappingKey, PROVIDER_REPOSITORY_REVALIDATION_TTL_MS,
  resetProviderMappingCache, revalidateProviderMapping,
} from '@/composables/providerRepositoryMappingCache'
import GcRepositoryPullRequestsPanel from '@/components/organisms/GcRepositoryPullRequestsPanel.vue'
import GcPullRequestDashboard from '@/components/organisms/GcPullRequestDashboard.vue'
import { PROVIDER_REVALIDATION_TASK_IDENTITY, REPOSITORY_PULL_REQUESTS_PANEL_COPY as COPY } from '@/constants/repositoryPullRequestsPanel'
import { LOCAL_PULL_REQUEST_COPY, LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY } from '@/constants/localPullRequests'
import { REPOSITORY_UNAVAILABLE_COPY } from '@/constants/copy'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_DENIED_CODE, CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { PROVIDER_ACCOUNT_LOAD_TOAST_KEY, PROVIDER_COPY } from '@/constants/providers'
import { PROVIDER_REPOSITORY_IDENTITY_CHANGED_CODE } from '@/constants/providerRepositoryErrors'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { REPOSITORY_PROVIDER_LEASE_BUSY_CODE, REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT, REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS, REPOSITORY_PROVIDER_LEASE_RETRY_MS, REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER, SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useWorkspaceStore } from '@/stores/workspace'
import type {
  ForwardRepositoryLinkOutcome, IpcError, LinkedProviderRepository, MappedProviderRepository,
  NormalizedPullRequest, PrPageResponse, ProviderAccountListing, ProviderAccountView, ProviderRepository, Result,
} from '@/types/generated/bindings'

const bindings = vi.hoisted(() => ({
  resolveRepositoryProviderLink: vi.fn(),
  mapLinkedProviderRepository: vi.fn(),
  listProviderAccounts: vi.fn(),
  listLocalPullRequests: vi.fn(),
  issueJobSequence: vi.fn(),
  getJobProgress: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: bindings,
  PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))

const api = vi.hoisted(() => {
  class PullRequestApiError extends Error {
    ipcError: IpcError
    constructor(ipcError: IpcError) {
      super(ipcError.message)
      this.ipcError = ipcError
    }
  }
  return { PullRequestApiError, syncPullRequests: vi.fn(), listCachedPullRequests: vi.fn() }
})
vi.mock('@/api/pullRequests', () => api)
vi.mock('@/api/credentialStore', () => ({ retryCredentialStore: async (reload: () => void | Promise<void>) => reload() }))

enableAutoUnmount(afterEach)
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

const linked: LinkedProviderRepository = {
  providerAccountId: 'provider_account:1', host: 'github.com', fullPath: 'group/project',
}

const account: ProviderAccountView = {
  connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: 'account-1',
  login: 'octocat', apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'provider_account:1',
}

const gitlabAccount: ProviderAccountView = {
  ...account, connectionId: 'gitlab|2', kind: 'gitLab', accountId: '2',
  apiOrigin: 'https://gitlab.com/api/v4', webOrigin: 'https://gitlab.com',
  providerAccountId: 'provider_account:2',
}
const gitlabLinked: LinkedProviderRepository = {
  providerAccountId: gitlabAccount.providerAccountId, host: 'gitlab.com', fullPath: 'group/project',
}

const providerRepository: ProviderRepository = {
  connectionId: 'github|account-1', remoteId: '42', fullPath: 'group/project',
  webUrl: 'https://github.com/group/project', canWrite: true,
}

function ok<T>(data: T): Result<T, IpcError> { return { status: 'ok', data } }

function outcome(resolution: ForwardRepositoryLinkOutcome['resolution']): ForwardRepositoryLinkOutcome {
  return { resolution, unrecognizedRemotes: [], unconnectedHosts: [] }
}

function accountListing(accounts: ProviderAccountView[]): ProviderAccountListing {
  return { accounts, unavailable: [] }
}

function pr(overrides: Partial<NormalizedPullRequest> = {}): NormalizedPullRequest {
  return {
    id: overrides.id ?? `pr-${overrides.number ?? 1}`,
    providerRepositoryId: 'repo-1',
    remotePullRequestId: String(overrides.number ?? 1),
    number: 1,
    title: 'Add feature',
    state: 'open',
    headOid: 'a'.repeat(40),
    fetchedAt: 1_700_000_000,
    baseOid: 'b'.repeat(40),
    author: 'octocat',
    labels: [],
    reviewDecision: null,
    providerUpdatedAt: 1_699_000_000,
    display: PR_DISPLAY_UNAVAILABLE,
    ...overrides,
  }
}

function page(overrides: Partial<PrPageResponse> = {}): PrPageResponse {
  return {
    items: [], page: 0, limit: 50, returned: 0, truncated: false,
    freshness: { kind: 'fresh', fetchedAt: Math.floor(Date.now() / MILLISECONDS_PER_SECOND) }, providerAccountId: 'account-1',
    needsFactRefresh: false, ...overrides,
  }
}

function readyRepository(pinia: ReturnType<typeof createPinia>, repoPath: string): void {
  useRepositoryStore(pinia).$patch({ repoPath, loadState: 'ready', activeTabId: 'tab-1', loadGeneration: 1 })
}

function mountPanel(repoPath: string | null) {
  const pinia = createPinia()
  setActivePinia(pinia)
  if (repoPath !== null) readyRepository(pinia, repoPath)
  const wrapper = mount(GcRepositoryPullRequestsPanel, { props: { repoPath }, global: { plugins: [pinia] } })
  return { wrapper, pinia }
}

beforeEach(() => {
  vi.resetAllMocks()
  resetProviderAccountsBootstrap()
  resetProviderMappingCache()
  let jobSequence = 0
  bindings.issueJobSequence.mockImplementation(async () => ok(++jobSequence))
  bindings.getJobProgress.mockImplementation(async job => ok({ job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null }))
  bindings.listProviderAccounts.mockResolvedValue(ok(accountListing([account])))
})

describe('GcRepositoryPullRequestsPanel', () => {
  it.each([
    { name: 'repository loss', path: '/repos/missing', mode: 'load',
      error: { code: 'repository_path_unavailable', message: 'path vanished' },
      kind: 'unavailable' },
    { name: 'remote session loss', path: 'remote://session/grant', mode: 'refresh',
      error: { code: 'remote_session_unavailable', message: 'session closed' },
      kind: 'unavailable' },
    { name: 'repository grant refusal', path: 'remote://session/grant', mode: 'load',
      error: { code: 'repository_not_in_session', message: 'grant denied' },
      kind: 'authorization' },
  ] as const)('keeps one owning repository message for early $name', async ({ path, mode, error, kind }) => {
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, path)
    const repository = useRepositoryStore(pinia)
    if (mode === 'load') repository.$patch({ loadState: 'error', error })
    else repository.$patch({ refreshState: 'error', refreshError: error })
    useBackgroundTasksStore(pinia).recordFailure({ kind: mode === 'load' ? 'repository-load' : 'refresh', repoPath: path },
      error.message, null, true, error.code, false)

    const first = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: path }, global: { plugins: [pinia] } })
    await vi.waitFor(() => expect(first.attributes('data-pr-panel-state')).toBe(kind))
    const messages = useMessagesStore(pinia)
    expect(messages.items).toMatchObject([{ failure: { code: error.code, repository: path }, count: 1 }])
    expect(bindings.resolveRepositoryProviderLink).not.toHaveBeenCalled()
    expect(useToastStore(pinia).items).toHaveLength(0)

    first.unmount()
    const second = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: path }, global: { plugins: [pinia] } })
    await vi.waitFor(() => expect(second.attributes('data-pr-panel-state')).toBe(kind))
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(1)
  })

  it.each([
    { code: 'provider', kind: 'error' },
    { code: CREDENTIAL_STORE_UNAVAILABLE_CODE, kind: 'error' },
  ] as const)('keeps one $code account failure when the full panel resolves a linked repository', async ({ code, kind }) => {
    const detail = 'account listing unavailable'
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.listProviderAccounts.mockResolvedValue({ status: 'error', error: { code, message: detail } })

    const { wrapper, pinia } = mountPanel('/repos/account-unavailable')
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe(kind))

    expect(bindings.listProviderAccounts).toHaveBeenCalledTimes(1)
    expect(useMessagesStore(pinia).items).toMatchObject([{
      key: PROVIDER_ACCOUNT_LOAD_TOAST_KEY, severity: 'error', text: PROVIDER_COPY.operationFailed,
      detail, count: 1,
    }])
    expect(useToastStore(pinia).items).toHaveLength(0)
    expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)

    wrapper.unmount()
    const repeated = mount(GcRepositoryPullRequestsPanel, {
      props: { repoPath: '/repos/account-unavailable' }, global: { plugins: [pinia] },
    })
    await vi.waitFor(() => expect(repeated.attributes('data-pr-panel-state')).toBe(kind))
    expect(useMessagesStore(pinia).items).toMatchObject([{ key: PROVIDER_ACCOUNT_LOAD_TOAST_KEY, count: 1 }])
    expect(bindings.listProviderAccounts).toHaveBeenCalledTimes(1)
  })

  it('shows keychain unavailability with a retry action', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: {
      code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable,
    } })
    const { wrapper } = mountPanel('/repos/keychain')
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('credentialStoreUnavailable'))
    expect(wrapper.find('[data-ui="pr-panel.credential-store-unavailable"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(CREDENTIAL_STORE_COPY.unavailable)
    expect(wrapper.find('[data-pr-panel-loading]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === CREDENTIAL_STORE_COPY.unavailable)).toHaveLength(0)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', repoPath: '/repos/keychain' }])
  })
  it('reports denied keychain access in Messages without a waiting job', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: {
      code: CREDENTIAL_STORE_DENIED_CODE, message: CREDENTIAL_STORE_COPY.denied,
    } })
    const { wrapper } = mountPanel('/repos/denied')
    await vi.waitFor(() => expect(useMessagesStore().items.some(item =>
      item.text === CREDENTIAL_STORE_COPY.denied)).toBe(true))
    expect(wrapper.text()).not.toContain(CREDENTIAL_STORE_COPY.denied)
    expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'credential-approval')).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.text === CREDENTIAL_STORE_COPY.denied))
      .toMatchObject([{ severity: 'error' }])
  })
  it('words the unrecognized remote reason grammatically', () => {
    const copy = COPY.notLinkedReason.unrecognizedRemotes
    expect(copy).not.toContain('checkout remotes')
    expect(copy).toContain('remotes point to')
  })

  it('tracks one repository provider mapping without inline loading copy', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    let finish!: (value: Result<MappedProviderRepository, IpcError>) => void
    bindings.mapLinkedProviderRepository.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, '/repos/group/project')
    const tasks = useBackgroundTasksStore(pinia)
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    const wrapper = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia] } })
    await vi.waitFor(() => expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(1))
    expect(begin.mock.calls.filter(([start]) => start.subject === COPY.heading)).toHaveLength(1)
    expect(wrapper.attributes('data-pr-panel-state')).toBe('loading')
    expect(wrapper.find('[data-pr-panel-loading]').exists()).toBe(false)
    expect(wrapper.find('.animate-pulse').exists()).toBe(false)
    const task = tasks.tasks.find(item => item.subject === COPY.heading)
    finish(ok({ repository: providerRepository }))
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('resolved'))
    await wrapper.vm.$nextTick()
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
  })

  it.each(['returned', 'rejected'] as const)('waits for a %s busy mapping and does not publish it', async mode => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const path = '/repos/busy-mapping'
    const busy = { code: 'store_busy', message: 'Store is busy' }
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    if (mode === 'returned') bindings.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'error', error: busy })
    else bindings.mapLinkedProviderRepository.mockRejectedValueOnce(busy)
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const { wrapper, pinia } = mountPanel(path)
    await vi.advanceTimersByTimeAsync(0)

    const identity = JSON.stringify([path, 'tab-1', 1])
    const key = providerMappingKey(account.connectionId, linked)
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(1)
    expect(wrapper.attributes('data-pr-panel-state')).toBe('loading')
    expect(cachedProviderMapping(path, identity, key)).toBeNull()
    expect(useBackgroundTasksStore(pinia).tasks.filter(task => task.subject === COPY.heading)).toHaveLength(1)
    expect(useMessagesStore(pinia).items.filter(item => item.text === busy.message)).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
    await wrapper.vm.$nextTick()
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)
    expect(wrapper.attributes('data-pr-panel-state')).toBe('resolved')
    expect(cachedProviderMapping(path, identity, key)?.value.kind).toBe('resolved')
    expect(useMessagesStore(pinia).items.filter(item => item.text === busy.message)).toHaveLength(0)
    expect(useBackgroundTasksStore(pinia).tasks.filter(task => task.subject === COPY.heading)).toHaveLength(0)
  })

  it('continues a shared busy mapping after one panel unmounts', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const path = '/repos/shared-busy-mapping'
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: 'store_busy', message: 'Store is busy',
    } }).mockResolvedValue(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const { wrapper: first, pinia } = mountPanel(path)
    await vi.advanceTimersByTimeAsync(0)
    const second = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: path }, global: { plugins: [pinia] } })
    await vi.advanceTimersByTimeAsync(0)
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(1)
    first.unmount()

    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
    await second.vm.$nextTick()
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)
    expect(second.attributes('data-pr-panel-state')).toBe('resolved')
    expect(useMessagesStore(pinia).items.filter(item => item.text === 'Store is busy')).toHaveLength(0)
  })

  it('keeps a contended provider lookup in Background until its lease clears', async () => {
    vi.useFakeTimers()
    const path = '/repos/group/project'
    bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: {
      code: REPOSITORY_PROVIDER_LEASE_BUSY_CODE, message: 'worktree occupied by agent runtime',
    } })
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const { wrapper, pinia } = mountPanel(path)
    await flushPromises()

    const busyReads = REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT + 2
    for (let attempt = 0; attempt < busyReads - 1; attempt += 1) {
      const delay = Math.min(REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS,
        REPOSITORY_PROVIDER_LEASE_RETRY_MS * REPOSITORY_PROVIDER_LEASE_RETRY_MULTIPLIER ** Math.min(attempt, REPOSITORY_PROVIDER_LEASE_MAX_EXPONENT))
      await vi.advanceTimersByTimeAsync(delay)
    }
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(busyReads)
    expect(useBackgroundTasksStore(pinia).queued.filter(task => task.subject === SAVED_PR_VIEW_COPY.accountPending)).toHaveLength(1)
    expect(useMessagesStore(pinia).items.filter(item => item.failure?.code === REPOSITORY_PROVIDER_LEASE_BUSY_CODE)).toHaveLength(0)

    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    await vi.advanceTimersByTimeAsync(REPOSITORY_PROVIDER_LEASE_MAX_RETRY_MS)
    await flushPromises()
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(busyReads + 1)
    expect(wrapper.attributes('data-pr-panel-state')).toBe('resolved')
    expect(useBackgroundTasksStore(pinia).queued.filter(task => task.subject === SAVED_PR_VIEW_COPY.accountPending)).toHaveLength(0)
    expect(useMessagesStore(pinia).items.filter(item => item.failure?.code === REPOSITORY_PROVIDER_LEASE_BUSY_CODE)).toHaveLength(0)
  })

  it('resolves the open repository and scopes the reused pull request dashboard', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    const items = [pr({ id: 'pr-7', number: 7, title: 'Ship the panel' })]
    api.listCachedPullRequests.mockResolvedValue(page({ items, returned: items.length }))

    const { wrapper, pinia } = mountPanel('/repos/group/project')

    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('resolved'))
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledWith('/repos/group/project')
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledWith(account.connectionId, linked.providerAccountId, linked.fullPath, null)

    await vi.waitFor(() => expect(usePullRequestDashboardStore(pinia).loadState).toBe('ready'))
    await wrapper.vm.$nextTick()
    const rows = wrapper.findAll('[data-pr-id]')
    expect(rows).toHaveLength(1)
    expect(rows[0]?.text()).toContain('Ship the panel')
  })

  it('shows local pull requests and creation for a repository without remotes', async () => {
    const path = '/repos/constellation'
    const record = { repository_identity: 'repository-1', id: 'local-review-1', title: 'Local change',
      state: 'open' as const, base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40),
      revision: 0, revision_oid: 'c'.repeat(40) }
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'noRemote' })))
    bindings.listLocalPullRequests.mockResolvedValue(ok({ kind: 'Listed', data: { records: [record] } }))
    const { wrapper, pinia } = mountPanel(path)
    useRepositoryStore(pinia).branches = [
      { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null,
        targetSha: 'a'.repeat(40), isHead: true, upstream: null, ahead: 0, behind: 0 },
      { name: 'feature', fullName: 'refs/heads/feature', kind: 'localBranch', remoteName: null,
        targetSha: 'b'.repeat(40), isHead: false, upstream: null, ahead: 0, behind: 0 },
    ]
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('noProvider'))
    expect(bindings.listLocalPullRequests).not.toHaveBeenCalled()
    expect(bindings.listProviderAccounts).not.toHaveBeenCalled()
    expect(bindings.mapLinkedProviderRepository).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="pr-panel.refresh-local"]').trigger('click')
    await vi.waitFor(() => expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(1))
    expect(bindings.listLocalPullRequests).toHaveBeenCalledTimes(1)
    expect(wrapper.get('[data-ui="pr-panel.create-local"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.text()).toContain('Local change')
    expect(wrapper.text()).not.toContain(COPY.notLinkedHeading)
    expect(useMessagesStore(pinia).items.filter(item => item.severity === 'error')).toHaveLength(0)
    await wrapper.get('[data-ui="pr-inbox.row"]').trigger('click')
    expect(useShellStore(pinia).activeView).toBe('review')
  })

  it('shows the local empty state and create entry point without remotes', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'noRemote' })))
    const { wrapper } = mountPanel('/repos/constellation')
    await vi.waitFor(() => expect(wrapper.text()).toContain(LOCAL_PULL_REQUEST_COPY.refreshToLoad))
    expect(bindings.listLocalPullRequests).not.toHaveBeenCalled()
    expect(bindings.listProviderAccounts).not.toHaveBeenCalled()
    expect(bindings.mapLinkedProviderRepository).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="pr-panel.refresh-local"]').text()).toBe(LOCAL_PULL_REQUEST_COPY.refresh)
    expect(wrapper.get('[data-ui="pr-panel.create-local"]').text()).toBe(LOCAL_PULL_REQUEST_COPY.create)
    expect(wrapper.find('[data-pr-panel-loading]').exists()).toBe(false)
  })

  it('publishes one retryable local list failure after an explicit refresh', async () => {
    const path = '/repos/constellation'
    const detail = 'local pull request list is unavailable'
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'noRemote' })))
    bindings.listLocalPullRequests.mockResolvedValueOnce({ status: 'error',
      error: { code: 'storage', message: detail } })
    const { wrapper, pinia } = mountPanel(path)
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('noProvider'))
    expect(bindings.listLocalPullRequests).not.toHaveBeenCalled()

    await wrapper.get('[data-ui="pr-panel.refresh-local"]').trigger('click')
    const messages = useMessagesStore(pinia)
    await vi.waitFor(() => expect(messages.items.filter(item => item.identity.kind === 'localPullRequests')).toHaveLength(1))
    const failure = messages.items.find(item => item.identity.kind === 'localPullRequests')
    expect(failure).toMatchObject({
      key: `${LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY}:${path}`,
      identity: { kind: 'localPullRequests', subject: JSON.stringify([path, LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY]) },
      text: LOCAL_PULL_REQUEST_COPY.loadFailed(detail), detail,
      action: expect.objectContaining({ label: LOCAL_PULL_REQUEST_COPY.refresh }),
    })
    expect(wrapper.text()).not.toContain(detail)
    expect(useToastStore(pinia).items).toEqual([])
    expect(useBackgroundTasksStore(pinia).failures.filter(item => item.kind === 'localPullRequests' && item.repoPath === path)).toHaveLength(1)

    bindings.listLocalPullRequests.mockResolvedValueOnce(ok({ kind: 'Listed', data: { records: [] } }))
    if (failure === undefined) throw new Error('local list failure is missing')
    await messages.act(failure.id)
    await wrapper.vm.$nextTick()
    expect(messages.items.filter(item => item.identity.kind === 'localPullRequests')).toHaveLength(0)
    expect(useBackgroundTasksStore(pinia).failures.filter(item => item.kind === 'localPullRequests' && item.repoPath === path)).toHaveLength(0)
    expect(wrapper.text()).toContain(LOCAL_PULL_REQUEST_COPY.empty)
  })

  it('renders a warm mapping before any provider call on a repeat visit', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, '/repos/group/project')
    const first = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia] } })
    await vi.waitFor(() => expect(first.attributes('data-pr-panel-state')).toBe('resolved'))
    first.unmount()
    bindings.mapLinkedProviderRepository.mockClear()

    const second = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia] } })
    expect(second.attributes('data-pr-panel-state')).toBe('resolved')
    expect(bindings.resolveRepositoryProviderLink.mock.calls.length).toBeGreaterThan(0)
    expect(bindings.mapLinkedProviderRepository).not.toHaveBeenCalled()
    await flushPromises()
    expect(bindings.mapLinkedProviderRepository).not.toHaveBeenCalled()
  })

  it('evicts a removed repository mapping before reopening the same path', async () => {
    const path = '/repos/group/project'
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, path)
    const first = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: path }, global: { plugins: [pinia] } })
    await vi.waitFor(() => expect(first.attributes('data-pr-panel-state')).toBe('resolved'))
    first.unmount()

    const recent = useRecentRepositories(pinia)
    recent.$patch({ repositories: [{ path, openedAt: 1_000 }] })
    expect(recent.removeRepository(path)).not.toBeNull()
    expect(cachedProviderMapping(path, JSON.stringify([path, 'tab-1', 1]))).toBeNull()
    const repository = useRepositoryStore(pinia)
    repository.$patch({ loadState: 'loading', loadGeneration: 2 })
    const second = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: path }, global: { plugins: [pinia] } })
    expect(second.attributes('data-pr-panel-state')).toBe('loading')
    expect(second.findComponent(GcPullRequestDashboard).exists()).toBe(false)
    expect(bindings.resolveRepositoryProviderLink).toHaveBeenCalledTimes(1)
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(1)

    repository.$patch({ loadState: 'error', error: { code: 'repository_path_unavailable', message: 'path vanished' } })
    await second.vm.$nextTick()
    expect(second.attributes('data-pr-panel-state')).toBe('unavailable')
    expect(second.text()).not.toContain(COPY.repositoryUnavailable)
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(1)
  })

  it('rejects a warm mapping after the repository tab identity changes at the same path', async () => {
    const path = '/repos/group/project'
    bindings.resolveRepositoryProviderLink.mockResolvedValueOnce(ok(outcome({ kind: 'resolved', repository: linked })))
    let finish!: (value: Result<ForwardRepositoryLinkOutcome, IpcError>) => void
    bindings.resolveRepositoryProviderLink.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, path)
    const first = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: path }, global: { plugins: [pinia] } })
    await vi.waitFor(() => expect(first.attributes('data-pr-panel-state')).toBe('resolved'))
    first.unmount()

    useRepositoryStore(pinia).$patch({ activeTabId: 'tab-2', loadGeneration: 1 })
    const second = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: path }, global: { plugins: [pinia] } })
    expect(second.attributes('data-pr-panel-state')).toBe('loading')
    expect(second.findComponent(GcPullRequestDashboard).exists()).toBe(false)
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(1)
    finish(ok(outcome({ kind: 'resolved', repository: linked })))
    await vi.waitFor(() => expect(second.attributes('data-pr-panel-state')).toBe('resolved'))
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)
  })

  it('preserves both warm mappings across mounted repository tab switches', async () => {
    const firstPath = '/repos/group/project'
    const secondPath = '/repos/group/another-project'
    const secondLink = { ...linked, fullPath: 'group/another-project' }
    const secondRepository = { ...providerRepository, remoteId: '43', fullPath: secondLink.fullPath,
      webUrl: 'https://github.com/group/another-project' }
    bindings.resolveRepositoryProviderLink.mockImplementation(async (path: string) => ok(outcome({
      kind: 'resolved', repository: path === firstPath ? linked : secondLink,
    })))
    bindings.mapLinkedProviderRepository.mockImplementation(async (
      _connectionId: string, _providerAccountId: string, fullPath: string,
    ) => ok({ repository: fullPath === linked.fullPath ? providerRepository : secondRepository }))
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, firstPath)
    const repository = useRepositoryStore(pinia)
    expect(repository.registerTab('tab-2')).toBe(true)
    const Host = defineComponent({
      setup() { return () => h(GcRepositoryPullRequestsPanel, { repoPath: repository.repoPath }) },
    })
    const wrapper = mount(Host, { global: { plugins: [pinia], stubs: { GcPullRequestDashboard: true } } })
    const panel = () => wrapper.findComponent(GcRepositoryPullRequestsPanel)
    await vi.waitFor(() => expect(panel().findComponent(GcPullRequestDashboard).props('repository')).toEqual(providerRepository))

    expect(repository.activateTab('tab-2')).toBe(true)
    repository.$patch({ repoPath: secondPath, loadState: 'ready', loadGeneration: 1 })
    await wrapper.vm.$nextTick()
    await vi.waitFor(() => expect(panel().findComponent(GcPullRequestDashboard).props('repository')).toEqual(secondRepository))
    expect(cachedProviderMapping(firstPath, JSON.stringify([firstPath, 'tab-1', 1]))).not.toBeNull()
    expect(cachedProviderMapping(secondPath, JSON.stringify([secondPath, 'tab-2', 1]))).not.toBeNull()
    const firstSwitchPaths = bindings.resolveRepositoryProviderLink.mock.calls.map(([path]) => path)
    expect(firstSwitchPaths.length).toBeGreaterThan(0)
    expect(firstSwitchPaths).toEqual([firstPath, secondPath])
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)

    expect(repository.activateTab('tab-1')).toBe(true)
    await wrapper.vm.$nextTick()
    expect(panel().findComponent(GcPullRequestDashboard).props('repository')).toEqual(providerRepository)
    await flushPromises()
    expect(cachedProviderMapping(secondPath, JSON.stringify([secondPath, 'tab-2', 1]))).not.toBeNull()

    expect(repository.activateTab('tab-2')).toBe(true)
    await wrapper.vm.$nextTick()
    expect(panel().findComponent(GcPullRequestDashboard).props('repository')).toEqual(secondRepository)
    await flushPromises()
    const linkPaths = bindings.resolveRepositoryProviderLink.mock.calls.map(([path]) => path)
    expect(linkPaths.length).toBeGreaterThan(0)
    expect(linkPaths).toEqual([firstPath, secondPath, firstPath, secondPath])
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)
  })

  it('never sets the dashboard repository against another tab path', async () => {
    const firstPath = '/repos/group/project'
    const secondPath = '/repos/group/another-project'
    const secondLink = { ...linked, fullPath: 'group/another-project' }
    const secondRepository = { ...providerRepository, remoteId: '43', fullPath: secondLink.fullPath,
      webUrl: 'https://github.com/group/another-project' }
    bindings.resolveRepositoryProviderLink.mockImplementation(async (path: string) => ok(outcome({
      kind: 'resolved', repository: path === firstPath ? linked : secondLink,
    })))
    bindings.mapLinkedProviderRepository.mockImplementation(async (
      _connectionId: string, _providerAccountId: string, fullPath: string,
    ) => ok({ repository: fullPath === linked.fullPath ? providerRepository : secondRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, firstPath)
    const repository = useRepositoryStore(pinia)
    expect(repository.registerTab('tab-2')).toBe(true)
    const setRepository = vi.spyOn(usePullRequestDashboardStore(pinia), 'setRepository')
    const Host = defineComponent({
      setup() { return () => h(GcRepositoryPullRequestsPanel, { repoPath: repository.repoPath }) },
    })
    const wrapper = mount(Host, { global: { plugins: [pinia] } })
    const dashboard = () => wrapper.findComponent(GcPullRequestDashboard)
    await vi.waitFor(() => expect(dashboard().props('repository')).toEqual(providerRepository))

    expect(repository.activateTab('tab-2')).toBe(true)
    repository.$patch({ repoPath: secondPath, loadState: 'ready', loadGeneration: 1 })
    await vi.waitFor(() => expect(dashboard().props('repository')).toEqual(secondRepository))

    expect(repository.activateTab('tab-1')).toBe(true)
    await vi.waitFor(() => expect(dashboard().props('repository')).toEqual(providerRepository))
    await flushPromises()
    const pairs = setRepository.mock.calls.map(([mapping, path]) => [mapping.fullPath, path])
    expect(pairs.length).toBeGreaterThan(0)
    expect(pairs).toContainEqual([linked.fullPath, firstPath])
    expect(pairs).toContainEqual([secondLink.fullPath, secondPath])
    expect(pairs.every(([fullPath, path]) => (fullPath === linked.fullPath && path === firstPath)
      || (fullPath === secondLink.fullPath && path === secondPath))).toBe(true)
  })

  it('drops a mounted mapping when local repository refresh reports an unavailable path', async () => {
    const path = '/repos/group/project'
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const { wrapper, pinia } = mountPanel(path)
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('resolved'))

    useRepositoryStore(pinia).$patch({ refreshState: 'error',
      refreshError: { code: 'repository_path_unavailable', message: 'path vanished' } })
    await wrapper.vm.$nextTick()
    expect(wrapper.attributes('data-pr-panel-state')).toBe('unavailable')
    expect(wrapper.findComponent(GcPullRequestDashboard).exists()).toBe(false)
    expect(wrapper.text()).not.toContain(COPY.repositoryUnavailable)
    expect(cachedProviderMapping(path, JSON.stringify([path, 'tab-1', 1]))).toBeNull()
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(1)
  })

  it('revalidates a mounted mapping once at expiry and clears its timer on unmount', async () => {
    vi.useFakeTimers()
    vi.setSystemTime(1_000)
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValueOnce(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, '/repos/group/project')
    const wrapper = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia], stubs: { GcPullRequestDashboard: true } } })
    await vi.advanceTimersByTimeAsync(0)
    await wrapper.vm.$nextTick()
    expect(wrapper.attributes('data-pr-panel-state')).toBe('resolved')
    let finish!: (value: Result<MappedProviderRepository, IpcError>) => void
    bindings.mapLinkedProviderRepository.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))

    const checkedAt = cachedProviderMapping('/repos/group/project', JSON.stringify(['/repos/group/project', 'tab-1', 1]))?.checkedAt
    if (checkedAt === undefined) throw new Error('provider mapping was not cached')
    await vi.advanceTimersByTimeAsync(checkedAt + PROVIDER_REPOSITORY_REVALIDATION_TTL_MS - Date.now() - 1)
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(1)
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)
    expect(wrapper.attributes('data-pr-panel-state')).toBe('resolved')
    const tasks = useBackgroundTasksStore(pinia).tasks.filter(task => task.identityKey === PROVIDER_REVALIDATION_TASK_IDENTITY)
    expect(tasks.length).toBeGreaterThan(0)
    expect(tasks).toHaveLength(1)
    finish(ok({ repository: providerRepository }))
    await vi.advanceTimersByTimeAsync(0)
    expect(useBackgroundTasksStore(pinia).tasks.some(task => task.identityKey === PROVIDER_REVALIDATION_TASK_IDENTITY)).toBe(false)
    wrapper.unmount()
    await vi.advanceTimersByTimeAsync(PROVIDER_REPOSITORY_REVALIDATION_TTL_MS)
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)
  })

  it('drops a mounted warm mapping when its expiry check returns 404', async () => {
    vi.useFakeTimers()
    vi.setSystemTime(1_000)
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValueOnce(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, '/repos/group/project')
    const wrapper = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia], stubs: { GcPullRequestDashboard: true } } })
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('resolved'))
    bindings.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Repository not found (404)' } })

    await vi.advanceTimersByTimeAsync(PROVIDER_REPOSITORY_REVALIDATION_TTL_MS)
    await wrapper.vm.$nextTick()
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)
    expect(wrapper.attributes('data-pr-panel-state')).toBe('unavailable')
    expect(wrapper.findComponent(GcPullRequestDashboard).exists()).toBe(false)
    expect(useMessagesStore(pinia).items.some(item => item.text === 'Repository not found (404)')).toBe(true)
  })

  it('starts exactly one background revalidation after the mapping TTL expires', async () => {
    const now = vi.spyOn(Date, 'now').mockReturnValue(1_000)
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValueOnce(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, '/repos/group/project')
    const first = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia] } })
    await vi.waitFor(() => expect(first.attributes('data-pr-panel-state')).toBe('resolved'))
    await flushPromises()
    first.unmount()
    now.mockReturnValue(1_000 + PROVIDER_REPOSITORY_REVALIDATION_TTL_MS)
    let finish!: (value: Result<MappedProviderRepository, IpcError>) => void
    bindings.mapLinkedProviderRepository.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))

    const second = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia] } })
    expect(second.attributes('data-pr-panel-state')).toBe('resolved')
    await vi.waitFor(() => expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2))
    const tasks = useBackgroundTasksStore(pinia)
    const revalidationTasks = tasks.tasks.filter(task => task.identityKey === PROVIDER_REVALIDATION_TASK_IDENTITY)
    expect(revalidationTasks.length).toBeGreaterThan(0)
    expect(revalidationTasks).toHaveLength(1)
    const third = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia] } })
    await flushPromises()
    expect(third.attributes('data-pr-panel-state')).toBe('resolved')
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)
    finish(ok({ repository: providerRepository }))
    await vi.waitFor(() => expect(revalidationTasks.filter(task => tasks.tasks.some(active => active.id === task.id))).toHaveLength(0))
  })

  it('does not cache keychain approval as a fresh mapping and retries it on focus', async () => {
    const path = '/repos/pending-mapping'
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable,
    } }).mockResolvedValueOnce(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const { wrapper, pinia } = mountPanel(path)
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('credentialStoreUnavailable'))
    const identity = JSON.stringify([path, 'tab-1', 1])
    expect(cachedProviderMapping(path, identity, providerMappingKey(account.connectionId, linked))).toBeNull()
    expect(useMessagesStore(pinia).items).toHaveLength(0)
    window.dispatchEvent(new Event('focus'))
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('resolved'))
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
  })

  it('replaces a warm mapping with unavailable when background revalidation returns 404', async () => {
    const now = vi.spyOn(Date, 'now').mockReturnValue(1_000)
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValueOnce(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, '/repos/group/project')
    const first = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia] } })
    await vi.waitFor(() => expect(first.attributes('data-pr-panel-state')).toBe('resolved'))
    await flushPromises()
    first.unmount()
    now.mockReturnValue(1_000 + PROVIDER_REPOSITORY_REVALIDATION_TTL_MS)
    bindings.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Repository not found (404)' } })

    const second = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia] } })
    expect(second.attributes('data-pr-panel-state')).toBe('resolved')
    await vi.waitFor(() => expect(second.attributes('data-pr-panel-state')).toBe('unavailable'))
    expect(second.text()).not.toContain(COPY.unavailableHeading)
    expect(useMessagesStore(pinia).items.some(item => item.text === 'Repository not found (404)')).toBe(true)
  })

  it('invalidates a warm mapping when the resolved remote URL changes', async () => {
    const movedLink = { ...linked, fullPath: 'group/moved' }
    const movedRepository = { ...providerRepository, fullPath: movedLink.fullPath, remoteId: '43' }
    bindings.resolveRepositoryProviderLink.mockResolvedValueOnce(ok(outcome({ kind: 'resolved', repository: linked })))
      .mockResolvedValue(ok(outcome({ kind: 'resolved', repository: movedLink })))
    bindings.mapLinkedProviderRepository.mockResolvedValueOnce(ok({ repository: providerRepository }))
      .mockResolvedValue(ok({ repository: movedRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, '/repos/group/project')
    const first = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia] } })
    await vi.waitFor(() => expect(first.attributes('data-pr-panel-state')).toBe('resolved'))
    await flushPromises()
    first.unmount()

    const second = mount(GcRepositoryPullRequestsPanel, { props: { repoPath: '/repos/group/project' }, global: { plugins: [pinia] } })
    expect(second.attributes('data-pr-panel-state')).toBe('resolved')
    await vi.waitFor(() => expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledWith(
      account.connectionId, movedLink.providerAccountId, movedLink.fullPath, null,
    ))
    await vi.waitFor(() => expect(second.findComponent(GcPullRequestDashboard).props('repository')).toEqual(movedRepository))
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(2)
  })

  it('rejects a warm mapping when the loaded remote fingerprint changes', async () => {
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    const path = '/repos/group/project'
    const identity = JSON.stringify([path, 'tab-1', 1])
    const key = providerMappingKey(account.connectionId, linked)
    await revalidateProviderMapping(path, identity, key, account.connectionId, linked, undefined, 'origin:old')

    expect(cachedProviderMapping(path, identity, key, 'origin:old')).not.toBeNull()
    expect(cachedProviderMapping(path, identity, key, 'origin:new')).toBeNull()
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(1)
  })

  it('renders an unavailable state when provider repository mapping rejects', async () => {
    const message = 'Provider repository mapping failed'
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockRejectedValue(new Error(message))

    const { wrapper, pinia } = mountPanel('/repos/group/project')

    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('unavailable'))
    expect(wrapper.text()).not.toContain(COPY.unavailableHeading)
    expect(useMessagesStore(pinia).items.filter(item => item.text === message)).toHaveLength(1)
    expect(useMessagesStore(pinia).items.find(item => item.text === message)?.identity.kind).toBe('repository-provider-link')
  })

  it('shows unavailable without a failed job or toast when a linked GitLab project was deleted', async () => {
    bindings.listProviderAccounts.mockResolvedValue(ok(accountListing([gitlabAccount])))
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({
      kind: 'unverified', repository: gitlabLinked, linkedRemoteId: '42',
    })))
    bindings.mapLinkedProviderRepository.mockResolvedValue({ status: 'error', error: {
      code: 'provider_not_found', message: '404 Project Not Found',
    } })

    const { wrapper, pinia } = mountPanel('/repos/deleted-gitlab')
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('notLinked'))
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledWith(gitlabAccount.connectionId, gitlabLinked.providerAccountId, gitlabLinked.fullPath, '42')
    expect(wrapper.text()).not.toContain(COPY.notLinkedReason.unavailable)
    expect(useMessagesStore(pinia).items.some(item => item.text === COPY.notLinkedReason.unavailable)).toBe(true)
    expect(wrapper.text()).not.toContain(COPY.errorHeading)
    expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
    expect(useToastStore(pinia).items.some(item => item.message === COPY.notLinkedReason.unavailable)).toBe(true)
  })

  it('shows unavailable without a failed job or toast when a linked GitLab path is reassigned', async () => {
    bindings.listProviderAccounts.mockResolvedValue(ok(accountListing([gitlabAccount])))
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({
      kind: 'unverified', repository: gitlabLinked, linkedRemoteId: '42',
    })))
    bindings.mapLinkedProviderRepository.mockResolvedValue({ status: 'error', error: {
      code: PROVIDER_REPOSITORY_IDENTITY_CHANGED_CODE, message: 'project path reassigned',
    } })

    const { wrapper, pinia } = mountPanel('/repos/reassigned-gitlab')
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('notLinked'))
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledWith(gitlabAccount.connectionId, gitlabLinked.providerAccountId, gitlabLinked.fullPath, '42')
    expect(wrapper.text()).not.toContain(COPY.notLinkedReason.unavailable)
    expect(wrapper.text()).not.toContain(COPY.errorHeading)
    expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
    expect(useMessagesStore(pinia).items.some(item => item.text === COPY.notLinkedReason.unavailable)).toBe(true)
  })

  it('shows unavailable when linked mapping rejects with a typed identity change', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockRejectedValue({
      code: PROVIDER_REPOSITORY_IDENTITY_CHANGED_CODE, message: 'project path reassigned',
    })
    const { wrapper, pinia } = mountPanel('/repos/reassigned')
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('notLinked'))
    expect(wrapper.text()).not.toContain(COPY.notLinkedReason.unavailable)
    expect(useMessagesStore(pinia).items.some(item => item.text === COPY.notLinkedReason.unavailable)).toBe(true)
  })

  it('shows unavailable when repository link resolution reports a missing checkout', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_found', message: 'Checkout no longer exists',
    } })
    const { wrapper, pinia } = mountPanel('/repos/missing')
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('unavailable'))
    expect(wrapper.text()).not.toContain(COPY.repositoryUnavailableHeading)
    expect(wrapper.text()).not.toContain(COPY.repositoryUnavailable)
    expect(bindings.mapLinkedProviderRepository).not.toHaveBeenCalled()
    expect(useMessagesStore(pinia).items.filter(item => item.text === COPY.repositoryUnavailable)).toHaveLength(1)
    expect(useToastStore(pinia).items.some(item => item.message === COPY.repositoryUnavailable)).toBe(false)
  })

  it('renders an unavailable state when a mapped provider repository disappears', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'repository unavailable' } })

    const { wrapper } = mountPanel('/repos/group/project')

    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('unavailable'))
    expect(wrapper.text()).not.toContain(COPY.unavailableHeading)
    expect(wrapper.text()).not.toContain('repository unavailable')
    expect(useMessagesStore().items.filter(item => item.text === 'repository unavailable')).toHaveLength(1)
    expect(useMessagesStore().items.find(item => item.text === 'repository unavailable')?.identity.kind).toBe('repository-provider-link')
  })

  it('renders an error state when repository link resolution rejects', async () => {
    const message = 'Repository link resolution failed'
    bindings.resolveRepositoryProviderLink.mockRejectedValue(new Error(message))

    const { wrapper } = mountPanel('/repos/group/project')
    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('error'))

    expect(wrapper.text()).not.toContain(COPY.errorHeading)
    expect(wrapper.text()).not.toContain(message)
    const failures = useMessagesStore().items.filter(item => item.text === message)
    expect(failures).toMatchObject([
      { source: COPY.heading, severity: 'error' },
    ])
    expect(failures[0]?.action).toBeDefined()
    expect(useToastStore().items).toHaveLength(0)
  })

  it.each(['error result', 'IPC rejection'] as const)('renders unavailable when link resolution reports a missing repository by %s', async failure => {
    const refused = { code: 'repository_path_unavailable' as const, message: 'path vanished' }
    if (failure === 'error result') bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: refused })
    else bindings.resolveRepositoryProviderLink.mockRejectedValue(refused)

    const { wrapper } = mountPanel('/repos/missing')
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('unavailable'))
    expect(wrapper.text()).not.toContain(COPY.repositoryUnavailableHeading)
    expect(wrapper.text()).not.toContain(COPY.repositoryUnavailable)
    expect(wrapper.text()).not.toContain(COPY.notLinkedHeading)
    expect(bindings.mapLinkedProviderRepository).not.toHaveBeenCalled()
  })

  it.each(['error result', 'IPC rejection'] as const)('renders remote session loss without reporting repository loss by %s', async failure => {
    const closed = { code: 'remote_session_unavailable' as const, message: 'session closed' }
    if (failure === 'error result') bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: closed })
    else bindings.resolveRepositoryProviderLink.mockRejectedValue(closed)

    const { wrapper } = mountPanel('remote://session/grant')
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('unavailable'))
    expect(wrapper.text()).not.toContain(COPY.remoteSessionUnavailableHeading)
    expect(wrapper.text()).not.toContain(COPY.remoteSessionUnavailable)
    expect(wrapper.text()).not.toContain(COPY.repositoryUnavailableHeading)
  })

  it('keeps a repository grant refusal as an error', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Grant denied',
    } })
    const { wrapper } = mountPanel('remote://session/grant')
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('authorization'))
    expect(wrapper.text()).not.toContain(REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session)
    expect(useMessagesStore().items.some(item => item.text === REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session)).toBe(true)
    expect(wrapper.text()).not.toContain(COPY.repositoryUnavailableHeading)
  })

  it('previews a selected row before opening its review with the resolved scope', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    const items = [pr({ id: 'pr-7', number: 7, title: 'Ship the panel' })]
    api.listCachedPullRequests.mockResolvedValue(page({ items, returned: items.length }))

    const { wrapper, pinia } = mountPanel('/repos/group/project')
    await vi.waitFor(() => expect(usePullRequestDashboardStore(pinia).loadState).toBe('ready'))
    await wrapper.vm.$nextTick()

    const workspace = useWorkspaceStore(pinia)
    const shell = useShellStore(pinia)
    const openReviewTabSpy = vi.spyOn(workspace, 'openReviewTab').mockReturnValue('review-tab-1')
    const navigateSpy = vi.spyOn(shell, 'navigate')

    await wrapper.get('[data-pr-id="pr-7"]').trigger('click')
    expect(wrapper.get('[data-ui="pull-request-preview"]').text()).toContain('Ship the panel')
    expect(openReviewTabSpy).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="pull-request-preview.open-review"]').trigger('click')

    expect(openReviewTabSpy).toHaveBeenCalledWith(
      { connectionId: providerRepository.connectionId, remoteId: providerRepository.remoteId, fullPath: providerRepository.fullPath, number: 7 },
      '#7 Ship the panel',
    )
    expect(navigateSpy).toHaveBeenCalledWith({ view: 'review', surface: shell.repositorySurface })
  })

  it('renders an unavailable state when no repository is open', async () => {
    const { wrapper } = mountPanel(null)
    await wrapper.vm.$nextTick()

    expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('unavailable')
    expect(wrapper.text()).not.toContain(COPY.repositoryUnavailableHeading)
    expect(wrapper.text()).toContain(COPY.noRepository)
    expect(bindings.resolveRepositoryProviderLink).not.toHaveBeenCalled()
  })

  it('renders the not-linked state honestly when the checkout has no connected account for its host', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'unconnectedHost' })))

    const { wrapper } = mountPanel('/repos/unlinked')
    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('notLinked'))
    expect(wrapper.text()).not.toContain(COPY.notLinkedReason.unconnectedHost)
  })

  it('rechecks a previously unconnected host after an account change event', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValueOnce(ok(outcome({ kind: 'unconnectedHost' })))
      .mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page())
    const { wrapper } = mountPanel('/repos/unlinked')
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('notLinked'))

    invalidateProviderMapping()
    await vi.waitFor(() => expect(wrapper.attributes('data-pr-panel-state')).toBe('resolved'))
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledTimes(1)
  })

  it('renders an unavailable remote session without mapping a provider repository', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'unavailable' })))

    const { wrapper } = mountPanel('remote://session/grant')
    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('unavailable'))
    expect(wrapper.text()).not.toContain(COPY.repositoryUnavailableHeading)
    expect(wrapper.text()).not.toContain(COPY.repositoryUnavailable)
    expect(bindings.mapLinkedProviderRepository).not.toHaveBeenCalled()
  })

  it('never falls back to a guess and renders the ambiguous state when two provider repositories match', async () => {
    const otherLinked: LinkedProviderRepository = { providerAccountId: 'provider_account:2', host: 'github.com', fullPath: 'group/other' }
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'ambiguous', candidates: [linked, otherLinked] })))

    const { wrapper } = mountPanel('/repos/ambiguous')
    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('ambiguousRepositories'))
    expect(wrapper.text()).toContain(linked.fullPath)
    expect(wrapper.text()).toContain(otherLinked.fullPath)
    expect(bindings.mapLinkedProviderRepository).not.toHaveBeenCalled()
  })

  it('never trusts an unverified single candidate and renders the not-linked state honestly', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'unverified', repository: linked })))

    const { wrapper } = mountPanel('/repos/unverified')
    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('notLinked'))
    expect(wrapper.text()).not.toContain(COPY.notLinkedReason.unverifiedCandidate)
    expect(bindings.mapLinkedProviderRepository).not.toHaveBeenCalled()
  })

  it('maps an unverified candidate by the persisted numeric id and shows the current path', async () => {
    const staleRemoteUrl = { remoteFullPath: 'group/old-name', currentFullPath: 'group/project' }
    const oldPathLinked: LinkedProviderRepository = { ...linked, fullPath: 'group/old-name' }
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'unverified', repository: oldPathLinked, linkedRemoteId: '42' })))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository, staleRemoteUrl }))
    api.listCachedPullRequests.mockResolvedValue(page({ items: [], returned: 0 }))

    const { wrapper } = mountPanel('/repos/group/renamed')
    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('resolved'))
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledWith(account.connectionId, oldPathLinked.providerAccountId, 'group/old-name', '42')
    expect(wrapper.findAll('[data-pr-panel-stale-remote]')).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.text === COPY.staleRemoteUrl(staleRemoteUrl.remoteFullPath, staleRemoteUrl.currentFullPath))).toBe(true)
  })

  it('uses exact providerAccountId matching to resolve the correct account among multiple on the same host', async () => {
    const repoPath = '/repos/group/project'
    const workAccount: ProviderAccountView = {
      connectionId: 'github|account-2', kind: 'gitHub', deployment: 'cloud', accountId: 'account-2',
      login: 'octocat-work', apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'provider_account:2',
    }
    const workLinked: LinkedProviderRepository = { ...linked, providerAccountId: 'provider_account:2' }
    bindings.listProviderAccounts.mockResolvedValue(ok(accountListing([account, workAccount])))
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: workLinked })))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    const items = [pr({ id: 'pr-7', number: 7, title: 'Ship the panel' })]
    api.listCachedPullRequests.mockResolvedValue(page({ items, returned: items.length }))

    const pinia = createPinia()
    setActivePinia(pinia)
    readyRepository(pinia, repoPath)
    await bootstrapProviderAccounts(useProvidersStore(pinia))
    expect(useProvidersStore(pinia).accounts).toEqual([account, workAccount])
    expect(bindings.listProviderAccounts).toHaveBeenCalledTimes(1)
    const wrapper = mount(GcRepositoryPullRequestsPanel, {
      props: { repoPath }, global: { plugins: [pinia] },
    })
    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('resolved'))
    expect(bindings.mapLinkedProviderRepository).toHaveBeenCalledWith(workAccount.connectionId, workLinked.providerAccountId, workLinked.fullPath, null)
  })

  it('renders the not-linked state honestly when the resolved account is not connected in this session', async () => {
    const unconnectedLinked: LinkedProviderRepository = {
      providerAccountId: 'provider_account:missing',
      host: 'github.com',
      fullPath: 'group/project',
    }
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: unconnectedLinked })))

    const { wrapper } = mountPanel('/repos/group/project')
    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('notLinked'))
    expect(wrapper.text()).not.toContain(COPY.notLinkedReason.unconnectedAccount)
    expect(bindings.mapLinkedProviderRepository).not.toHaveBeenCalled()
  })

  it('shows the stale remote URL hint reported by the id lookup and keeps the panel resolved', async () => {
    const staleRemoteUrl = { remoteFullPath: 'group/old-name', currentFullPath: 'group/project' }
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository, staleRemoteUrl }))
    api.listCachedPullRequests.mockResolvedValue(page({ items: [], returned: 0 }))

    const { wrapper } = mountPanel('/repos/group/project')
    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('resolved'))

    const hints = wrapper.findAll('[data-pr-panel-stale-remote]')
    expect(hints).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.text === COPY.staleRemoteUrl(staleRemoteUrl.remoteFullPath, staleRemoteUrl.currentFullPath))).toBe(true)
  })

  it('shows no stale hint when the remote path is current', async () => {
    bindings.resolveRepositoryProviderLink.mockResolvedValue(ok(outcome({ kind: 'resolved', repository: linked })))
    bindings.mapLinkedProviderRepository.mockResolvedValue(ok({ repository: providerRepository }))
    api.listCachedPullRequests.mockResolvedValue(page({ items: [], returned: 0 }))

    const { wrapper } = mountPanel('/repos/group/project')
    await vi.waitFor(() => expect(wrapper.get('[data-pr-panel-state]').attributes('data-pr-panel-state')).toBe('resolved'))

    expect(wrapper.findAll('[data-pr-panel-stale-remote]')).toHaveLength(0)
  })
})
