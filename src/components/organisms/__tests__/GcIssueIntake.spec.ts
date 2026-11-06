import { MILLISECONDS_PER_SECOND } from '@/constants/time'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import { transientRetryDelayMs } from '@/utils/ipcError'
import { groupMessageRows, useMessagesStore } from '@/stores/messages'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_LOCKED_CODE, CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { PROVIDER_ACCOUNT_LOAD_TOAST_KEY, PROVIDER_COPY } from '@/constants/providers'
import { useIssueIntakeRequestsStore } from '@/stores/issueIntakeRequests'
import { createPinia, setActivePinia } from 'pinia'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, expect, it, vi } from 'vitest'
import { ref } from 'vue'
import GcIssueIntake from '@/components/organisms/GcIssueIntake.vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import GcIssueHovercard from '@/components/molecules/GcIssueHovercard.vue'
import { resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import { PROVIDER_LINK_RECORD_MISSING_CODE, PROVIDER_REPOSITORY_IDENTITY_CHANGED_CODE } from '@/constants/providerRepositoryErrors'
import { SAFE_MARKDOWN_MAX_SOURCE_BYTES } from '@/composables/useSafeMarkdown'
import { ISSUE_ROW_HEIGHT_PX, ISSUE_STATE_IDS, ISSUE_STATE_OPTIONS, ISSUE_SYNC_FAILURE_BACKOFF_MS, ISSUE_SYNC_INTERVAL_MS, REPOSITORY_ISSUES_COPY as copy, trackerIssueToastKey } from '@/constants/repositoryIssues'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useToastStore } from '@/stores/toasts'
import { useWorkspaceStore } from '@/stores/workspace'
import { JIRA_COPY } from '@/constants/jira'
import type { TrackerIssuePreview } from '@/types/generated/bindings'

const ipc = vi.hoisted(() => ({
  resolveRepositoryProviderLink: vi.fn(), listProviderAccounts: vi.fn(), mapLinkedProviderRepository: vi.fn(),
  listProviderIssues: vi.fn(), getProviderIssue: vi.fn(), openProviderIssueInBrowser: vi.fn(), listAssignedIssueTrackerIssues: vi.fn(),
  listOpenIssueTrackerIssues: vi.fn(),
  listIssueTrackerConnections: vi.fn(), getIssueTrackerBindings: vi.fn(), getIssueTrackerPreview: vi.fn(), openIssueTrackerIssue: vi.fn(),
  listBranches: vi.fn(), createBranch: vi.fn(),
  getJiraTransitions: vi.fn(), transitionJiraIssue: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands: ipc, ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 } }))
enableAutoUnmount(afterEach)
afterEach(() => { vi.unstubAllGlobals(); document.body.innerHTML = '' })

const account = {
  connectionId: 'github|1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'exploshot',
  apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null,
  providerAccountId: 'provider_account:1',
}
const linked = { providerAccountId: account.providerAccountId, host: 'github.com', fullPath: 'exploshot/next-git-gui' }
const repository = { connectionId: account.connectionId, remoteId: '42', fullPath: linked.fullPath,
  webUrl: 'https://github.com/exploshot/next-git-gui', canWrite: true }
const issue = { number: 973, title: '<script>alert(1)</script>', author: 'exploshot',
  id: '973', state: 'open', assignee: 'exploshot', assignees: ['exploshot'], labels: [], source: 'gitHub',
  webUrl: 'https://github.com/exploshot/next-git-gui/issues/973', updatedAtMillis: Date.now(),
  description: null, commentCount: null }
const detailFixture: TrackerIssuePreview = {
  connectionId: 'work', issueId: 'NGG-59', summary: 'OAuth acceptance',
  project: { key: 'NGG', name: 'GitVane', icon: null },
  issueType: { name: 'Task', color: { red: 12, green: 34, blue: 56 } },
  state: { name: 'Open', color: { red: 56, green: 78, blue: 90 } }, stateCategory: 'open',
  priority: { name: 'Major', color: { red: 90, green: 120, blue: 150 } },
  assignees: [{ login: 'marc', name: 'Marc', avatar: null }], labels: ['OAuth'],
  dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: '**Acceptance details**',
  reporter: { login: 'alice', name: 'Alice', avatar: null },
  createdAtMillis: Date.now(), updatedAtMillis: Date.now(),
  linkedIssues: [{ issueId: 'NGG-57', summary: 'Consent', linkType: 'Depends on', state: { name: 'Open', color: null }, resolvedAtMillis: null }],
  subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: 2,
  latestComment: { author: { login: 'bob', name: 'Bob', avatar: null }, createdAtMillis: Date.now() },
}
function configureTrackerDetail(issuePreview: TrackerIssuePreview = detailFixture): void {
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{ repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: { kind: 'fresh', issues: [issuePreview], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: Date.now() } })
  ipc.getIssueTrackerPreview.mockResolvedValue({ status: 'ok', data: { kind: 'found', issue: issuePreview } })
}

beforeEach(() => {
  vi.resetAllMocks()
  resetProviderAccountsBootstrap()
  setActivePinia(createPinia())
  vi.spyOn(useProvidersStore(), 'getIssue').mockImplementation((target, number) => ipc.getProviderIssue(target, number))
  vi.spyOn(useIssueTrackerStore(), 'listConnections').mockImplementation(() => ipc.listIssueTrackerConnections())
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  ipc.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: {
    resolution: { kind: 'resolved', repository: linked }, unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  ipc.mapLinkedProviderRepository.mockResolvedValue({ status: 'ok', data: { repository } })
  ipc.listProviderIssues.mockResolvedValue({ status: 'ok', data: { items: [issue], nextCursor: null } })
  ipc.getProviderIssue.mockResolvedValue({ status: 'ok', data: issue })
  ipc.openProviderIssueInBrowser.mockResolvedValue({ status: 'ok', data: null })
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [], lookupFailures: [] } })
  ipc.listBranches.mockResolvedValue({ status: 'ok', data: [] })
  ipc.openIssueTrackerIssue.mockResolvedValue({ status: 'ok', data: null })
  ipc.createBranch.mockResolvedValue({ status: 'ok', data: null })
})

it('loads the OAuth-connected remote provider issues without a tracker project key', async () => {
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()

  expect(ipc.mapLinkedProviderRepository).toHaveBeenCalledWith(account.connectionId, linked.providerAccountId, linked.fullPath, null)
  expect(ipc.listProviderIssues).toHaveBeenCalledWith(repository, null, 'open')
  expect(ipc.listAssignedIssueTrackerIssues).not.toHaveBeenCalled()
  expect(wrapper.findAll('li')).toHaveLength(1)
  expect(wrapper.find('script').exists()).toBe(false)
  expect(wrapper.text()).toContain(issue.title)
  await wrapper.get('li button').trigger('click')
  expect(ipc.openProviderIssueInBrowser).toHaveBeenCalledWith(repository, issue.number)
})

it('registers visible provider issue IDs with the hover workspace', async () => {
  const register = vi.fn()
  const wrapper = mount(GcIssueIntake, {
    props: { repoPath: '/repos/next-git-gui' },
    global: { provide: { [ISSUE_HOVER_CONTEXT as symbol]: {
      bindings: ref([]), provider: ref({ connectionId: account.connectionId,
        fullPath: repository.fullPath, kind: 'gitHub' }), id: 'issue-hover',
      active: () => false, enter: vi.fn(), register, leave: vi.fn(), dismiss: vi.fn(), focusCard: vi.fn(),
    } } },
  })
  await flushPromises()
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  expect(register).toHaveBeenCalledWith(expect.any(Symbol),
    [expect.objectContaining({ connectionId: account.connectionId, issueId: '#973' })],
    [expect.any(HTMLElement)])
})

it('shows a pending provider link as one Background job without inline loading copy', async () => {
  const path = '/repos/next-git-gui'
  let finish!: (value: { status: 'ok'; data: { resolution: { kind: 'resolved'; repository: typeof linked }; unrecognizedRemotes: []; unconnectedHosts: [] } }) => void
  ipc.resolveRepositoryProviderLink.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: path } })
  await flushPromises()

  const tasks = useBackgroundTasksStore()
  expect(tasks.tasks.filter(task => task.subject === copy.linkLoading)).toHaveLength(1)
  expect(wrapper.text()).not.toContain(copy.loading)
  finish({ status: 'ok', data: { resolution: { kind: 'resolved', repository: linked }, unrecognizedRemotes: [], unconnectedHosts: [] } })
  await flushPromises()
  expect(tasks.tasks.filter(task => task.subject === copy.linkLoading)).toHaveLength(0)
})

it('tracks a pending tracker read once while its link lookup completes', async () => {
  const path = '/repos/next-git-gui'
  let finish!: (value: { status: 'ok'; data: { bindings: []; lookupFailures: [] } }) => void
  ipc.getIssueTrackerBindings.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
  mount(GcIssueIntake, { props: { repoPath: path } })
  await flushPromises()

  const tasks = useBackgroundTasksStore()
  expect(tasks.tasks.filter(task => task.repoPath === path)).toEqual([
    expect.objectContaining({ kind: 'issues', subject: copy.trackerLoading }),
  ])
  finish({ status: 'ok', data: { bindings: [], lookupFailures: [] } })
  await flushPromises()
  expect(tasks.tasks.filter(task => task.repoPath === path)).toHaveLength(0)
})

it('shows the connect state for an unbound YouTrack source', async () => {
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue source"]').setValue('youtrack')

  expect(useMessagesStore().items.filter(item => item.text === copy.trackerUnconfigured)).toHaveLength(1)
  expect(wrapper.text()).not.toContain(copy.empty)
  expect(ipc.listOpenIssueTrackerIssues).not.toHaveBeenCalled()
  await wrapper.get('.issue-message button').trigger('click')
  expect(useShellStore().activeView).toBe('settings')
  expect(useShellStore().settingsSection).toBe('accounts')
})

it('uses the linked GitLab account for a GitLab remote', async () => {
  const gitlabAccount = { ...account, connectionId: 'gitlab|2', kind: 'gitLab', accountId: '2',
    login: 'reviewer', apiOrigin: 'https://gitlab.com/api/v4', webOrigin: 'https://gitlab.com',
    providerAccountId: 'provider_account:2' }
  const gitlabLinked = { providerAccountId: gitlabAccount.providerAccountId, host: 'gitlab.com', fullPath: 'group/project' }
  const gitlabRepository = { ...repository, connectionId: gitlabAccount.connectionId, fullPath: gitlabLinked.fullPath,
    webUrl: 'https://gitlab.com/group/project' }
  ipc.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [account, gitlabAccount], unavailable: [] } })
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'ok', data: {
    resolution: { kind: 'resolved', repository: gitlabLinked }, unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  ipc.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'ok', data: { repository: gitlabRepository } })

  mount(GcIssueIntake, { props: { repoPath: '/repos/project' } })
  await flushPromises()

  expect(ipc.mapLinkedProviderRepository).toHaveBeenCalledWith(gitlabAccount.connectionId, gitlabLinked.providerAccountId, gitlabLinked.fullPath, null)
  expect(ipc.listProviderIssues).toHaveBeenCalledWith(gitlabRepository, null, 'open')
})

it('loads renamed GitLab issues through the linked numeric project id', async () => {
  const gitlabAccount = { ...account, connectionId: 'gitlab|2', kind: 'gitLab', accountId: '2',
    apiOrigin: 'https://gitlab.com/api/v4', webOrigin: 'https://gitlab.com',
    providerAccountId: 'provider_account:2' }
  const oldLink = { providerAccountId: gitlabAccount.providerAccountId, host: 'gitlab.com', fullPath: 'group/old-name' }
  const current = { ...repository, connectionId: gitlabAccount.connectionId, fullPath: 'group/new-name',
    webUrl: 'https://gitlab.com/group/new-name' }
  ipc.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [gitlabAccount], unavailable: [] } })
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'ok', data: {
    resolution: { kind: 'unverified', repository: oldLink, linkedRemoteId: current.remoteId },
    unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  ipc.mapLinkedProviderRepository.mockImplementation(async (_connectionId: string, _accountId: string, _path: string, remoteId: string | null) =>
    remoteId === current.remoteId
      ? { status: 'ok', data: { repository: current, staleRemoteUrl: { remoteFullPath: oldLink.fullPath, currentFullPath: current.fullPath } } }
      : { status: 'error', error: { code: 'provider', message: '301 Moved Permanently' } })

  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/renamed' } })
  await flushPromises()

  expect(ipc.mapLinkedProviderRepository).toHaveBeenCalledWith(gitlabAccount.connectionId, oldLink.providerAccountId, oldLink.fullPath, current.remoteId)
  expect(ipc.listProviderIssues).toHaveBeenCalledWith(current, null, 'open')
  expect(wrapper.findAll('li')).toHaveLength(1)
  expect(useMessagesStore().items.some(item => item.text === copy.loadFailed)).toBe(false)
})

it('shows unavailable when a linked provider repository disappears from the cache', async () => {
  ipc.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'error', error: {
    code: PROVIDER_LINK_RECORD_MISSING_CODE, message: 'provider repository missing',
  } })

  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/removed' } })
  await flushPromises()

  expect(wrapper.text()).not.toContain(copy.unavailable)
  expect(ipc.listProviderIssues).not.toHaveBeenCalled()
  expect(useMessagesStore().items.some(item => item.text === copy.unavailable)).toBe(true)
})

it('records the same unavailable failure once for each repository', async () => {
  ipc.mapLinkedProviderRepository.mockResolvedValue({ status: 'error', error: {
    code: PROVIDER_LINK_RECORD_MISSING_CODE, message: 'provider repository missing',
  } })
  const paths = ['/repos/first', '/repos/second']
  const wrappers = paths.map(repoPath => mount(GcIssueIntake, { props: { repoPath } }))
  await flushPromises()

  expect(wrappers.every(wrapper => wrapper.attributes('data-issues-state') === 'unavailable')).toBe(true)
  const failures = useMessagesStore().items.filter(item => item.text === copy.unavailable)
  expect(failures).toHaveLength(paths.length)
  for (const repoPath of paths) expect(failures).toContainEqual(
    expect.objectContaining({ key: `repository-issues:state:${repoPath}`, count: 1, severity: 'error' }))
})

it('shows unavailable without a toast when a linked GitLab project was deleted', async () => {
  const gitlabAccount = { ...account, connectionId: 'gitlab|2', kind: 'gitLab', accountId: '2',
    apiOrigin: 'https://gitlab.com/api/v4', webOrigin: 'https://gitlab.com',
    providerAccountId: 'provider_account:2' }
  const gitlabLinked = { providerAccountId: gitlabAccount.providerAccountId, host: 'gitlab.com', fullPath: 'group/deleted' }
  ipc.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [gitlabAccount], unavailable: [] } })
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'ok', data: {
    resolution: { kind: 'unverified', repository: gitlabLinked, linkedRemoteId: '42' },
    unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  ipc.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'error', error: {
    code: 'provider_not_found', message: '404 Project Not Found',
  } })

  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/deleted-gitlab' } })
  await flushPromises()

  expect(ipc.mapLinkedProviderRepository).toHaveBeenCalledWith(gitlabAccount.connectionId, gitlabLinked.providerAccountId, gitlabLinked.fullPath, '42')
  expect(wrapper.text()).not.toContain(copy.unavailable)
  expect(ipc.listProviderIssues).not.toHaveBeenCalled()
  expect(ipc.mapLinkedProviderRepository.mock.calls.length).toBeGreaterThan(0)
  expect(useMessagesStore().items.some(item => item.text === copy.unavailable)).toBe(true)
})

