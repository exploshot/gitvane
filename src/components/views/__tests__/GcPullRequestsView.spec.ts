import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcLocalPullRequests from '@/components/organisms/GcLocalPullRequests.vue'
import GcPullRequestsView from '@/components/views/GcPullRequestsView.vue'
import { LOCAL_PULL_REQUEST_COPY, LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY } from '@/constants/localPullRequests'
import { PULL_REQUEST_ERROR_COPY, PULL_REQUEST_ERROR_TOAST_KEYS } from '@/constants/pullRequestErrors'
import { PR_INBOX_BUCKETS, PR_INBOX_COPY, PR_INBOX_SYNC_ERROR_TOAST_KEY } from '@/constants/pullRequestInbox'
import {
  CREDENTIAL_STORE_CAUSE_KEY_PREFIX,
  CREDENTIAL_STORE_COPY,
  CREDENTIAL_STORE_UNAVAILABLE_CODE,
} from '@/constants/credentialStore'
import { PROVIDER_ACCOUNT_LOAD_TOAST_KEY, PROVIDER_COPY } from '@/constants/providers'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useProvidersStore } from '@/stores/providers'
import { useWorkspaceStore } from '@/stores/workspace'
import { inboxPage, inboxRow } from '@/tests/support/pullRequestInboxFixtures'
import { programmeAnalysis } from '@/tests/support/programmeFixtures'
import type { ProviderAccountView } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  listProviderAccounts: vi.fn(),
  sweepPullRequestInbox: vi.fn(),
  listPullRequestInbox: vi.fn(),
  listSavedPrInboxFilters: vi.fn(),
  getPrInboxLastUsedFilter: vi.fn(),
  listLocalPullRequests: vi.fn(),
  createLocalPullRequest: vi.fn(),
  programmeList: vi.fn(),
  programmeListForRepository: vi.fn(),
  programmeShow: vi.fn(),
  programmeNearby: vi.fn(),
}))
const retryCredentialStore = vi.hoisted(() => vi.fn(async (reload: () => void | Promise<void>) => { await reload() }))

vi.mock('@/api/credentialStore', async (importOriginal) => ({
  ...await importOriginal<typeof import('@/api/credentialStore')>(), retryCredentialStore,
}))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands), PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }
})
const ok = <T>(data: T) => ({ status: 'ok' as const, data })
const account: ProviderAccountView = { connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' }

enableAutoUnmount(afterEach)

beforeEach(() => {
  setActivePinia(createPinia())
  for (const command of Object.values(mockCommands)) command.mockReset()
  retryCredentialStore.mockClear()
  mockCommands.listProviderAccounts.mockResolvedValue(ok({ accounts: [account], unavailable: [] }))
  mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [inboxRow(1), inboxRow(2, { isDraft: true })])))
  mockCommands.sweepPullRequestInbox.mockResolvedValue(ok({ accounts: [], changed: false }))
  mockCommands.listSavedPrInboxFilters.mockResolvedValue(ok({ filters: [], rejected: [], limit: 50, truncated: false }))
  mockCommands.getPrInboxLastUsedFilter.mockResolvedValue(ok(null))
  mockCommands.listLocalPullRequests.mockResolvedValue(ok({ kind: 'Listed', data: { records: [] } }))
  mockCommands.programmeListForRepository.mockResolvedValue(ok([programmeAnalysis().snapshot.programme]))
  mockCommands.programmeShow.mockResolvedValue(ok(programmeAnalysis()))
  mockCommands.programmeNearby.mockResolvedValue(ok([]))
})

