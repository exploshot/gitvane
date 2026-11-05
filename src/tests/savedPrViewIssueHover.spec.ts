import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { h, nextTick } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import GcIssueHoverWorkspace from '@/components/organisms/GcIssueHoverWorkspace.vue'
import GcIssueHovercard from '@/components/molecules/GcIssueHovercard.vue'
import GcPullRequestList from '@/components/organisms/GcPullRequestList.vue'
import { ISSUE_HOVER, ISSUE_PREFETCH_ROOT_SELECTOR } from '@/constants/issueHover'
import { REPOSITORY_ISSUES_COPY } from '@/constants/repositoryIssues'
import { resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import { useMessagesStore } from '@/stores/messages'
import { useProvidersStore } from '@/stores/providers'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { inboxRow } from '@/tests/support/pullRequestInboxFixtures'
import type { ProviderAccountView, ProviderRepository, SavedPrViewResultRow, TrackerIssueOutcome, TrackerIssuePreview } from '@/types/generated/bindings'

const ipc = vi.hoisted(() => ({
  listProviderAccounts: vi.fn(), listSavedPrViewMatches: vi.fn(), listIssueTrackerConnections: vi.fn(),
  getIssueTrackerBindings: vi.fn(), resolveRepositoryProviderLink: vi.fn(), mapProviderRepository: vi.fn(),
  getProviderReference: vi.fn(), getIssueTrackerPreview: vi.fn(), warmIssueTrackerPreviews: vi.fn(),
  cancelIssueTrackerPreview: vi.fn(), openProviderIssueInBrowser: vi.fn(), openIssueTrackerIssue: vi.fn(),
}))
vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(ipc), ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 } }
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
const FIRST_TRACKER = 'tracker-first'
const SECOND_TRACKER = 'tracker-second'
const MINIMUM_ROWS = 2
const MINIMUM_CHIPS_PER_ROW = 4
const MINIMUM_BATCHES = 2
const MINIMUM_PROVIDER_REQUESTS = 4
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
function savedRows(): SavedPrViewResultRow[] {
  return [
    inboxRow(1, { repositoryFullPath: FIRST_REPOSITORY, repositoryRemoteId: FIRST_REMOTE }, 'Fix NGG-1 and #7'),
    inboxRow(2, { repositoryFullPath: SECOND_REPOSITORY, repositoryRemoteId: SECOND_REMOTE }, 'Fix NGG-1 and #7'),
  ].map(row => ({ repositoryFullPath: row.repositoryFullPath, repositoryRemoteId: row.repositoryRemoteId,
    pullRequest: { ...row.pullRequest, display: { ...row.pullRequest.display, description: 'Related NGG-2 and #8' } } }))
}
async function render() {
  const dashboard = usePullRequestDashboardStore()
  dashboard.repository = repository(FIRST_REPOSITORY, FIRST_REMOTE)
  dashboard.repoPath = FIRST_PATH
  dashboard.sort = 'numberAsc'
  dashboard.setSavedView(account.providerAccountId, { state: 'open' })
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, global: { plugins: [pinia] },
    props: { view: 'repository' }, slots: { default: () => h(GcPullRequestList) } })
  await flushPromises()
  expect(wrapper.findAll('[data-pr-id]').length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
  return wrapper
}
async function warm(wrapper: Awaited<ReturnType<typeof render>>) {
  const rows = wrapper.findAll('[data-pr-id]')
  expect(rows.length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
  for (const row of rows) expect(row.findAll('.issue-pill').length).toBeGreaterThanOrEqual(MINIMUM_CHIPS_PER_ROW)
  const pills = wrapper.findAll<HTMLElement>('[data-pr-id] .issue-pill')
  visibility(scrollports(wrapper), true)
  visibility(pills.map(pill => pill.element), true)
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
}
async function show(wrapper: Awaited<ReturnType<typeof render>>, rowId: string, issueId: string) {
  const pills = wrapper.get(`[data-pr-id="${rowId}"]`).findAll('.issue-pill')
  expect(pills.length).toBeGreaterThanOrEqual(MINIMUM_CHIPS_PER_ROW)
  const pill = pills.find(candidate => candidate.text() === issueId)
  if (pill === undefined) throw new Error(`Missing issue chip ${issueId}`)
  await pill.trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  const card = wrapper.getComponent(GcIssueHovercard)
  expect(card.props('loading')).toBe(false)
  const element = document.querySelector<HTMLElement>('[data-issue-hovercard]')
  if (element === null) throw new Error('Missing issue card')
  return element
}
async function open(card: HTMLElement) {
  const button = card.querySelector<HTMLButtonElement>('[data-ui="issue-hover.open"]')
  if (button === null) throw new Error('Missing issue open action')
  button.click()
  await flushPromises()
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
  ipc.listSavedPrViewMatches.mockResolvedValue(ok({ rows: savedRows(), truncated: false }))
  ipc.listIssueTrackerConnections.mockResolvedValue(ok([FIRST_TRACKER, SECOND_TRACKER].map(connectionId => ({
    connectionId, baseUrl: `https://${connectionId}.example`, label: connectionId, source: 'youTrack',
  }))))
  ipc.getIssueTrackerBindings.mockImplementation((path: string) => Promise.resolve(ok({
    bindings: [{ repositoryPath: path, connectionId: path === FIRST_PATH ? FIRST_TRACKER : SECOND_TRACKER, prefixes: ['NGG'] }],
    lookupFailures: [],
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

describe('saved PR view issue hover context', () => {
  it('waits for the scrollport before warming intersecting issue chips', async () => {
    const wrapper = await render()
    const rows = wrapper.findAll('[data-pr-id]')
    expect(rows.length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
    for (const row of rows) expect(row.findAll('.issue-pill').length).toBeGreaterThanOrEqual(MINIMUM_CHIPS_PER_ROW)
    const pills = wrapper.findAll<HTMLElement>('[data-pr-id] .issue-pill')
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
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(MINIMUM_BATCHES)
    expect(ipc.getProviderReference).toHaveBeenCalledTimes(MINIMUM_PROVIDER_REQUESTS)
  })

  it('warms titles and descriptions by row repository and opens warm first and repeat hovers', async () => {
    const wrapper = await render()
    await warm(wrapper)
    const requests = ipc.warmIssueTrackerPreviews.mock.calls
    expect(requests.length).toBeGreaterThanOrEqual(MINIMUM_BATCHES)
    expect(requests.map(call => call.slice(0, 3))).toEqual([
      [FIRST_PATH, FIRST_TRACKER, ['NGG-1', 'NGG-2']], [SECOND_PATH, SECOND_TRACKER, ['NGG-1', 'NGG-2']],
    ])
    expect(ipc.getProviderReference.mock.calls.length).toBeGreaterThanOrEqual(MINIMUM_PROVIDER_REQUESTS)
    expect(ipc.getProviderReference).toHaveBeenCalledTimes(MINIMUM_PROVIDER_REQUESTS)
    const rows = usePullRequestDashboardStore().viewRows
    expect(rows.length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
    for (const row of rows) {
      for (const number of [7, 8]) expect(ipc.getProviderReference).toHaveBeenCalledWith(
        repository(row.repositoryFullPath, row.repositoryRemoteId), number, false)
    }
    expect((await show(wrapper, 'pull-request-1', 'NGG-1')).textContent).toContain(`${FIRST_PATH} NGG-1`)
    const trackerCard = await show(wrapper, 'pull-request-2', 'NGG-2')
    expect(trackerCard.textContent).toContain(`${SECOND_PATH} NGG-2`)
    await open(trackerCard)
    expect(ipc.openIssueTrackerIssue).toHaveBeenCalledWith(SECOND_PATH, SECOND_TRACKER, 'NGG-2')
    for (const issueId of ['#7', '#8']) {
      const card = await show(wrapper, 'pull-request-2', issueId)
      expect(card.textContent).toContain(`${SECOND_REPOSITORY} ${issueId}`)
      await open(card)
      expect(ipc.openProviderIssueInBrowser).toHaveBeenLastCalledWith(repository(SECOND_REPOSITORY, SECOND_REMOTE), Number(issueId.slice(1)))
    }
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await nextTick()
    expect((await show(wrapper, 'pull-request-2', '#8')).textContent).toContain(`${SECOND_REPOSITORY} #8`)
    await warm(wrapper)
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(MINIMUM_BATCHES)
    expect(ipc.getProviderReference).toHaveBeenCalledTimes(MINIMUM_PROVIDER_REQUESTS)
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  })

  it('withholds row chips until their own provider mapping resolves', async () => {
    let finish!: (value: ReturnType<typeof ok<ProviderRepository>>) => void
    ipc.mapProviderRepository.mockImplementation((_connectionId: string, fullPath: string) => fullPath === SECOND_REPOSITORY
      ? new Promise(resolve => { finish = resolve }) : Promise.resolve(ok(repository(FIRST_REPOSITORY, FIRST_REMOTE))))
    const wrapper = await render()
    expect(wrapper.get('[data-pr-id="pull-request-1"]').findAll('.issue-pill').length).toBeGreaterThanOrEqual(MINIMUM_CHIPS_PER_ROW)
    expect(wrapper.get('[data-pr-id="pull-request-2"]').findAll('.issue-pill')).toHaveLength(0)
    finish(ok(repository(SECOND_REPOSITORY, SECOND_REMOTE)))
    await flushPromises()
    await warm(wrapper)
    expect((await show(wrapper, 'pull-request-2', '#7')).textContent).toContain(`${SECOND_REPOSITORY} #7`)
  })

  it('revokes chips when saved row metadata disappears without borrowing the active repository', async () => {
    const wrapper = await render()
    await warm(wrapper)
    const dashboard = usePullRequestDashboardStore()
    expect(dashboard.viewRows.length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
    dashboard.viewRows = dashboard.viewRows.filter(row => row.repositoryFullPath !== SECOND_REPOSITORY)
    await flushPromises()
    expect(wrapper.findAll('[data-pr-id]').length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
    expect(wrapper.get('[data-pr-id="pull-request-1"]').findAll('.issue-pill').length).toBeGreaterThanOrEqual(MINIMUM_CHIPS_PER_ROW)
    expect(wrapper.get('[data-pr-id="pull-request-2"]').findAll('.issue-pill')).toHaveLength(0)
  })

  it('cancels saved-view prefetch when the view changes and suppresses its late failure', async () => {
    let finish!: (outcomes: TrackerIssueOutcome[]) => void
    const settled = vi.fn((outcomes: TrackerIssueOutcome[]) => outcomes)
    ipc.warmIssueTrackerPreviews.mockImplementation((path: string, connectionId: string, issueIds: string[]) => path === SECOND_PATH
      ? new Promise<TrackerIssueOutcome[]>(resolve => { finish = resolve }).then(settled)
      : Promise.resolve(issueIds.map(issueId => ({ kind: 'found', issue: preview(path, connectionId, issueId) }))))
    const wrapper = await render()
    await warm(wrapper)
    expect(ipc.warmIssueTrackerPreviews.mock.calls.length).toBeGreaterThanOrEqual(MINIMUM_BATCHES)
    const request = ipc.warmIssueTrackerPreviews.mock.calls.find(call => call[0] === SECOND_PATH)
    if (request === undefined) throw new Error('Missing warm request')
    usePullRequestDashboardStore().setSavedView(account.providerAccountId, { state: 'closed' })
    await flushPromises()
    expect(ipc.cancelIssueTrackerPreview).toHaveBeenCalledWith(request[3])
    finish(request[2].map((issueId: string) => ({ kind: 'unavailable', connectionId: request[1], issueId, reason: 'network' })))
    await flushPromises()
    expect(settled.mock.calls.length).toBeGreaterThan(0)
    expect(wrapper.findAll('[data-pr-id]').length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
    expect(wrapper.findComponent(GcIssueHovercard).exists()).toBe(false)
    expect(useMessagesStore().items.filter(message => message.text === REPOSITORY_ISSUES_COPY.trackerFailed)).toHaveLength(0)
  })

  it('rejects a mismatched mapped repository without exposing active-repository chips', async () => {
    ipc.mapProviderRepository.mockImplementation((_connectionId: string, fullPath: string) =>
      Promise.resolve(ok(repository(fullPath, FIRST_REMOTE))))
    const wrapper = await render()
    expect(ipc.mapProviderRepository.mock.calls.length).toBeGreaterThanOrEqual(MINIMUM_ROWS)
    expect(wrapper.get('[data-pr-id="pull-request-1"]').findAll('.issue-pill').length).toBeGreaterThanOrEqual(MINIMUM_CHIPS_PER_ROW)
    expect(wrapper.get('[data-pr-id="pull-request-2"]').findAll('.issue-pill')).toHaveLength(0)
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThan(0)
    expect(messages.some(message => message.detail === REPOSITORY_ISSUES_COPY.unverifiedCandidate)).toBe(true)
  })
})