it('shows unavailable without a failed job when a linked GitLab path is reassigned', async () => {
  const path = '/repos/reassigned-gitlab'
  const gitlabAccount = { ...account, connectionId: 'gitlab|2', kind: 'gitLab', accountId: '2',
    apiOrigin: 'https://gitlab.com/api/v4', webOrigin: 'https://gitlab.com',
    providerAccountId: 'provider_account:2' }
  const gitlabLinked = { providerAccountId: gitlabAccount.providerAccountId, host: 'gitlab.com', fullPath: 'group/reassigned' }
  ipc.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [gitlabAccount], unavailable: [] } })
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'ok', data: {
    resolution: { kind: 'unverified', repository: gitlabLinked, linkedRemoteId: '42' },
    unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  ipc.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'error', error: {
    code: PROVIDER_REPOSITORY_IDENTITY_CHANGED_CODE, message: 'project path reassigned',
  } })
  useToastStore().show({ key: `repository-issues:${path}`, kind: 'error', message: copy.loadFailed })
  expect(useToastStore().items).toHaveLength(1)

  const wrapper = mount(GcIssueIntake, { props: { repoPath: path } })
  await flushPromises()

  expect(ipc.mapLinkedProviderRepository).toHaveBeenCalledWith(gitlabAccount.connectionId, gitlabLinked.providerAccountId, gitlabLinked.fullPath, '42')
  expect(wrapper.get('[data-issues-state]').attributes('data-issues-state')).toBe('unavailable')
  expect(wrapper.text()).not.toContain(copy.unavailable)
  expect(ipc.listProviderIssues).not.toHaveBeenCalled()
  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items.some(item => item.text === copy.unavailable)).toBe(true)
})

it('loads issues for a connected remote without a cached provider repository', async () => {
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'ok', data: {
    resolution: { kind: 'unverified', repository: linked }, unrecognizedRemotes: [], unconnectedHosts: [],
  } })

  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/uncached' } })
  await flushPromises()

  expect(ipc.mapLinkedProviderRepository).toHaveBeenCalledWith(account.connectionId, linked.providerAccountId, linked.fullPath, null)
  expect(ipc.listProviderIssues).toHaveBeenCalledWith(repository, null, 'open')
  expect(wrapper.findAll('li')).toHaveLength(1)
})

it('offers an action to connect the matching account when no account is connected', async () => {
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'ok', data: {
    resolution: { kind: 'unconnectedHost' }, unrecognizedRemotes: [], unconnectedHosts: ['github.com'],
  } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()

  expect(wrapper.text()).not.toContain(copy.unconnectedHost)
  expect(useMessagesStore().items.filter(item => item.text === copy.unconnectedHost)).toHaveLength(1)
  expect(ipc.listProviderIssues).not.toHaveBeenCalled()
  await wrapper.findAll('button').find(button => button.text() === copy.connect)!.trigger('click')
  const shell = useShellStore()
  expect(shell.activeView).toBe('settings')
  expect(shell.settingsSection).toBe('accounts')
})

it('shows typed no-provider copy for a checkout without remotes', async () => {
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'ok', data: {
    resolution: { kind: 'noRemote' }, unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/constellation' } })
  await flushPromises()

  expect(wrapper.attributes('data-issues-state')).toBe('noProvider')
  expect(wrapper.text()).toContain(copy.noRemote)
  expect(wrapper.find('.issue-message').exists()).toBe(false)
  expect(ipc.listProviderIssues).not.toHaveBeenCalled()
  const messages = useMessagesStore().items
  expect(messages.filter(item => item.text === copy.noRemote)).toHaveLength(1)
  expect(messages.filter(item => item.severity === 'error')).toHaveLength(0)
})

it('shows typed unavailable when no repository is open', async () => {
  const wrapper = mount(GcIssueIntake, { props: { repoPath: null } })
  await flushPromises()

  expect(wrapper.get('[data-issues-state]').attributes('data-issues-state')).toBe('unavailable')
  expect(wrapper.text()).not.toContain(copy.noRepository)
  expect(useMessagesStore().items.filter(item => item.text === copy.noRepository)).toHaveLength(1)
  expect(ipc.resolveRepositoryProviderLink).not.toHaveBeenCalled()
})

it('queues keychain approval without an inline state', async () => {
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'error', error: {
    code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable,
  } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/keychain' } })
  await flushPromises()
  expect(wrapper.attributes('data-issues-state')).toBe('credentialStoreUnavailable')
  expect(wrapper.find('[data-ui="issues.credential-store-unavailable"]').exists()).toBe(false)
  expect(useMessagesStore().items.filter(item => item.text === CREDENTIAL_STORE_COPY.unavailable)).toHaveLength(0)
  expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', repoPath: '/repos/keychain' }])
  expect(wrapper.text()).not.toContain(CREDENTIAL_STORE_COPY.unavailable)
})

it.each(['error result', 'rejected promise'] as const)('waits for provider issue %s approval and reloads on focus', async delivery => {
  const pending = { code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable }
  if (delivery === 'error result') ipc.listProviderIssues.mockResolvedValueOnce({ status: 'error', error: pending })
  else ipc.listProviderIssues.mockRejectedValueOnce(pending)
  vi.spyOn(useProvidersStore(), 'retryWaitingAccounts').mockImplementation(async active => {
    await Promise.all(active().map(reload => reload()))
  })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()

  expect(wrapper.attributes('data-issues-state')).toBe('credentialStoreUnavailable')
  expect(wrapper.text()).not.toContain(copy.loadFailed)
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'credential-approval')).toHaveLength(1)
  expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'issues')).toHaveLength(0)
  expect(useMessagesStore().items.filter(item => item.severity === 'error')).toHaveLength(0)

  window.dispatchEvent(new Event('focus'))
  await vi.waitFor(() => expect(ipc.listProviderIssues).toHaveBeenCalledTimes(2))
  await flushPromises()
  expect(wrapper.attributes('data-issues-state')).toBe('ready')
  expect(wrapper.findAll('.issue-row')).toHaveLength(1)
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'credential-approval')).toHaveLength(0)
  expect(useMessagesStore().items.filter(item => item.severity === 'error')).toHaveLength(0)
})

it('waits for keychain approval before publishing simultaneous tracker results', async () => {
  const path = '/repos/next-git-gui'
  let resolveLink!: (value: unknown) => void
  ipc.resolveRepositoryProviderLink.mockImplementationOnce(() => new Promise(resolve => { resolveLink = resolve }))
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [
    { connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' },
  ] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [
    { repositoryPath: path, connectionId: 'work', prefixes: ['NGG', 'OTHER'] },
  ], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockImplementation(async (_path: string, _connection: string, prefix: string) =>
    ({ status: 'error', error: { code: prefix === 'NGG' ? CREDENTIAL_STORE_PENDING_CODE : 'provider',
      message: prefix === 'NGG' ? CREDENTIAL_STORE_COPY.unavailable : copy.connectionUnavailable } }))

  const wrapper = mount(GcIssueIntake, { props: { repoPath: path } })
  await vi.waitFor(() => expect(ipc.listOpenIssueTrackerIssues).toHaveBeenCalledTimes(2))
  await flushPromises()

  expect(wrapper.attributes('data-issues-state')).toBe('credentialStoreUnavailable')
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'credential-approval')).toHaveLength(1)
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'issues' && task.subject === copy.trackerLoading)).toHaveLength(1)
  expect(useMessagesStore().items.filter(item => item.text === copy.trackerFailed)).toHaveLength(0)
  expect(ipc.resolveRepositoryProviderLink).toHaveBeenCalledTimes(1)
  resolveLink({ status: 'ok', data: {
    resolution: { kind: 'resolved', repository: linked }, unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  await flushPromises()
  expect(wrapper.attributes('data-issues-state')).toBe('credentialStoreUnavailable')
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'credential-approval')).toHaveLength(1)
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'issues' && task.subject === copy.trackerLoading)).toHaveLength(1)
  expect(useMessagesStore().items.filter(item => item.text === copy.trackerFailed)).toHaveLength(0)
})

it.each(['connections', 'bindings'] as const)('keeps a simultaneous %s failure pending while keychain approval waits', async pending => {
  const path = '/repos/next-git-gui'
  const waiting = { status: 'error', error: { code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable } }
  const failure = { status: 'error', error: { code: 'provider', message: 'Tracker unavailable' } }
  ipc.listIssueTrackerConnections.mockResolvedValue(pending === 'connections' ? waiting : failure)
  ipc.getIssueTrackerBindings.mockResolvedValue(pending === 'bindings' ? waiting : failure)
  const wrapper = mount(GcIssueIntake, { props: { repoPath: path } })
  await flushPromises()

  expect(ipc.listIssueTrackerConnections).toHaveBeenCalledOnce()
  expect(ipc.getIssueTrackerBindings).toHaveBeenCalledOnce()
  expect(wrapper.attributes('data-issues-state')).toBe('credentialStoreUnavailable')
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'credential-approval')).toHaveLength(1)
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'issues' && task.subject === copy.trackerLoading)).toHaveLength(1)
  expect(useMessagesStore().items.filter(item => item.text === copy.trackerFailed)).toHaveLength(0)
  expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'issues')).toHaveLength(0)
})

it('keeps a standalone pending tracker read queued until focus retry succeeds', async () => {
  const path = '/repos/next-git-gui'
  const pending = { status: 'error', error: { code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable } }
  ipc.listIssueTrackerConnections.mockResolvedValueOnce(pending)
  vi.spyOn(useProvidersStore(), 'retryWaitingAccounts').mockImplementation(async active => {
    await Promise.all(active().map(reload => reload()))
  })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: path } })
  await flushPromises()

  const tasks = useBackgroundTasksStore()
  expect(wrapper.attributes('data-issues-state')).toBe('credentialStoreUnavailable')
  expect(tasks.queued.filter(task => task.kind === 'issues' && task.subject === copy.trackerLoading)).toHaveLength(1)
  expect(tasks.failures.filter(task => task.kind === 'issues')).toHaveLength(0)
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'issues')).toHaveLength(0)

  window.dispatchEvent(new Event('focus'))
  await vi.waitFor(() => expect(ipc.listIssueTrackerConnections).toHaveBeenCalledTimes(2))
  await flushPromises()
  expect(wrapper.attributes('data-issues-state')).toBe('ready')
  expect(tasks.tasks.filter(task => task.kind === 'issues' && task.subject === copy.trackerLoading)).toHaveLength(0)
  expect(tasks.failures.filter(task => task.kind === 'issues')).toHaveLength(0)
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'issues')).toHaveLength(0)
})
it('reports a locked keychain in Messages without a waiting job', async () => {
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'error', error: {
    code: CREDENTIAL_STORE_LOCKED_CODE, message: CREDENTIAL_STORE_COPY.locked,
  } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/locked' } })
  await flushPromises()
  expect(wrapper.text()).not.toContain(CREDENTIAL_STORE_COPY.locked)
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'credential-approval')).toHaveLength(0)
  expect(useMessagesStore().items.filter(item => item.text === CREDENTIAL_STORE_COPY.locked))
    .toMatchObject([{ severity: 'error' }])
})

it.each([
  { code: 'provider', kind: 'error' },
  { code: CREDENTIAL_STORE_UNAVAILABLE_CODE, kind: 'error' },
] as const)('keeps one $code account-list failure in the full issue intake', async ({ code, kind }) => {
  const detail = 'account listing unavailable'
  ipc.listProviderAccounts.mockResolvedValue({ status: 'error', error: { code, message: detail } })

  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()

  expect(wrapper.get('[data-issues-state]').attributes('data-issues-state')).toBe(kind)
  expect(useMessagesStore().items).toMatchObject([{
    key: PROVIDER_ACCOUNT_LOAD_TOAST_KEY, severity: 'error', text: PROVIDER_COPY.operationFailed,
    detail, count: 1,
  }])
  expect(useToastStore().items).toHaveLength(0)
  expect(ipc.mapLinkedProviderRepository).not.toHaveBeenCalled()
})

it('shows a typed unavailable remote session without a provider error toast', async () => {
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'error', error: {
    code: 'remote_session_unavailable', message: 'remote session retired',
  } })
  const endpoint = 'remote://session/grant'
  const wrapper = mount(GcIssueIntake, { props: { repoPath: endpoint } })
  await flushPromises()

  expect(ipc.resolveRepositoryProviderLink).toHaveBeenCalledWith(endpoint)
  expect(wrapper.get('[data-issues-state]').attributes('data-issues-state')).toBe('unavailable')
  expect(wrapper.text()).not.toContain(copy.remoteSessionUnavailable)
  expect(useMessagesStore().items.some(item => item.text === copy.remoteSessionUnavailable)).toBe(true)
  expect(ipc.listBranches).not.toHaveBeenCalled()
  expect(ipc.mapLinkedProviderRepository).not.toHaveBeenCalled()
  expect(ipc.listProviderIssues).not.toHaveBeenCalled()
  expect(ipc.getIssueTrackerBindings).not.toHaveBeenCalled()
})

it('surfaces an ungranted remote branch repository as authorization', async () => {
  const endpoint = 'remote://session/grant'
  ipc.listBranches.mockRejectedValueOnce({ code: 'repository_not_in_session', message: 'grant denied' })

  const wrapper = mount(GcIssueIntake, { props: { repoPath: endpoint } })
  await flushPromises()

  expect(ipc.listBranches).toHaveBeenCalledWith(endpoint)
  expect(wrapper.get('[data-issues-state]').attributes('data-issues-state')).toBe('authorization')
  expect(wrapper.text()).not.toContain(copy.authorization)
  expect(useMessagesStore().items.some(item => item.text === copy.authorization)).toBe(true)
  expect(useMessagesStore().items.some(item => item.text === copy.loadFailed)).toBe(false)
})

it('toasts a rejected branch IPC failure for a live remote session', async () => {
  const endpoint = 'remote://session/grant'
  ipc.listBranches.mockRejectedValueOnce(new Error('IPC failed'))

  mount(GcIssueIntake, { props: { repoPath: endpoint } })
  await flushPromises()

  expect(ipc.listBranches).toHaveBeenCalledWith(endpoint)
  expect(useToastStore().items).toEqual([expect.objectContaining({
    key: `repository-issues:branches:${endpoint}:`, kind: 'error', message: copy.loadFailed,
  })])
})