describe('GcPullRequestsView', () => {
  it('shows programme approval only in the Programme tab', async () => {
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()
    const otherTabs = wrapper.findAll('[role="tab"]').filter(tab => tab.attributes('data-ui') !== 'pr-inbox.programme')
    expect(otherTabs.length).toBeGreaterThan(PR_INBOX_BUCKETS.length)
    for (const tab of otherTabs) {
      await tab.trigger('click')
      await flushPromises()
      expect(wrapper.find('[data-ui="programme.approval"]').exists()).toBe(false)
    }
    await wrapper.get('[data-ui="pr-inbox.programme"]').trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-ui="programme.approval"]')).toHaveLength(1)
    expect(wrapper.get('[data-ui="programme.switcher"]').element.tagName).toBe('SELECT')
  })

  it('opens Programme from the compact inbox tabs and refreshes providers before rereading its analysis', async () => {
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()
    expect(mockCommands.programmeListForRepository).not.toHaveBeenCalled()
    const tabs = wrapper.findAll('[role="tab"]')
    expect(tabs.length).toBeGreaterThan(PR_INBOX_BUCKETS.length)
    await wrapper.get('[data-ui="pr-inbox.programme"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="pr-inbox.programme"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.find('[data-ui="programme.overview"]').exists()).toBe(true)
    const rows = wrapper.findAll('[data-ui="programme.board"] [data-ui="programme.pr-row"]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(programmeAnalysis().snapshot.prs.length)
    let settleSweep: (value: unknown) => void = () => undefined
    mockCommands.sweepPullRequestInbox.mockReturnValueOnce(new Promise((resolve) => { settleSweep = resolve }))
    await wrapper.get('[data-ui="pr-page.refresh"]').trigger('click')
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledOnce()
    expect(mockCommands.programmeShow).toHaveBeenCalledTimes(1)
    expect(tasks.tasks.filter(task => task.subject === PR_INBOX_COPY.syncing)).toHaveLength(1)
    settleSweep(ok({ accounts: [], changed: false }))
    await flushPromises()
    expect(mockCommands.programmeShow).toHaveBeenCalledTimes(2)
    expect(tasks.tasks.filter(task => task.subject === PR_INBOX_COPY.syncing)).toHaveLength(0)
    mockCommands.sweepPullRequestInbox.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'offline' } })
    await wrapper.get('[data-ui="pr-page.refresh"]').trigger('click')
    await flushPromises()
    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(mockCommands.programmeShow).toHaveBeenCalledTimes(3)
    expect(useMessagesStore().items.filter(item => item.key === PR_INBOX_SYNC_ERROR_TOAST_KEY)).toHaveLength(1)
    await wrapper.get('[data-bucket="all"]').trigger('click')
    expect(wrapper.find('[data-ui="programme.view"]').exists()).toBe(false)
  })

  it('reuses pending account state on mount until an explicit retry', async () => {
    const providers = useProvidersStore()
    mockCommands.listProviderAccounts.mockResolvedValueOnce(ok({ accounts: [], unavailable: [{
      connectionId: account.connectionId, detail: CREDENTIAL_STORE_COPY.unavailable,
      canDisconnect: true, errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending',
    }] }))
    await providers.loadAccounts()
    expect(mockCommands.listProviderAccounts).toHaveBeenCalledTimes(1)

    const wrapper = mount(GcPullRequestsView)
    await flushPromises()

    expect(wrapper.find('[data-ui="pr-inbox.credential-store-unavailable"]').exists()).toBe(false)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: account.connectionId }])
    expect(mockCommands.listProviderAccounts).toHaveBeenCalledTimes(1)
    await providers.loadAccounts()
    await flushPromises()
    expect(mockCommands.listProviderAccounts).toHaveBeenCalledTimes(2)
  })

  it('keeps pending credentials out of generic errors and clears resolved account messages', async () => {
    const providers = useProvidersStore()
    mockCommands.listProviderAccounts.mockResolvedValueOnce(ok({ accounts: [], unavailable: [{
      connectionId: account.connectionId, detail: CREDENTIAL_STORE_COPY.unavailable,
      canDisconnect: true, errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending',
    }] }))
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()

    const restoreKey = `${PULL_REQUEST_ERROR_TOAST_KEYS.providerAccountRestore}:${account.connectionId}`
    expect(useMessagesStore().items.some(item => item.key === restoreKey)).toBe(false)
    expect(useMessagesStore().items.some(item => item.key === `provider-account:${account.connectionId}`
      && item.severity === 'warning')).toBe(false)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: account.connectionId }])

    await providers.loadAccounts()
    await flushPromises()

    expect(wrapper.find('[data-ui="pr-inbox.credential-store-unavailable"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.key === `provider-account:${account.connectionId}`)).toBe(false)
    expect(useMessagesStore().items.some(item => item.key === restoreKey)).toBe(false)
    expect(useBackgroundTasksStore().queued).toHaveLength(0)
  })

  it('dismisses a saved-account failure when that account reconnects after unmount', async () => {
    const providers = useProvidersStore()
    mockCommands.listProviderAccounts.mockResolvedValueOnce(ok({ accounts: [], unavailable: [{
      connectionId: account.connectionId, detail: 'credential keychain entry is unavailable', canDisconnect: true,
    }] }))
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()
    const restoreKey = `provider-account:${account.connectionId}`
    expect(useMessagesStore().items.filter(item => item.key === restoreKey)).toHaveLength(1)

    wrapper.unmount()

    await providers.loadAccounts()
    await flushPromises()

    expect(useMessagesStore().items.some(item => item.key === restoreKey)).toBe(false)
  })

  it('queues one keychain approval without inline controls and retries saved accounts explicitly', async () => {
    mockCommands.listProviderAccounts.mockResolvedValue(ok({ accounts: [], unavailable: [{
      connectionId: account.connectionId, detail: CREDENTIAL_STORE_COPY.unavailable,
      canDisconnect: true, errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending',
    }] }))
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()

    expect(wrapper.find('.provider-unavailable').exists()).toBe(false)
    expect(wrapper.findAll('[data-ui="pr-inbox.credential-store-unavailable"]')).toHaveLength(0)
    expect(wrapper.text()).not.toContain(CREDENTIAL_STORE_COPY.detail)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: account.connectionId }])
    await retryCredentialStore(() => useProvidersStore().loadAccounts())
    await flushPromises()
    expect(retryCredentialStore).toHaveBeenCalledTimes(1)
    expect(mockCommands.listProviderAccounts).toHaveBeenCalledTimes(2)
  })

  it.each([
    ['locked', 'credentialLocked', CREDENTIAL_STORE_COPY.locked],
    ['denied', 'credentialDenied', CREDENTIAL_STORE_COPY.denied],
  ] as const)('shows %s credential copy without the approval state', async (reason, kind, copy) => {
    mockCommands.listProviderAccounts.mockResolvedValue(ok({ accounts: [], unavailable: [{
      connectionId: account.connectionId, detail: `credential store unavailable: ${reason}`,
      canDisconnect: true, errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: reason,
    }] }))
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()

    expect(wrapper.find('[data-ui="pr-inbox.credential-store-unavailable"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.key === `${CREDENTIAL_STORE_CAUSE_KEY_PREFIX}${kind}`))
      .toMatchObject([{ text: copy }])
  })
  it('shows a visible header with creation and refresh actions', async () => {
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()
    expect(wrapper.get('header h1').text()).toBe(PROVIDER_COPY.title)
    expect(wrapper.get('header p').text()).toBe(PR_INBOX_COPY.pageDescription)
    expect(wrapper.get('[data-ui="pr-page.create"]').text()).toBe(LOCAL_PULL_REQUEST_COPY.create)
    await wrapper.get('[data-ui="pr-page.refresh"]').trigger('click')
    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-ui="pr-inbox.refresh"]').exists()).toBe(false)
  })

  it('disables creation with a branch hint until two local branches are loaded', async () => {
    const repository = useRepositoryStore()
    repository.repoPath = '/work/repository'
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()
    const create = wrapper.get('[data-ui="pr-page.create"]')
    expect(create.attributes('disabled')).toBeDefined()
    expect(create.attributes('title')).toBe(LOCAL_PULL_REQUEST_COPY.noBranches)
    expect(wrapper.text()).not.toContain(LOCAL_PULL_REQUEST_COPY.noBranches)
  })

  it('keeps Local available without provider accounts and opens local rows through the shared row', async () => {
    mockCommands.listProviderAccounts.mockResolvedValue(ok({ accounts: [], unavailable: [] }))
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [])))
    const record = { repository_identity: 'repository-1', id: 'local-review-1', title: 'Review local changes',
      state: 'open' as const, base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40), revision: 0, revision_oid: 'c'.repeat(40) }
    mockCommands.listLocalPullRequests.mockResolvedValue(ok({ kind: 'Listed', data: { records: [record] } }))
    useRepositoryStore().repoPath = '/work/repository'
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()
    expect(wrapper.find('[data-ui="provider.no-accounts"]').exists()).toBe(true)
    await wrapper.get('[data-bucket="local"]').trigger('click')
    expect(wrapper.find('[data-ui="provider.no-accounts"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="pr-inbox.local-badge"]').text()).toBe(LOCAL_PULL_REQUEST_COPY.localBadge)
    expect(wrapper.get('[data-bucket="local"] [data-ui="pr-inbox.count"]').text()).toBe('1')
    await wrapper.get('[data-ui="pr-inbox.row"]').trigger('click')
    expect(useShellStore().activeView).toBe('review')
  })

  it('loads local pull requests while provider credentials wait for approval', async () => {
    mockCommands.listProviderAccounts.mockResolvedValue(ok({ accounts: [], unavailable: [{
      connectionId: account.connectionId, detail: CREDENTIAL_STORE_COPY.unavailable,
      canDisconnect: true, errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending',
    }] }))
    const record = { repository_identity: 'repository-1', id: 'local-review-1', title: 'Review local changes',
      state: 'open' as const, base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40), revision: 0, revision_oid: 'c'.repeat(40) }
    mockCommands.listLocalPullRequests.mockResolvedValue(ok({ kind: 'Listed', data: { records: [record] } }))
    useRepositoryStore().repoPath = '/work/repository'
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()

    expect(mockCommands.listLocalPullRequests).toHaveBeenCalledTimes(1)
    expect(wrapper.find('[data-ui="pr-inbox.credential-store-unavailable"]').exists()).toBe(false)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: account.connectionId }])
    await wrapper.get('[data-bucket="local"]').trigger('click')
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(1)
    expect(wrapper.get('[data-bucket="local"] [data-ui="pr-inbox.count"]').text()).toBe('1')
    expect(useMessagesStore().items.some(item => item.key === `${LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY}:/work/repository`)).toBe(false)
  })

  it('ignores a completed local pull request create after switching repositories', async () => {
    const originalPath = '/work/original'
    const nextPath = '/work/next'
    const repository = useRepositoryStore()
    repository.repoPath = originalPath
    repository.branches = [
      { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: 'a'.repeat(40), isHead: true, upstream: null, ahead: 0, behind: 0 },
      { name: 'feature', fullName: 'refs/heads/feature', kind: 'localBranch', remoteName: null, targetSha: 'b'.repeat(40), isHead: false, upstream: null, ahead: 0, behind: 0 },
    ]
    const localReview = {
      repository_identity: 'repository-1',
      id: 'local-review-1071',
      title: 'Review local changes',
      state: 'open' as const,
      base_oid: 'a'.repeat(40),
      head_oid: 'b'.repeat(40),
      revision: 0,
      revision_oid: 'c'.repeat(40),
    }
    let resolveCreation!: (value: unknown) => void
    mockCommands.createLocalPullRequest.mockReturnValueOnce(new Promise((resolve) => { resolveCreation = resolve }))
    const openLocalReviewTab = vi.spyOn(useWorkspaceStore(), 'openLocalReviewTab')
    const wrapper = mount(GcPullRequestsView, { global: { stubs: { teleport: true } } })
    await flushPromises()
    await wrapper.get('[data-ui="pr-page.create"]').trigger('click')
    const form = wrapper.getComponent(GcLocalPullRequests).get('form')
    expect(form.findAll('input')).toHaveLength(1)
    await form.get('input').setValue(localReview.title)
    await form.trigger('submit')
    expect(mockCommands.createLocalPullRequest).toHaveBeenCalledTimes(1)
    expect(mockCommands.createLocalPullRequest).toHaveBeenCalledWith({
      repository_path: originalPath,
      id: expect.any(String),
      title: localReview.title,
      base: { kind: 'Branch', data: { name: 'main' } },
      head: { kind: 'Branch', data: { name: 'feature' } },
    })

    repository.repoPath = nextPath
    resolveCreation(ok({ kind: 'Created', data: { record: localReview, projection: { kind: 'Current' } } }))
    await flushPromises()

    expect(mockCommands.createLocalPullRequest).toHaveBeenCalledTimes(1)
    expect(openLocalReviewTab).not.toHaveBeenCalled()
    expect(useLocalPullRequestsStore().repoPath).toBe(nextPath)
    expect(useLocalPullRequestsStore().records).toHaveLength(0)
  })

  it('routes account restoration through one background task without claiming no accounts', async () => {
    let release!: (value: unknown) => void
    mockCommands.listProviderAccounts.mockImplementation(() => new Promise((resolve) => { release = resolve }))
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [])))
    const wrapper = mount(GcPullRequestsView)
    const tasks = useBackgroundTasksStore()
    expect(mockCommands.listProviderAccounts).toHaveBeenCalledTimes(1)
    await flushPromises()
    expect(wrapper.findAll('h1')).toHaveLength(1)
    expect(wrapper.get('h1').text()).toBe(PROVIDER_COPY.title)
    expect(tasks.tasks.filter(task => task.subject === PROVIDER_COPY.restoringAccounts)).toHaveLength(1)
    expect(wrapper.find('[data-ui="provider.accounts-loading"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="provider.no-accounts"]').exists()).toBe(false)
    release(ok({ accounts: [], unavailable: [] }))
    await flushPromises()
    expect(wrapper.find('[data-ui="provider.accounts-loading"]').exists()).toBe(false)
    expect(tasks.tasks.filter(task => task.subject === PROVIDER_COPY.restoringAccounts)).toHaveLength(0)
    expect(wrapper.findAll('h1')).toHaveLength(1)
    expect(wrapper.get('[data-ui="provider.no-accounts"]').text()).toBe(PR_INBOX_COPY.noAccounts)
    expect(wrapper.find('[data-ui="pr-inbox"]').exists()).toBe(true)
  })

  it('renders the cross-repository inbox without a repository picker or repository path field', async () => {
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()
    expect(wrapper.findAll('h1')).toHaveLength(1)
    expect(wrapper.find('[data-ui="pr-inbox"]').exists()).toBe(true)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(1)
    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledTimes(0)
    expect(wrapper.findAll('[data-ui="pr-inbox.bucket"]')).toHaveLength(PR_INBOX_BUCKETS.length + 2)
    expect(wrapper.get('[data-ui="pr-inbox.saved-filters"]').element.tagName).toBe('SELECT')
    expect(wrapper.get('[data-ui="pr-inbox.saved-filters"]').element.parentElement?.getAttribute('role')).toBe('combobox')
    expect(wrapper.find('[data-ui="programme.approval"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="pr-inbox.filters-toggle"]').exists()).toBe(true)
    expect(wrapper.text()).not.toContain('Repository path')
    expect(wrapper.find('[data-ui="pr-inbox.filter-repository"]').exists()).toBe(false)
  })

  it('opens an inbox row in the review workspace', async () => {
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()
    const rows = wrapper.findAll('[data-ui="pr-inbox.row"]')
    expect(rows).toHaveLength(2)
    await rows.at(0)?.trigger('click')
    expect(useShellStore().activeView).toBe('review')
  })

  it('gives the inbox a single native scroll owner instead of a second one on the content wrapper', async () => {
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()
    const content = wrapper.get('[data-ui="provider.content"]')
    expect(content.attributes('style')).toContain('overflow: hidden')
    const scrollers = wrapper.findAll('.overflow-y-auto')
    expect(scrollers).toHaveLength(1)
    expect(scrollers.at(0)?.attributes('data-ui')).toBe('pr-inbox.scroll')
  })

  it('keeps provider account failures in the message centre after the full view mounts', async () => {
    const details = 'credential profile could not be restored'
    mockCommands.listProviderAccounts.mockResolvedValue({ status: 'error', error: { code: 'provider', message: details } })
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()

    expect(wrapper.find('.provider-error').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.key === PROVIDER_ACCOUNT_LOAD_TOAST_KEY)).toMatchObject([
      { severity: 'error', text: PROVIDER_COPY.operationFailed, detail: details },
    ])
  })

  it('publishes each credential restoration failure once and keeps its diagnostic out of the page', async () => {
    const details = 'credential keychain entry is unavailable'
    const secondDetails = 'stored token was rejected'
    const secondConnectionId = 'gitlab|https://gitlab.com:443/api/v4|2'
    mockCommands.listProviderAccounts.mockResolvedValue(ok({
      accounts: [],
      unavailable: [
        { connectionId: account.connectionId, detail: details, canDisconnect: true },
        { connectionId: secondConnectionId, detail: secondDetails, canDisconnect: true },
      ],
    }))
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()

    expect(wrapper.text()).not.toContain(PROVIDER_COPY.accountRestoreFailed)
    expect(wrapper.text()).not.toContain(details)
    expect(wrapper.text()).not.toContain(secondDetails)
    const failures = useMessagesStore().items.filter(item => item.key.startsWith('provider-account:'))
    expect(failures).toHaveLength(2)
    expect(failures).toEqual(expect.arrayContaining([
      expect.objectContaining({ key: `provider-account:${account.connectionId}`, detail: details }),
      expect.objectContaining({ key: `provider-account:${secondConnectionId}`, detail: secondDetails }),
    ]))
  })

  it('keeps local pull request load failures in the message centre', async () => {
    const details = 'local metadata could not be read'
    mockCommands.listLocalPullRequests.mockResolvedValue({
      status: 'error', error: { code: 'store', message: details },
    })
    const repository = useRepositoryStore()
    repository.repoPath = '/work/repository'
    const wrapper = mount(GcPullRequestsView)
    await flushPromises()

    expect(wrapper.text()).not.toContain(LOCAL_PULL_REQUEST_COPY.loadFailed(details))
    expect(wrapper.text()).not.toContain(details)
    expect(wrapper.find('.local-pr-error').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.key === `${LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY}:/work/repository`)).toEqual([
      expect.objectContaining({
        key: `${LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY}:/work/repository`,
        identity: { kind: 'localPullRequests', subject: JSON.stringify(['/work/repository', LOCAL_PULL_REQUEST_LOAD_MESSAGE_KEY]) },
        severity: 'error',
        text: LOCAL_PULL_REQUEST_COPY.loadFailed(details),
        detail: details,
        action: expect.objectContaining({ label: LOCAL_PULL_REQUEST_COPY.refresh }),
      }),
    ])
    expect(useToastStore().items.filter(item => item.message === LOCAL_PULL_REQUEST_COPY.loadFailed(details))).toEqual([])
  })

  it('toasts local pull request creation failures with mapped copy and the backend diagnostic in details', async () => {
    const details = 'local metadata could not be written'
    mockCommands.createLocalPullRequest.mockResolvedValue({
      status: 'error', error: { code: 'store', message: details },
    })
    const repository = useRepositoryStore()
    repository.repoPath = '/work/repository'
    repository.branches = [
      { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: 'a'.repeat(40), isHead: true, upstream: null, ahead: 0, behind: 0 },
      { name: 'feature', fullName: 'refs/heads/feature', kind: 'localBranch', remoteName: null, targetSha: 'b'.repeat(40), isHead: false, upstream: null, ahead: 0, behind: 0 },
    ]
    const wrapper = mount(GcPullRequestsView, { global: { stubs: { teleport: true } } })
    await flushPromises()
    await wrapper.get('[data-ui="pr-page.create"]').trigger('click')
    const form = wrapper.getComponent(GcLocalPullRequests).get('form')
    expect(form.findAll('input')).toHaveLength(1)
    await form.get('input').setValue('Review local changes')
    await form.trigger('submit')
    await flushPromises()

    expect(mockCommands.createLocalPullRequest).toHaveBeenCalledTimes(1)
    expect(mockCommands.createLocalPullRequest).toHaveBeenCalledWith({
      repository_path: repository.repoPath,
      id: expect.any(String),
      title: 'Review local changes',
      base: { kind: 'Branch', data: { name: 'main' } },
      head: { kind: 'Branch', data: { name: 'feature' } },
    })
    expect(wrapper.find('form [role="alert"]').exists()).toBe(false)
    expect(useLocalPullRequestsStore().createError).toBeNull()
    expect(useToastStore().items).toEqual(expect.arrayContaining([
      expect.objectContaining({
        key: expect.stringContaining(PULL_REQUEST_ERROR_TOAST_KEYS.localCreate),
        kind: 'error',
        message: PULL_REQUEST_ERROR_COPY.localCreate,
        details,
      }),
    ]))
  })
})
