import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { h } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcIssueHoverWorkspace from '@/components/organisms/GcIssueHoverWorkspace.vue'
import GcIssueHovercard from '@/components/molecules/GcIssueHovercard.vue'
import GcPullRequestsView from '@/components/views/GcPullRequestsView.vue'
import { ISSUE_HOVER, ISSUE_PREFETCH_ROOT_SELECTOR } from '@/constants/issueHover'
import { REPOSITORY_ISSUES_COPY } from '@/constants/repositoryIssues'
import { resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import { useMessagesStore } from '@/stores/messages'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { inboxPage, inboxRow } from '@/tests/support/pullRequestInboxFixtures'
import type { ProviderAccountView, ProviderRepository, TrackerIssueOutcome, TrackerIssuePreview } from '@/types/generated/bindings'

const ipc = vi.hoisted(() => ({
  listProviderAccounts: vi.fn(), listPullRequestInbox: vi.fn(), listSavedPrInboxFilters: vi.fn(),
  getPrInboxLastUsedFilter: vi.fn(), listLocalPullRequests: vi.fn(), listIssueTrackerConnections: vi.fn(),
  getIssueTrackerBindings: vi.fn(), resolveRepositoryProviderLink: vi.fn(), mapProviderRepository: vi.fn(),
  getProviderReference: vi.fn(), getIssueTrackerPreview: vi.fn(), warmIssueTrackerPreviews: vi.fn(),
  cancelIssueTrackerPreview: vi.fn(), openProviderIssueInBrowser: vi.fn(), openIssueTrackerIssue: vi.fn(),
}))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(ipc), ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 },
    PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }
})
vi.mock('@/api/issuePreview', () => ({ getIssueTrackerPreview: ipc.getIssueTrackerPreview,
  warmIssueTrackerPreviews: ipc.warmIssueTrackerPreviews, cancelIssueTrackerPreview: ipc.cancelIssueTrackerPreview }))
const ok = <T>(data: T) => ({ status: 'ok' as const, data })
const account: ProviderAccountView = { connectionId: 'github|account-1', providerAccountId: 'provider_account:1',
  kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer', apiOrigin: 'https://api.github.com',
  webOrigin: 'https://github.com', serverVersion: null }
const FIRST_PATH = '/work/first'
const SECOND_PATH = '/work/second'
const FIRST_REPOSITORY = 'acme/first'
const SECOND_REPOSITORY = 'acme/second'
const FIRST_REMOTE = 'remote-first'
const SECOND_REMOTE = 'remote-second'
const MINIMUM_ROWS = 3
const MINIMUM_SCOPES = 2
const MINIMUM_CHIPS = 5
const MINIMUM_LOCAL_CHIPS = 2
const MINIMUM_OBSERVERS = 3
let pinia: ReturnType<typeof createPinia>
const visibilityObservers: ((elements: HTMLElement[], visible: boolean) => HTMLElement[])[] = []

function visibility(elements: HTMLElement[], visible: boolean): void {
  expect(elements.length).toBeGreaterThan(0)
  expect(visibilityObservers.length).toBeGreaterThanOrEqual(MINIMUM_OBSERVERS)
  const notified = new Set(visibilityObservers.flatMap(observer => observer(elements, visible)))
  expect(notified.size).toBe(elements.length)
}
function scrollports(wrapper: Awaited<ReturnType<typeof render>>): HTMLElement[] {
  const elements = wrapper.findAll<HTMLElement>(ISSUE_PREFETCH_ROOT_SELECTOR)
  expect(elements.length).toBeGreaterThan(0)
  return elements.map(element => element.element)
}