it('shows unavailable without a toast when a remote branch path vanishes', async () => {
  const endpoint = 'remote://session/grant'
  ipc.listBranches.mockRejectedValueOnce({ code: 'repository_path_unavailable', message: 'path vanished' })

  const wrapper = mount(GcIssueIntake, { props: { repoPath: endpoint } })
  await flushPromises()

  expect(wrapper.get('[data-issues-state]').attributes('data-issues-state')).toBe('unavailable')
  expect(wrapper.text()).not.toContain(copy.unavailable)
  expect(useMessagesStore().items.some(item => item.text === copy.unavailable)).toBe(true)
})

it('toasts a remote protocol refusal from listBranches', async () => {
  const endpoint = 'remote://session/grant'
  ipc.listBranches.mockResolvedValueOnce({ status: 'error', error: {
    code: 'remote_protocol', message: 'invalid server envelope',
  } })

  mount(GcIssueIntake, { props: { repoPath: endpoint } })
  await flushPromises()

  expect(useToastStore().items).toEqual([expect.objectContaining({
    key: `repository-issues:branches:${endpoint}:`, kind: 'error', message: copy.loadFailed,
  })])
})

it('loads provider issues for a remote endpoint without looking up local tracker bindings', async () => {
  const endpoint = 'remote://session/grant'
  const wrapper = mount(GcIssueIntake, { props: { repoPath: endpoint } })
  await flushPromises()

  expect(ipc.resolveRepositoryProviderLink).toHaveBeenCalledWith(endpoint)
  expect(ipc.listProviderIssues).toHaveBeenCalledWith(repository, null, 'open')
  expect(ipc.getIssueTrackerBindings).not.toHaveBeenCalled()
  expect(wrapper.findAll('li')).toHaveLength(1)
  expect(useToastStore().items).toEqual([])
})

it('shows a missing local repository without provider or branch error toasts', async () => {
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'ok', data: {
    resolution: { kind: 'unavailable' }, unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  ipc.listBranches.mockResolvedValueOnce({ status: 'error', error: {
    code: 'repository_not_found', message: 'repository missing',
  } })
  ipc.getIssueTrackerBindings.mockResolvedValueOnce({ status: 'error', error: {
    code: 'repository_not_found', message: 'repository missing',
  } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/missing' } })
  await flushPromises()

  expect(wrapper.text()).not.toContain(copy.unavailable)
  expect(useMessagesStore().items.some(item => item.text === copy.unavailable)).toBe(true)
})

it('toasts repository mapping failures after resolving a connected account', async () => {
  ipc.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Access expired' } })

  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()

  expect(wrapper.text()).not.toContain(copy.loadFailed)
  expect(wrapper.text()).not.toContain('Access expired')
  expect(useToastStore().items).toEqual([expect.objectContaining({
    key: 'repository-issues:/repos/next-git-gui', kind: 'error',
    message: copy.loadFailed, details: copy.providerUnavailable,
  })])
  expect(ipc.listProviderIssues).not.toHaveBeenCalled()
})

it('toasts thrown repository resolution failures', async () => {
  ipc.resolveRepositoryProviderLink.mockRejectedValueOnce(new Error('Connection unavailable'))

  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()

  expect(wrapper.text()).not.toContain('Connection unavailable')
  expect(useToastStore().items).toEqual([expect.objectContaining({
    kind: 'error', message: copy.loadFailed, details: copy.providerUnavailable,
  })])
})

it('pages provider issues and records a failed refresh in Background jobs and the message centre', async () => {
  ipc.listProviderIssues.mockResolvedValueOnce({ status: 'ok', data: { items: [issue], nextCursor: 'https://api.github.com/page=2' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('.pages button:last-child').trigger('click')
  await flushPromises()
  expect(ipc.listProviderIssues).toHaveBeenLastCalledWith(repository, 'https://api.github.com/page=2', 'open')

  ipc.listProviderIssues.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Denied' } })
  await wrapper.get('[data-ui="issues.refresh"]').trigger('click')
  await flushPromises()
  expect(ipc.getIssueTrackerBindings).toHaveBeenNthCalledWith(1, '/repos/next-git-gui', false)
  expect(ipc.getIssueTrackerBindings).toHaveBeenNthCalledWith(2, '/repos/next-git-gui', true)
  expect(useBackgroundTasksStore().failures).toHaveLength(1)
  expect(useToastStore().items).toHaveLength(1)
  expect(useMessagesStore().items).toEqual([expect.objectContaining({
    severity: 'error', text: copy.loadFailed, count: 1,
  })])
  expect(wrapper.text()).not.toContain('Denied')
  expect(wrapper.findAll('li')).toHaveLength(1)
})

it('offers Next when a pull-request-only scan has more provider pages', async () => {
  const following = 'https://api.github.com/repos/exploshot/next-git-gui/issues?per_page=100&state=open&page=11'
  ipc.listProviderIssues.mockResolvedValueOnce({ status: 'ok', data: { items: [], nextCursor: following } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()

  expect(wrapper.text()).toContain(copy.continue)
  expect(wrapper.text()).not.toContain(copy.empty)
  expect(wrapper.get('.pages button:last-child').attributes('disabled')).toBeUndefined()

  await wrapper.get('.pages button:last-child').trigger('click')
  await flushPromises()

  expect(ipc.listProviderIssues).toHaveBeenLastCalledWith(repository, following, 'open')
  expect(wrapper.findAll('li')).toHaveLength(1)
  expect(wrapper.text()).not.toContain(copy.continue)
})

it('retains Previous after a failed request and restores the prior page on retry', async () => {
  const following = 'https://api.github.com/repos/exploshot/next-git-gui/issues?per_page=100&state=open&page=2'
  const laterIssue = { ...issue, number: 974, title: 'Later issue' }
  ipc.listProviderIssues.mockResolvedValueOnce({ status: 'ok', data: { items: [issue], nextCursor: following } })
  ipc.listProviderIssues.mockResolvedValueOnce({ status: 'ok', data: { items: [laterIssue], nextCursor: null } })
  ipc.listProviderIssues.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Previous denied' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('.pages button:last-child').trigger('click')
  await flushPromises()
  await wrapper.get('.pages button:first-child').trigger('click')
  await flushPromises()

  expect(ipc.listProviderIssues).toHaveBeenLastCalledWith(repository, null, 'open')
  expect(wrapper.text()).toContain('Later issue')
  expect(wrapper.get('.pages button:first-child').attributes('disabled')).toBeUndefined()
  expect(wrapper.text()).not.toContain('Previous denied')
  expect(useToastStore().items).toEqual([expect.objectContaining({
    kind: 'error', message: copy.loadFailed, details: copy.providerUnavailable,
  })])

  await wrapper.get('.pages button:first-child').trigger('click')
  await flushPromises()

  expect(wrapper.text()).toContain(issue.title)
  expect(wrapper.text()).not.toContain('Later issue')
  expect(wrapper.get('.pages button:first-child').attributes('disabled')).toBeDefined()
})

it('loads GitHub and automatically resolved YouTrack issues together', async () => {
  const trackerIssue = { connectionId: 'work', issueId: 'NGG-978', summary: 'Multi-source issues',
    project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null, state: { name: 'Open', color: null }, stateCategory: 'open',
    priority: null, assignees: [{ login: 'exploshot', name: 'ExploShot', avatar: null }], labels: [],
    dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null }
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{ repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: { kind: 'fresh', issues: [trackerIssue], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1 } })
  ipc.listAssignedIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: { kind: 'fresh', issues: [trackerIssue], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1 } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('li')).toHaveLength(2)
  expect(wrapper.text()).toContain(copy.github)
  expect(wrapper.text()).toContain(copy.youtrack)
  expect(ipc.listOpenIssueTrackerIssues).toHaveBeenCalledWith('/repos/next-git-gui', 'work', 'NGG', 0)
  await wrapper.get('[aria-label="Issue filter"]').setValue('assigned')
  await flushPromises()
  expect(ipc.listAssignedIssueTrackerIssues).toHaveBeenCalledWith('/repos/next-git-gui', 'work', 'NGG', 0)
  expect(wrapper.findAll('li')).toHaveLength(2)
  expect(wrapper.text()).toContain(issue.title)
  expect(wrapper.text()).toContain('NGG-978')
  await wrapper.get('[data-source="youtrack"] [data-ui="issue.start"]').trigger('click')
  await flushPromises()
  expect(ipc.createBranch).toHaveBeenCalledWith('/repos/next-git-gui', { branchName: 'issue/NGG-978-multi-source-issues', startPoint: 'HEAD' })
  await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
  await flushPromises()
  expect(wrapper.text()).not.toContain('NGG-978')
  expect(wrapper.text()).toContain(copy.empty)
})

it('refreshes bound tracker issues when the repository has no provider link', async () => {
  const trackerIssue = { connectionId: 'work', issueId: 'NGG-978', summary: 'Tracker issue',
    project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null, state: { name: 'Open', color: null }, stateCategory: 'open',
    priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null }
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'ok', data: {
    resolution: { kind: 'unconnectedHost' }, unrecognizedRemotes: [], unconnectedHosts: ['tracker.example'],
  } })
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{ repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: { kind: 'fresh', issues: [trackerIssue], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1 } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()

  expect(wrapper.findAll('[data-source="youtrack"]').length).toBeGreaterThanOrEqual(1)
  expect(wrapper.get('[data-ui="issues.refresh"]').text()).toBe(copy.refresh)
  await wrapper.get('[data-ui="issues.refresh"]').trigger('click')
  await flushPromises()

  expect(ipc.getIssueTrackerBindings).toHaveBeenNthCalledWith(2, '/repos/next-git-gui', true)
  expect(ipc.listOpenIssueTrackerIssues).toHaveBeenCalledTimes(2)
})

it('keeps GitHub issues visible when the YouTrack source fails', async () => {
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{ repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: { kind: 'unavailable', reason: 'permissionDenied', lookupFailures: [] } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('li')).toHaveLength(1)
  expect(wrapper.text()).toContain(issue.title)
  expect(wrapper.text()).not.toContain(copy.permissionDenied)
  expect(useMessagesStore().items.some(item => item.text === copy.trackerFailed && item.detail === copy.permissionDenied)).toBe(true)
})

it.each(['error result', 'rejected promise'] as const)(
  'keeps the provider issue job queued through %s busy capacity until recovery', async delivery => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    try {
      const path = '/repos/next-git-gui'
      const busy = { code: TRANSIENT_ERROR_CODE.schedulerSaturated, message: 'Provider capacity busy.' }
      const busyReads = TRANSIENT_READ_RETRY.attempts + 2
      for (let attempt = 0; attempt < busyReads; attempt += 1) {
        if (delivery === 'error result') ipc.listProviderIssues.mockResolvedValueOnce({ status: 'error', error: busy })
        else ipc.listProviderIssues.mockRejectedValueOnce(busy)
      }
      const wrapper = mount(GcIssueIntake, { props: { repoPath: path } })
      await flushPromises()
      const shortWindow = Array.from({ length: busyReads - 1 }, (_, attempt) =>
        TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** attempt)
        .reduce((total, delay) => total + delay, 0)
      await vi.advanceTimersByTimeAsync(shortWindow)
      await flushPromises()
      expect(ipc.listProviderIssues).toHaveBeenCalledTimes(busyReads)
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'issues' && task.repoPath === path
        && task.subject === repository.fullPath)).toHaveLength(1)
      expect(useMessagesStore().items.filter(item => item.failure?.code === busy.code)).toHaveLength(0)
      expect(wrapper.text()).not.toContain(issue.title)

      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
        * TRANSIENT_READ_RETRY.multiplier ** (busyReads - 1))
      await flushPromises()
      expect(ipc.listProviderIssues).toHaveBeenCalledTimes(busyReads + 1)
      expect(wrapper.text()).toContain(issue.title)
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'issues' && task.repoPath === path
        && task.subject === repository.fullPath)).toHaveLength(0)
      expect(useMessagesStore().items.filter(item => item.failure?.code === busy.code)).toHaveLength(0)
      wrapper.unmount()
    } finally { vi.useRealTimers() }
  })

it.each([TRANSIENT_ERROR_CODE.providerLeaseBusy, TRANSIENT_ERROR_CODE.repositoryScopeBusy])(
  'keeps a %s provider link waiting until the lease clears and fills the issues pane', async code => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    try {
      const busyReads = TRANSIENT_READ_RETRY.attempts * 4
      for (let attempt = 0; attempt < busyReads; attempt += 1) {
        ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'error', error: { code, message: 'Provider link busy.' } })
      }
      const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
      await flushPromises()
      for (let attempt = 1; attempt <= busyReads; attempt += 1) {
        expect(wrapper.text()).not.toContain(issue.title)
        expect(useMessagesStore().items.filter(item => item.failure?.code === code)).toHaveLength(0)
        await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
      }
      await flushPromises()

      expect(ipc.resolveRepositoryProviderLink).toHaveBeenCalledTimes(busyReads + 1)
      expect(ipc.listProviderIssues).toHaveBeenCalledWith(repository, null, 'open')
      expect(wrapper.attributes('data-issues-state')).toBe('ready')
      expect(wrapper.text()).toContain(issue.title)
      expect(useMessagesStore().items.filter(item => item.severity === 'error')).toHaveLength(0)
      expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'issues')).toHaveLength(0)
      wrapper.unmount()
    } finally { vi.useRealTimers() }
  })

it('keeps tracker binding requests queued beyond the short busy retry window', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  try {
    const busy = { status: 'error', error: { code: 'repository_scope_busy', message: 'Tracker busy.' } }
    const attempts = TRANSIENT_READ_RETRY.attempts + 2
    ipc.getIssueTrackerBindings.mockReset()
    for (let attempt = 0; attempt < attempts; attempt += 1) {
      ipc.getIssueTrackerBindings.mockResolvedValueOnce(busy)
    }
    ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [], lookupFailures: [] } })
    const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
    const retryDelay = Array.from({ length: attempts }, (_, attempt) =>
      TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** attempt)
      .reduce((total, delay) => total + delay, 0)
    await vi.advanceTimersByTimeAsync(retryDelay)
    await flushPromises()

    expect(ipc.getIssueTrackerBindings).toHaveBeenCalledTimes(attempts + 1)
    expect(useMessagesStore().items.filter(item => item.text === copy.trackerFailed)).toHaveLength(0)
    expect(useBackgroundTasksStore().failures.filter(item => item.kind === 'issues')).toHaveLength(0)
    wrapper.unmount()
  } finally { vi.useRealTimers() }
})

