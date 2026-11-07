import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { nextTick } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcPullRequestInbox from '@/components/organisms/GcPullRequestInbox.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { prInboxClauseChipLabel } from '@/composables/prInboxFilterChips'
import type { SavedPrViewDraftClause } from '@/composables/savedPrViewFilter'
import { PR_INBOX_BUCKET_COPY, PR_INBOX_BUCKETS, PR_INBOX_BUSY_FOLLOW_UP, PR_INBOX_COPY, PR_INBOX_CREDENTIAL_TASK_IDENTITY, PR_INBOX_EMPTY_STATES, PR_INBOX_LAST_USED_FILTER_ERROR_TOAST_KEY, PR_INBOX_LOAD_ERROR_TOAST_KEY, providerFailureCopy } from '@/constants/pullRequestInbox'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_DENIED_CODE, CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { useProvidersStore } from '@/stores/providers'
import { usePullRequestInboxStore } from '@/stores/pullRequestInbox'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { matchPreview, savedPrViewPage } from '@/tests/support/savedPrViewFixtures'
import { inboxAccountStatus, inboxPage, inboxRow, textFilter } from '@/tests/support/pullRequestInboxFixtures'
import type { PrInboxAccountStatus, PrInboxLastUsedFilter, PrTeamMembershipStatus, ProviderAccountUnavailable, ProviderAccountView, SavedPrInboxFilterInput, SavedPrViewInput } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  sweepPullRequestInbox: vi.fn(),
  listPullRequestInbox: vi.fn(),
  listSavedPrInboxFilters: vi.fn(),
  upsertSavedPrInboxFilter: vi.fn(),
  getPrInboxLastUsedFilter: vi.fn(),
  setPrInboxLastUsedFilter: vi.fn(),
  rankPullRequestInbox: vi.fn(),
  listSavedPrViews: vi.fn(),
  upsertSavedPrView: vi.fn(),
  previewSavedPrViewMatches: vi.fn(),
}))
const retryCredentialStoreMock = vi.hoisted(() => vi.fn(async (reload: () => void | Promise<void>) => reload()))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands), PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }
})
vi.mock('@/api/credentialStore', () => ({ retryCredentialStore: retryCredentialStoreMock }))
const ok = <T>(data: T) => ({ status: 'ok' as const, data })
const account: ProviderAccountView = { connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' }
const slowAccount: ProviderAccountUnavailable = {
  connectionId: 'github|slow', detail: 'keychain is slow', errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE,
  credentialStoreReason: 'slow', canDisconnect: true,
}
const updatedRow = inboxRow(11, { repositoryFullPath: 'acme/widgets' }, 'Fix widget')
const rows = [
  { ...updatedRow, pullRequest: { ...updatedRow.pullRequest, providerUpdatedAt: 1_700_000_000 } },
  inboxRow(12, { isDraft: true, repositoryFullPath: 'acme/gadgets', repositoryRemoteId: 'remote-repository-2' }, 'Draft gadget'),
  inboxRow(13, { connectionId: 'gitlab|account-2', repositoryFullPath: 'group/sub/tools', repositoryRemoteId: 'remote-repository-3' }, 'Tool change'),
]
const emptyRanking = { policyVersion: 1, evaluatedAt: 1, accounts: [], truncated: false, rows: [] }
const SCROLL_TOP_PX = 44
const statuses: PrInboxAccountStatus[] = [
  { connectionId: 'github|restored', providerAccountId: null, bucket: null, state: { kind: 'reconnectRequired' }, lastCompleteAt: null, teamMembership: null },
  { connectionId: 'gitlab|restored', providerAccountId: null, bucket: null, state: { kind: 'reconnectRequired' }, lastCompleteAt: null, teamMembership: null },
  { connectionId: 'gitlab|account-2', providerAccountId: 'provider_account:2', bucket: 'authored', state: { kind: 'failed', reason: 'offline' }, lastCompleteAt: 1, teamMembership: null },
  { connectionId: 'github|unswept', providerAccountId: 'provider_account:3', bucket: 'authored', state: { kind: 'neverSynced' }, lastCompleteAt: null, teamMembership: null },
]

enableAutoUnmount(afterEach)

beforeEach(() => {
  setActivePinia(createPinia())
  for (const command of Object.values(mockCommands)) command.mockReset()
  retryCredentialStoreMock.mockClear()
  useProvidersStore().accounts = [account]
  mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', rows, statuses)))
  mockCommands.sweepPullRequestInbox.mockResolvedValue(ok({ accounts: statuses, changed: false }))
  mockCommands.listSavedPrInboxFilters.mockResolvedValue(ok({ filters: [], rejected: [], limit: 50, truncated: false }))
  mockCommands.getPrInboxLastUsedFilter.mockResolvedValue(ok(null))
  mockCommands.rankPullRequestInbox.mockResolvedValue(ok(emptyRanking))
  mockCommands.listSavedPrViews.mockResolvedValue(ok(savedPrViewPage({ views: [], rejected: [] })))
  mockCommands.previewSavedPrViewMatches.mockResolvedValue(ok(matchPreview()))
  mockCommands.upsertSavedPrView.mockImplementation(async (accountId: string, view: SavedPrViewInput) =>
    ok({ ...view, id: 'view-1', providerAccountId: accountId, updatedAt: 5, origin: 'custom' }))
  mockCommands.setPrInboxLastUsedFilter.mockImplementation(async (lastUsed: PrInboxLastUsedFilter) => ok({ ...lastUsed, updatedAt: 5 }))
  mockCommands.upsertSavedPrInboxFilter.mockImplementation(async (input: SavedPrInboxFilterInput) =>
    ok({ id: 'saved-1', name: input.name, filter: input.filter, sortOrder: input.sortOrder, updatedAt: 5, origin: 'custom' }))
})

const FILTER = 'pr-inbox.filter'
const titleClause: SavedPrViewDraftClause = { field: 'titleContains', value: 'widget', negated: false }
const repoPatternClause: SavedPrViewDraftClause = { field: 'repoPattern', value: 'next-git-gui', negated: false }

async function addFilterClause(wrapper: Awaited<ReturnType<typeof mountInbox>>, field: string, value?: string) {
  await wrapper.get(`[data-ui="${FILTER}.add-clause"]`).trigger('click')
  const fields = wrapper.findAll(`[data-ui="${FILTER}.clause.field"]`)
  await fields[fields.length - 1]!.setValue(field)
  if (value === undefined) return
  const values = wrapper.findAll(`[data-ui="${FILTER}.clause.value"]`)
  await values[values.length - 1]!.setValue(value)
}

async function mountInbox(attachTo?: Element, openFilters = false) {
  const wrapper = mount(GcPullRequestInbox, attachTo === undefined ? {} : { attachTo })
  await flushPromises()
  if (openFilters) await wrapper.get('[data-ui="pr-inbox.filters-toggle"]').trigger('click')
  return wrapper
}

describe('GcPullRequestInbox', () => {
  it('tracks first load in Background tasks then shows cached rows before account restoration completes', async () => {
    const providers = useProvidersStore()
    providers.accounts = []
    providers.accountsLoaded = false
    providers.accountsLoading = true
    let release!: (value: unknown) => void
    mockCommands.listPullRequestInbox.mockImplementation(() => new Promise(resolve => { release = resolve }))
    const population = rows.length
    expect(population).toBeGreaterThan(2)

    const wrapper = mount(GcPullRequestInbox)
    await flushPromises()
    expect(useBackgroundTasksStore().tasks.filter(task => task.subject === PR_INBOX_COPY.loading)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(PR_INBOX_COPY.loading)
    expect(wrapper.find('[role="status"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(PR_INBOX_COPY.noAccounts)

    release(ok(inboxPage('authored', rows, statuses)))
    await flushPromises()
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(population)
    expect(wrapper.text()).not.toContain(PR_INBOX_COPY.loading)
    expect(providers.accountsLoaded).toBe(false)
    expect(providers.accountsLoading).toBe(true)
  })
  it('renders cached pull requests while account approval remains unresolved', async () => {
    const providers = useProvidersStore()
    providers.accounts = []
    providers.accountsLoaded = true
    providers.accountsLoading = true
    providers.unavailable = [{ connectionId: account.connectionId,
      detail: CREDENTIAL_STORE_COPY.unavailable, errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE,
      credentialStoreReason: 'promptPending', canDisconnect: true }]
    const population = rows.length
    expect(population).toBeGreaterThan(2)
    const wrapper = await mountInbox()
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(population)
    expect(wrapper.find('[data-ui="provider.no-accounts"]').exists()).toBe(false)
    expect(providers.accountsLoading).toBe(true)
  })
  it('reloads cached status after a denied restoration with no connected accounts', async () => {
    const providers = useProvidersStore()
    providers.accounts = []
    providers.accountsLoaded = true
    const pending = inboxAccountStatus({ state: { kind: 'credentialPending' } })
    const denied = inboxAccountStatus({ state: { kind: 'reconnectRequired' } })
    let restored = false
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, rows, [restored ? denied : pending])))
    const population = rows.length
    expect(population).toBeGreaterThan(2)
    const wrapper = await mountInbox()
    const store = usePullRequestInboxStore()
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(population)
    expect(store.accountStatuses.some(status => status.state.kind === 'credentialPending')).toBe(true)
    const previousCalls = mockCommands.listPullRequestInbox.mock.calls.length
    restored = true
    providers.accountRestorationRevision += 1
    await flushPromises()
    expect(mockCommands.listPullRequestInbox.mock.calls.length).toBeGreaterThan(previousCalls)
    expect(store.accountStatuses.some(status => status.state.kind === 'credentialPending')).toBe(false)
    expect(store.accountStatuses.some(status => status.state.kind === 'reconnectRequired')).toBe(true)
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(population)
    expect(providers.accounts).toHaveLength(0)
  })
  it('reports denied keychain access with a retry action in Messages', async () => {
    mockCommands.listPullRequestInbox.mockResolvedValue({ status: 'error', error: {
      code: CREDENTIAL_STORE_DENIED_CODE, message: CREDENTIAL_STORE_COPY.denied,
    } })
    const wrapper = await mountInbox()
    expect(wrapper.getComponent(GcSectionHeader).props('variant')).toBe('panel')
    expect(wrapper.find('[data-ui="pr-inbox.credential-store-unavailable"]').exists()).toBe(false)
    expect(useMessagesStore().items).toEqual(expect.arrayContaining([
      expect.objectContaining({
        key: PR_INBOX_LOAD_ERROR_TOAST_KEY,
        text: CREDENTIAL_STORE_COPY.denied,
        action: expect.objectContaining({ label: CREDENTIAL_STORE_COPY.retryAccounts }),
      }),
    ]))
    expect(useToastStore().items).toEqual(expect.arrayContaining([
      expect.objectContaining({ message: CREDENTIAL_STORE_COPY.denied, action: expect.any(Object) }),
    ]))
  })
  it('shows approval pending when an empty inbox load waits for credentials', async () => {
    mockCommands.listPullRequestInbox.mockResolvedValue({ status: 'error', error: {
      code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable,
    } })
    const wrapper = await mountInbox()
    expect(wrapper.find('[data-ui="pr-inbox.credential-store-unavailable"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="pr-inbox.approval-pending"]').findAll('.gc-empty-state-copy p').map(line => line.text()))
      .toEqual([PR_INBOX_EMPTY_STATES.credentialPending.line, PR_INBOX_EMPTY_STATES.credentialPending.detail])
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: 'pull-request-inbox' }])
  })
  it('renders the credential-pending state as a typed empty state with a Background tasks pointer and no inline error', async () => {
    mockCommands.listPullRequestInbox.mockResolvedValue({ status: 'error', error: {
      code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable,
    } })
    const wrapper = await mountInbox()
    const pendingState = wrapper.get('[data-ui="pr-inbox.approval-pending"]')
    expect(pendingState.classes()).toContain('gc-empty-state')
    expect(pendingState.findAll('.gc-empty-state-copy p').map(line => line.text()))
      .toEqual([PR_INBOX_EMPTY_STATES.credentialPending.line, PR_INBOX_EMPTY_STATES.credentialPending.detail])
    expect(wrapper.find('[data-ui="pr-inbox.empty"]').exists()).toBe(false)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
  })
  it('renders the no-pull-requests state as a typed empty state distinct from credential approval', async () => {
    useProvidersStore().accounts = [account]
    useProvidersStore().accountsLoaded = true
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [])))
    const wrapper = await mountInbox()
    const emptyState = wrapper.get('[data-ui="pr-inbox.empty"]')
    expect(emptyState.classes()).toContain('gc-empty-state')
    expect(emptyState.findAll('.gc-empty-state-copy p').map(line => line.text()))
      .toEqual([PR_INBOX_EMPTY_STATES.noPullRequests.line, PR_INBOX_EMPTY_STATES.noPullRequests.detail])
    expect(wrapper.find('[data-ui="pr-inbox.approval-pending"]').exists()).toBe(false)
  })
  it('keeps the busy copy free of the approval instruction', () => {
    const states = Object.values(PR_INBOX_EMPTY_STATES)
    expect(states.length).toBeGreaterThanOrEqual(3)
    const busy = PR_INBOX_EMPTY_STATES.credentialBusy
    expect(busy.line).toBe(CREDENTIAL_STORE_COPY.busy)
    expect(`${busy.line} ${busy.detail}`).not.toContain(CREDENTIAL_STORE_COPY.detail)
    expect(PR_INBOX_EMPTY_STATES.credentialPending.detail).toContain(CREDENTIAL_STORE_COPY.detail)
  })
  it('renders the keychain busy state with a Background tasks pointer while the busy job exists', async () => {
    const providers = useProvidersStore()
    providers.accountsLoaded = true
    providers.accountStates = [{ kind: 'credentialBusy', account: slowAccount }]
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [])))
    const wrapper = await mountInbox()
    const busyState = wrapper.get('[data-ui="pr-inbox.keychain-busy"]')
    const busy = PR_INBOX_EMPTY_STATES.credentialBusy
    expect(busyState.findAll('.gc-empty-state-copy p').map(line => line.text()))
      .toEqual([busy.line, `${busy.detail} ${PR_INBOX_BUSY_FOLLOW_UP}`])
    expect(busyState.text()).not.toContain(CREDENTIAL_STORE_COPY.detail)
    expect(wrapper.find('[data-ui="pr-inbox.approval-pending"]').exists()).toBe(false)
    expect(useBackgroundTasksStore().queued).toMatchObject([{
      kind: 'credential-busy', identityKey: PR_INBOX_CREDENTIAL_TASK_IDENTITY, subject: CREDENTIAL_STORE_COPY.busy,
    }])
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('does not point at Background tasks for a job that only shares the busy text', async () => {
    const providers = useProvidersStore()
    providers.accountsLoaded = true
    providers.accountStates = [{ kind: 'credentialBusy', account: slowAccount }]
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [])))
    const wrapper = await mountInbox()
    const tasks = useBackgroundTasksStore()
    const busyJob = tasks.queued.find(task => task.kind === 'credential-busy')
    if (busyJob === undefined) throw new Error('Expected the keychain busy job')
    tasks.abandon(busyJob.id)
    const lookalike = tasks.begin({ kind: 'component-progress', phase: 'queued', repoPath: null,
      subject: CREDENTIAL_STORE_COPY.busy, identityKey: PR_INBOX_CREDENTIAL_TASK_IDENTITY })
    tasks.reveal(lookalike)
    const otherScope = tasks.begin({ kind: 'credential-busy', phase: 'queued', repoPath: null,
      subject: CREDENTIAL_STORE_COPY.busy, identityKey: 'another-surface' })
    tasks.reveal(otherScope)
    await nextTick()
    expect(tasks.queued).toHaveLength(2)
    const busy = PR_INBOX_EMPTY_STATES.credentialBusy
    expect(wrapper.get('[data-ui="pr-inbox.keychain-busy"]').findAll('.gc-empty-state-copy p').map(line => line.text()))
      .toEqual([busy.line, busy.detail])
  })
  it('waits for saved filter restoration before showing an empty inbox result', async () => {
    const restoredFilter = textFilter('restored', '', true)
    let releaseRestore!: (value: unknown) => void
    mockCommands.getPrInboxLastUsedFilter.mockImplementationOnce(() => new Promise(resolve => { releaseRestore = resolve }))
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [])))

    const wrapper = mount(GcPullRequestInbox)
    await nextTick()

    expect(useProvidersStore().accounts.length).toBeGreaterThan(0)
    expect(usePullRequestInboxStore().initialLoadPending).toBe(true)
    expect(usePullRequestInboxStore().loading).toBe(false)
    expect(mockCommands.listPullRequestInbox).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="pr-inbox.empty"]').exists()).toBe(false)

    releaseRestore(ok({ bucket: 'authored', filter: restoredFilter, savedFilterId: null, updatedAt: 0 }))
    await flushPromises()

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith(expect.objectContaining({ filter: restoredFilter }))
    expect(usePullRequestInboxStore().initialLoadPending).toBe(false)
    expect(wrapper.get('[data-ui="pr-inbox.empty"]').text()).toContain(PR_INBOX_EMPTY_STATES.noPullRequests.line)
  })
  it('keeps inbox retry available when one account is pending and another is available', async () => {
    const providers = useProvidersStore()
    providers.accounts = [account]
    providers.accountStates = [{ kind: 'available', account }]
    providers.transitionAccount('github|pending-account',
      { kind: 'credentialPending', account: {
        connectionId: 'github|pending-account', detail: CREDENTIAL_STORE_COPY.unavailable,
        errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true,
      } })
    mockCommands.listPullRequestInbox
      .mockResolvedValueOnce({ status: 'error', error: { code: CREDENTIAL_STORE_UNAVAILABLE_CODE, message: 'pending' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: CREDENTIAL_STORE_UNAVAILABLE_CODE, message: 'pending' } })
      .mockResolvedValueOnce(ok(inboxPage('authored', rows, statuses)))

    await mountInbox()
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: 'github|pending-account' }])
    const inboxErrors = messages.filter(message => message.identity.kind === 'pr-inbox-load')
    expect(inboxErrors).toHaveLength(1)
    expect(inboxErrors[0]?.action?.label).toBe(CREDENTIAL_STORE_COPY.retryAccounts)

    const firstRetry = inboxErrors[0]
    if (firstRetry === undefined) throw new Error('Inbox retry message was not retained')
    await useMessagesStore().act(firstRetry.id)
    expect(retryCredentialStoreMock).toHaveBeenCalledTimes(1)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)

    const retriedInboxErrors = useMessagesStore().items.filter(message => message.identity.kind === 'pr-inbox-load')
    expect(retriedInboxErrors).toHaveLength(1)
    const retryMessage = retriedInboxErrors[0]
    expect(retryMessage?.action).toBeDefined()
    if (retryMessage === undefined) throw new Error('Inbox retry message was not retained')
    await useMessagesStore().act(retryMessage.id)
    expect(retryCredentialStoreMock).toHaveBeenCalledTimes(2)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(3)
  })
  it('shows the typed pending account status without reconnect guidance', async () => {
    const status = inboxAccountStatus({ bucket: null, state: { kind: 'credentialPending' } })
    useProvidersStore().accounts = []
    useProvidersStore().accountsLoaded = true
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [status])))

    const wrapper = await mountInbox()

    expect(wrapper.findAll('[data-ui="pr-inbox.credential-store-unavailable"]')).toHaveLength(0)
    expect(useMessagesStore().items.some(message => message.text === PR_INBOX_COPY.reconnect)).toBe(false)
    expect(wrapper.get('[data-ui="pr-inbox.approval-pending"]').findAll('.gc-empty-state-copy p').map(line => line.text()))
      .toEqual([PR_INBOX_EMPTY_STATES.credentialPending.line, PR_INBOX_EMPTY_STATES.credentialPending.detail])
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: 'pull-request-inbox' }])
  })
  it('opens filters from a labelled icon button', async () => {
    const wrapper = await mountInbox(document.body)
    const toggle = wrapper.get('[data-ui="pr-inbox.filters-toggle"]')
    expect(toggle.text()).toContain(PR_INBOX_COPY.filters)
    expect(toggle.find('svg').exists()).toBe(true)
    expect(toggle.attributes('aria-expanded')).toBe('false')
    await toggle.trigger('click')
    expect(toggle.attributes('aria-expanded')).toBe('true')
    expect(wrapper.get('[data-ui="pr-inbox.filter"]').isVisible()).toBe(true)
    expect(wrapper.get('[data-ui="pr-inbox.filter"]').classes()).toContain('gc-surface--island')
    expect(wrapper.get(`[data-ui="${FILTER}.conditions"]`).isVisible()).toBe(true)
    expect(wrapper.get(`[data-ui="${FILTER}.add-clause"]`).text()).toBe(SAVED_PR_VIEW_COPY.addCondition)
    expect(wrapper.find('[data-ui="pr-inbox.filter-title"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="pr-inbox.filter-repository"]').exists()).toBe(false)
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await nextTick()
    expect(wrapper.find('[data-ui="pr-inbox.filter"]').exists()).toBe(false)
    expect(document.activeElement).toBe(toggle.element)
  })

  it('publishes one message and one toast for a failed inbox load', async () => {
    mockCommands.listPullRequestInbox.mockResolvedValue({
      status: 'error', error: { code: 'provider', message: 'Upstream unavailable' },
    })
    await mountInbox()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.text).toBe(PR_INBOX_COPY.operationFailed)
    expect(useToastStore().items).toHaveLength(1)
    expect(useToastStore().items[0]?.message).toBe(PR_INBOX_COPY.operationFailed)
  })
  it('tracks one inbox load without rendering inline loading copy', async () => {
    const wrapper = await mountInbox()
    const store = usePullRequestInboxStore()
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    store.pages = { authored: null, reviewRequested: null }
    store.loading = true
    await nextTick()
    expect(begin.mock.calls.filter(([start]) => start.subject === PR_INBOX_COPY.loading)).toHaveLength(1)
    expect(wrapper.text()).not.toContain(PR_INBOX_COPY.loading)
    const task = tasks.tasks.find(item => item.subject === PR_INBOX_COPY.loading)
    store.loading = false
    await nextTick()
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
  })

  it('renders cached CI and change size on an inbox row', async () => {
    const measured = inboxRow(21, { ciStatus: 'failure', additions: 14, deletions: 3 })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [measured])))
    const wrapper = await mountInbox()
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(1)
    expect(wrapper.get('[data-ui="pr-inbox.ci"]').text()).toBe(PR_INBOX_COPY.ciStatus('failure'))
    expect(wrapper.get('[data-ui="pr-inbox.ci"]').classes()).toContain('pr-ci-failed')
    expect(useMessagesStore().items.some(item => item.text === PR_INBOX_COPY.ciStatus('failure'))).toBe(false)
    expect(wrapper.get('[data-ui="pr-inbox.change-size"]').text()).toBe(PR_INBOX_COPY.changeSize(14, 3))
  })
  it('shows GitLab file count when cached line counts are unknown', async () => {
    const measured = inboxRow(22, { ciStatus: 'failure', changesCount: 7 })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [measured])))
    const wrapper = await mountInbox()
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(1)
    expect(wrapper.get('[data-ui="pr-inbox.file-count"]').text()).toBe(PR_INBOX_COPY.fileCount(7))
    expect(wrapper.find('[data-ui="pr-inbox.change-size"]').exists()).toBe(false)
  })
  it('shows the settled oversized change size state', async () => {
    const measured = inboxRow(23, { connectionId: 'gitlab|account-2', changeSizeTooLarge: true })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [measured])))
    const wrapper = await mountInbox()
    expect(wrapper.get('[data-ui="pr-inbox.change-size-too-large"]').text()).toBe(PR_INBOX_COPY.changeSizeTooLarge)
  })
  it('contains no unused ranking helper after removing the score chip', () => {
    const source = readFileSync(resolve('src/components/organisms/GcPullRequestInbox.vue'), 'utf8')
    expect(source).not.toMatch(/function ranking\s*\(/)
  })

  it.each([
    [{ kind: 'current', teams: 2, refreshedAt: 1_700_000_000 }, PR_INBOX_COPY.teamCurrent(2)],
    [{ kind: 'refreshFailed', detail: 'offline' }, PR_INBOX_COPY.teamRefreshFailed],
    [{ kind: 'unavailable', reason: 'credentialNotAuthorized' }, PR_INBOX_COPY.teamUnavailable],
  ] as [PrTeamMembershipStatus, string][])('shows the %s team membership outcome', async (teamMembership, expected) => {
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', rows, [inboxAccountStatus({ teamMembership })])))
    const wrapper = await mountInbox()
    const notices = wrapper.findAll('[data-ui="pr-inbox.team-membership"]')
    if (teamMembership.kind === 'current') {
      expect(notices).toHaveLength(1)
      expect(notices[0]?.text()).toBe(`reviewer: ${expected}`)
    } else {
      expect(notices).toHaveLength(0)
      expect(useMessagesStore().items.some(item => item.text === expected)).toBe(true)
    }
  })

  it('keeps GitLab verdict limitations out of the inbox', async () => {
    useProvidersStore().accounts = [account, {
      ...account, connectionId: 'opaque-connection', kind: 'gitLab', login: 'gitlab-reviewer',
    }]
    const wrapper = await mountInbox()
    const notices = wrapper.findAll('[data-ui="pr-inbox.gitlab-verdict"]')
    expect(notices).toHaveLength(0)
  })

  it('renders all and both buckets and tags every row with its source repository', async () => {
    const wrapper = await mountInbox()
    const tabs = wrapper.findAll('[data-ui="pr-inbox.bucket"]')
    expect(tabs).toHaveLength(PR_INBOX_BUCKETS.length + 2)
    expect(tabs.map((tab) => tab.attributes('data-bucket'))).toEqual(['all', 'authored', 'reviewRequested', 'local'])
    expect(tabs.map((tab) => tab.text())).toEqual([
      expect.stringContaining(PR_INBOX_COPY.allBuckets),
      expect.stringContaining(PR_INBOX_BUCKET_COPY.authored),
      expect.stringContaining(PR_INBOX_BUCKET_COPY.reviewRequested),
      expect.stringContaining(PR_INBOX_COPY.localScope),
    ])
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(3)
    expect(wrapper.findAll('[data-ui="pr-inbox.repository"]').map((label) => label.text())).toEqual(['acme/widgets', 'acme/gadgets', 'group/sub/tools'])
  })

  it('selects and focuses each inbox bucket with arrow keys', async () => {
    const wrapper = await mountInbox(document.body)
    const tabs = wrapper.findAll<HTMLElement>('[data-ui="pr-inbox.bucket"]')
    expect(tabs).toHaveLength(PR_INBOX_BUCKETS.length + 2)
    expect(tabs.map((tab) => tab.attributes('tabindex'))).toEqual(['-1', '0', '-1', '-1'])
    tabs[1]!.element.focus()

    await tabs[1]!.trigger('keydown', { key: 'ArrowRight' })
    await flushPromises()
    expect(document.activeElement).toBe(tabs[2]!.element)
    expect(tabs[2]!.attributes('aria-selected')).toBe('true')
    expect(tabs.map((tab) => tab.attributes('tabindex'))).toEqual(['-1', '-1', '0', '-1'])

    await tabs[2]!.trigger('keydown', { key: 'ArrowLeft' })
    await flushPromises()
    expect(document.activeElement).toBe(tabs[1]!.element)
    expect(tabs[1]!.attributes('aria-selected')).toBe('true')
  })

  it('does not expose the raw rank score', async () => {
    expect(rows.length).toBeGreaterThan(0)
    mockCommands.rankPullRequestInbox.mockResolvedValue(ok({
      ...emptyRanking, rows: [{ row: rows[0]!, rankScore: 12, scoreBreakdown: [] }],
    }))

    const wrapper = await mountInbox()

    expect(wrapper.findAll('[data-ui="pr-inbox.score"]')).toHaveLength(0)
    expect(wrapper.findAll('[data-ui="pr-inbox.review-state"]')).toHaveLength(0)
    expect(wrapper.findAll('[data-ui="pr-inbox.draft-state"]')).toHaveLength(rows.filter(row => row.isDraft).length)
  })

  it('shows a review pill only when the provider supplies a verdict', async () => {
    const approved = inboxRow(14, { repositoryRemoteId: 'remote-repository-4' }, 'Approved change')
    approved.pullRequest.reviewDecision = 'approved'
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [rows[2]!, approved], statuses)))
    const wrapper = await mountInbox()
    const renderedRows = wrapper.findAll('[data-ui="pr-inbox.row"]')
    expect(renderedRows).toHaveLength(2)
    expect(renderedRows[0]!.find('[data-ui="pr-inbox.review-state"]').exists()).toBe(false)
    expect(renderedRows[1]!.find('[data-ui="pr-inbox.review-state"]').exists()).toBe(true)
  })

  it('keeps row status visible when ranking cannot be computed', async () => {
    mockCommands.rankPullRequestInbox.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Ranking rejected' } })

    const wrapper = await mountInbox()

    const renderedRows = wrapper.findAll('[data-ui="pr-inbox.row"]')
    expect(renderedRows).toHaveLength(rows.length)
    expect(wrapper.findAll('[data-ui="pr-inbox.score"]')).toHaveLength(0)
  })

  it('shows a mapped error state with retry after dashboard navigation fails', async () => {
    const wrapper = await mountInbox()
    mockCommands.listPullRequestInbox.mockResolvedValue({
      status: 'error', error: { code: 'provider', message: 'Provider outage details' },
    })

    const { usePullRequestInboxStore } = await import('@/stores/pullRequestInbox')
    await usePullRequestInboxStore().selectDashboardBucket('reviewRequested')
    await flushPromises()

    expect(wrapper.find('[data-ui="pr-inbox.load-error"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(PR_INBOX_COPY.operationFailed)
    expect(wrapper.text()).not.toContain('Provider outage details')
    expect(useMessagesStore().items.filter(item => item.key === PR_INBOX_LOAD_ERROR_TOAST_KEY)).toMatchObject([{ text: PR_INBOX_COPY.operationFailed,
      action: { label: PR_INBOX_COPY.refresh } }])
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(0)
    const callsBeforeRetry = mockCommands.listPullRequestInbox.mock.calls.length
    const retryMessage = useMessagesStore().items.find(item => item.key === PR_INBOX_LOAD_ERROR_TOAST_KEY)
    if (retryMessage === undefined) throw new Error('Inbox retry message was not retained')
    await useMessagesStore().act(retryMessage.id)
    await flushPromises()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(callsBeforeRetry + 1)
  })

  it('marks only draft pull requests as drafts', async () => {
    const wrapper = await mountInbox()
    const renderedRows = wrapper.findAll('[data-ui="pr-inbox.row"]')
    expect(renderedRows).toHaveLength(3)
    const drafts = wrapper.findAll('[data-ui="pr-inbox.draft-state"]').filter((pill) => pill.text() === PR_INBOX_COPY.draft)
    expect(drafts).toHaveLength(1)
    expect(drafts.at(0)?.text()).toBe(PR_INBOX_COPY.draft)
    expect(renderedRows.at(1)?.find('[data-ui="pr-inbox.draft-state"]').text()).toBe(PR_INBOX_COPY.draft)
  })

  it('renders removable chips for every editable active filter', async () => {
    const wrapper = await mountInbox(undefined, true)
    await addFilterClause(wrapper, 'titleContains', 'widget')
    await addFilterClause(wrapper, 'repoPattern', 'next-git-gui')
    await wrapper.get('[data-ui="pr-inbox.filter-drafts"]').setValue(false)
    await wrapper.get('[data-ui="pr-inbox.filter-apply"]').trigger('click')
    await flushPromises()

    const titleChip = PR_INBOX_COPY.removeFilter(prInboxClauseChipLabel(titleClause, {}))
    const chips = wrapper.findAll('[data-ui="pr-inbox.filter-chip"]')
    expect(chips).toHaveLength(3)
    expect(chips.map((chip) => chip.attributes('aria-label'))).toEqual([
      titleChip,
      PR_INBOX_COPY.removeFilter(prInboxClauseChipLabel(repoPatternClause, {})),
      PR_INBOX_COPY.removeFilter(PR_INBOX_COPY.draftsExcludedFilterChip),
    ])
    await chips[1]?.trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-ui="pr-inbox.filter-chip"]').map((chip) => chip.attributes('aria-label'))).toEqual([
      titleChip,
      PR_INBOX_COPY.removeFilter(PR_INBOX_COPY.draftsExcludedFilterChip),
    ])
  })

  it('filters rows to either of two selected repositories as an OR', async () => {
    const repositoryRows = [
      ['repo-widgets', 'acme/widgets'],
      ['repo-gadgets', 'acme/gadgets'],
      ['repo-tools', 'group/tools'],
    ].map(([id, path], index) => {
      const row = inboxRow(40 + index, { repositoryFullPath: path, repositoryRemoteId: `remote-${id}` })
      return { ...row, pullRequest: { ...row.pullRequest, providerRepositoryId: id } }
    })
    expect(repositoryRows.length).toBe(3)
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored'; filter: { query: { or?: { repoIdEquals: string }[] } | null } }) => {
      const selected = request.filter.query?.or?.map(clause => clause.repoIdEquals)
      const matching = selected === undefined ? repositoryRows : repositoryRows.filter(row => selected.includes(row.pullRequest.providerRepositoryId))
      return ok(inboxPage(request.bucket, matching, statuses))
    })
    const wrapper = await mountInbox(undefined, true)
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(repositoryRows.length)

    await addFilterClause(wrapper, 'repositories')
    const choices = wrapper.findAll(`[data-ui="${FILTER}.clause.repository"]`)
    expect(choices.map(choice => choice.attributes('data-value'))).toEqual(['repo-gadgets', 'repo-tools', 'repo-widgets'])
    await wrapper.get(`[data-ui="${FILTER}.clause.repository"][data-value="repo-widgets"]`).setValue(true)
    await wrapper.get(`[data-ui="${FILTER}.clause.repository"][data-value="repo-tools"]`).setValue(true)
    await wrapper.get('[data-ui="pr-inbox.filter-apply"]').trigger('click')
    await flushPromises()

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith(expect.objectContaining({
      filter: { query: { or: [{ repoIdEquals: 'repo-widgets' }, { repoIdEquals: 'repo-tools' }] }, includeDrafts: true },
    }))
    const rendered = wrapper.findAll('[data-ui="pr-inbox.row"]')
    expect(rendered).toHaveLength(2)
    expect(rendered.map(row => row.text()).join(' ')).not.toContain('acme/gadgets')
    expect(wrapper.findAll('[data-ui="pr-inbox.filter-chip"]').map(chip => chip.attributes('aria-label'))).toEqual([
      PR_INBOX_COPY.removeFilter(PR_INBOX_COPY.clauseFilterChip('Repository', 'acme/widgets, group/tools', false)),
    ])
  })

  it('loads a persisted legacy substring filter into the clause builder', async () => {
    const legacy = { query: { and: [{ titleContains: 'widget' }, { repoPattern: 'acme' }] }, includeDrafts: false }
    mockCommands.getPrInboxLastUsedFilter.mockResolvedValue(ok({ bucket: 'authored', filter: legacy, savedFilterId: null, updatedAt: 3 }))
    const wrapper = await mountInbox(undefined, true)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith(expect.objectContaining({ filter: legacy }))
    const clauseFields = wrapper.findAll(`[data-ui="${FILTER}.clause.field"]`)
    expect(clauseFields.map(select => (select.element as HTMLSelectElement).value)).toEqual(['titleContains', 'repoPattern'])
    expect(wrapper.findAll(`[data-ui="${FILTER}.clause.value"]`).map(input => (input.element as HTMLInputElement).value)).toEqual(['widget', 'acme'])
    await wrapper.get('[data-ui="pr-inbox.filter-apply"]').trigger('click')
    await flushPromises()
    expect(mockCommands.listPullRequestInbox).toHaveBeenLastCalledWith(expect.objectContaining({ filter: legacy }))
  })

  it('reports the number of rows hidden by an active filter', async () => {
    expect(rows.length).toBeGreaterThan(0)
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: string; filter: { query: unknown; includeDrafts: boolean } }) => {
      if (request.filter.query !== null || !request.filter.includeDrafts) {
        return ok({ ...inboxPage(request.bucket as 'authored', [], statuses), authoredCount: 0, reviewRequestedCount: 0 })
      }
      return ok({ ...inboxPage(request.bucket as 'authored', rows, statuses), authoredCount: rows.length, reviewRequestedCount: 0 })
    })
    const wrapper = await mountInbox(undefined, true)
    await addFilterClause(wrapper, 'repoPattern', 'next-git-gui')
    await wrapper.get('[data-ui="pr-inbox.filter-apply"]').trigger('click')
    await flushPromises()

    expect(wrapper.get('[data-ui="pr-inbox.hidden-count"]').text()).toBe(PR_INBOX_COPY.hiddenByFilter(rows.length))
  })

  it('shows inbox error copy when the hidden count query fails', async () => {
    const { useToastStore } = await import('@/stores/toasts')
    const wrapper = await mountInbox(undefined, true)
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { filter: { query: unknown; includeDrafts: boolean } }) => {
      if (request.filter.query !== null || !request.filter.includeDrafts) return ok(inboxPage('authored', [], statuses))
      return { status: 'error', error: { code: 'provider', message: 'Count failed' } }
    })

    await addFilterClause(wrapper, 'repoPattern', 'next-git-gui')
    await wrapper.get('[data-ui="pr-inbox.filter-apply"]').trigger('click')
    await flushPromises()

    const countFailureToast = useToastStore().items.find((toast) => toast.key === 'pr-inbox-hidden-count')
    expect(countFailureToast?.message).toBe(PR_INBOX_COPY.operationFailed)
    expect(countFailureToast?.message).not.toContain('Count failed')
  })

  it('shows one reconnect row per restored account and records a failed account', async () => {
    const wrapper = await mountInbox()
    const reconnect = wrapper.findAll('[data-ui="pr-inbox.reconnect-row"]')
    expect(reconnect).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.text === PR_INBOX_COPY.reconnect)).toHaveLength(2)
    expect(wrapper.findAll('[data-ui="pr-inbox.failed"]')).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.identity?.kind === 'pr-inbox-account')).toBe(true)
  })

  it.each([
    [503, 'sync failed (provider_response, HTTP 503): Provider temporarily unavailable'],
    [null, 'sync failed (provider_response): Provider temporarily unavailable'],
  ])('records the provider cause in the message centre when the status is %s', async (statusCode, expected) => {
    const cause = { code: 'provider_response', statusCode, message: 'Provider temporarily unavailable' }
    const providerFailure = {
      connectionId: 'github|account-1', providerAccountId: 'provider_account:1', bucket: 'authored',
      state: { kind: 'failed', reason: { provider: cause } }, lastCompleteAt: 1, teamMembership: null,
    } as unknown as PrInboxAccountStatus
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', rows, [providerFailure])))

    const wrapper = await mountInbox()
    expect(providerFailureCopy(cause)).toBe(expected)
    expect(wrapper.findAll('[data-ui="pr-inbox.failed"]')).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.text === PR_INBOX_COPY.failed(expected))).toBe(true)
  })

  it('records the stable error variant in the message centre', async () => {
    const cause = { code: 'store', statusCode: null, message: 'pull request sync failed with an unclassified error' }
    const storeFailure = {
      connectionId: 'github|account-1', providerAccountId: 'provider_account:1', bucket: 'authored',
      state: { kind: 'failed', reason: { provider: cause } }, lastCompleteAt: 1, teamMembership: null,
    } as unknown as PrInboxAccountStatus
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', rows, [storeFailure])))

    const wrapper = await mountInbox()

    expect(wrapper.findAll('[data-ui="pr-inbox.failed"]')).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.text ===
      PR_INBOX_COPY.failed('sync failed (store): pull request sync failed with an unclassified error'))).toBe(true)
  })

  it('reports an account with no stored sweep status as never synced', async () => {
    const wrapper = await mountInbox()
    const neverSynced = wrapper.findAll('[data-ui="pr-inbox.never-synced-row"]')
    expect(neverSynced).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.text === PR_INBOX_COPY.neverSynced)).toBe(true)
  })

  it('shows an unavailable bucket instead of an empty result after a first refresh fails', async () => {
    const failed: PrInboxAccountStatus = {
      connectionId: account.connectionId, providerAccountId: account.providerAccountId, bucket: 'authored',
      state: { kind: 'failed', reason: 'offline' }, lastCompleteAt: null, teamMembership: null,
    }
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [failed])))

    const wrapper = await mountInbox()

    expect(wrapper.get('[data-ui="pr-inbox.unavailable"]').text()).not.toContain(PR_INBOX_COPY.unavailable)
    expect(wrapper.get('[data-ui="pr-inbox.unavailable"]').text()).not.toContain(PR_INBOX_COPY.unavailableDetail)
    expect(wrapper.findAll('[data-ui="pr-inbox.failed"]')).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.identity?.kind === 'pr-inbox-account')).toBe(true)
    expect(wrapper.text()).not.toContain(PR_INBOX_COPY.empty)
  })

  it('does not treat an empty stale snapshot as a confirmed empty bucket', async () => {
    const failed: PrInboxAccountStatus = {
      connectionId: account.connectionId, providerAccountId: account.providerAccountId, bucket: 'authored',
      state: { kind: 'failed', reason: 'offline' }, lastCompleteAt: 1, teamMembership: null,
    }
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [failed])))

    const wrapper = await mountInbox()

    expect(wrapper.get('[data-ui="pr-inbox.unavailable"]').text()).not.toContain(PR_INBOX_COPY.unavailable)
    expect(wrapper.findAll('[data-ui="pr-inbox.failed"]')).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.identity?.kind === 'pr-inbox-account')).toBe(true)
    expect(wrapper.text()).not.toContain(PR_INBOX_COPY.empty)
  })

  it('keeps a confirmed empty bucket distinct from a failure in the other bucket', async () => {
    const completed: PrInboxAccountStatus = {
      connectionId: account.connectionId, providerAccountId: account.providerAccountId, bucket: 'authored',
      state: { kind: 'complete' }, lastCompleteAt: 1, teamMembership: null,
    }
    const failedElsewhere: PrInboxAccountStatus = {
      ...completed, bucket: 'reviewRequested', state: { kind: 'failed', reason: 'offline' }, lastCompleteAt: null, teamMembership: null,
    }
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [completed, failedElsewhere])))

    const wrapper = await mountInbox()

    expect(wrapper.text()).toContain(PR_INBOX_COPY.empty)
    expect(wrapper.find('[data-ui="pr-inbox.unavailable"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-ui="pr-inbox.failed"]')).toHaveLength(0)
  })

  it('keeps cached pull requests visible while reporting a failed refresh', async () => {
    const cachedFailure: PrInboxAccountStatus = {
      connectionId: account.connectionId, providerAccountId: account.providerAccountId, bucket: 'authored',
      state: { kind: 'failed', reason: 'offline' }, lastCompleteAt: 1, teamMembership: null,
    }
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [updatedRow], [cachedFailure])))

    const wrapper = await mountInbox()

    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(1)
    expect(wrapper.findAll('[data-ui="pr-inbox.failed"]')).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.identity?.kind === 'pr-inbox-account')).toBe(true)
    expect(wrapper.find('[data-ui="pr-inbox.unavailable"]').exists()).toBe(false)
  })

  it('switches buckets from the tab list', async () => {
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, request.bucket === 'authored' ? rows : [], request.bucket === 'authored' ? statuses : [])))
    const wrapper = await mountInbox()
    await wrapper.get('[data-bucket="reviewRequested"]').trigger('click')
    await flushPromises()
    expect(mockCommands.listPullRequestInbox).toHaveBeenLastCalledWith(expect.objectContaining({ bucket: 'reviewRequested' }))
    expect(wrapper.get('[data-bucket="reviewRequested"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.text()).toContain(PR_INBOX_COPY.empty)
  })

  it('applies and saves a custom filter that becomes the last used filter', async () => {
    const wrapper = await mountInbox(undefined, true)
    await addFilterClause(wrapper, 'titleContains', 'widget')
    await addFilterClause(wrapper, 'repoPattern', 'acme')
    await wrapper.get('[data-ui="pr-inbox.filter-drafts"]').setValue(false)
    await wrapper.get('[data-ui="pr-inbox.filter-apply"]').trigger('click')
    await flushPromises()
    const filter = textFilter('widget', 'acme', false)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledWith(expect.objectContaining({ filter }))
    await wrapper.get('[data-ui="pr-inbox.filter-name"]').setValue('Acme widgets')
    await wrapper.get('[data-ui="pr-inbox.filter-save"]').trigger('click')
    await flushPromises()
    expect(mockCommands.upsertSavedPrInboxFilter).toHaveBeenCalledTimes(1)
    expect(mockCommands.upsertSavedPrInboxFilter).toHaveBeenCalledWith({ id: null, name: 'Acme widgets', filter, sortOrder: 0 })
    const options = wrapper.findAll('[data-ui="pr-inbox.saved-filters"] option')
    expect(options.map((option) => option.text())).toEqual([PR_INBOX_COPY.noSavedFilter, 'Acme widgets'])
    expect(mockCommands.setPrInboxLastUsedFilter).toHaveBeenLastCalledWith({ bucket: 'authored', filter, savedFilterId: 'saved-1', updatedAt: 0 })
  })

  it('saves the applied inbox filter clauses as a saved pull request view', async () => {
    const wrapper = await mountInbox(undefined, true)
    const saveAsView = wrapper.get('[data-ui="pr-inbox.filter-save-view"]')
    await wrapper.get('[data-ui="pr-inbox.filter-name"]').setValue('Widget view')
    expect(saveAsView.attributes('disabled')).toBeDefined()

    await addFilterClause(wrapper, 'titleContains', 'widget')
    await wrapper.get('[data-ui="pr-inbox.filter-apply"]').trigger('click')
    await flushPromises()
    expect(saveAsView.attributes('disabled')).toBeUndefined()

    await saveAsView.trigger('click')
    await flushPromises()

    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledTimes(1)
    expect(mockCommands.upsertSavedPrView).toHaveBeenCalledWith(account.providerAccountId,
      { id: null, name: 'Widget view', filter: { titleContains: 'widget' }, sortOrder: 0 })
    expect(mockCommands.upsertSavedPrInboxFilter).not.toHaveBeenCalled()
    expect((wrapper.get('[data-ui="pr-inbox.filter-name"]').element as HTMLInputElement).value).toBe('')
  })

  it('reports a failed saved view save only through the message centre and keeps the name', async () => {
    mockCommands.upsertSavedPrView.mockResolvedValue({ status: 'error', error: { code: 'savedPrView', message: 'raw database error' } })
    const wrapper = await mountInbox(undefined, true)
    await addFilterClause(wrapper, 'titleContains', 'widget')
    await wrapper.get('[data-ui="pr-inbox.filter-apply"]').trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="pr-inbox.filter-name"]').setValue('Widget view')

    await wrapper.get('[data-ui="pr-inbox.filter-save-view"]').trigger('click')
    await flushPromises()

    expect(useToastStore().items.at(-1)?.message).toBe(SAVED_PR_VIEW_COPY.operationFailed)
    expect(wrapper.text()).not.toContain('raw database error')
    expect((wrapper.get('[data-ui="pr-inbox.filter-name"]').element as HTMLInputElement).value).toBe('Widget view')
  })

  it('disables saving while a filter save is pending', async () => {
    let resolveSave!: (value: unknown) => void
    mockCommands.upsertSavedPrInboxFilter.mockImplementation(() => new Promise((resolve) => { resolveSave = resolve }))
    const wrapper = await mountInbox(undefined, true)
    await wrapper.get('[data-ui="pr-inbox.filter-name"]').setValue('Pending')
    const button = wrapper.get('[data-ui="pr-inbox.filter-save"]')
    await button.trigger('click')

    expect(button.attributes('disabled')).toBeDefined()
    resolveSave(ok({ id: 'saved-1', name: 'Pending', filter: textFilter('', '', true), sortOrder: 0, updatedAt: 5, origin: 'custom' }))
    await flushPromises()
    await wrapper.get('[data-ui="pr-inbox.filter-name"]').setValue('Another')
    expect(button.attributes('disabled')).toBeUndefined()
  })

  it('keeps a new filter name when an earlier save resolves', async () => {
    let resolveSave!: (value: unknown) => void
    mockCommands.upsertSavedPrInboxFilter.mockImplementationOnce(() => new Promise((resolve) => { resolveSave = resolve }))
    const wrapper = await mountInbox(undefined, true)
    const name = wrapper.get('[data-ui="pr-inbox.filter-name"]')
    await name.setValue('Earlier')
    await wrapper.get('[data-ui="pr-inbox.filter-save"]').trigger('click')
    expect(mockCommands.upsertSavedPrInboxFilter).toHaveBeenCalledTimes(1)

    await name.setValue('Next')
    resolveSave(ok({ id: 'saved-1', name: 'Earlier', filter: textFilter('', '', true), sortOrder: 0, updatedAt: 5, origin: 'custom' }))
    await flushPromises()

    expect((name.element as HTMLInputElement).value).toBe('Next')
  })

  it('keeps the filter name when selection changes before its save resolves', async () => {
    let resolveSave!: (value: unknown) => void
    mockCommands.upsertSavedPrInboxFilter.mockImplementationOnce(() => new Promise((resolve) => { resolveSave = resolve }))
    const wrapper = await mountInbox(undefined, true)
    const name = wrapper.get('[data-ui="pr-inbox.filter-name"]')
    await name.setValue('Earlier')
    await wrapper.get('[data-ui="pr-inbox.filter-save"]').trigger('click')
    expect(mockCommands.upsertSavedPrInboxFilter).toHaveBeenCalledTimes(1)

    await wrapper.get('[data-bucket="reviewRequested"]').trigger('click')
    resolveSave(ok({ id: 'saved-1', name: 'Earlier', filter: textFilter('', '', true), sortOrder: 0, updatedAt: 5, origin: 'custom' }))
    await flushPromises()

    expect((name.element as HTMLInputElement).value).toBe('Earlier')
    expect(wrapper.get('[data-bucket="reviewRequested"]').attributes('aria-selected')).toBe('true')
  })

  it('mounts from the cache without forcing a provider sweep', async () => {
    const first = await mountInbox()
    first.unmount()
    await mountInbox()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledTimes(0)
  })

  it('shows a refresh failure and reloads account status', async () => {
    await mountInbox()
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(1)
    mockCommands.sweepPullRequestInbox.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Sweep rejected' } })
    await usePullRequestInboxStore().sweep()
    await flushPromises()
    expect(mockCommands.sweepPullRequestInbox).toHaveBeenCalledTimes(1)
    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(useMessagesStore().items.filter(item => item.text === PR_INBOX_COPY.syncFailed(PR_INBOX_COPY.operationFailed))).toHaveLength(1)
  })

  it('keeps the scroll container and offset during a background account-status refresh', async () => {
    const wrapper = await mountInbox()
    const container = wrapper.get<HTMLElement>('[data-ui="pr-inbox.scroll"]').element
    container.scrollTop = SCROLL_TOP_PX
    container.dispatchEvent(new Event('scroll'))
    let finish!: (value: unknown) => void
    mockCommands.listPullRequestInbox.mockImplementationOnce(() => new Promise((resolve) => { finish = resolve }))

    const refreshing = usePullRequestInboxStore().refreshAccountStatuses()
    await flushPromises()
    expect(wrapper.get('[data-ui="pr-inbox.scroll"]').element).toBe(container)
    expect(container.scrollTop).toBe(SCROLL_TOP_PX)
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(rows.length)
    expect(wrapper.find('[data-ui="pr-inbox.load-error"]').exists()).toBe(false)

    finish(ok(inboxPage('authored', [], [inboxAccountStatus({ state: { kind: 'failed', reason: 'authentication' } })])))
    await refreshing
    await flushPromises()
    expect(wrapper.get('[data-ui="pr-inbox.scroll"]').element).toBe(container)
    expect(container.scrollTop).toBe(SCROLL_TOP_PX)
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(rows.length)
  })

  it('keeps a persistence error visible after a successful account-status refresh', async () => {
    await mountInbox()
    const store = usePullRequestInboxStore()
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested';
      providerAccountId: string | null; connectionId: string | null }) =>
      ok(inboxPage(request.bucket, [], statuses.filter(status =>
        (request.providerAccountId === null && request.connectionId === null)
        || (status.providerAccountId === request.providerAccountId
          && (request.connectionId === null || status.connectionId === request.connectionId))))))
    mockCommands.listPullRequestInbox.mockResolvedValueOnce({
      status: 'error', error: { code: 'provider', message: 'Status unavailable' },
    })

    await store.refreshAccountStatuses()
    await flushPromises()
    expect(store.statusRefreshError).toBe(PR_INBOX_COPY.operationFailed)
    expect(useMessagesStore().items.filter(item => item.text === PR_INBOX_COPY.operationFailed)).toHaveLength(1)
    expect(mockCommands.listPullRequestInbox.mock.lastCall?.[0]).toEqual(expect.objectContaining({
      providerAccountId: null, connectionId: null,
    }))

    mockCommands.setPrInboxLastUsedFilter.mockRejectedValueOnce(new Error('Persistence unavailable'))
    await store.rememberFilter()
    await store.refreshAccountStatuses()
    await flushPromises()

    expect(store.statusRefreshError).toBeNull()
    expect(store.error).toBe(PR_INBOX_COPY.operationFailed)
    expect(useMessagesStore().items.filter(item => item.text === PR_INBOX_COPY.operationFailed)).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.key === PR_INBOX_LAST_USED_FILTER_ERROR_TOAST_KEY
      && item.text === PR_INBOX_COPY.lastUsedFilterFailed)).toHaveLength(1)
  })

  it('keeps the inbox retry visible while another account status remains unavailable', async () => {
    const first = inboxAccountStatus({ state: { kind: 'complete' } })
    const second = inboxAccountStatus({ connectionId: 'github|account-2', providerAccountId: 'provider_account:2',
      state: { kind: 'complete' } })
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], [first, second])))
    const wrapper = await mountInbox()
    const store = usePullRequestInboxStore()
    mockCommands.listPullRequestInbox.mockImplementation(async () => ({
      status: 'error', error: { code: 'provider', message: 'Status unavailable' },
    }))

    await store.refreshAccountStatuses({ providerAccountId: first.providerAccountId, connectionId: null })
    await store.refreshAccountStatuses({ providerAccountId: second.providerAccountId, connectionId: null })
    await flushPromises()
    const failures = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(failures).toHaveLength(2)
    expect(wrapper.find('[data-ui="pr-inbox.load-error"]').exists()).toBe(false)

    mockCommands.listPullRequestInbox.mockClear().mockImplementation(async (request: { providerAccountId: string }) =>
      ok(inboxPage('authored', [], request.providerAccountId === first.providerAccountId ? [first] : [second])))
    const firstFailure = failures.find(item => item.failure?.provider === first.providerAccountId)
    expect(firstFailure).toBeDefined()
    if (firstFailure === undefined) throw new Error('First account refresh failure is missing')
    await useMessagesStore().act(firstFailure.id)
    await flushPromises()

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledOnce()
    expect(mockCommands.listPullRequestInbox.mock.calls[0]?.[0].providerAccountId).toBe(first.providerAccountId)
    const unresolved = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(unresolved).toHaveLength(1)
    expect(unresolved).toMatchObject([
      { failure: { provider: second.providerAccountId } },
    ])
    expect(store.statusRefreshError).toBe(PR_INBOX_COPY.operationFailed)
    expect(wrapper.find('[data-ui="pr-inbox.load-error"]').exists()).toBe(false)
  })

  it('publishes one account failure when both All bucket status requests fail', async () => {
    const status = inboxAccountStatus({ state: { kind: 'complete' } })
    mockCommands.listPullRequestInbox.mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [{ ...status, bucket: request.bucket }])))
    const store = usePullRequestInboxStore()
    store.bucket = null
    const wrapper = await mountInbox()
    expect(store.accountStatuses).toHaveLength(2)
    mockCommands.listPullRequestInbox.mockClear().mockResolvedValue({
      status: 'error', error: { code: 'provider', message: 'Account status unavailable' },
    })

    await store.refreshAccountStatuses({ providerAccountId: status.providerAccountId, connectionId: null })
    await flushPromises()

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    const messages = useMessagesStore()
    const failures = messages.items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(failures[0]?.failure?.provider).toBe(status.providerAccountId)
    expect(useToastStore().items.filter(item => item.key === failures[0]?.key)).toHaveLength(0)
    expect(wrapper.find('[data-ui="pr-inbox.load-error"]').exists()).toBe(false)

    mockCommands.listPullRequestInbox.mockClear().mockImplementation(async (request: { bucket: 'authored' | 'reviewRequested' }) =>
      ok(inboxPage(request.bucket, [], [{ ...status, bucket: request.bucket }])))
    if (failures[0] === undefined) throw new Error('Expected account status failure')
    await messages.act(failures[0].id)

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledTimes(2)
    expect(mockCommands.listPullRequestInbox.mock.calls.map(([request]) => request.providerAccountId))
      .toEqual([status.providerAccountId, status.providerAccountId])
    expect(messages.items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')).toHaveLength(0)
    expect(store.statusRefreshError).toBeNull()
  })

  it('retries only the failed restored account when two accounts lack provider IDs', async () => {
    const restored = statuses.filter(status => status.providerAccountId === null)
    expect(restored).toHaveLength(2)
    mockCommands.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', [], restored)))
    const wrapper = await mountInbox()
    const store = usePullRequestInboxStore()
    mockCommands.listPullRequestInbox.mockClear().mockResolvedValue({
      status: 'error', error: { code: 'provider', message: 'Status unavailable' },
    })

    for (const status of restored) {
      await store.refreshAccountStatuses({ providerAccountId: null, connectionId: status.connectionId })
    }
    await flushPromises()
    const failures = useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')
    expect(failures).toHaveLength(restored.length)
    expect(new Set(failures.map(item => item.key)).size).toBe(restored.length)
    expect(wrapper.find('[data-ui="pr-inbox.load-error"]').exists()).toBe(false)

    mockCommands.listPullRequestInbox.mockClear().mockImplementation(async (request: { connectionId: string | null }) =>
      ok(inboxPage('authored', [], restored.filter(status => status.connectionId === request.connectionId))))
    await useMessagesStore().act(failures[0]!.id)
    await flushPromises()

    expect(mockCommands.listPullRequestInbox).toHaveBeenCalledOnce()
    expect(mockCommands.listPullRequestInbox.mock.calls[0]?.[0]).toEqual(expect.objectContaining({
      providerAccountId: null, connectionId: restored[0]?.connectionId,
    }))
    expect(useMessagesStore().items.filter(item => item.identity.kind === 'pr-inbox-status-refresh')).toEqual([
      expect.objectContaining({ key: failures[1]?.key, count: 1 }),
    ])
    expect(store.accountStatuses).toHaveLength(restored.length)
    expect(wrapper.find('[data-ui="pr-inbox.load-error"]').exists()).toBe(false)
  })

  it('labels only provider update times, never the local fetch time', async () => {
    const wrapper = await mountInbox()
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]')).toHaveLength(3)
    const labels = wrapper.findAll('[data-ui="pr-inbox.updated"]')
    expect(labels).toHaveLength(1)
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]').at(0)?.find('[data-ui="pr-inbox.updated"]').exists()).toBe(true)
  })

  it('opens a row as a review tab', async () => {
    const wrapper = await mountInbox()
    const openReviewTab = vi.spyOn(useWorkspaceStore(), 'openReviewTab')
    const renderedRows = wrapper.findAll('[data-ui="pr-inbox.row"]')
    expect(renderedRows).toHaveLength(3)
    await renderedRows.at(2)?.trigger('click')
    expect(openReviewTab).toHaveBeenCalledTimes(1)
    expect(openReviewTab).toHaveBeenCalledWith(
      { connectionId: 'gitlab|account-2', remoteId: 'remote-repository-3', fullPath: 'group/sub/tools', number: 13 }, '#13 Tool change',
    )
    expect(useShellStore().activeView).toBe('review')
  })
})