function repository(fullPath: string, remoteId: string): ProviderRepository {
  return { connectionId: account.connectionId, fullPath, remoteId, webUrl: `https://github.com/${fullPath}`, canWrite: true }
}
function preview(path: string, connectionId: string, issueId: string): TrackerIssuePreview {
  return { connectionId, issueId, summary: `${path} ${issueId}`, project: { key: 'NGG', name: 'GitVane', icon: null },
    issueType: null, state: null, stateCategory: 'open', priority: null, assignees: [], labels: [], dueDateMillis: null,
    resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null,
    linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null }
}
function providerRows() {
  return [
    inboxRow(1, { repositoryFullPath: FIRST_REPOSITORY, repositoryRemoteId: FIRST_REMOTE }, 'Fix NGG-1 and #7'),
    inboxRow(2, { repositoryFullPath: FIRST_REPOSITORY, repositoryRemoteId: FIRST_REMOTE }, 'Fix NGG-2'),
    inboxRow(3, { repositoryFullPath: SECOND_REPOSITORY, repositoryRemoteId: SECOND_REMOTE }, 'Fix NGG-1 and #7'),
  ]
}
async function render() {
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, global: { plugins: [pinia] },
    props: { view: 'pullRequests' }, slots: { default: () => h(GcPullRequestsView) } })
  await flushPromises()
  expect(wrapper.findAll('[data-ui="pr-inbox.row"]').length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
  return wrapper
}
async function warm(wrapper: Awaited<ReturnType<typeof render>>) {
  const pills = wrapper.findAll<HTMLElement>('[data-ui="pr-inbox.row"] .issue-pill')
  expect(pills.length).toBeGreaterThanOrEqual(MINIMUM_CHIPS)
  visibility(scrollports(wrapper), true)
  visibility(pills.map(pill => pill.element), true)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  return pills
}

enableAutoUnmount(afterEach)
beforeEach(async () => {
  vi.useFakeTimers()
  vi.resetAllMocks()
  visibilityObservers.length = 0
  resetProviderAccountsBootstrap()
  pinia = createPinia()
  setActivePinia(pinia)
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  vi.stubGlobal('IntersectionObserver', class implements IntersectionObserver {
    readonly root = null
    readonly rootMargin = '0px'
    readonly thresholds = [0]
    private observed = new Set<Element>()
    constructor(callback: IntersectionObserverCallback) {
      visibilityObservers.push((elements, visible) => {
        const observed = elements.filter(element => this.observed.has(element))
        if (observed.length > 0) callback(observed.map(element => ({
          target: element, isIntersecting: visible, intersectionRatio: visible ? 1 : 0,
          boundingClientRect: element.getBoundingClientRect(), intersectionRect: element.getBoundingClientRect(),
          rootBounds: null, time: performance.now(),
        })), this)
        return observed
      })
    }
    observe(element: Element) { this.observed.add(element) }
    unobserve(element: Element) { this.observed.delete(element) }
    disconnect() { this.observed.clear() }
    takeRecords(): IntersectionObserverEntry[] { return [] }
  })
  ipc.listProviderAccounts.mockResolvedValue(ok({ accounts: [account], unavailable: [] }))
  ipc.listPullRequestInbox.mockResolvedValue(ok(inboxPage('authored', providerRows())))
  ipc.listSavedPrInboxFilters.mockResolvedValue(ok({ filters: [], rejected: [], limit: 50, truncated: false }))
  ipc.getPrInboxLastUsedFilter.mockResolvedValue(ok(null))
  ipc.listLocalPullRequests.mockResolvedValue(ok({ kind: 'Listed', data: { records: [{
    repository_identity: 'first', id: 'local-first', title: 'Local NGG-9 and #9', state: 'open',
    base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40), revision: 0, revision_oid: 'c'.repeat(40),
  }] } }))
  ipc.listIssueTrackerConnections.mockResolvedValue(ok([{ connectionId: 'tracker', baseUrl: 'https://tracker.example', label: 'Tracker', source: 'youTrack' }]))
  ipc.getIssueTrackerBindings.mockImplementation((path: string) => Promise.resolve(ok({
    bindings: [{ repositoryPath: path, connectionId: 'tracker', prefixes: ['NGG'] }], lookupFailures: [],
  })))
  ipc.resolveRepositoryProviderLink.mockImplementation((path: string) => Promise.resolve(ok({
    resolution: { kind: 'resolved', repository: { providerAccountId: account.providerAccountId,
      host: 'github.com', fullPath: path === FIRST_PATH ? FIRST_REPOSITORY : SECOND_REPOSITORY } },
    unrecognizedRemotes: [], unconnectedHosts: [],
  })))
  ipc.mapProviderRepository.mockImplementation((_connectionId: string, fullPath: string, remoteId: string | null) =>
    Promise.resolve(ok(repository(fullPath, remoteId ?? (fullPath === FIRST_REPOSITORY ? FIRST_REMOTE : SECOND_REMOTE)))))
  ipc.warmIssueTrackerPreviews.mockImplementation((path: string, connectionId: string, issueIds: string[]) =>
    Promise.resolve(issueIds.map(issueId => ({ kind: 'found', issue: preview(path, connectionId, issueId) }))))
  ipc.getIssueTrackerPreview.mockImplementation((path: string, connectionId: string, issueId: string) =>
    Promise.resolve(ok({ kind: 'found', issue: preview(path, connectionId, issueId) })))
  ipc.getProviderReference.mockImplementation((target: ProviderRepository, number: number) => Promise.resolve(ok({
    kind: 'issue', issue: { id: String(number), number, title: `${target.fullPath} #${number}`, author: 'reviewer',
      state: 'open', assignee: null, assignees: [], labels: [], source: 'gitHub', webUrl: `${target.webUrl}/issues/${number}`,
      updatedAtMillis: null, description: null, commentCount: null },
  })))
  ipc.cancelIssueTrackerPreview.mockResolvedValue(undefined)
  ipc.openIssueTrackerIssue.mockResolvedValue(ok(null))
  ipc.openProviderIssueInBrowser.mockResolvedValue(ok(null))
  const workspace = useWorkspaceStore()
  workspace.tabs = [
    { id: 'first', kind: 'repository', repoPath: FIRST_PATH, label: 'First', available: true },
    { id: 'second', kind: 'repository', repoPath: SECOND_PATH, label: 'Second', available: true },
  ]
  workspace.activeTabId = 'first'
  useRepositoryStore().repoPath = FIRST_PATH
  await useProvidersStore().loadAccounts()
})
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks() })