it('keeps a busy branch scan pending until mentions can load', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  try {
    const path = '/repos/next-git-gui'
    const busy = { status: 'error', error: { code: TRANSIENT_ERROR_CODE.schedulerSaturated, message: 'Branch scan busy.' } }
    const busyReads = TRANSIENT_READ_RETRY.attempts + 2
    for (let attempt = 0; attempt < busyReads; attempt += 1) ipc.listBranches.mockResolvedValueOnce(busy)
    ipc.listBranches.mockResolvedValue({ status: 'ok', data: [
      { name: 'issue/973-fix', kind: 'localBranch', remoteName: null },
    ] })
    const wrapper = mount(GcIssueIntake, { props: { repoPath: path } })
    await flushPromises()
    const shortWindow = Array.from({ length: busyReads - 1 }, (_, attempt) =>
      TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** attempt)
      .reduce((total, delay) => total + delay, 0)
    await vi.advanceTimersByTimeAsync(shortWindow)
    expect(ipc.listBranches).toHaveBeenCalledTimes(busyReads)
    expect(useBackgroundTasksStore().failures.filter(item => item.kind === 'issues')).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.failure?.code === busy.error.code)).toHaveLength(0)

    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
      * TRANSIENT_READ_RETRY.multiplier ** (busyReads - 1))
    await flushPromises()
    await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
    await flushPromises()
    expect(ipc.listBranches).toHaveBeenCalledTimes(busyReads + 1)
    expect(wrapper.findAll('[data-source="github"]')).toHaveLength(1)
    expect(useBackgroundTasksStore().failures.filter(item => item.kind === 'issues')).toHaveLength(0)
    expect(useMessagesStore().items.filter(item => item.failure?.code === busy.error.code)).toHaveLength(0)
    wrapper.unmount()
  } finally { vi.useRealTimers() }
})

it('toasts a failed detected project lookup without a binding while keeping GitHub issues visible', async () => {
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [
    { connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' },
  ] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [], lookupFailures: [
    { connectionId: 'work', projectKey: 'NGG', reason: 'network' },
    { connectionId: 'work', projectKey: 'OTHER', reason: 'network' },
  ] } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('[data-source="github"]')).toHaveLength(1)
  expect(ipc.listOpenIssueTrackerIssues).not.toHaveBeenCalled()
  expect(useMessagesStore().items.filter(item => item.text === copy.trackerFailed && item.detail === copy.network)).toHaveLength(1)
  await wrapper.get('[data-ui="issues.refresh"]').trigger('click')
  await flushPromises()
  expect(ipc.getIssueTrackerBindings).toHaveBeenNthCalledWith(2, '/repos/next-git-gui', true)
  expect(useMessagesStore().items.filter(item => item.text === copy.trackerFailed && item.detail === copy.network)).toHaveLength(1)
})

it('keeps distinct tracker connection failures and clears them after retry', async () => {
  const path = '/repos/next-git-gui'
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [
    { connectionId: 'first', baseUrl: 'https://first.example/', label: 'First' },
    { connectionId: 'second', baseUrl: 'https://second.example/', label: 'Second' },
  ] })
  ipc.getIssueTrackerBindings
    .mockResolvedValueOnce({ status: 'ok', data: { bindings: [], lookupFailures: [
      { connectionId: 'first', projectKey: 'ONE', reason: 'network' },
      { connectionId: 'second', projectKey: 'TWO', reason: 'network' },
    ] } })
    .mockResolvedValueOnce({ status: 'ok', data: { bindings: [], lookupFailures: [] } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: path } })
  await flushPromises()

  expect(ipc.getIssueTrackerBindings).toHaveBeenCalledTimes(1)
  const failures = useMessagesStore().items.filter(item => item.text === copy.trackerFailed)
  expect(failures).toHaveLength(2)
  expect(failures.map(item => item.identity.subject)).toEqual([
    JSON.stringify([path, 'tracker-list', 'first', '']),
    JSON.stringify([path, 'tracker-list', 'second', '']),
  ])
  expect(failures.map(item => item.action?.identity)).toEqual([
    trackerIssueToastKey(path, 'list'), trackerIssueToastKey(path, 'list'),
  ])
  expect(failures.map(item => [item.detail, item.count])).toEqual([
    [copy.network, 1], [copy.network, 1],
  ])
  expect(groupMessageRows(failures)).toMatchObject([{ count: 2, members: [{}, {}] }])
  await wrapper.get('[data-ui="issues.refresh"]').trigger('click')
  await flushPromises()

  expect(ipc.getIssueTrackerBindings).toHaveBeenCalledTimes(2)
  expect(useMessagesStore().items.filter(item => item.text === copy.trackerFailed)).toHaveLength(0)
})

it('replaces a recovered tracker connection failure with the still failing connection', async () => {
  const path = '/repos/next-git-gui'
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [
    { connectionId: 'first', baseUrl: 'https://first.example/', label: 'First' },
    { connectionId: 'second', baseUrl: 'https://second.example/', label: 'Second' },
  ] })
  ipc.getIssueTrackerBindings
    .mockResolvedValueOnce({ status: 'ok', data: { bindings: [], lookupFailures: [
      { connectionId: 'first', projectKey: 'ONE', reason: 'network' },
      { connectionId: 'second', projectKey: 'TWO', reason: 'network' },
    ] } })
    .mockResolvedValueOnce({ status: 'ok', data: { bindings: [], lookupFailures: [
      { connectionId: 'second', projectKey: 'TWO', reason: 'network' },
    ] } })
    .mockResolvedValueOnce({ status: 'ok', data: { bindings: [], lookupFailures: [] } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: path } })
  await flushPromises()

  const initial = useMessagesStore().items.filter(item => item.text === copy.trackerFailed)
  expect(initial).toHaveLength(2)
  expect(initial.map(item => item.identity.subject)).toEqual([
    JSON.stringify([path, 'tracker-list', 'first', '']),
    JSON.stringify([path, 'tracker-list', 'second', '']),
  ])
  await wrapper.get('[data-ui="issues.refresh"]').trigger('click')
  await flushPromises()

  const remaining = useMessagesStore().items.filter(item => item.text === copy.trackerFailed)
  expect(remaining).toHaveLength(1)
  expect(remaining[0]?.identity.subject).toBe(JSON.stringify([path, 'tracker-list', 'second', '']))
  expect(remaining[0]?.count).toBe(1)
  await wrapper.get('[data-ui="issues.refresh"]').trigger('click')
  await flushPromises()
  expect(useMessagesStore().items.filter(item => item.text === copy.trackerFailed)).toHaveLength(0)
})

it('renders a valid tracker project and toasts one mapped failure for another detected key', async () => {
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [
    { connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' },
  ] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{
    repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['ABC', 'NGG'],
  }], lookupFailures: [] } })
  const lookupFailures = [{ connectionId: 'work', projectKey: 'ABC', reason: 'network' }]
  ipc.listOpenIssueTrackerIssues.mockImplementation(async (_path: string, _connectionId: string, projectKey: string) => ({
    status: 'ok', data: projectKey === 'ABC'
      ? { kind: 'unavailable', reason: 'network', lookupFailures: lookupFailures }
      : { kind: 'fresh', issues: [{ connectionId: 'work', issueId: 'NGG-978', summary: 'Valid project issue',
        project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null, state: null, stateCategory: 'open', priority: null,
        assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null }], records: [], lookupFailures: lookupFailures,
        nextOffset: null, fetchedAtMillis: 1 },
  }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(1)
  expect(wrapper.text()).toContain('Valid project issue')
  expect(wrapper.text()).not.toContain(copy.network)
  expect(useMessagesStore().items.some(item => item.text === copy.trackerFailed && item.detail === copy.network)).toBe(true)
})

it('detects once and shows one typed toast for sixteen failed project keys', async () => {
  const prefixes = Array.from({ length: 16 }, (_, index) => `A${index}`)
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [
    { connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' },
  ] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{
    repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes,
  }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: {
    kind: 'unavailable', reason: { kind: 'rateLimited', retryAfterSeconds: 5 }, lookupFailures: prefixes.map(projectKey => ({
      connectionId: 'work', projectKey, reason: 'network',
    })),
  } })
  mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(ipc.getIssueTrackerBindings).toHaveBeenCalledTimes(1)
  expect(ipc.listOpenIssueTrackerIssues).toHaveBeenCalledTimes(prefixes.length)
  expect(useMessagesStore().items.filter(item => item.text === copy.trackerFailed)).toHaveLength(1)
})

it('keeps YouTrack issues visible when the GitHub source fails', async () => {
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{ repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: { kind: 'fresh', issues: [{
    connectionId: 'work', issueId: 'NGG-978', summary: 'Multi-source issues', project: { key: 'NGG', name: 'GitVane', icon: null },
    issueType: null, state: null, stateCategory: 'open', priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null,
  }], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1 } })
  ipc.listProviderIssues.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'GitHub unavailable' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(1)
  expect(wrapper.text()).toContain('NGG-978')
  expect(wrapper.text()).not.toContain('GitHub unavailable')
  expect(useToastStore().items).toEqual([expect.objectContaining({ message: copy.loadFailed, details: copy.providerUnavailable })])
})

it('starts an issue branch from HEAD and toasts a creation refusal', async () => {
  ipc.createBranch.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Branch already exists' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-ui="issue.start"]').trigger('click')
  expect(ipc.createBranch).toHaveBeenCalledWith('/repos/next-git-gui', { branchName: 'issue/973-script-alert-1-script', startPoint: 'HEAD' })
  expect(useToastStore().items).toEqual([expect.objectContaining({ message: copy.branchFailed })])
  expect(useMessagesStore().items.filter(item => item.text === copy.branchFailed)).toHaveLength(1)
})

it('does not show an issue branch failure after switching repositories', async () => {
  const createBranchRequest: { reject?: (reason?: unknown) => void } = {}
  ipc.createBranch.mockImplementationOnce(() => new Promise((_, reject) => { createBranchRequest.reject = reject }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-ui="issue.start"]').trigger('click')
  expect(ipc.createBranch).toHaveBeenCalledTimes(1)
  await wrapper.setProps({ repoPath: '/repos/other' })
  await flushPromises()
  if (createBranchRequest.reject === undefined) throw new Error('Expected issue branch creation to start')
  createBranchRequest.reject(new Error('Branch creation failed'))
  await flushPromises()

  expect(useToastStore().items.filter(item => item.key === 'issue-branch:/repos/next-git-gui')).toHaveLength(0)
})

it.each(['switch', 'unmount'])('does not refresh issues after Start work repository refresh when the view %s', async action => {
  let finishRefresh: (() => void) | undefined
  const repositoryRefresh = vi.spyOn(useRepositoryStore(), 'refreshRepository').mockImplementation(() => new Promise(resolve => {
    finishRefresh = () => resolve(true)
  }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-ui="issue.start"]').trigger('click')
  await flushPromises()
  expect(repositoryRefresh).toHaveBeenCalledTimes(1)
  expect(finishRefresh).toBeDefined()

  if (action === 'switch') {
    await wrapper.setProps({ repoPath: '/repos/other' })
    await flushPromises()
  } else wrapper.unmount()
  const bindingCalls = ipc.getIssueTrackerBindings.mock.calls.length
  const providerCalls = ipc.listProviderIssues.mock.calls.length
  finishRefresh!()
  await flushPromises()

  expect(ipc.getIssueTrackerBindings).toHaveBeenCalledTimes(bindingCalls)
  expect(ipc.listProviderIssues).toHaveBeenCalledTimes(providerCalls)
})

it('keeps a newly started issue visible under Mentioned in branches', async () => {
  ipc.createBranch.mockImplementation(async (_path: string, options: { branchName: string }) => {
    ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name: options.branchName, kind: 'localBranch', remoteName: null }] })
    return { status: 'ok', data: null }
  })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-ui="issue.start"]').trigger('click')
  await flushPromises()
  await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
  await flushPromises()
  expect(wrapper.findAll('[data-source="github"]')).toHaveLength(1)
  expect(ipc.createBranch).toHaveBeenCalledWith('/repos/next-git-gui', { branchName: 'issue/973-script-alert-1-script', startPoint: 'HEAD' })
  expect(ipc.listProviderIssues).toHaveBeenCalledTimes(2)
})

it.each(['origin', 'team/fork'])('keeps a remote-only Start work issue from %s under Mentioned in branches', async remoteName => {
  const name = `${remoteName}/issue/973-fix`
  ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name, kind: 'remoteBranch', remoteName }] })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
  await flushPromises()
  expect(wrapper.findAll('[data-source="github"]')).toHaveLength(1)
  expect(wrapper.text()).toContain(issue.title)
})

it('looks up a closed GitHub issue mentioned by multiple branches without fetching it twice', async () => {
  const closed = { ...issue, number: 978, id: '978', title: 'Closed GitHub issue', state: 'closed' }
  ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name: 'fix/#978', kind: 'localBranch', remoteName: null }, { name: 'review/#978', kind: 'remoteBranch', remoteName: 'review' }] })
  ipc.getProviderIssue.mockResolvedValue({ status: 'ok', data: closed })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue source"]').setValue('github')
  await wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === copy.closed)!.trigger('click')
  await flushPromises()
  expect(useProvidersStore().getIssue).toHaveBeenCalledTimes(1)
  expect(useProvidersStore().getIssue).toHaveBeenCalledWith(repository, 978)
  expect(wrapper.findAll('[data-source="github"]')).toHaveLength(1)
  expect(wrapper.text()).toContain('Closed GitHub issue')
  expect(wrapper.text()).toContain('closed')
})

it.each(['gitHub', 'gitLab'] as const)('lists unmentioned closed %s issues from the selected provider', async kind => {
  const selectedAccount = kind === 'gitHub' ? account : { ...account, connectionId: 'gitlab|2', kind: 'gitLab',
    apiOrigin: 'https://gitlab.com/api/v4', webOrigin: 'https://gitlab.com' }
  const selectedRepository = { ...repository, connectionId: selectedAccount.connectionId }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [selectedAccount], unavailable: [] } })
  ipc.mapLinkedProviderRepository.mockResolvedValue({ status: 'ok', data: { repository: selectedRepository } })
  const closed = { ...issue, number: 978, id: '978', title: 'Unmentioned closed issue', state: 'closed', source: kind }
  ipc.listProviderIssues.mockImplementation(async (_target: unknown, _cursor: unknown, state: string) => ({
    status: 'ok', data: { items: state === 'closed' ? [closed] : [issue], nextCursor: null },
  }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue source"]').setValue(kind === 'gitHub' ? 'github' : 'gitlab')
  await wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === copy.closed)!.trigger('click')
  await flushPromises()

  expect(ipc.listProviderIssues).toHaveBeenLastCalledWith(selectedRepository, null, 'closed')
  expect(ipc.getProviderIssue).not.toHaveBeenCalled()
  expect(wrapper.findAll('.issue-row')).toHaveLength(1)
  expect(wrapper.text()).toContain('Unmentioned closed issue')
})

it.each([
  [ISSUE_STATE_IDS.open, ISSUE_STATE_IDS.closed],
  [ISSUE_STATE_IDS.closed, ISSUE_STATE_IDS.open],
] as const)('supersedes a pending %s provider load when selecting %s', async (from, to) => {
  const closed = { ...issue, number: 978, id: '978', title: 'Closed provider issue', state: ISSUE_STATE_IDS.closed }
  const selected = to === ISSUE_STATE_IDS.closed ? closed : issue
  const stale = from === ISSUE_STATE_IDS.closed ? closed : issue
  let finishStale: ((value: unknown) => void) | undefined
  ipc.listProviderIssues.mockImplementation((_target: unknown, _cursor: unknown, state: string) => state === from
    ? new Promise(resolve => { finishStale = resolve })
    : Promise.resolve({ status: 'ok', data: { items: [selected], nextCursor: null } }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue source"]').setValue('github')
  if (from === ISSUE_STATE_IDS.closed) {
    await wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === copy.closed)!.trigger('click')
    await flushPromises()
  }
  expect(finishStale).toBeDefined()

  await wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === ISSUE_STATE_OPTIONS.find(option => option.id === to)?.label)!.trigger('click')
  await flushPromises()
  expect(ipc.listProviderIssues).toHaveBeenLastCalledWith(repository, null, to)
  expect(wrapper.findAll('.issue-row')).toHaveLength(1)
  expect(wrapper.get('.issue-row').text()).toContain(selected.title)

  finishStale!({ status: 'ok', data: { items: [stale], nextCursor: null } })
  await flushPromises()
  expect(wrapper.findAll('.issue-row')).toHaveLength(1)
  expect(wrapper.get('.issue-row').text()).toContain(selected.title)
  expect(useBackgroundTasksStore().tasks).toHaveLength(0)
})

it('abandons a stale closed provider failure when switching to YouTrack', async () => {
  let finishClosed: ((value: unknown) => void) | undefined
  ipc.listProviderIssues.mockImplementation((_target: unknown, _cursor: unknown, state: string) => state === 'closed'
    ? new Promise(resolve => { finishClosed = resolve })
    : Promise.resolve({ status: 'ok', data: { items: [issue], nextCursor: null } }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue source"]').setValue('github')
  await wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === copy.closed)!.trigger('click')
  await flushPromises()
  await wrapper.get('[aria-label="Issue source"]').setValue('youtrack')
  finishClosed!({ status: 'error', error: { code: 'provider', message: 'Old closed request failed' } })
  await flushPromises()

  expect(useBackgroundTasksStore().failures).toHaveLength(0)
  expect(useMessagesStore().items.some(item => item.text === copy.loadFailed)).toBe(false)
  expect(wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === copy.closed)!.attributes('disabled')).toBeDefined()
  await wrapper.get('[aria-label="Issue source"]').setValue('github')
  await flushPromises()
  expect(ipc.listProviderIssues).toHaveBeenLastCalledWith(repository, null, ISSUE_STATE_IDS.open)
  expect(wrapper.get('.issue-row').text()).toContain(issue.title)
})

it('looks up a closed GitLab issue mentioned by a branch', async () => {
  const gitlabAccount = { ...account, connectionId: 'gitlab|2', kind: 'gitLab', accountId: '2',
    login: 'reviewer', apiOrigin: 'https://gitlab.com/api/v4', webOrigin: 'https://gitlab.com', providerAccountId: 'provider_account:2' }
  const gitlabLinked = { providerAccountId: gitlabAccount.providerAccountId, host: 'gitlab.com', fullPath: 'group/project' }
  const gitlabRepository = { ...repository, connectionId: gitlabAccount.connectionId, fullPath: gitlabLinked.fullPath,
    webUrl: 'https://gitlab.com/group/project' }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [gitlabAccount], unavailable: [] } })
  ipc.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: {
    resolution: { kind: 'resolved', repository: gitlabLinked }, unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  ipc.mapLinkedProviderRepository.mockResolvedValue({ status: 'ok', data: { repository: gitlabRepository } })
  ipc.listProviderIssues.mockResolvedValue({ status: 'ok', data: { items: [], nextCursor: null } })
  ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name: 'group/project#47', kind: 'localBranch', remoteName: null }] })
  ipc.getProviderIssue.mockResolvedValue({ status: 'ok', data: { ...issue, number: 47, id: '47', title: 'Closed GitLab issue',
    state: 'closed', source: 'gitLab', webUrl: 'https://gitlab.com/group/project/-/issues/47' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/project' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue source"]').setValue('gitlab')
  await wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === copy.closed)!.trigger('click')
  await flushPromises()
  expect(useProvidersStore().getIssue).toHaveBeenCalledWith(gitlabRepository, 47)
  expect(wrapper.findAll('[data-source="gitlab"]')).toHaveLength(1)
  expect(wrapper.text()).toContain('Closed GitLab issue')
  expect(wrapper.text()).toContain('closed')
})

it('keeps Closed unavailable for YouTrack with Assigned selected', async () => {
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{
    repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'],
  }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: {
    kind: 'fresh', issues: [], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1,
  } })
  ipc.listAssignedIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: {
    kind: 'fresh', issues: [], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1,
  } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  const closed = wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === copy.closed)!
  expect(closed.attributes('disabled')).toBeDefined()
  await wrapper.get('[aria-label="Issue filter"]').setValue('assigned')
  await wrapper.get('[aria-label="Issue source"]').setValue('youtrack')
  expect(closed.attributes('disabled')).toBeDefined()
  await flushPromises()
  expect(closed.attributes('aria-selected')).toBe('false')
  expect(ipc.listAssignedIssueTrackerIssues).toHaveBeenCalledWith('/repos/next-git-gui', 'work', 'NGG', 0)
  expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
})

it('resets Closed when switching from a provider to All sources', async () => {
  const closedIssue = { ...issue, title: 'Closed provider issue', state: 'closed' }
  ipc.listProviderIssues.mockImplementation(async (_target: unknown, _cursor: unknown, state: string) => ({
    status: 'ok', data: { items: state === 'closed' ? [closedIssue] : [issue], nextCursor: null },
  }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue source"]').setValue('github')
  await wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === copy.closed)!.trigger('click')
  await flushPromises()
  expect(wrapper.get('.issue-row').text()).toContain(closedIssue.title)
  await wrapper.get('[aria-label="Issue source"]').setValue('all')
  await flushPromises()
  expect(wrapper.get('.issue-row').text()).toContain(issue.title)
  expect(ipc.listProviderIssues).toHaveBeenLastCalledWith(repository, null, 'open')
  expect(wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === copy.closed)!.attributes('disabled')).toBeDefined()
})

it('does not count a tag as a branch mention', async () => {
  ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name: 'release/NGG-978', kind: 'tag', remoteName: null }] })
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{
    repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'],
  }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: {
    kind: 'fresh', issues: [], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1,
  } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
  await flushPromises()
  expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(0)
  expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
})

it('toasts a failed mention lookup and keeps issues from another source visible', async () => {
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{
    repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'],
  }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: {
    kind: 'fresh', issues: [], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1,
  } })
  ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name: 'fix/#973-NGG-978', kind: 'localBranch', remoteName: null }] })
  ipc.getIssueTrackerPreview.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'private tracker error' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
  await flushPromises()
  expect(wrapper.findAll('[data-source="github"]')).toHaveLength(1)
  expect(useProvidersStore().getIssue).not.toHaveBeenCalled()
  expect(wrapper.text()).not.toContain('private tracker error')
  expect(useToastStore().items).toEqual([expect.objectContaining({ message: copy.trackerFailed, details: copy.connectionUnavailable })])
  const failure = useMessagesStore().items.find(item => item.identity.subject === JSON.stringify([
    '/repos/next-git-gui', 'tracker-lookup', 'work', 'NGG-978',
  ]))
  expect(failure?.action).toBeDefined()
  ipc.getIssueTrackerPreview.mockResolvedValue({ status: 'ok', data: { kind: 'found', issue: {
    ...detailFixture, issueId: 'NGG-978', summary: 'Recovered tracker issue',
  } } })
  await useMessagesStore().act(failure!.id)
  await flushPromises()
  expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2)
  expect(wrapper.find('[data-issue-key="work:NGG-978"]').exists()).toBe(true)
  expect(wrapper.text()).toContain('Recovered tracker issue')
  expect(useMessagesStore().items.some(item => item.id === failure?.id)).toBe(false)
})

it('retries only an automatic tracker lookup from its message action', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{
    repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'],
  }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: {
    kind: 'fresh', issues: [], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1,
  } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
    ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name: 'fix/NGG-978', kind: 'localBranch', remoteName: null }] })
    ipc.getIssueTrackerPreview.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Tracker unavailable' } })
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()
    const failure = useMessagesStore().items.find(item => item.text === copy.trackerFailed)
    expect(failure?.action).toBeDefined()
    const unit = JSON.stringify(['/repos/next-git-gui', 'work', 'NGG-978'])
    const jobFailure = useBackgroundTasksStore().failures.find(item => item.identityKey === unit)
    expect(jobFailure).toBeDefined()
    const listCalls = ipc.listOpenIssueTrackerIssues.mock.calls.length
    await useMessagesStore().act(failure!.id)
    await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2)
    expect(useMessagesStore().items.filter(item => item.id === failure?.id)).toHaveLength(1)
    expect(useMessagesStore().items.find(item => item.id === failure?.id)?.count).toBe(1)
    expect(useBackgroundTasksStore().failures.filter(item => item.identityKey === unit && item.id === jobFailure?.id)).toHaveLength(1)
    await wrapper.get('[aria-label="Issue filter"]').setValue('open')
    const attempts = ipc.getIssueTrackerPreview.mock.calls.length
    expect(useMessagesStore().items.find(item => item.id === failure?.id)?.action?.disabled?.()).toBe(true)
    await useMessagesStore().act(failure!.id)
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(attempts)
    await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
    await flushPromises()
    ipc.getIssueTrackerPreview.mockResolvedValue({ status: 'ok', data: { kind: 'found', issue: {
      ...detailFixture, issueId: 'NGG-978', summary: 'Recovered tracker issue',
    } } })
    await useMessagesStore().act(failure!.id)
    await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(3)
    expect(ipc.listOpenIssueTrackerIssues).toHaveBeenCalledTimes(listCalls)
    expect(wrapper.find('[data-issue-key="work:NGG-978"]').exists()).toBe(true)
    expect(useBackgroundTasksStore().failures.filter(item => item.identityKey === unit)).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.id === failure?.id)).toBe(false)
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('keeps a mentioned YouTrack issue visible when a provider mention lookup fails', async () => {
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{
    repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'],
  }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: {
    kind: 'fresh', issues: [{ connectionId: 'work', issueId: 'NGG-978', summary: 'Tracker issue',
      project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null, state: null, stateCategory: 'open', priority: null,
      assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null }],
    records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1,
  } })
  ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name: 'fix/#47-NGG-978', kind: 'localBranch', remoteName: null }] })
  ipc.getProviderIssue.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'private provider error' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
  await flushPromises()
  expect(useProvidersStore().getIssue).toHaveBeenCalledWith(repository, 47)
  expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(1)
  expect(wrapper.text()).not.toContain('private provider error')
  expect(useToastStore().items).toEqual([expect.objectContaining({ message: copy.loadFailed, details: copy.providerUnavailable })])
})

it('loads the next YouTrack page and leaves the cursor retryable after a failure', async () => {
  const trackerIssue = { connectionId: 'work', issueId: 'NGG-1', summary: 'First', project: { key: 'NGG', name: 'Project', icon: null },
    issueType: null, state: null, stateCategory: 'open', priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null }
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{ repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValueOnce({ status: 'ok', data: { kind: 'fresh', issues: [trackerIssue], records: [], lookupFailures: [], nextOffset: 20, fetchedAtMillis: 1 } })
    .mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Temporary failure' } })
    .mockResolvedValueOnce({ status: 'ok', data: { kind: 'fresh', issues: [{ ...trackerIssue, issueId: 'NGG-21', summary: 'Later' }], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 2 } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  const more = wrapper.findAll('button').find(button => button.text() === copy.loadMore)
  expect(more).toBeDefined()
  await more!.trigger('click')
  await flushPromises()
  expect(ipc.listOpenIssueTrackerIssues).toHaveBeenLastCalledWith('/repos/next-git-gui', 'work', 'NGG', 20)
  expect(wrapper.text()).not.toContain('NGG-21')
  await more!.trigger('click')
  await flushPromises()
  expect(wrapper.text()).toContain('NGG-21')
  expect(ipc.listOpenIssueTrackerIssues).toHaveBeenCalledTimes(3)
})

it('matches the connected account anywhere in the provider assignee list', async () => {
  ipc.listProviderIssues.mockResolvedValue({ status: 'ok', data: { items: [{ ...issue, assignee: 'first', assignees: ['first', 'exploshot'] }], nextCursor: null } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue filter"]').setValue('assigned')
  await flushPromises()
  expect(wrapper.findAll('[data-source="github"]')).toHaveLength(1)
})

it('lists matching projects without repeating tracker hosts in each row', async () => {
  const connections = [
    { connectionId: 'first', baseUrl: 'https://first.example/', label: 'First' },
    { connectionId: 'second', baseUrl: 'https://second.example/', label: 'Second' },
  ]
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: connections })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: connections.map(connection => ({
    repositoryPath: '/repos/next-git-gui', connectionId: connection.connectionId, prefixes: ['NGG'],
  })), lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockImplementation(async (_path: string, connectionId: string) => ({ status: 'ok', data: {
    kind: 'fresh', issues: [{ connectionId, issueId: 'NGG-978', summary: connectionId,
      project: { key: 'NGG', name: 'Project', icon: null }, issueType: null, state: null, stateCategory: 'open', priority: null,
      assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null }], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1,
  } }))
  ipc.getIssueTrackerPreview.mockImplementation(async (_path: string, connectionId: string, issueId: string) => ({
    status: 'ok', data: { kind: 'found', issue: { ...detailFixture, connectionId, issueId, summary: connectionId } },
  }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(2)
  expect(wrapper.get('[data-source="youtrack"]').text()).not.toContain('.example')
  await wrapper.get('[data-source="youtrack"]').trigger('click')
  await flushPromises()
  expect(wrapper.get('.issue-detail').text()).toContain('first.example')
})

it('does not count another repository’s qualified issue as a mention of this repository', async () => {
  ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name: 'fix/other/repo#973', kind: 'localBranch', remoteName: null }] })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('.issue-row').trigger('click')
  expect(wrapper.get('.issue-detail').text()).toContain(copy.noBranches)
  await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
  await flushPromises()
  expect(wrapper.findAll('[data-source="github"]')).toHaveLength(0)
})

it('does not treat numeric release branch segments as mentioned provider issues', async () => {
  ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name: 'release/2026/09', kind: 'localBranch', remoteName: null }] })
  ipc.listProviderIssues.mockResolvedValue({ status: 'ok', data: { items: [{ ...issue, number: 2026 }, { ...issue, number: 9 }], nextCursor: null } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Issue filter"]').setValue('mentioned')
  await flushPromises()
  expect(wrapper.findAll('[data-source="github"]')).toHaveLength(0)
})