describe('production inbox issue hover context', () => {
  it('waits for the scrollport before warming intersecting issue chips', async () => {
    const wrapper = await render()
    const pills = wrapper.findAll<HTMLElement>('[data-ui="pr-inbox.row"] .issue-pill')
    expect(pills.length).toBeGreaterThanOrEqual(MINIMUM_CHIPS)
    const roots = scrollports(wrapper)
    visibility(roots, false)
    visibility(pills.map(pill => pill.element), true)
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.warmIssueTrackerPreviews).not.toHaveBeenCalled()
    expect(ipc.getProviderReference).not.toHaveBeenCalled()
    visibility(roots, true)
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(MINIMUM_SCOPES)
    expect(ipc.getProviderReference).toHaveBeenCalledTimes(MINIMUM_SCOPES)
  })

  it('warms the mounted view by repository and keeps identical provider numbers isolated', async () => {
    const wrapper = await render()
    const pills = await warm(wrapper)
    const requests = ipc.warmIssueTrackerPreviews.mock.calls
    expect(requests.length).toBeGreaterThanOrEqual(MINIMUM_SCOPES)
    expect(requests.map(call => call.slice(0, 3))).toEqual([
      [FIRST_PATH, 'tracker', ['NGG-1', 'NGG-2']], [SECOND_PATH, 'tracker', ['NGG-1']],
    ])
    expect(ipc.getProviderReference.mock.calls.length).toBeGreaterThanOrEqual(MINIMUM_SCOPES)
    expect(ipc.getProviderReference).toHaveBeenCalledWith(repository(FIRST_REPOSITORY, FIRST_REMOTE), 7, false)
    expect(ipc.getProviderReference).toHaveBeenCalledWith(repository(SECOND_REPOSITORY, SECOND_REMOTE), 7, false)
    await pills[0]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(wrapper.getComponent(GcIssueHovercard).props('loading')).toBe(false)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain(`${FIRST_PATH} NGG-1`)
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await flushPromises()
    await pills[0]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(wrapper.getComponent(GcIssueHovercard).props('loading')).toBe(false)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain(`${FIRST_PATH} NGG-1`)
    await pills[3]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain(`${SECOND_PATH} NGG-1`)
    await pills[4]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain(`${SECOND_REPOSITORY} #7`)
    document.querySelector<HTMLButtonElement>('[data-ui="issue-hover.open"]')!.click()
    await flushPromises()
    expect(ipc.openProviderIssueInBrowser).toHaveBeenCalledWith(repository(SECOND_REPOSITORY, SECOND_REMOTE), 7)
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
    expect(ipc.getProviderReference).toHaveBeenCalledTimes(MINIMUM_SCOPES)
  })

  it('uses the local row repository after leaving the provider bucket', async () => {
    const wrapper = await render()
    await wrapper.get('[data-bucket="local"]').trigger('click')
    await flushPromises()
    const pills = wrapper.findAll<HTMLElement>('[data-ui="pr-inbox.row"] .issue-pill')
    expect(pills.length).toBeGreaterThanOrEqual(MINIMUM_LOCAL_CHIPS)
    visibility(scrollports(wrapper), true)
    visibility(pills.map(pill => pill.element), true)
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledWith(FIRST_PATH, 'tracker', ['NGG-9'], expect.any(String))
    expect(ipc.getProviderReference).toHaveBeenCalledWith(repository(FIRST_REPOSITORY, FIRST_REMOTE), 9, false)
    await pills[0]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain(`${FIRST_PATH} NGG-9`)
    document.querySelector<HTMLButtonElement>('[data-ui="issue-hover.open"]')!.click()
    await flushPromises()
    expect(ipc.openIssueTrackerIssue).toHaveBeenCalledWith(FIRST_PATH, 'tracker', 'NGG-9')
  })

  it('keeps provider references available without borrowing an ambiguous local tracker binding', async () => {
    useWorkspaceStore().tabs.push({ id: 'duplicate', kind: 'repository', repoPath: '/work/duplicate', label: 'Duplicate', available: true })
    const wrapper = await render()
    const rows = wrapper.findAll('[data-ui="pr-inbox.row"]')
    expect(rows.length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
    const providerPills = rows[2]!.findAll('.issue-pill')
    expect(providerPills.length).toBeGreaterThan(0)
    expect(providerPills.map(pill => pill.text())).toEqual(['#7'])
    await providerPills[0]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(ipc.getProviderReference).toHaveBeenCalledWith(repository(SECOND_REPOSITORY, SECOND_REMOTE), 7, false)
    expect(ipc.getIssueTrackerBindings.mock.calls.length).toBeGreaterThan(0)
    expect(ipc.getIssueTrackerBindings).not.toHaveBeenCalledWith(SECOND_PATH, false)
  })

  it('cancels a visible batch on bucket changes and suppresses its late failure', async () => {
    let finish!: (outcomes: TrackerIssueOutcome[]) => void
    const settledWarm = vi.fn((outcomes: TrackerIssueOutcome[]) => outcomes)
    ipc.warmIssueTrackerPreviews.mockImplementationOnce(() => new Promise<TrackerIssueOutcome[]>(resolve => { finish = resolve }).then(settledWarm))
    const wrapper = await render()
    await warm(wrapper)
    expect(ipc.warmIssueTrackerPreviews.mock.calls.length).toBeGreaterThan(0)
    const requestId = ipc.warmIssueTrackerPreviews.mock.calls[0]![3]
    await wrapper.get('[data-bucket="local"]').trigger('click')
    await flushPromises()
    expect(ipc.cancelIssueTrackerPreview).toHaveBeenCalledWith(requestId)
    finish([{ kind: 'unavailable', connectionId: 'tracker', issueId: 'NGG-1', reason: 'network' }])
    await flushPromises()
    expect(settledWarm.mock.calls.length).toBeGreaterThan(0)
    expect(ipc.cancelIssueTrackerPreview.mock.calls.length).toBeGreaterThan(0)
    expect(wrapper.findAll('[data-ui="pr-inbox.row"]').length).toBeGreaterThan(0)
    expect(wrapper.findComponent(GcIssueHovercard).exists()).toBe(false)
    expect(useMessagesStore().items.filter(message => message.text === REPOSITORY_ISSUES_COPY.trackerFailed)).toHaveLength(0)
  })

  it('cancels a visible batch when its repository becomes unavailable', async () => {
    ipc.warmIssueTrackerPreviews.mockImplementationOnce(() => new Promise(() => undefined))
    const wrapper = await render()
    await warm(wrapper)
    expect(ipc.warmIssueTrackerPreviews.mock.calls.length).toBeGreaterThan(0)
    const requestId = ipc.warmIssueTrackerPreviews.mock.calls[0]![3]
    const workspace = useWorkspaceStore()
    const tab = workspace.tabs.find(candidate => candidate.id === 'first')
    expect(tab).toBeDefined()
    tab!.available = false
    await flushPromises()
    expect(ipc.cancelIssueTrackerPreview).toHaveBeenCalledWith(requestId)
    const rows = wrapper.findAll('[data-ui="pr-inbox.row"]')
    expect(rows.length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
    const pills = rows[0]!.findAll('.issue-pill')
    expect(pills.length).toBeGreaterThan(0)
    expect(pills.map(pill => pill.text())).toEqual(['#7'])
  })
})