it('keeps one tracker host rendered when another host fails', async () => {
  const connections = ['first', 'second'].map(id => ({ connectionId: id, baseUrl: `https://${id}.example/`, label: id }))
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: connections })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: connections.map(connection => ({
    repositoryPath: '/repos/next-git-gui', connectionId: connection.connectionId, prefixes: ['NGG'],
  })), lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockImplementation(async (_path: string, id: string) => id === 'first'
    ? { status: 'error', error: { code: 'provider', message: 'First tracker unavailable' } }
    : { status: 'ok', data: { kind: 'fresh', issues: [{ connectionId: id, issueId: 'NGG-978', summary: 'Second host issue',
      project: { key: 'NGG', name: 'Project', icon: null }, issueType: null, state: null, stateCategory: 'open', priority: null,
      assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null }], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1 } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(1)
  expect(wrapper.text()).toContain('Second host issue')
  expect(wrapper.text()).not.toContain(copy.trackerFailed)
  expect(wrapper.get('[data-ui="issues.sync-indicator"]').classes()).toContain('bg-red')
  await wrapper.get('[data-ui="issues.refresh"]').trigger('focusin')
  await flushPromises()
  expect(document.querySelector('[role="tooltip"]')?.textContent).toContain(copy.refresh)
  expect(wrapper.text()).not.toContain('First tracker unavailable')
  expect(useToastStore().items).toEqual([expect.objectContaining({ message: copy.trackerFailed, details: copy.connectionUnavailable })])
})

it('retains failed host rows and reports automatic tracker refresh failures in the message centre', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const connections = ['first', 'second'].map(id => ({ connectionId: id, baseUrl: `https://${id}.example/`, label: id }))
  const trackerIssue = (connectionId: string, issueId: string) => ({ connectionId, issueId, summary: issueId,
    project: { key: 'NGG', name: 'Project', icon: null }, issueType: null, state: null, stateCategory: 'open',
    priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null,
    descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null,
    linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null,
    commentCount: null, latestComment: null })
  let automatic = false
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: connections })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: connections.map(connection => ({
    repositoryPath: '/repos/next-git-gui', connectionId: connection.connectionId, prefixes: ['NGG'],
  })), lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockImplementation(async (_path: string, id: string) => automatic && id === 'first'
    ? { status: 'error', error: { code: 'provider', message: 'First tracker unavailable' } }
    : { status: 'ok', data: { kind: 'fresh', issues: [trackerIssue(id, id === 'first' ? 'NGG-1' : automatic ? 'NGG-3' : 'NGG-2')],
      records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1 } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(2)
    automatic = true
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()

    expect(wrapper.find('[data-issue-key="first:NGG-1"]').exists()).toBe(true)
    expect(wrapper.find('[data-issue-key="second:NGG-2"]').exists()).toBe(false)
    expect(wrapper.find('[data-issue-key="second:NGG-3"]').exists()).toBe(true)
    expect(wrapper.get('[data-ui="issues.sync-indicator"]').classes()).toContain('bg-red')
    await wrapper.get('[data-ui="issues.refresh"]').trigger('focusin')
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).toContain(copy.refresh)
    expect(useToastStore().items).toHaveLength(0)
    const failures = useMessagesStore().items.filter(item => item.text === copy.trackerFailed)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.action).toBeDefined()
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('retains only the failed project rows when sibling projects refresh on one tracker connection', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const trackerIssue = (projectKey: string, number: number) => ({ connectionId: 'work', issueId: `${projectKey}-${number}`, summary: `${projectKey}-${number}`,
    project: { key: projectKey, name: projectKey, icon: null }, issueType: null, state: null, stateCategory: 'open',
    priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null,
    descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null,
    linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null,
    commentCount: null, latestComment: null })
  let automatic = false
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{
    repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG', 'OPS'],
  }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockImplementation(async (_path: string, _id: string, prefix: string) => automatic && prefix === 'NGG'
    ? { status: 'error', error: { code: 'provider', message: 'NGG unavailable' } }
    : { status: 'ok', data: { kind: 'fresh', issues: [trackerIssue(prefix, automatic ? 2 : 1)],
      records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1 } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(2)
    automatic = true
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()

    expect(wrapper.find('[data-issue-key="work:NGG-1"]').exists()).toBe(true)
    expect(wrapper.find('[data-issue-key="work:OPS-1"]').exists()).toBe(false)
    expect(wrapper.find('[data-issue-key="work:OPS-2"]').exists()).toBe(true)
    expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(2)
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('clears a successful empty project when a failed sibling has no retained rows', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const trackerIssue = { connectionId: 'work', issueId: 'OPS-1', summary: 'OPS-1',
    project: { key: 'OPS', name: 'OPS', icon: null }, issueType: null, state: null, stateCategory: 'open',
    priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null,
    descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null,
    linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null,
    commentCount: null, latestComment: null }
  let automatic = false
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{
    repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG', 'OPS'],
  }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockImplementation(async (_path: string, _id: string, prefix: string) => automatic && prefix === 'NGG'
    ? { status: 'error', error: { code: 'provider', message: 'NGG unavailable' } }
    : { status: 'ok', data: { kind: 'fresh', issues: prefix === 'OPS' && !automatic ? [trackerIssue] : [],
      records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: 1 } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(1)
    automatic = true
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()

    expect(ipc.listOpenIssueTrackerIssues).toHaveBeenCalledTimes(4)
    expect(wrapper.find('[data-issue-key="work:OPS-1"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(0)
    expect(wrapper.get('[data-ui="issues.sync-indicator"]').classes()).toContain('bg-red')
    await wrapper.get('[data-ui="issues.refresh"]').trigger('focusin')
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).toContain(copy.refresh)
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('never places raw source errors in issue toasts or inline content', async () => {
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{ repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'tracker secret failure' } })
  ipc.listProviderIssues.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'provider secret failure' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.text()).not.toMatch(/secret failure/)
  expect(useToastStore().items).toEqual(expect.arrayContaining([
    expect.objectContaining({ message: copy.trackerFailed, details: copy.connectionUnavailable }),
    expect.objectContaining({ message: copy.loadFailed, details: copy.providerUnavailable }),
  ]))
  expect(JSON.stringify(useToastStore().items)).not.toMatch(/secret failure/)
})

it('renders full-width PR-height issue rows with compact metadata and a detail pane', async () => {
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{ repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: { kind: 'fresh', issues: [{
    connectionId: 'work', issueId: 'NGG-1552', summary: 'Improve Issues', project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null,
    state: { name: 'In Progress', color: null }, stateCategory: 'inProgress', priority: { name: 'Major', color: null },
    assignees: [{ login: 'marc', name: 'Marc', avatar: null }], labels: [], dueDateMillis: null,
    resolvedAtMillis: null, descriptionExcerpt: '**Details**', reporter: null, createdAtMillis: null,
    updatedAtMillis: Date.now(), linkedIssues: [], subtaskProgress: null, estimateMinutes: null,
    spentMinutes: null, commentCount: 3, latestComment: null,
  }], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: Date.now() } })
  ipc.listBranches.mockResolvedValue({ status: 'ok', data: [{ name: 'issue/NGG-1552-improve-issues', kind: 'localBranch', remoteName: null }] })
  ipc.getIssueTrackerPreview.mockResolvedValue({ status: 'ok', data: { kind: 'found', issue: {
    connectionId: 'work', issueId: 'NGG-1552', summary: 'Improve Issues', project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null,
    state: { name: 'In Progress', color: null }, stateCategory: 'inProgress', priority: { name: 'Major', color: null },
    assignees: [{ login: 'marc', name: 'Marc', avatar: null }], labels: [], dueDateMillis: null, resolvedAtMillis: null,
    descriptionExcerpt: '**Details**', reporter: null, createdAtMillis: null, updatedAtMillis: Date.now(), linkedIssues: [],
    subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: 3, latestComment: null,
  } } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === 'In progress')!.trigger('click')
  const row = wrapper.get('[data-issue-key="work:NGG-1552"]')
  expect(row.attributes('style')).toContain(`${ISSUE_ROW_HEIGHT_PX}px`)
  expect(row.text()).toContain('NGG-1552')
  expect(row.text()).toContain('Major')
  expect(row.text()).not.toContain('tracker.example')
  await row.trigger('click')
  await flushPromises()
  expect(wrapper.get('.issue-detail').text()).toContain('tracker.example')
  expect(wrapper.get('.issue-detail').text()).toContain('Details')
  expect(wrapper.get('.issue-detail').text()).toContain('3')
  expect(wrapper.get('.issue-detail').text()).toContain('issue/NGG-1552-improve-issues')
})

it('renders the same tracker fields in the hovercard and sidebar with loaded description', async () => {
  configureTrackerDetail()
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' }, attachTo: document.body })
  await flushPromises()
  await wrapper.get('[data-issue-key="work:NGG-59"]').trigger('click')
  await flushPromises()
  const anchor = document.createElement('button')
  document.body.append(anchor)
  const hover = mount(GcIssueHovercard, { attachTo: document.body, props: { id: 'parity',
    target: { reference: { connectionId: 'work', issueId: 'NGG-59' }, anchor }, loading: false,
    outcome: { kind: 'found', issue: detailFixture },
  } })
  await flushPromises()
  const sidebar = wrapper.get('.issue-detail')
  const hoverFields = document.querySelector<HTMLElement>('[data-issue-hovercard] [data-issue-fields]')
  expect(hoverFields).not.toBeNull()
  expect(sidebar.get('[data-issue-fields]').element.textContent?.replace(/\s+/g, ' ').trim()).toBe(hoverFields?.textContent?.replace(/\s+/g, ' ').trim())
  expect(sidebar.get('[data-issue-description] strong').text()).toBe('Acceptance details')
  expect(sidebar.text()).toContain(copy.descriptionExcerpt)
  expect(sidebar.text()).toContain('NGG-57')
  expect(sidebar.text()).not.toContain(copy.commentsUnsupported)
  expect(sidebar.text()).not.toContain(copy.noDescription)
  expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/repos/next-git-gui', 'work', 'NGG-59')
  hover.unmount()
  wrapper.unmount()
  anchor.remove()
})

it('shows an empty tracker description and no comments only after a successful detail lookup', async () => {
  const empty = { ...detailFixture, descriptionExcerpt: null, commentCount: 0, latestComment: null }
  configureTrackerDetail(empty)
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-issue-key="work:NGG-59"]').trigger('click')
  await flushPromises()
  const detail = wrapper.get('.issue-detail')
  expect(detail.text()).toContain(copy.noDescription)
  expect(detail.text()).toContain(copy.noComments)
  expect(detail.text()).not.toContain(copy.commentsUnavailable)
})

it('shows a typed detail failure with Retry and clears stale description and comments', async () => {
  configureTrackerDetail()
  ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'ok', data: { kind: 'unavailable',
    connectionId: 'work', issueId: 'NGG-59', reason: 'network' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-issue-key="work:NGG-59"]').trigger('click')
  await flushPromises()
  const detail = wrapper.get('.issue-detail')
  expect(detail.find('[role="alert"]').exists()).toBe(false)
  expect(useMessagesStore().items.some(item => item.text.includes(copy.network))).toBe(true)
  expect(detail.find('[data-issue-fields]').exists()).toBe(false)
  expect(detail.find('[data-issue-description]').exists()).toBe(false)
  expect(detail.text()).not.toContain(copy.noDescription)
  expect(detail.text()).not.toContain(copy.commentsUnavailable)
  expect(detail.find('.issue-detail-body button').exists()).toBe(false)
  const failure = useMessagesStore().items.find(item => item.text.includes(copy.network))
  expect(failure?.action).toBeDefined()
  await failure?.action?.run()
  await flushPromises()
  expect(detail.get('[data-issue-description]').text()).toContain('Acceptance details')
  expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2)
})

it.each(['error result', 'rejected promise'] as const)('reports a Jira preview %s in the message centre', async outcome => {
  configureTrackerDetail()
  const trackerDetail = vi.spyOn(useIssueIntakeRequestsStore(), 'trackerDetail')
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{
    connectionId: 'work', baseUrl: 'https://fixture.atlassian.net/', label: 'Jira', source: 'jira',
  }] })
  const previewError = { code: 'provider', message: 'private Jira preview error' }
  if (outcome === 'error result') ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'error', error: previewError })
  else ipc.getIssueTrackerPreview.mockRejectedValueOnce(previewError)
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-issue-key="work:NGG-59"]').trigger('click')
  await flushPromises()

  expect(wrapper.get('[data-issue-key="work:NGG-59"]').attributes('data-source')).toBe('jira')
  expect(wrapper.get('.issue-detail').find('[role="alert"]').exists()).toBe(false)
  expect(wrapper.text()).not.toContain(previewError.message)
  expect(trackerDetail).toHaveBeenCalledOnce()
  expect(useMessagesStore().items.filter(item => item.failure?.code === previewError.code)).toEqual([
    expect.objectContaining({ severity: 'error', text: copy.connectionUnavailable, count: 1 }),
  ])
})

it.each(['error result', 'rejected promise'] as const)('waits for tracker detail %s approval and reloads on focus', async delivery => {
  configureTrackerDetail()
  const pending = { code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable }
  if (delivery === 'error result') ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'error', error: pending })
  else ipc.getIssueTrackerPreview.mockRejectedValueOnce(pending)
  vi.spyOn(useProvidersStore(), 'retryWaitingAccounts').mockImplementation(async active => {
    await Promise.all(active().map(reload => reload()))
  })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-issue-key="work:NGG-59"]').trigger('click')
  await flushPromises()

  expect(wrapper.find('.issue-detail [data-issue-description]').exists()).toBe(false)
  expect(wrapper.find('.issue-detail [role="alert"]').exists()).toBe(false)
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'credential-approval')).toHaveLength(1)
  expect(useMessagesStore().items.filter(item => item.failure?.code === CREDENTIAL_STORE_PENDING_CODE)).toHaveLength(0)

  window.dispatchEvent(new Event('focus'))
  await vi.waitFor(() => expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2))
  await flushPromises()
  expect(wrapper.get('[data-issue-description]').text()).toContain('Acceptance details')
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'credential-approval')).toHaveLength(0)
  expect(useMessagesStore().items.filter(item => item.failure?.code === CREDENTIAL_STORE_PENDING_CODE)).toHaveLength(0)
})

it.each(['error result', 'rejected promise'] as const)('dismisses a previous tracker detail failure when approval is %s', async delivery => {
  configureTrackerDetail()
  ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Tracker unavailable' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-issue-key="work:NGG-59"]').trigger('click')
  await flushPromises()
  const messages = useMessagesStore()
  const failure = messages.items.find(item => item.failure?.kind === 'issues' && item.failure.code === 'provider')
  expect(failure).toBeDefined()

  const pending = { code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable }
  if (delivery === 'error result') ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'error', error: pending })
  else ipc.getIssueTrackerPreview.mockRejectedValueOnce(pending)
  await failure?.action?.run()
  await flushPromises()

  expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2)
  expect(messages.items.filter(item => item.id === failure?.id)).toHaveLength(0)
  expect(useBackgroundTasksStore().queued.filter(task => task.kind === 'credential-approval')).toHaveLength(1)
})

it.each(['error result', 'rejected promise'] as const)('clears issue actions when tracker detail reports a missing repository through %s', async outcome => {
  configureTrackerDetail()
  const missing = { code: 'repository_not_found', message: 'repository disappeared' }
  if (outcome === 'error result') ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'error', error: missing })
  else ipc.getIssueTrackerPreview.mockRejectedValueOnce(missing)
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('.issue-row').length).toBeGreaterThan(0)
  await wrapper.get('[data-issue-key="work:NGG-59"]').trigger('click')
  await flushPromises()

  expect(wrapper.get('[data-issues-state]').attributes('data-issues-state')).toBe('unavailable')
  expect(wrapper.text()).not.toContain(copy.unavailable)
  expect(wrapper.findAll('.issue-row')).toHaveLength(0)
  expect(wrapper.find('[data-ui="issue.start"]').exists()).toBe(false)
  expect(wrapper.find('.issue-detail').exists()).toBe(false)
  expect(useMessagesStore().items.some(item => item.text === copy.unavailable)).toBe(true)
})

it('reloads selected tracker detail after a list refresh with no update timestamp', async () => {
  let current = { ...detailFixture, summary: 'Before refresh', descriptionExcerpt: 'Old description', updatedAtMillis: null }
  configureTrackerDetail()
  ipc.listOpenIssueTrackerIssues.mockImplementation(async () => ({ status: 'ok', data: {
    kind: 'fresh', issues: [current], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: Date.now(),
  } }))
  ipc.getIssueTrackerPreview.mockImplementation(async () => ({ status: 'ok', data: { kind: 'found', issue: current } }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('.issue-row').length).toBeGreaterThan(0)
  await wrapper.get('[data-issue-key="work:NGG-59"]').trigger('click')
  await flushPromises()
  expect(wrapper.get('[data-issue-description]').text()).toContain('Old description')

  current = { ...current, summary: 'After refresh', descriptionExcerpt: 'New description' }
  await wrapper.get('[data-ui="issues.refresh"]').trigger('click')
  await flushPromises()

  expect(wrapper.get('[data-issue-key="work:NGG-59"]').text()).toContain('After refresh')
  expect(wrapper.get('[data-issue-description]').text()).toContain('New description')
  expect(wrapper.get('[data-issue-description]').text()).not.toContain('Old description')
  expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2)
})

it('refreshes Jira rows and state filtering after a successful transition', async () => {
  const path = '/repos/next-git-gui'
  const progressed = { ...detailFixture, state: { name: 'In Progress', color: null }, stateCategory: 'inProgress' as const }
  let transitioned = false
  configureTrackerDetail()
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [
    { connectionId: 'work', baseUrl: 'https://fixture.atlassian.net/', label: 'Jira', source: 'jira' },
  ] })
  ipc.listOpenIssueTrackerIssues.mockImplementation(async () => ({ status: 'ok', data: {
    kind: 'fresh', issues: [transitioned ? progressed : detailFixture], records: [],
    lookupFailures: [], nextOffset: null, fetchedAtMillis: Date.now(),
  } }))
  ipc.getIssueTrackerPreview.mockImplementation(async () => ({ status: 'ok', data: {
    kind: 'found', issue: transitioned ? progressed : detailFixture,
  } }))
  ipc.getJiraTransitions.mockResolvedValue({ status: 'ok', data: [{ id: '31', name: 'In Progress' }] })
  ipc.transitionJiraIssue.mockImplementation(async () => {
    transitioned = true
    return { status: 'ok', data: null }
  })

  const wrapper = mount(GcIssueIntake, { props: { repoPath: path } })
  await flushPromises()
  await wrapper.get('[data-issue-key="work:NGG-59"]').trigger('click')
  await flushPromises()
  const actionButton = (label: string) => wrapper.findAll('.jira-actions button').find(button => button.text() === label)
  await actionButton(JIRA_COPY.loadTransitions)!.trigger('click')
  await flushPromises()
  await actionButton(JIRA_COPY.transition)!.trigger('click')
  await flushPromises()

  expect(ipc.transitionJiraIssue).toHaveBeenCalledWith(path, 'work', 'NGG-59', '31')
  expect(ipc.listOpenIssueTrackerIssues).toHaveBeenCalledTimes(2)
  expect(wrapper.find('[data-issue-key="work:NGG-59"]').exists()).toBe(false)
  await wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === 'In progress')!.trigger('click')
  expect(wrapper.get('[data-issue-key="work:NGG-59"]').text()).toContain('In Progress')
})

it('keeps pending detail progress in Background jobs and discards a result after repository loss', async () => {
  configureTrackerDetail()
  let finish!: (value: { status: 'ok'; data: { kind: 'found'; issue: typeof detailFixture } }) => void
  ipc.getIssueTrackerPreview.mockImplementation(() => new Promise(resolve => { finish = resolve }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-issue-key="work:NGG-59"]').trigger('click')
  const jobs = useBackgroundTasksStore().tasks.filter(task => task.subject === copy.detailLoading)
  expect(jobs.length).toBeGreaterThan(0)
  expect(jobs).toHaveLength(1)
  expect(wrapper.get('.issue-detail').text()).not.toContain(copy.detailLoading)
  await wrapper.setProps({ repoPath: null })
  finish({ status: 'ok', data: { kind: 'found', issue: detailFixture } })
  await flushPromises()
  expect(wrapper.find('.issue-detail').exists()).toBe(false)
  expect(wrapper.text()).not.toContain('Acceptance details')
})

it('filters issues by search and source and sorts rows by title', async () => {
  ipc.listProviderIssues.mockResolvedValue({ status: 'ok', data: { items: [{ ...issue, title: 'Zulu fix' }, { ...issue, number: 12, id: '12', title: 'Alpha fix' }], nextCursor: null } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('.issue-row')).toHaveLength(2)
  await wrapper.get('[aria-label="Sort issues"]').setValue('title')
  expect(wrapper.findAll('.issue-row')[0]?.text()).toContain('Alpha fix')
  await wrapper.get('[aria-label="Search issues"]').setValue('973')
  expect(wrapper.findAll('.issue-row')).toHaveLength(1)
  expect(wrapper.get('.issue-row').text()).toContain('Zulu fix')
  await wrapper.get('[aria-label="Issue source"]').setValue('youtrack')
  expect(wrapper.findAll('.issue-row')).toHaveLength(0)
  expect(useMessagesStore().items.some(item => item.text === copy.trackerUnconfigured)).toBe(true)
})

it('opens compact actions and a context menu without opening the detail pane', async () => {
  const wrapper = mount(GcIssueIntake, { attachTo: document.body, props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[data-ui="issue.open"]').trigger('click')
  expect(ipc.openProviderIssueInBrowser).toHaveBeenCalledWith(repository, issue.number)
  expect(wrapper.find('.issue-detail').exists()).toBe(false)
  const trigger = wrapper.get('[data-ui="issue.menu"]')
  await trigger.trigger('click')
  expect(wrapper.get('[role="menu"]').text()).toContain(copy.startWork)
  expect(wrapper.get('[role="menu"]').attributes('aria-labelledby')).toBeDefined()
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
  await flushPromises()
  expect(wrapper.find('[role="menu"]').exists()).toBe(false)
  expect(document.activeElement).toBe(trigger.element)
  await trigger.trigger('click')
  await wrapper.get('[role="menuitem"]').trigger('click')
  await flushPromises()
  expect(ipc.createBranch).toHaveBeenCalledWith('/repos/next-git-gui', { branchName: 'issue/973-script-alert-1-script', startPoint: 'HEAD' })
})

it('navigates issue rows and runs keyboard shortcuts from the focused row', async () => {
  ipc.listProviderIssues.mockResolvedValue({ status: 'ok', data: { items: [{ ...issue, title: 'Alpha' }, { ...issue, number: 974, id: '974', title: 'Second' }], nextCursor: null } })
  ipc.getProviderIssue.mockResolvedValue({ status: 'ok', data: { ...issue, number: 974, id: '974', title: 'Second' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('[aria-label="Sort issues"]').setValue('title')
  const rows = wrapper.findAll('.issue-row')
  await rows[0]!.trigger('keydown', { key: 'ArrowDown' })
  expect(rows[1]!.attributes('aria-selected')).toBe('true')
  await rows[1]!.trigger('keydown', { key: 'Enter' })
  await flushPromises()
  expect(wrapper.get('.issue-detail').text()).toContain('Second')
  await rows[1]!.trigger('keydown', { key: 'o' })
  await flushPromises()
  expect(ipc.openProviderIssueInBrowser).toHaveBeenCalledWith(repository, 974)
  await rows[1]!.trigger('keydown', { key: 's' })
  expect(ipc.createBranch).toHaveBeenCalledWith('/repos/next-git-gui', { branchName: 'issue/974-second', startPoint: 'HEAD' })
  await rows[1]!.trigger('keydown', { key: 'Escape' })
  expect(wrapper.find('.issue-detail').exists()).toBe(false)
})

it('syncs issues on a visibility-safe timer and keeps manual refresh available', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    expect(wrapper.find('[data-ui="issues.synced"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Synced now')
    await wrapper.get('[data-ui="issues.refresh"]').trigger('focusin')
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).toContain('Synced')
    expect(ipc.listProviderIssues).toHaveBeenCalledTimes(1)
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()
    expect(ipc.listProviderIssues).toHaveBeenCalledTimes(2)
    await wrapper.get('[data-ui="issues.refresh"]').trigger('click')
    await flushPromises()
    expect(ipc.listProviderIssues).toHaveBeenCalledTimes(3)
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('keeps issue refresh progress and failure details inside the Refresh button', async () => {
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.find('[data-ui="issues.sync-indicator"]').exists()).toBe(false)
  let finish!: (value: { status: 'error'; error: { code: string; message: string } }) => void
  ipc.listProviderIssues.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
  await wrapper.get('[data-ui="issues.refresh"]').trigger('click')
  expect(wrapper.get('[data-ui="issues.refresh"]').attributes('aria-busy')).toBe('true')
  expect(wrapper.find('.issue-spin').exists()).toBe(true)
  finish({ status: 'error', error: { code: 'transport', message: 'Service down' } })
  await flushPromises()
  expect(wrapper.get('[data-ui="issues.sync-indicator"]').classes()).toContain('bg-red')
  await wrapper.get('[data-ui="issues.refresh"]').trigger('focusin')
  await flushPromises()
  expect(document.querySelector('[role="tooltip"]')?.textContent).not.toContain(copy.loadFailed)
  expect(wrapper.find('[data-ui="issues.synced"]').exists()).toBe(false)
})

it('marks the Refresh button stale when an inactive issue snapshot ages past the sync interval', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'] })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    expect(wrapper.find('[data-ui="issues.sync-indicator"]').exists()).toBe(false)
    vi.spyOn(document, 'visibilityState', 'get').mockReturnValue('hidden')
    document.dispatchEvent(new Event('visibilitychange'))
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await wrapper.vm.$nextTick()
    expect(wrapper.get('[data-ui="issues.sync-indicator"]').classes()).toContain('bg-amber')
  } finally { wrapper.unmount(); vi.restoreAllMocks(); vi.useRealTimers() }
})

it('shows an unavailable state and clears old rows when automatic provider sync loses the repository', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    expect(wrapper.findAll('.issue-row')).toHaveLength(1)
    await wrapper.get('.issue-row').trigger('click')
    ipc.listProviderIssues.mockResolvedValueOnce({ status: 'error', error: {
      code: 'repository_not_found', message: 'repository removed',
    } })
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()

    expect(wrapper.get('[data-issues-state]').attributes('data-issues-state')).toBe('unavailable')
    expect(wrapper.text()).not.toContain(copy.unavailable)
    expect(wrapper.findAll('.issue-row')).toHaveLength(0)
    expect(wrapper.find('.issue-detail').exists()).toBe(false)
    expect(wrapper.find('[data-ui="issues.synced"]').exists()).toBe(false)
    await wrapper.get('[data-ui="issues.refresh"]').trigger('focusin')
    await flushPromises()
    expect(document.querySelector('[role="tooltip"]')?.textContent).not.toContain(copy.notSynced)
    expect(useMessagesStore().items.some(item => item.text === copy.unavailable)).toBe(true)
    expect(vi.getTimerCount()).toBe(0)
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('shows unavailable without a failed job, toast or retry when a mapped GitLab project disappears during issue listing', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const gitlabAccount = { ...account, connectionId: 'gitlab|2', kind: 'gitLab', accountId: '2',
    apiOrigin: 'https://gitlab.com/api/v4', webOrigin: 'https://gitlab.com',
    providerAccountId: 'provider_account:2' }
  const gitlabLinked = { providerAccountId: gitlabAccount.providerAccountId, host: 'gitlab.com', fullPath: 'group/project' }
  const gitlabRepository = { ...repository, connectionId: gitlabAccount.connectionId, fullPath: gitlabLinked.fullPath,
    webUrl: 'https://gitlab.com/group/project' }
  ipc.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [gitlabAccount], unavailable: [] } })
  ipc.resolveRepositoryProviderLink.mockResolvedValueOnce({ status: 'ok', data: {
    resolution: { kind: 'resolved', repository: gitlabLinked }, unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  ipc.mapLinkedProviderRepository.mockResolvedValueOnce({ status: 'ok', data: { repository: gitlabRepository } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/gitlab-project' } })
  try {
    await flushPromises()
    expect(ipc.mapLinkedProviderRepository).toHaveBeenCalledTimes(1)
    expect(wrapper.findAll('.issue-row')).toHaveLength(1)
    ipc.listProviderIssues.mockResolvedValueOnce({ status: 'error', error: {
      code: 'provider_not_found', message: '404 Project Not Found',
    } })
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()

    expect(ipc.listProviderIssues).toHaveBeenCalledTimes(2)
    expect(wrapper.get('[data-issues-state]').attributes('data-issues-state')).toBe('unavailable')
    expect(wrapper.text()).not.toContain(copy.unavailable)
    expect(wrapper.findAll('.issue-row')).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.text === copy.unavailable)).toBe(true)
    expect(vi.getTimerCount()).toBe(0)
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_FAILURE_BACKOFF_MS)
    expect(ipc.listProviderIssues).toHaveBeenCalledTimes(2)
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('records repeated automatic provider failures in Background jobs and the message centre', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    ipc.listProviderIssues.mockResolvedValue({ status: 'error', error: { code: 'transport', message: 'Service down' } })
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(wrapper.text()).not.toContain(copy.loadFailed)
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      severity: 'error', text: `${copy.loadFailed} ${copy.providerUnavailable}`, count: 1,
    })])
    expect(useToastStore().items).toEqual([expect.objectContaining({ kind: 'error', message: `${copy.loadFailed} ${copy.providerUnavailable}` })])

    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_FAILURE_BACKOFF_MS)
    await flushPromises()
    expect(ipc.listProviderIssues).toHaveBeenCalledTimes(3)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useToastStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      severity: 'error', text: `${copy.loadFailed} ${copy.providerUnavailable}`, count: 2,
    })])
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it.each(['youTrack', 'jira'])('records automatic %s failures under a tracker subject', async source => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work', source }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [
    { repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] },
  ], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValueOnce({ status: 'ok', data: {
    kind: 'fresh', issues: [], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: Date.now(),
  } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'error', error: { code: 'transport', message: 'Tracker down' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()
    expect(useBackgroundTasksStore().failures).toEqual([expect.objectContaining({ subject: copy.trackerIssues })])
    expect(wrapper.text()).not.toContain(copy.trackerFailed)
    expect(useMessagesStore().items.some(item => item.text === copy.trackerFailed)).toBe(true)
    expect(useToastStore().items).toEqual([expect.objectContaining({ kind: 'error', message: copy.trackerFailed })])
    expect(useMessagesStore().items.find(item => item.text === copy.trackerFailed)?.action).toBeDefined()
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('reloads the viewed provider page and retains its selection during automatic sync', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const later = { ...issue, number: 974, id: '974', title: 'Later page issue' }
  const second = 'https://api.github.com/repos/exploshot/next-git-gui/issues?page=2&state=open'
  ipc.listProviderIssues.mockResolvedValueOnce({ status: 'ok', data: { items: [issue], nextCursor: second } })
  ipc.listProviderIssues.mockResolvedValue({ status: 'ok', data: { items: [later], nextCursor: null } })
  ipc.getProviderIssue.mockResolvedValue({ status: 'ok', data: later })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    await wrapper.get('.pages button:last-child').trigger('click')
    await flushPromises()
    await wrapper.get('.issue-row').trigger('click')
    await flushPromises()
    expect(wrapper.get('.issue-detail').text()).toContain('Later page issue')

    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()
    expect(ipc.listProviderIssues).toHaveBeenLastCalledWith(repository, second, 'open')
    expect(wrapper.get('.issue-row').attributes('aria-selected')).toBe('true')
    expect(wrapper.get('.issue-detail').text()).toContain('Later page issue')
    expect(wrapper.get('.pages button:first-child').attributes('disabled')).toBeUndefined()
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('reloads every viewed YouTrack page and retains a later-page selection during automatic sync', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  const first = { connectionId: 'work', issueId: 'NGG-1', summary: 'First page',
    project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null, state: null, stateCategory: 'open',
    priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null,
    reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null,
    estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null }
  const later = { ...first, issueId: 'NGG-2', summary: 'Later tracker page' }
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [
    { repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] },
  ], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockImplementation(async (_path: unknown, _connection: unknown, _prefix: unknown, offset: number) => ({
    status: 'ok', data: { kind: 'fresh', issues: offset === 0 ? [first] : [later], records: [], lookupFailures: [],
      nextOffset: offset === 0 ? 20 : null, fetchedAtMillis: Date.now() },
  }))
  ipc.getIssueTrackerPreview.mockResolvedValue({ status: 'ok', data: { kind: 'found', issue: later } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    await wrapper.findAll('button').find(button => button.text() === copy.loadMore)!.trigger('click')
    await flushPromises()
    await wrapper.findAll('.issue-row').find(row => row.text().includes('Later tracker page'))!.trigger('click')
    await flushPromises()
    expect(wrapper.get('.issue-detail').text()).toContain('Later tracker page')

    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    await flushPromises()
    expect(ipc.listOpenIssueTrackerIssues).toHaveBeenNthCalledWith(3, '/repos/next-git-gui', 'work', 'NGG', 0)
    expect(ipc.listOpenIssueTrackerIssues).toHaveBeenNthCalledWith(4, '/repos/next-git-gui', 'work', 'NGG', 20)
    expect(wrapper.findAll('[data-source="youtrack"]')).toHaveLength(2)
    expect(wrapper.get('.issue-detail').text()).toContain('Later tracker page')
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('tracks a pending YouTrack load in Background jobs', async () => {
  let finish: ((value: unknown) => void) | undefined
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{ repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockImplementation(() => new Promise(resolve => { finish = resolve }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(useBackgroundTasksStore().tasks.some(task => task.kind === 'issues' && task.subject === copy.trackerLoading)).toBe(true)
  expect(wrapper.text()).not.toContain(copy.loading)
  expect(finish).toBeDefined()
  finish!({ status: 'ok', data: { kind: 'fresh', issues: [], records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: Date.now() } })
  await flushPromises()
  expect(useBackgroundTasksStore().tasks.some(task => task.kind === 'issues' && task.subject === copy.trackerLoading)).toBe(false)
})

it('waits for the tracker retry window before automatic focus sync', async () => {
  const startedAt = Date.now()
  const retryAfterSeconds = 600
  const clock = vi.spyOn(Date, 'now').mockReturnValue(startedAt)
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [{ repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: { kind: 'unavailable', reason: { rateLimited: { retryAfterSeconds } }, lookupFailures: [] } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    clock.mockReturnValue(startedAt + ISSUE_SYNC_INTERVAL_MS)
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(ipc.listProviderIssues).toHaveBeenCalledTimes(1)
    clock.mockReturnValue(startedAt + retryAfterSeconds * MILLISECONDS_PER_SECOND)
    window.dispatchEvent(new Event('focus'))
    await flushPromises()
    expect(ipc.listProviderIssues).toHaveBeenCalledTimes(2)
  } finally { wrapper.unmount(); clock.mockRestore() }
})

it('does not schedule sync after an in-flight provider load finishes after unmount', async () => {
  vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
  let finish: ((value: unknown) => void) | undefined
  ipc.listProviderIssues.mockImplementation(() => new Promise(resolve => { finish = resolve }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  try {
    await flushPromises()
    expect(finish).toBeDefined()
    wrapper.unmount()
    finish!({ status: 'ok', data: { items: [issue], nextCursor: null } })
    await flushPromises()
    expect(vi.getTimerCount()).toBe(0)
    await vi.advanceTimersByTimeAsync(ISSUE_SYNC_INTERVAL_MS)
    expect(ipc.listProviderIssues).toHaveBeenCalledTimes(1)
  } finally { wrapper.unmount(); vi.useRealTimers() }
})

it('sorts provider issues by update time and renders their updated values', async () => {
  const older = { ...issue, updatedAtMillis: Date.now() - ISSUE_SYNC_INTERVAL_MS }
  const newer = { ...issue, number: 12, id: '12', title: 'Newer provider issue', updatedAtMillis: Date.now() }
  ipc.listProviderIssues.mockResolvedValue({ status: 'ok', data: { items: [older, newer], nextCursor: null } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('.issue-row')[0]?.text()).toContain('Newer provider issue')
  expect(wrapper.findAll('.issue-updated').every(label => label.text() !== copy.noUpdated)).toBe(true)
})
it('shows YouTrack update time, source name and visible row actions', async () => {
  configureTrackerDetail()
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  const row = wrapper.find('[data-source="youtrack"]')
  expect(row.exists()).toBe(true)
  expect(row.get('.issue-updated').text()).not.toBe(copy.noUpdated)
  expect(row.get('.issue-source').text()).toBe(copy.youtrack)
  expect(row.get('.issue-source').attributes('aria-label')).toBe(copy.youtrack)
  expect(row.findAll('.issue-actions button')).toHaveLength(3)
})
it('publishes one typed provider rate-limit failure with a retry time', async () => {
  ipc.listProviderIssues.mockResolvedValue({ status: 'error', error: { code: 'provider',
    message: 'provider rate limit is in cool-off; retry in 15 seconds' } })
  mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  const failures = useMessagesStore().items.filter(item => item.text === copy.loadFailed)
  expect(failures).toHaveLength(1)
  expect(failures[0]?.detail).toContain('rate limit')
  expect(failures[0]?.detail).toContain('Retry at')
})

it('shows provider full description, comment bodies and linked review identities', async () => {
  const detailed = { ...issue, description: '**Review details** <script>alert(1)</script>', commentCount: 4, labels: ['triage'],
    details: { description: '**Review details** <script>alert(1)</script>', comments: [
      { body: 'Reply **now**', author: 'reviewer', createdAtMillis: Date.now() },
    ], linkedIssues: [], linkedPullRequests: [
      { source: 'gitHub', id: 'exploshot/next-git-gui#18', title: 'Remote fix', relationship: 'cross-referenced', webUrl: null },
    ] } }
  ipc.listProviderIssues.mockResolvedValue({ status: 'ok', data: { items: [detailed], nextCursor: null } })
  ipc.getProviderIssue.mockResolvedValue({ status: 'ok', data: detailed })
  useWorkspaceStore().openReviewTab({ connectionId: repository.connectionId, remoteId: repository.remoteId,
    fullPath: repository.fullPath, number: 18 }, 'Fix #973 in PR 18')
  useWorkspaceStore().openReviewTab({ connectionId: repository.connectionId, remoteId: 'other',
    fullPath: 'other/project', number: 19 }, 'Unrelated #973')
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('.issue-row').trigger('click')
  await flushPromises()
  const detail = wrapper.get('.issue-detail')
  expect(detail.text()).toContain('Review details')
  expect(detail.get('[data-issue-fields]').text()).toContain('triage')
  expect(detail.get('[data-issue-fields]').text()).toContain('exploshot')
  expect(detail.text()).not.toContain(copy.commentsUnsupported)
  expect(detail.find('script').exists()).toBe(false)
  expect(detail.findAll('section').find(section => section.get('h3').text() === copy.comments)?.text()).toContain('Reply')
  expect(detail.text()).toContain('Remote fix')
  expect(detail.get('[data-issue-fields]').text()).toContain('4')
  expect(detail.text()).toContain(copy.linkedPullRequests)
  const sectionLabels = detail.findAll('section').map(section => section.get('h3').text())
  expect(sectionLabels).toHaveLength(5)
  expect(sectionLabels).toEqual([
    copy.description,
    copy.comments,
    copy.branches,
    copy.linkedPullRequests,
    copy.linkedIssues,
  ])
  expect(detail.find('.issue-detail-sections-full').exists()).toBe(true)
  const headings = detail.findAll('section h3')
  expect(headings).toHaveLength(5)
  for (const heading of headings) expect(heading.classes()).toContain('text-tx3')
  expect(detail.text()).toContain('Fix #973 in PR 18')
  expect(detail.text()).not.toContain('Unrelated #973')
})

it('shows full long provider description and comment bodies safely', async () => {
  const description = `${'a'.repeat(SAFE_MARKDOWN_MAX_SOURCE_BYTES)} <script>alert(1)</script> Description end`
  const comment = `${'b'.repeat(SAFE_MARKDOWN_MAX_SOURCE_BYTES)} <img src=x> Comment end`
  const detailed = { ...issue, details: { description, comments: [
    { body: comment, author: 'reviewer', createdAtMillis: Date.now() },
  ], linkedIssues: null, linkedPullRequests: null } }
  ipc.getProviderIssue.mockResolvedValue({ status: 'ok', data: detailed })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('.issue-row').trigger('click')
  await flushPromises()
  const detail = wrapper.get('.issue-detail')
  expect(detail.text()).toContain(description)
  expect(detail.text()).toContain(comment)
  expect(detail.find('script,img').exists()).toBe(false)
})

it('shows unavailable issue detail without stale content or a toast', async () => {
  ipc.getProviderIssue.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'remote missing' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('.issue-row').trigger('click')
  await flushPromises()
  const detail = wrapper.get('.issue-detail')
  expect(detail.text()).not.toContain(copy.unavailableDetails)
  expect(detail.findAll('section')).toHaveLength(0)
  expect(useToastStore().items).toEqual([])
})

it('clears provider issues when detail lookup loses the repository', async () => {
  ipc.getProviderIssue.mockResolvedValue({ status: 'error', error: { code: 'repository_not_found', message: 'repository disappeared' } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.findAll('.issue-row').length).toBeGreaterThan(0)
  await wrapper.get('.issue-row').trigger('click')
  await flushPromises()
  expect(wrapper.get('[data-issues-state]').attributes('data-issues-state')).toBe('unavailable')
  expect(wrapper.text()).not.toContain(copy.unavailable)
  expect(wrapper.findAll('.issue-row')).toHaveLength(0)
  expect(wrapper.find('.issue-detail').exists()).toBe(false)
  expect(useMessagesStore().items.some(item => item.text === copy.unavailable)).toBe(true)
})

it('rejects detail from another provider repository', async () => {
  ipc.getProviderIssue.mockResolvedValue({ status: 'ok', data: { ...issue,
    webUrl: 'https://github.com/other/repo/issues/973', details: { description: 'Foreign content' } } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('.issue-row').trigger('click')
  await flushPromises()
  expect(wrapper.get('.issue-detail').text()).not.toContain(copy.unavailableDetails)
  expect(wrapper.get('.issue-detail').text()).not.toContain('Foreign content')
})

it('cancels background detail progress when the issue is dismissed', async () => {
  let finish!: (value: { status: 'ok'; data: typeof issue }) => void
  ipc.getProviderIssue.mockReturnValue(new Promise(resolve => { finish = resolve }))
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  await wrapper.get('.issue-row').trigger('click')
  await flushPromises()
  expect(useBackgroundTasksStore().tasks.filter(task => task.subject === copy.details)).toHaveLength(1)
  expect(wrapper.get('.issue-detail').text()).not.toContain(copy.noDescription)
  await wrapper.get(`button[aria-label="${copy.dismissDetails}"]`).trigger('click')
  await flushPromises()
  expect(useBackgroundTasksStore().tasks.filter(task => task.subject === copy.details)).toHaveLength(0)
  finish({ status: 'ok', data: issue })
  await flushPromises()
  expect(wrapper.find('.issue-detail').exists()).toBe(false)
})

it('puts a custom unresolved tracker state in the In progress filter', async () => {
  const trackerIssue = { connectionId: 'work', issueId: 'NGG-1552', summary: 'Implement issue flow',
    project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null,
    state: { name: 'Implementation', color: null }, stateCategory: 'inProgress', priority: null,
    assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null,
    reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null,
    estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null }
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [
    { repositoryPath: '/repos/next-git-gui', connectionId: 'work', prefixes: ['NGG'] },
  ], lookupFailures: [] } })
  ipc.listOpenIssueTrackerIssues.mockResolvedValue({ status: 'ok', data: { kind: 'fresh', issues: [trackerIssue],
    records: [], lookupFailures: [], nextOffset: null, fetchedAtMillis: Date.now() } })
  const wrapper = mount(GcIssueIntake, { props: { repoPath: '/repos/next-git-gui' } })
  await flushPromises()
  expect(wrapper.find('[data-issue-key="work:NGG-1552"]').exists()).toBe(false)
  await wrapper.findAll('.issue-pills [role="tab"]').find(button => button.text() === 'In progress')!.trigger('click')
  expect(wrapper.get('[data-issue-key="work:NGG-1552"]').text()).toContain('Implementation')
})
