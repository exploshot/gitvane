import { createPinia, setActivePinia } from 'pinia'
import { config, enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { h, nextTick, ref } from 'vue'
import GcIssueHoverWorkspace from '@/components/organisms/GcIssueHoverWorkspace.vue'
import GcIssueTrackerSettings from '@/components/organisms/GcIssueTrackerSettings.vue'
import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import GcIssueHovercard from '@/components/molecules/GcIssueHovercard.vue'
import GcCommitGraphRow from '@/components/organisms/GcCommitGraphRow.vue'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import { childCommit, FIXTURE_NOW_MS, makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { useWorkspaceStore } from '@/stores/workspace'
import { useRepositoryStore } from '@/stores/repository'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useProvidersStore } from '@/stores/providers'
import { ISSUE_HOVER, ISSUE_HOVER_COPY, ISSUE_PREFETCH_ROOT_SELECTOR, TRACKER_SUBTASK_COUNT_MAX } from '@/constants/issueHover'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import { COMMIT_HOVER } from '@/constants/commitHover'
import { REPOSITORY_ISSUES_COPY, TRACKER_HOVER_LOOKUP_CONCURRENCY } from '@/constants/repositoryIssues'
import { ISSUE_TRACKER_COPY } from '@/constants/issueTracker'
import { CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS, CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import { PROVIDER_ACCOUNT_LOAD_TOAST_KEY, PROVIDER_COPY } from '@/constants/providers'
import { useToastStore } from '@/stores/toasts'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { useIssueHoverStore } from '@/stores/issueHover'
import { bootstrapProviderAccounts, resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import type { IssueReference } from '@/composables/issueReferences'
import type { ProviderReviewDetail, TrackerIssueOutcome, TrackerIssuePreview } from '@/types/generated/bindings'
const unavailableProviderReference: IssueReference = {
  kind: 'provider', issueId: '#973', repository: 'owner/repo', start: 0, end: 4, connectionId: 'github',
}
const reviewDetailFixture: ProviderReviewDetail = {
  request: { id: '1', number: 7, title: 'Fixture review', body: '', state: 'open', draft: false, author: 'author-user', sourceBranch: 'topic', targetBranch: 'main', headOid: 'b'.repeat(40), baseOid: 'a'.repeat(40), fromFork: false, webUrl: 'https://github.com/octo/repo/pull/7', updatedAt: '', changedFiles: null },
  files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null }, checks: { items: [], nextCursor: null, diagnostics: [] }, statuses: { items: [], nextCursor: null, diagnostics: [] }, actions: [], diagnostics: [],
}
function trackerPreview(summary: string): TrackerIssuePreview {
  return {
    connectionId: 'work', issueId: 'NGG-1', summary,
    project: { key: 'NGG', name: 'GitVane', icon: null },
    issueType: null, state: null, stateCategory: 'open', priority: null, assignees: [], labels: [],
    dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null,
    reporter: null, createdAtMillis: null, updatedAtMillis: null,
    linkedIssues: [], subtaskProgress: null, estimateMinutes: null,
    spentMinutes: null, commentCount: null, latestComment: null,
  }
}
function foundTrackerPreviews(): void {
  ipc.getIssueTrackerPreview.mockImplementation((_path: string, connectionId: string, issueId: string) =>
    Promise.resolve({ status: 'ok', data: { kind: 'found', issue: {
      ...trackerPreview(issueId), connectionId, issueId,
    } } }))
}
const ipc = vi.hoisted(() => ({ listIssueTrackerConnections: vi.fn(), getIssueTrackerBindings: vi.fn(), connectIssueTracker: vi.fn(), getIssueTrackerPreview: vi.fn(), warmIssueTrackerPreviews: vi.fn(), cancelIssueTrackerPreview: vi.fn(), openIssueTrackerIssue: vi.fn(), resolveRepositoryProviderLink: vi.fn(), listProviderAccounts: vi.fn(), mapProviderRepository: vi.fn(), getProviderReference: vi.fn(), listProviderIssues: vi.fn(), openProviderIssueInBrowser: vi.fn(), openChangeRequestInBrowser: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: ipc, ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 } }))
vi.mock('@/api/issuePreview', () => ({ getIssueTrackerPreview: ipc.getIssueTrackerPreview, warmIssueTrackerPreviews: ipc.warmIssueTrackerPreviews, cancelIssueTrackerPreview: ipc.cancelIssueTrackerPreview }))
type VisibilityObserver = IntersectionObserver & {
  observed: Set<Element>
  emit: (elements: HTMLElement[], visible: boolean) => void
  measure: () => void
}
let visibility: { show: (elements: HTMLElement[]) => void; hide: (elements: HTMLElement[]) => void; measure: () => void }
let observers: VisibilityObserver[]
let testPinia: ReturnType<typeof createPinia>
let previousPlugins: typeof config.global.plugins
enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.useFakeTimers(); vi.resetAllMocks(); resetProviderAccountsBootstrap()
  testPinia = createPinia()
  setActivePinia(testPinia)
  previousPlugins = config.global.plugins
  config.global.plugins = [testPinia]
  vi.spyOn(useIssueTrackerStore(), 'listConnections').mockImplementation(() => ipc.listIssueTrackerConnections())
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  observers = []
  visibility = {
    show: elements => observers.forEach(observer => observer.emit(elements, true)),
    hide: elements => observers.forEach(observer => observer.emit(elements, false)),
    measure: () => observers.forEach(observer => observer.measure()),
  }
  vi.stubGlobal('IntersectionObserver', class implements IntersectionObserver {
    readonly root: Element | Document | null
    readonly rootMargin: string
    readonly thresholds = [0]
    private callback: IntersectionObserverCallback
    readonly observed = new Set<Element>()
    constructor(callback: IntersectionObserverCallback, options?: IntersectionObserverInit) {
      this.callback = callback
      this.root = options?.root ?? null
      this.rootMargin = options?.rootMargin ?? '0px'
      observers.push(this)
    }
    observe(element: Element) { this.observed.add(element) }
    unobserve(element: Element) { this.observed.delete(element) }
    disconnect() { this.observed.clear() }
    takeRecords(): IntersectionObserverEntry[] { return [] }
    emit(elements: HTMLElement[], visible: boolean) {
      this.callback(elements.filter(element => this.observed.has(element)).map(element => ({
        target: element, isIntersecting: visible, intersectionRatio: visible ? 1 : 0,
        boundingClientRect: element.getBoundingClientRect(),
        intersectionRect: element.getBoundingClientRect(), rootBounds: null, time: performance.now(),
      })), this)
    }
    measure() {
      if (!(this.root instanceof HTMLElement)) throw new Error('Expected an element observer root')
      const root = this.root.getBoundingClientRect()
      const margin = Number.parseFloat(this.rootMargin)
      for (const element of this.observed) {
        if (!(element instanceof HTMLElement)) throw new Error('Expected an element target')
        const target = element.getBoundingClientRect()
        let top = Math.max(target.top, root.top - margin)
        let bottom = Math.min(target.bottom, root.bottom + margin)
        let left = Math.max(target.left, root.left)
        let right = Math.min(target.right, root.right)
        for (let parent = element.parentElement; parent !== null && parent !== this.root; parent = parent.parentElement) {
          const style = getComputedStyle(parent)
          const bounds = parent.getBoundingClientRect()
          if (/auto|scroll|hidden|clip/.test(style.overflowY || style.overflow)) {
            top = Math.max(top, bounds.top)
            bottom = Math.min(bottom, bounds.bottom)
          }
          if (/auto|scroll|hidden|clip/.test(style.overflowX || style.overflow)) {
            left = Math.max(left, bounds.left)
            right = Math.min(right, bounds.right)
          }
        }
        this.emit([element], this.root.contains(element) && root.width > 0 && root.height > 0
          && target.width > 0 && target.height > 0 && bottom > top && right > left)
      }
    }
  })
  vi.stubGlobal('crypto', { randomUUID: vi.fn(() => 'warm-request-1') })
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockImplementation((repoPath: string) => Promise.resolve({ status: 'ok', data: { bindings: [{ repositoryPath: repoPath, connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } }))
  ipc.getIssueTrackerPreview.mockImplementation((_repo: string, connectionId: string, issueId: string) => Promise.resolve({ status: 'ok', data: { kind: 'notFound', connectionId, issueId } }))
  ipc.warmIssueTrackerPreviews.mockImplementation((_repo: string, connectionId: string, issueIds: string[]) =>
    Promise.resolve(issueIds.map(issueId => ({ kind: 'found', issue: { ...trackerPreview(issueId), connectionId, issueId } }))))
  ipc.cancelIssueTrackerPreview.mockResolvedValue(undefined)
  ipc.openIssueTrackerIssue.mockResolvedValue({ status: 'ok', data: null })
  ipc.openProviderIssueInBrowser.mockResolvedValue({ status: 'ok', data: null })
  ipc.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: { resolution: { kind: 'noRemote' }, unrecognizedRemotes: [], unconnectedHosts: [] } })
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'one', kind: 'repository', repoPath: '/one', label: 'One', available: true }, { id: 'two', kind: 'repository', repoPath: '/two', label: 'Two', available: true }]
  workspace.activeTabId = 'one'
})
afterEach(() => { config.global.plugins = previousPlugins; vi.useRealTimers(); vi.unstubAllGlobals(); vi.restoreAllMocks() })
function render(text = 'Fix NGG-1 then NGG-2') { return mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' }, slots: { default: () => h(GcIssueText, { text }) } }) }
function messageDiagnostics(messages = useMessagesStore()): string {
  return JSON.stringify(messages.items.map(({ key, identity, failure, text }) => ({ key, identity, failure, text })))
}

const validTrackerPreview: TrackerIssuePreview = {
  connectionId: 'work', issueId: 'NGG-1', summary: 'Issue',
  project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null, state: null, stateCategory: 'open',
  priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null,
  descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null,
  linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null,
  commentCount: null, latestComment: null,
}
describe('workspace issue integration', () => {
  it('replays a waiting connection after settings is no longer visible', async () => {
    const connection = { connectionId: 'work', label: 'Work', baseUrl: 'https://tracker.example/', source: 'youTrack' as const }
    ipc.connectIssueTracker
      .mockResolvedValueOnce({ status: 'error', error: { code: CREDENTIAL_STORE_PENDING_CODE, message: 'Approve keychain access' } })
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'connected', connection } })
    vi.spyOn(useProvidersStore(), 'retryWaitingAccounts').mockImplementation(async reloads => {
      await Promise.all(reloads().map(reload => reload()))
    })
    const showSettings = ref(true)
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' },
      slots: { default: () => showSettings.value ? h(GcIssueTrackerSettings) : null } })
    await flushPromises()
    expect(wrapper.find('.issue-settings').exists()).toBe(true)
    const tracker = useIssueTrackerStore()
    await tracker.connect(connection, 'private-test-token', '')
    expect(tracker.credentialWaiting).toBe(true)
    showSettings.value = false
    await nextTick()
    expect(wrapper.find('.issue-settings').exists()).toBe(false)
    window.dispatchEvent(new Event('focus'))
    await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
    await flushPromises()
    expect(ipc.connectIssueTracker).toHaveBeenCalledTimes(2)
    expect(ipc.connectIssueTracker).toHaveBeenLastCalledWith(connection, 'private-test-token')
    expect(tracker.credentialWaiting).toBe(false)
  })
  it('replays a waiting connection again for a focus that arrives during an active replay', async () => {
    const connection = { connectionId: 'work', label: 'Work', baseUrl: 'https://tracker.example/', source: 'youTrack' as const }
    const awaitingApproval = { status: 'error', error: { code: CREDENTIAL_STORE_PENDING_CODE, message: 'Approve keychain access' } }
    let finishReplay: ((value: typeof awaitingApproval) => void) | undefined
    ipc.connectIssueTracker
      .mockResolvedValueOnce(awaitingApproval)
      .mockImplementationOnce(() => new Promise(resolve => { finishReplay = resolve }))
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'connected', connection } })
    vi.spyOn(useProvidersStore(), 'retryWaitingAccounts').mockImplementation(async reloads => {
      await Promise.all(reloads().map(reload => reload()))
    })
    mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' } })
    await flushPromises()
    const tracker = useIssueTrackerStore()
    await tracker.connect(connection, 'private-test-token', '')
    expect(tracker.credentialWaiting).toBe(true)
    window.dispatchEvent(new Event('focus'))
    await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
    expect(ipc.connectIssueTracker).toHaveBeenCalledTimes(2)
    window.dispatchEvent(new Event('focus'))
    await vi.advanceTimersByTimeAsync(CREDENTIAL_STORE_FOCUS_DEBOUNCE_MS)
    expect(ipc.connectIssueTracker).toHaveBeenCalledTimes(2)
    finishReplay?.(awaitingApproval)
    await flushPromises()
    expect(ipc.connectIssueTracker).toHaveBeenCalledTimes(3)
    expect(ipc.connectIssueTracker).toHaveBeenLastCalledWith(connection, 'private-test-token')
    expect(tracker.credentialWaiting).toBe(false)
  })
  it('warms the visible references once as one bounded tracker batch', async () => {
    const wrapper = render()
    await flushPromises()
    expect(observers.length).toBeGreaterThan(0)
    expect(observers.some(observer => observer.root === wrapper.get('.issue-workspace-content').element
      && observer.rootMargin === `${ISSUE_HOVER.prefetchOverscanPx}px 0px`)).toBe(true)
    expect(wrapper.findAll('.issue-pill')).toHaveLength(2)
    visibility.show(wrapper.findAll<HTMLElement>('.issue-pill').map(pill => pill.element))
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(1)
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledWith('/one', 'work', ['NGG-1', 'NGG-2'], 'warm-request-1')
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('NGG-1')
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
    visibility.hide(wrapper.findAll<HTMLElement>('.issue-pill').map(pill => pill.element))
    visibility.show(wrapper.findAll<HTMLElement>('.issue-pill').map(pill => pill.element))
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(1)
  })
  it('warms nested-scrollport overscan above and below without warming distant or horizontally clipped chips', async () => {
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' },
      slots: { default: () => h('div', { 'data-issue-prefetch-root': '', style: { overflow: 'auto' } },
        h(GcIssueText, { text: 'NGG-1 NGG-2 NGG-3 NGG-4 NGG-5' })) } })
    await flushPromises()
    const viewport = wrapper.get<HTMLElement>(ISSUE_PREFETCH_ROOT_SELECTOR).element
    const pills = wrapper.findAll<HTMLElement>('.issue-pill')
    expect(pills).toHaveLength(5)
    const bounds = new DOMRect(100, 400, 400, 200)
    vi.spyOn(wrapper.get('.issue-workspace-content').element, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 800, 1200))
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue(bounds)
    const positions = [
      new DOMRect(bounds.left, bounds.top - ISSUE_HOVER.prefetchOverscanPx / 2, 80, 20),
      new DOMRect(bounds.left, bounds.bottom + ISSUE_HOVER.prefetchOverscanPx / 2, 80, 20),
      new DOMRect(bounds.left, bounds.bottom + ISSUE_HOVER.prefetchOverscanPx + 1, 80, 20),
      new DOMRect(bounds.right + 1, bounds.top, 80, 20),
      new DOMRect(bounds.left, bounds.top, 80, 20),
    ]
    for (const [index, pill] of pills.entries()) vi.spyOn(pill.element, 'getBoundingClientRect').mockReturnValue(positions[index]!)
    visibility.measure()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(1)
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledWith('/one', 'work', ['NGG-1', 'NGG-2', 'NGG-5'], 'warm-request-1')
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
    await pills[1]!.trigger('mouseenter')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('NGG-2')
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
    visibility.measure()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(1)
  })
  it('only warms a nested list after its scrollport enters the workspace', async () => {
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' },
      slots: { default: () => h('div', { 'data-issue-prefetch-root': '', style: { overflow: 'auto' } },
        h(GcIssueText, { text: 'NGG-1' })) } })
    await flushPromises()
    const viewport = wrapper.get<HTMLElement>(ISSUE_PREFETCH_ROOT_SELECTOR).element
    const pills = wrapper.findAll<HTMLElement>('.issue-pill')
    expect(pills).toHaveLength(1)
    const content = wrapper.get('.issue-workspace-content').element
    vi.spyOn(content, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 800, 600))
    const rootBounds = vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue(new DOMRect(100, 650, 400, 200))
    const chipBounds = vi.spyOn(pills[0]!.element, 'getBoundingClientRect').mockReturnValue(new DOMRect(100, 700, 80, 20))
    visibility.measure()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(ipc.warmIssueTrackerPreviews).not.toHaveBeenCalled()
    rootBounds.mockReturnValue(new DOMRect(100, 100, 400, 200))
    chipBounds.mockReturnValue(new DOMRect(100, 150, 80, 20))
    content.dispatchEvent(new Event('scroll'))
    visibility.measure()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(1)
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledWith('/one', 'work', ['NGG-1'], 'warm-request-1')
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  })
  it('cancels a nested warm batch on scroll even when intersection membership does not change', async () => {
    let finish!: (outcomes: TrackerIssueOutcome[]) => void
    ipc.warmIssueTrackerPreviews.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' },
      slots: { default: () => h('div', { 'data-issue-prefetch-root': '', style: { overflow: 'auto' } },
        h(GcIssueText, { text: 'NGG-1' })) } })
    await flushPromises()
    const viewport = wrapper.get<HTMLElement>(ISSUE_PREFETCH_ROOT_SELECTOR).element
    const pills = wrapper.findAll<HTMLElement>('.issue-pill')
    expect(pills).toHaveLength(1)
    vi.spyOn(wrapper.get('.issue-workspace-content').element, 'getBoundingClientRect').mockReturnValue(new DOMRect(0, 0, 800, 600))
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue(new DOMRect(100, 100, 400, 200))
    vi.spyOn(pills[0]!.element, 'getBoundingClientRect').mockReturnValue(new DOMRect(100, 150, 80, 20))
    visibility.measure()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(1)
    viewport.dispatchEvent(new Event('scroll'))
    expect(ipc.cancelIssueTrackerPreview).toHaveBeenCalledWith('warm-request-1')
    finish([{ kind: 'unavailable', connectionId: 'work', issueId: 'NGG-1', reason: 'network' }])
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === REPOSITORY_ISSUES_COPY.trackerFailed)).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(2)
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
    wrapper.unmount()
    expect(observers.length).toBeGreaterThan(0)
    expect(observers.every(observer => observer.observed.size === 0)).toBe(true)
  })
  it('records one message and one background failure for a rejected warm batch', async () => {
    ipc.warmIssueTrackerPreviews.mockRejectedValueOnce(new Error('private warm failure'))
    const wrapper = render('NGG-1')
    await flushPromises()
    const pill = wrapper.get<HTMLElement>('.issue-pill')
    visibility.show([pill.element])
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(useMessagesStore().items.filter(item => item.text === REPOSITORY_ISSUES_COPY.trackerFailed)).toEqual([
      expect.objectContaining({ severity: 'error', count: 1 }),
    ])
    expect(JSON.stringify(useMessagesStore().items)).not.toContain('private warm failure')
  })
  it('only warms intersecting references and reports batch progress', async () => {
    const wrapper = render()
    await flushPromises()
    const pills = wrapper.findAll<HTMLElement>('.issue-pill')
    expect(pills.length).toBeGreaterThan(1)
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(ipc.warmIssueTrackerPreviews).not.toHaveBeenCalled()
    visibility.show([pills[1]!.element])
    const report = vi.spyOn(useBackgroundTasksStore(), 'report')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledWith('/one', 'work', ['NGG-2'], 'warm-request-1')
    expect(report.mock.calls.map(([, completed, total]) => [completed, total])).toEqual([[0, 2], [1, 2], [2, 2]])
  })
  it('deduplicates visible chips with the same issue key', async () => {
    const wrapper = render('NGG-1 and NGG-1')
    await flushPromises()
    const pills = wrapper.findAll<HTMLElement>('.issue-pill')
    expect(pills.length).toBeGreaterThan(1)
    visibility.show(pills.map(pill => pill.element))
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledWith('/one', 'work', ['NGG-1'], 'warm-request-1')
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  })
  it('combines bulk results from two tracker sources without individual lookups', async () => {
    const connectionIds = ['work', 'personal']
    ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: connectionIds.map(connectionId => (
      { connectionId, baseUrl: `https://${connectionId}.example/`, label: connectionId })) })
    ipc.getIssueTrackerBindings.mockImplementation((repositoryPath: string) => Promise.resolve({ status: 'ok', data: {
      bindings: connectionIds.map(connectionId => ({ repositoryPath, connectionId, prefixes: ['NGG'] })), lookupFailures: [],
    } }))
    const wrapper = render('NGG-1')
    await flushPromises()
    const pills = wrapper.findAll<HTMLElement>('.issue-pill')
    expect(pills).toHaveLength(1)
    visibility.show(pills.map(pill => pill.element))
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(connectionIds.length)
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
    await pills[0]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(document.querySelectorAll('[data-ui="issue-hover.open"]')).toHaveLength(connectionIds.length)
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  })
  it('rejects a mismatched bulk outcome and reports the source failure', async () => {
    ipc.warmIssueTrackerPreviews.mockResolvedValueOnce([{ kind: 'found', issue: {
      ...trackerPreview('Wrong issue'), issueId: 'NGG-2',
    } }])
    const wrapper = render('NGG-1')
    await flushPromises()
    const pills = wrapper.findAll<HTMLElement>('.issue-pill')
    expect(pills).toHaveLength(1)
    visibility.show(pills.map(pill => pill.element))
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === REPOSITORY_ISSUES_COPY.trackerFailed)).toHaveLength(1)
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  })
  it('cancels an in-flight warm request when the repository context changes', async () => {
    let finish!: (outcomes: TrackerIssueOutcome[]) => void
    ipc.warmIssueTrackerPreviews.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const wrapper = render()
    await flushPromises()
    const pills = wrapper.findAll<HTMLElement>('.issue-pill')
    expect(pills.length).toBeGreaterThan(0)
    visibility.show([pills[0]!.element])
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(ipc.warmIssueTrackerPreviews).toHaveBeenCalledTimes(1)
    useWorkspaceStore().activeTabId = 'two'
    await flushPromises()
    expect(ipc.cancelIssueTrackerPreview).toHaveBeenCalledWith('warm-request-1')
    finish([{ kind: 'unavailable', connectionId: 'work', issueId: 'NGG-1', reason: 'network' }])
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === REPOSITORY_ISSUES_COPY.trackerFailed)).toHaveLength(0)
  })
  it('drains visible tracker references beyond one bounded batch without individual lookups', async () => {
    const count = ISSUE_HOVER.prefetchCapacity + 1
    const text = Array.from({ length: count }, (_, index) => `NGG-${index + 1}`).join(' ')
    const wrapper = render(text)
    await flushPromises()
    const pills = wrapper.findAll<HTMLElement>('.issue-pill')
    expect(pills).toHaveLength(count)
    visibility.show(pills.map(pill => pill.element))
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs * 2)
    await flushPromises()
    const requests = ipc.warmIssueTrackerPreviews.mock.calls.flatMap((call: unknown[]) => call[2] as string[])
    expect(requests).toHaveLength(count)
    expect(new Set(requests).size).toBe(count)
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  })
  it('aborts every in-flight source lookup when the repository context changes', async () => {
    const connectionIds = ['work', 'personal']
    ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: connectionIds.map(connectionId => (
      { connectionId, baseUrl: `https://${connectionId}.example/`, label: connectionId })) })
    ipc.getIssueTrackerBindings.mockImplementation((repositoryPath: string) => Promise.resolve({ status: 'ok', data: {
      bindings: connectionIds.map(connectionId => ({ repositoryPath, connectionId, prefixes: ['NGG'] })), lookupFailures: [],
    } }))
    ipc.getIssueTrackerPreview.mockImplementation(() => new Promise(() => undefined))
    const wrapper = render('NGG-1')
    await flushPromises()
    await wrapper.get('.issue-pill').trigger('focus')
    const signals = ipc.getIssueTrackerPreview.mock.calls.map((call: unknown[]) => call[3] as AbortSignal)
    expect(signals.length).toBeGreaterThan(1)
    expect(signals.every(signal => !signal.aborted)).toBe(true)
    useWorkspaceStore().activeTabId = 'two'
    await flushPromises()
    expect(signals.every(signal => signal.aborted)).toBe(true)
  })
  it('leaves repository provider-link failures to the issues publisher', async () => {
    ipc.resolveRepositoryProviderLink.mockRejectedValue(new Error('Provider link unavailable'))
    render()
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === REPOSITORY_ISSUES_COPY.loadFailed)).toHaveLength(0)
  })
  it('registers and settles one hover lookup without inline loading text', async () => {
    let finish!: (value: { status: 'ok'; data: TrackerIssueOutcome }) => void
    ipc.getIssueTrackerPreview.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
    const wrapper = render()
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(begin.mock.calls.filter(([start]) => start.subject === ISSUE_HOVER_COPY.loading)).toHaveLength(1)
    expect(tasks.tasks.filter(task => task.subject === ISSUE_HOVER_COPY.loading)).toHaveLength(1)
    expect(document.body.textContent).not.toContain(ISSUE_HOVER_COPY.loading)
    finish({ status: 'ok', data: { kind: 'notFound', connectionId: 'work', issueId: 'NGG-1' } })
    await flushPromises()
    const taskId = begin.mock.results.find((_, index) => begin.mock.calls[index]?.[0].subject === ISSUE_HOVER_COPY.loading)?.value
    expect(settle).toHaveBeenCalledWith(taskId)
    expect(tasks.tasks.filter(task => task.subject === ISSUE_HOVER_COPY.loading)).toHaveLength(0)
  })
  it('publishes one store warning for a failed detected tracker lookup', async () => {
    ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [], lookupFailures: [
      { connectionId: 'work', projectKey: 'NGG', reason: 'signInRequired' },
    ] } })
    const wrapper = render()
    await flushPromises()
    expect(useIssueTrackerStore().lookupFailures.length).toBeGreaterThan(0)
    expect(wrapper.findAll('.issue-pill')).toHaveLength(0)
    const entries = useMessagesStore().items
    expect(ipc.getIssueTrackerBindings.mock.calls.length).toBeGreaterThan(0)
    expect(entries.length).toBeGreaterThan(0)
    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ severity: 'warning', text: ISSUE_TRACKER_COPY.failed,
      detail: REPOSITORY_ISSUES_COPY.signInRequired, count: 1 })
  })
  it('publishes one store error for oversized tracker bindings while keeping the issue chip', async () => {
    ipc.getIssueTrackerBindings.mockImplementation((repositoryPath: string) => Promise.resolve({ status: 'ok', data: { bindings: [{
      repositoryPath, connectionId: 'work', prefixes: ['NGG', ...Array.from({ length: 16 }, (_, index) => `A${index}`)],
    }], lookupFailures: [] } }))
    const wrapper = render()
    await flushPromises()
    expect(useIssueTrackerStore().bindings.length).toBeGreaterThan(0)
    expect(wrapper.findAll('.issue-pill')).toHaveLength(2)
    const entries = useMessagesStore().items
    expect(ipc.getIssueTrackerBindings.mock.calls.length).toBeGreaterThan(0)
    expect(entries.length).toBeGreaterThan(0)
    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({ severity: 'error', text: ISSUE_TRACKER_COPY.invalidPrefixes, count: 1 })
  })
  it('associates a provider review with its matching repository automatically', async () => {
    ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: ['work', 'personal'].map(connectionId => (
      { connectionId, baseUrl: `https://${connectionId}.example/`, label: connectionId })) })
    ipc.getIssueTrackerBindings.mockImplementation((repoPath: string) => Promise.resolve({ status: 'ok', data: { bindings: ['work', 'personal'].map(connectionId => (
      { repositoryPath: repoPath, connectionId, prefixes: ['NGG'] })), lookupFailures: [] } }))
    ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [{
      connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
      apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1',
    }], unavailable: [] } })
    ipc.resolveRepositoryProviderLink.mockImplementation((path: string) => Promise.resolve({ status: 'ok', data: {
      resolution: path === '/one' ? { kind: 'resolved', repository: { providerAccountId: 'account-1', host: 'github.com', fullPath: 'owner/repo' } } : { kind: 'noRemote' },
      unrecognizedRemotes: [], unconnectedHosts: [],
    } }))
    const workspace = useWorkspaceStore()
    workspace.tabs.push({ id: 'review1', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true,
      review: { connectionId: 'github', remoteId: 'r', fullPath: 'owner/repo', number: 1 } })
    workspace.activeTabId = 'review1'
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: { default: () => h(GcIssueText, { text: 'NGG-1' }) } })
    await flushPromises()
    expect(useIssueTrackerStore().repoPath).toBe('/one')
    expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'work', 'NGG-1', expect.any(AbortSignal))
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'personal', 'NGG-1', expect.any(AbortSignal))
  })
  it('reports provider-link lookup failures while resolving a review repository', async () => {
    ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [{
      connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
      apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1',
    }], unavailable: [] } })
    ipc.mapProviderRepository.mockResolvedValue({ status: 'ok', data: {
      connectionId: 'github', remoteId: 'r', fullPath: 'owner/repo',
      webUrl: 'https://github.com/owner/repo', canWrite: true,
    } })
    ipc.resolveRepositoryProviderLink.mockImplementation((path: string) => path === '/one'
      ? Promise.reject(new Error('Provider link IPC failed'))
      : Promise.resolve({ status: 'error', error: { code: 'provider', message: 'Provider link unavailable' } }))
    const workspace = useWorkspaceStore()
    workspace.tabs.push({ id: 'review1', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true,
      review: { connectionId: 'github', remoteId: 'r', fullPath: 'owner/repo', number: 1 } })
    workspace.activeTabId = 'review1'

    mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: { default: () => h(GcIssueText, { text: 'NGG-1' }) } })
    await flushPromises()

    expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo', 'r')
    expect(useMessagesStore().items.filter(item => item.text === REPOSITORY_ISSUES_COPY.loadFailed)).toEqual([
      expect.objectContaining({ severity: 'error', detail: REPOSITORY_ISSUES_COPY.providerUnavailable,
        failure: expect.objectContaining({ repository: '/one' }), count: 1 }),
      expect.objectContaining({ severity: 'error', detail: REPOSITORY_ISSUES_COPY.providerUnavailable,
        failure: expect.objectContaining({ repository: '/two' }), count: 1 }),
    ])
    expect(useToastStore().items).toEqual([])
    expect(useIssueTrackerStore().repoPath).toBeNull()
  })
  it('keeps one account-list failure while resolving review repository tabs', async () => {
    const detail = 'account listing unavailable'
    ipc.listProviderAccounts.mockResolvedValue({ status: 'error', error: { code: 'provider', message: detail } })
    ipc.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: {
      resolution: { kind: 'resolved', repository: {
        providerAccountId: 'account-1', host: 'github.com', fullPath: 'owner/repo',
      } }, unrecognizedRemotes: [], unconnectedHosts: [],
    } })
    const workspace = useWorkspaceStore()
    workspace.tabs.push({ id: 'review1', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null,
      label: 'PR', available: true, review: { connectionId: 'github', remoteId: 'r', fullPath: 'owner/repo', number: 1 } })
    workspace.activeTabId = 'review1'

    mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' },
      slots: { default: () => h(GcIssueText, { text: 'NGG-1' }) } })
    await flushPromises()

    expect(ipc.resolveRepositoryProviderLink).toHaveBeenCalledTimes(2)
    expect(ipc.listProviderAccounts).toHaveBeenCalledTimes(1)
    expect(useMessagesStore().items).toMatchObject([{
      key: PROVIDER_ACCOUNT_LOAD_TOAST_KEY, severity: 'error', text: PROVIDER_COPY.operationFailed,
      detail, count: 1,
    }])
    expect(useToastStore().items).toHaveLength(0)
  })
  it('keeps PR issue chips after rebinding a repository tab without changing the tab count', async () => {
    ipc.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: {
      resolution: { kind: 'noRemote' }, unrecognizedRemotes: [], unconnectedHosts: [],
    } })
    const workspace = useWorkspaceStore()
    workspace.tabs.push({ id: 'review1', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true,
      review: { connectionId: 'github', remoteId: 'r', fullPath: 'owner/repo', number: 1 } })
    workspace.activeTabId = 'review1'
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
      default: () => [h(GcReviewHeader, { detail: reviewDetailFixture }), h(GcIssueText, { text: 'NGG-978' })],
    } })
    await flushPromises()
    await wrapper.get('.review-issue-repository select').setValue('/one')
    await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
    const count = workspace.tabs.length
    expect(workspace.rebindRemoteEndpoint('/one', '/rebound')).toEqual(['one'])
    expect(workspace.tabs).toHaveLength(count)
    await flushPromises()
    expect((wrapper.get('.review-issue-repository select').element as HTMLSelectElement).value).toBe('/rebound')
    expect(useIssueTrackerStore().repoPath).toBe('/rebound')
    expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/rebound', 'work', 'NGG-978', expect.any(AbortSignal))
  })
  it.each([
    null,
    { kind: 'found', issue: null },
    { kind: 'found', issue: { connectionId: 'work', issueId: 'NGG-1', summary: 'Incomplete preview' } },
  ])('publishes one store failure for a malformed hover response: %j', async data => {
    ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'ok', data })
    const lookup = vi.spyOn(useIssueHoverStore(), 'lookup')
    const wrapper = render('NGG-1')
    await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(1)
    expect(lookup).toHaveBeenCalledTimes(1)
    await expect(lookup.mock.results[0]?.value).resolves.toMatchObject({ kind: 'unavailable', reason: 'invalidResponse' })
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      severity: 'error', text: REPOSITORY_ISSUES_COPY.trackerFailed,
      detail: REPOSITORY_ISSUES_COPY.invalidResponse, count: 1,
    })])
    expect(useToastStore().items).toEqual([])
  })
  it.each([
    { field: 'stateCategory', value: undefined },
    { field: 'estimateMinutes', value: -1 },
    { field: 'spentMinutes', value: -1 },
    { field: 'commentCount', value: -1 },
    { field: 'subtaskProgress', value: { resolved: -1, total: 1 } },
    { field: 'subtaskProgress', value: { resolved: 0, total: -1 } },
    { field: 'subtaskProgress', value: { resolved: TRACKER_SUBTASK_COUNT_MAX + 1, total: TRACKER_SUBTASK_COUNT_MAX } },
  ])('rejects a malformed $field preview with one message', async ({ field, value }) => {
    const issue: Record<string, unknown> = { ...validTrackerPreview }
    if (value === undefined) delete issue[field]
    else issue[field] = value
    ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'ok', data: { kind: 'found', issue } })
    const lookup = vi.spyOn(useIssueHoverStore(), 'lookup')
    const wrapper = render('NGG-1')
    await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    await expect(lookup.mock.results[0]?.value).resolves.toMatchObject({ kind: 'unavailable', reason: 'invalidResponse' })
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      severity: 'error', text: REPOSITORY_ISSUES_COPY.trackerFailed,
      detail: REPOSITORY_ISSUES_COPY.invalidResponse, count: 1,
    })])
  })
  it('maps preview and open failures into the message centre without toasts', async () => {
    ipc.getIssueTrackerPreview.mockRejectedValueOnce({ code: 'provider', message: 'Preview denied by tracker' })
    const lookup = vi.spyOn(useIssueHoverStore(), 'lookup')
    const wrapper = render()
    await flushPromises()
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    expect(lookup).toHaveBeenCalled()
    expect(useMessagesStore().items.filter(item => item.text === REPOSITORY_ISSUES_COPY.trackerFailed)).toEqual([
      expect.objectContaining({ severity: 'error', count: 1 }),
    ])
    expect(useToastStore().items).toEqual([])
    const messages = useMessagesStore()
    const previewFailure = messages.items.find(item => item.detail === REPOSITORY_ISSUES_COPY.connectionUnavailable)
    expect(previewFailure?.action?.disabled?.()).toBe(false)
    expect(previewFailure?.failure?.code).toBe('provider')
    ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'ok', data: {
      kind: 'found', issue: trackerPreview('Recovered preview'),
    } })
    await messages.act(previewFailure!.id)
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2)
    expect(messages.items.some(item => item.id === previewFailure?.id)).toBe(false)
    expect(useToastStore().items.filter(item => item.key.includes('issue-source:'))).toHaveLength(0)
    ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'ok', data: { kind: 'found', issue: {
      connectionId: 'work', issueId: 'NGG-2', summary: 'Issue', project: { key: 'NGG', name: 'GitVane', icon: null },
      issueType: null, state: null, stateCategory: 'open', priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null,
    } } })
    ipc.openIssueTrackerIssue.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Issue URL was rejected' } })
    await wrapper.findAll('.issue-pill')[1]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    const beforeOpenMessageSequence = messages.sequence
    document.querySelector<HTMLButtonElement>('[data-ui="issue-hover.open"]')!.click()
    await flushPromises()
    expect(messages.sequence).toBe(beforeOpenMessageSequence + 1)
    expect(useToastStore().items).toEqual([])
    expect(useMessagesStore().items.filter(item => item.text === REPOSITORY_ISSUES_COPY.trackerFailed)).toEqual([
      expect.objectContaining({ severity: 'error', count: 1, action: expect.any(Object) }),
    ])
  })
  it('retries a retained tracker failure after navigating to another tab', async () => {
    ipc.getIssueTrackerPreview.mockRejectedValueOnce({ code: 'provider', message: 'Tracker read failed' })
    const repository = useRepositoryStore()
    repository.registerTab('one')
    repository.registerTab('two')
    const wrapper = render('NGG-1')
    await flushPromises()
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    const messages = useMessagesStore()
    const failed = messages.items.find(item => item.text === REPOSITORY_ISSUES_COPY.trackerFailed)
    expect(failed).toBeDefined()
    expect(useWorkspaceStore().activateTab('two')).toBe(true)
    await flushPromises()
    expect(failed?.action?.disabled?.()).toBe(false)
    await messages.act(failed!.id)
    await flushPromises()
    expect(useWorkspaceStore().activeTabId).toBe('one')
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2)
    expect(messages.items.some(item => item.id === failed?.id)).toBe(false)
  })
  it.each(['notFound', 'signInRequired'] as const)(
    'dismisses a %s message after Retry succeeds with the hover closed', async kind => {
      ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'ok', data: {
        kind, connectionId: 'work', issueId: 'NGG-1',
      } }).mockResolvedValueOnce({ status: 'ok', data: { kind: 'found', issue: trackerPreview('Recovered preview') } })
      const wrapper = render('NGG-1')
      await flushPromises()
      await wrapper.get('.issue-pill').trigger('focus')
      await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
      await flushPromises()
      const messages = useMessagesStore()
      expect(messages.items).toHaveLength(1)
      const failure = messages.items[0]!
      expect(failure.text).toBe(kind === 'notFound' ? ISSUE_HOVER_COPY.notFound : ISSUE_HOVER_COPY.signInRequired)
      document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
      await nextTick()
      expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
      await messages.act(failure.id)
      await flushPromises()
      expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2)
      expect(messages.items).toHaveLength(0)
      expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    })
  it.each(['credential_store_pending', 'job_cancelled', 'scheduler_saturated'])(
    'keeps a rejected %s tracker preview out of messages', async code => {
      ipc.getIssueTrackerPreview.mockRejectedValueOnce({ code, message: 'Preview is waiting' })
        .mockResolvedValueOnce({ status: 'ok', data: { kind: 'found', issue: trackerPreview('Recovered preview') } })
      const wrapper = render('NGG-1')
      await flushPromises()
      expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
      await wrapper.get('.issue-pill').trigger('focus')
      expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
      await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(code === TRANSIENT_ERROR_CODE.schedulerSaturated ? 2 : 1)
      expect(useMessagesStore().items).toHaveLength(0)
    if (code === TRANSIENT_ERROR_CODE.schedulerSaturated) {
        expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('Recovered preview')
      }
    })
  it.each(['error result', 'rejected promise'] as const)(
    'waits through repeated %s busy tracker previews without a Message', async delivery => {
      const busy = { code: 'scheduler_saturated', message: 'Preview workers busy' }
      const busyReads = TRANSIENT_READ_RETRY.attempts + 1
      for (let attempt = 0; attempt < busyReads; attempt += 1) {
        if (delivery === 'error result') ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'error', error: busy })
        else ipc.getIssueTrackerPreview.mockRejectedValueOnce(busy)
      }
      ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'ok', data: {
        kind: 'found', issue: trackerPreview('Recovered preview'),
      } })
      const wrapper = render('NGG-1')
      await flushPromises()
      await wrapper.get('.issue-pill').trigger('focus')
      await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs * (busyReads - 1))
      await flushPromises()
      expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(busyReads)
      expect(useMessagesStore().items).toHaveLength(0)

      await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
      await flushPromises()
      expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(busyReads + 1)
      expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('Recovered preview')
      expect(useMessagesStore().items).toHaveLength(0)
    })
  it('keeps an unavailable repository issue chip scoped to its active tab without preview IPC', async () => {
    const workspace = useWorkspaceStore()
    const tracker = useIssueTrackerStore()
    const wrapper = render()
    await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(2)
    workspace.tabs = workspace.tabs.map(tab => tab.id === 'one' ? { ...tab, available: false } : tab)
    await flushPromises()
    expect(tracker.repoPath).toBeNull()
    expect(tracker.bindings).toEqual([])
    expect(wrapper.findAll('.issue-pill')).toHaveLength(2)
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
    workspace.tabs = workspace.tabs.map(tab => tab.id === 'two' ? { ...tab, available: false } : tab)
    workspace.activeTabId = 'two'
    await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(0)
    workspace.activeTabId = 'one'
    await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(0)
  })
  it('shares one card across references and uses scoped IPC after the delay', async () => {
    foundTrackerPreviews()
    const wrapper = render(); await flushPromises()
    const pills = wrapper.findAll('.issue-pill'); expect(pills).toHaveLength(2)
    await pills[0].trigger('mouseenter'); await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs - 1)
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'work', 'NGG-1', expect.any(AbortSignal))
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    await vi.advanceTimersByTimeAsync(1); await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'work', 'NGG-1', expect.any(AbortSignal))
    await pills[1].trigger('focus'); await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(document.querySelectorAll('[data-issue-hovercard]')).toHaveLength(1)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('NGG-2')
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' })); await nextTick()
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
  })
  it('keeps stale tracker details visible and reports a failed refresh to messages', async () => {
    foundTrackerPreviews()
    const wrapper = render('NGG-1')
    await flushPromises()
    const pill = wrapper.get('.issue-pill')
    await pill.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('NGG-1')
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
    await nextTick()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(1)
    ipc.getIssueTrackerPreview.mockRejectedValueOnce(new Error('Refresh denied'))
    vi.setSystemTime(Date.now() + ISSUE_HOVER.cacheTtlMs + 1)
    await pill.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('NGG-1')
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2)
    expect(ipc.getIssueTrackerPreview).toHaveBeenLastCalledWith('/one', 'work', 'NGG-1', expect.any(AbortSignal), true)
    expect(useMessagesStore().items.filter(item => item.text === REPOSITORY_ISSUES_COPY.trackerFailed)).toHaveLength(1)
  })
  it('keeps one chip for two tracker owners and lets the user choose a matching source', async () => {
    ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [
      { connectionId: 'work', baseUrl: 'https://work.example/', label: 'Work' },
      { connectionId: 'personal', baseUrl: 'https://personal.example/', label: 'Personal' },
    ] })
    ipc.getIssueTrackerBindings.mockImplementation((repoPath: string) => Promise.resolve({ status: 'ok', data: { bindings: ['work', 'personal'].map(connectionId => (
      { repositoryPath: repoPath, connectionId, prefixes: ['NGG'] })), lookupFailures: [] } }))
    ipc.getIssueTrackerPreview.mockImplementation((_path: string, connectionId: string, issueId: string) => Promise.resolve({ status: 'ok', data: { kind: 'found', issue: {
      connectionId, issueId, summary: `${connectionId} issue`, project: { key: 'NGG', name: 'GitVane', icon: null },
      issueType: null, state: null, stateCategory: 'open', priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null,
    } } }))
    const wrapper = render(); await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(2)
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'work', 'NGG-1', expect.any(AbortSignal))
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'personal', 'NGG-1', expect.any(AbortSignal))
    const choices = document.querySelectorAll<HTMLButtonElement>('[data-ui="issue-hover.open"]')
    expect(choices).toHaveLength(2)
    expect(choices[0]?.textContent).toContain('Work')
    expect(choices[1]?.textContent).toContain('Personal')
    choices[1]?.click(); await flushPromises()
    expect(ipc.openIssueTrackerIssue).toHaveBeenCalledWith('/one', 'personal', 'NGG-1')
  })
  it('retries every tracker that owns a shared reference', async () => {
    const connectionIds = ['work', 'personal']
    ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: connectionIds.map(connectionId => (
      { connectionId, baseUrl: `https://${connectionId}.example/`, label: connectionId })) })
    ipc.getIssueTrackerBindings.mockImplementation((repoPath: string) => Promise.resolve({ status: 'ok', data: {
      bindings: connectionIds.map(connectionId => ({ repositoryPath: repoPath, connectionId, prefixes: ['NGG'] })),
      lookupFailures: [],
    } }))
    const wrapper = render('NGG-1'); await flushPromises()
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(2)
    const message = useMessagesStore().items.find(item => item.text === ISSUE_HOVER_COPY.notFound)
    expect(message?.action).toBeDefined()
    await useMessagesStore().act(message!.id)
    await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledTimes(4)
    for (const connectionId of connectionIds) {
      expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', connectionId, 'NGG-1', expect.any(AbortSignal))
    }
  })
  it('bounds concurrent tracker previews and preserves candidate order', async () => {
    const connectionIds = ['work', 'personal', 'shared', 'team', 'legacy']
    expect(connectionIds.length).toBeGreaterThanOrEqual(TRACKER_HOVER_LOOKUP_CONCURRENCY + 1)
    ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: connectionIds.map(connectionId => (
      { connectionId, baseUrl: `https://${connectionId}.example/`, label: connectionId })) })
    ipc.getIssueTrackerBindings.mockImplementation((repoPath: string) => Promise.resolve({ status: 'ok', data: { bindings: connectionIds.map(connectionId => (
      { repositoryPath: repoPath, connectionId, prefixes: ['NGG'] })), lookupFailures: [] } }))
    let active = 0
    let peak = 0
    const pending: Array<{ connectionId: string; resolve: (value: { status: 'ok'; data: TrackerIssueOutcome }) => void }> = []
    ipc.getIssueTrackerPreview.mockImplementation((_path: string, connectionId: string) => {
      active += 1
      peak = Math.max(peak, active)
      return new Promise(resolve => pending.push({ connectionId, resolve: value => {
        active -= 1
        resolve(value)
      } }))
    })
    const wrapper = render(); await flushPromises()
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(pending.length).toBe(TRACKER_HOVER_LOOKUP_CONCURRENCY)
    for (const request of [...pending].reverse()) {
      request.resolve({ status: 'ok', data: { kind: 'found', issue: {
        connectionId: request.connectionId, issueId: 'NGG-1', summary: String(connectionIds.indexOf(request.connectionId)),
        project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null, state: null, stateCategory: 'open',
        priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null,
      } } })
    }
    await flushPromises()
    expect(pending.length).toBe(connectionIds.length)
    expect(peak).toBeLessThanOrEqual(TRACKER_HOVER_LOOKUP_CONCURRENCY)
    for (const request of pending.slice(TRACKER_HOVER_LOOKUP_CONCURRENCY).reverse()) {
      request.resolve({ status: 'ok', data: { kind: 'found', issue: {
        connectionId: request.connectionId, issueId: 'NGG-1', summary: String(connectionIds.indexOf(request.connectionId)),
        project: { key: 'NGG', name: 'GitVane', icon: null }, issueType: null, state: null, stateCategory: 'open',
        priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null,
      } } })
    }
    await flushPromises()
    const choices = [...document.querySelectorAll<HTMLButtonElement>('[data-ui="issue-hover.open"]')]
    expect(choices).toHaveLength(connectionIds.length)
    expect(choices.map(choice => choice.textContent?.trim().split(' · ').at(-1))).toEqual(connectionIds.map((_, index) => String(index)))
  })
  it('uses the sole matching tracker when another owner does not have the issue', async () => {
    ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: ['work', 'personal'].map(connectionId => (
      { connectionId, baseUrl: `https://${connectionId}.example/`, label: connectionId })) })
    ipc.getIssueTrackerBindings.mockImplementation((repoPath: string) => Promise.resolve({ status: 'ok', data: { bindings: ['work', 'personal'].map(connectionId => (
      { repositoryPath: repoPath, connectionId, prefixes: ['NGG'] })), lookupFailures: [] } }))
    ipc.getIssueTrackerPreview.mockImplementation((_path: string, connectionId: string, issueId: string) => Promise.resolve({ status: 'ok', data:
      connectionId === 'work' ? { kind: 'notFound', connectionId, issueId } : { kind: 'found', issue: {
        connectionId, issueId, summary: 'Personal issue', project: { key: 'NGG', name: 'GitVane', icon: null },
        issueType: null, state: null, stateCategory: 'open', priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null,
      } },
    }))
    const wrapper = render(); await flushPromises()
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('Personal issue')
    document.querySelector<HTMLButtonElement>('[data-ui="issue-hover.open"]')?.click(); await flushPromises()
    expect(ipc.openIssueTrackerIssue).toHaveBeenCalledWith('/one', 'personal', 'NGG-1')
    const outcome = vi.spyOn(useIssueHoverStore(), 'outcome')
    ipc.getIssueTrackerPreview.mockImplementation((_path: string, connectionId: string, issueId: string) => Promise.resolve({ status: 'ok', data: { kind: 'notFound', connectionId, issueId } }))
    await wrapper.findAll('.issue-pill')[1]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    expect(outcome).toHaveBeenCalledWith('/one', expect.any(String), expect.objectContaining({ kind: 'notFound' }), expect.any(Function), 'repository')
    expect(useMessagesStore().items.filter(item => item.text === ISSUE_HOVER_COPY.notFound)).toEqual([
      expect.objectContaining({ severity: 'warning', count: 1 }),
    ])
  })
  it('discards a pending preview on repository and configuration changes', async () => {
    let resolve!: (value: { status: 'ok'; data: TrackerIssueOutcome }) => void
    ipc.getIssueTrackerPreview.mockImplementationOnce(() => new Promise(done => { resolve = done }))
      .mockImplementation(() => new Promise(() => undefined))
    const wrapper = render(); await flushPromises()
    await wrapper.get('.issue-pill').trigger('focus'); await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    expect(ipc.getIssueTrackerPreview).toHaveBeenLastCalledWith('/one', 'work', 'NGG-1', expect.any(AbortSignal))
    const firstSignal = ipc.getIssueTrackerPreview.mock.calls.at(-1)?.[3] as AbortSignal | undefined
    expect(firstSignal).toBeDefined()
    useWorkspaceStore().activeTabId = 'two'; await flushPromises()
    expect(firstSignal?.aborted, 'repository switch must abort the first preview').toBe(true)
    resolve({ status: 'ok', data: { kind: 'found', issue: trackerPreview('Old repository preview') } }); await flushPromises()
    expect(wrapper.findComponent(GcIssueHovercard).exists()).toBe(false)
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    await wrapper.get('.issue-pill').trigger('focus'); await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenLastCalledWith('/two', 'work', 'NGG-1', expect.any(AbortSignal))
    const secondSignal = ipc.getIssueTrackerPreview.mock.calls.at(-1)?.[3] as AbortSignal | undefined
    expect(secondSignal).toBeDefined()
    useIssueTrackerStore().revision += 1; await nextTick()
    expect(secondSignal?.aborted, 'configuration change must abort the second preview').toBe(true)
    expect(wrapper.findComponent(GcIssueHovercard).exists()).toBe(false)
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
  })
  it('requires explicit PR repository association and clears it on another review tab', async () => {
    const workspace = useWorkspaceStore()
    workspace.tabs.push({ id: 'review1', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true, review: { connectionId: 'github', remoteId: 'r', fullPath: 'owner/repo', number: 1 } })
    workspace.tabs.push({ id: 'review2', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'Other PR', available: true, review: { connectionId: 'github', remoteId: 'r', fullPath: 'owner/repo', number: 2 } })
    workspace.activeTabId = 'review1'
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: { default: () => [h(GcReviewHeader, { detail: reviewDetailFixture }), h(GcIssueText, { text: 'NGG-1' })] } })
    await flushPromises(); expect(wrapper.findAll('.issue-pill')).toHaveLength(0)
    const workspaceRoot = wrapper.get('.issue-workspace')
    expect(wrapper.get('.review-issue-repository').element.closest('.issue-workspace')).toBe(workspaceRoot.element)
    expect(wrapper.get('.issue-workspace-content').element.parentElement).toBe(workspaceRoot.element)
    expect((wrapper.get('.review-issue-repository select').element as HTMLSelectElement).value).toBe('')
    await wrapper.get('.review-issue-repository select').setValue('/one'); await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
    workspace.activeTabId = 'review2'; await flushPromises()
    expect((wrapper.get('.review-issue-repository select').element as HTMLSelectElement).value).toBe('')
    expect(wrapper.findAll('.issue-pill')).toHaveLength(0)
  })
  it('keeps issue controls outside the row selection button and preserves row selection', async () => {
    foundTrackerPreviews()
    const selected = vi.fn()
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' }, slots: { default: () => h(GcCommitGraphRow, { commit: { ...childCommit, summary: 'Fix NGG-1' }, refs: [], selected: false, now: FIXTURE_NOW_MS, onSelect: selected }) } })
    await flushPromises()
    const pill = wrapper.get<HTMLElement>('.issue-pill')
    expect(pill.element.parentElement?.closest('button')).toBeNull()
    await pill.trigger('keydown', { key: 'Enter' }); expect(selected).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'work', 'NGG-1', expect.any(AbortSignal))
    const rowSurfaces = ['[data-ref-column]', '[data-commit-row]', '[data-graph-column="author"]',
      '[data-graph-column="when"]', '[data-graph-column="sha"]', '[data-commit-row-select]']
    expect(rowSurfaces.length).toBeGreaterThan(0)
    for (const surface of rowSurfaces) {
      await wrapper.get(surface).trigger('mouseenter')
      await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
      expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
      expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
    }
    pill.element.focus()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(document.querySelectorAll('[data-issue-hovercard]')).toHaveLength(1)
    expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
    await pill.trigger('mouseleave')
    expect(document.querySelectorAll('[data-issue-hovercard]')).toHaveLength(1)
    pill.element.blur()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.closeDelayMs); await flushPromises()
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
    await wrapper.get('[data-commit-row-select]').trigger('click')
    expect(selected).toHaveBeenCalledWith(childCommit.sha)
  })
  it('shows the commit card from the row and only the issue card from its chip', async () => {
    foundTrackerPreviews()
    const commit = { ...childCommit, summary: 'Fix NGG-1', committer: { ...childCommit.committer, name: 'Review Committer' } }
    const refsBySha = new Map([[commit.sha, [makeBranch('main', commit.sha)]]])
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' },
      global: { stubs: { GcCommitGraphCanvas: true } },
      slots: { default: () => h(GcCommitGraphList, { commits: [commit], layout: [{ sha: commit.sha, row: 0, lane: 0, edges: [] }],
        refsBySha, selectedSha: null, now: FIXTURE_NOW_MS }) } })
    await flushPromises()
    const button = wrapper.get('[data-commit-row-select]')
    expect(button.attributes('title')).toBeUndefined()
    await button.trigger('mouseenter')
    await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs - 1)
    expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
    await vi.advanceTimersByTimeAsync(1); await flushPromises()
    expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
    const cardText = document.querySelector('[data-commit-hovercard]')?.textContent
    expect(cardText).toContain(commit.body)
    expect(cardText).toContain(commit.author.name)
    expect(cardText).toContain(commit.committer.name)
    expect(cardText).toContain(commit.sha)
    expect(cardText).toContain(commit.parents[0])
    expect(cardText).toContain('main')
    expect(cardText).toContain('NGG-1')
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    await wrapper.get('.issue-pill').trigger('mouseenter'); await flushPromises()
    expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(document.querySelectorAll('[data-issue-hovercard]')).toHaveLength(1)
    expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
    await button.trigger('mouseenter')
    await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs); await flushPromises()
    expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    const linkedIssue = document.querySelector<HTMLButtonElement>('[data-commit-issue]')
    expect(linkedIssue).not.toBeNull()
    linkedIssue?.click()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(document.querySelector('[data-commit-hovercard]')).toBeNull()
    expect(document.querySelectorAll('[data-issue-hovercard]')).toHaveLength(1)
  })
  it('replaces a pinned graph card when an issue opens in the commit detail panel', async () => {
    foundTrackerPreviews()
    const commit = { ...childCommit, summary: 'Fix NGG-1' }
    useRepositoryStore().$patch({ commitGraph: [commit], selectedSha: commit.sha })
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' },
      global: { stubs: { GcCommitGraphCanvas: true } },
      slots: { default: () => h('div', [
        h(GcCommitGraphList, { commits: [commit], layout: [{ sha: commit.sha, row: 0, lane: 0, edges: [] }],
          refsBySha: new Map(), selectedSha: commit.sha, now: FIXTURE_NOW_MS }),
        h(GcCommitDetailPanel, { now: FIXTURE_NOW_MS }),
      ]) } })
    await flushPromises()
    const row = wrapper.get('[data-commit-row-select]')
    const issue = wrapper.getComponent(GcCommitDetailPanel).get('.issue-pill')
    await row.trigger('mouseenter')
    await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs + COMMIT_HOVER.pinAfterMs)
    await flushPromises()
    expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
    expect(document.querySelector('[data-commit-hovercard] [data-hovercard-pin]')).not.toBeNull()
    await row.trigger('mouseleave')
    await issue.trigger('mouseenter')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs - 1)
    expect(document.querySelectorAll('[data-commit-hovercard]')).toHaveLength(1)
    await vi.advanceTimersByTimeAsync(1)
    await flushPromises()
    const cards = document.querySelectorAll('[data-commit-hovercard], [data-issue-hovercard]')
    expect(cards.length).toBeGreaterThan(0)
    expect(cards).toHaveLength(1)
    expect(cards[0]?.hasAttribute('data-issue-hovercard')).toBe(true)
    await vi.advanceTimersByTimeAsync(COMMIT_HOVER.pinAfterMs)
    await flushPromises()
    expect(document.querySelector('[data-issue-hovercard] [data-hovercard-pin]')).not.toBeNull()
    await issue.trigger('mouseleave')
    await row.trigger('mouseenter')
    await vi.advanceTimersByTimeAsync(COMMIT_HOVER.delayMs)
    await flushPromises()
    const replacement = document.querySelectorAll('[data-commit-hovercard], [data-issue-hovercard]')
    expect(replacement.length).toBeGreaterThan(0)
    expect(replacement).toHaveLength(1)
    expect(replacement[0]?.hasAttribute('data-commit-hovercard')).toBe(true)
  })
})

it('shows GitHub issue chips in a PR title and opens their provider hovercard', async () => {
  const account = { connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1' }
  const repository = { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', webUrl: 'https://github.com/owner/repo', canWrite: true }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  ipc.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: { resolution: { kind: 'resolved', repository: {
    providerAccountId: 'account-1', host: 'github.com', fullPath: 'owner/repo',
  } }, unrecognizedRemotes: [], unconnectedHosts: [] } })
  ipc.mapProviderRepository.mockResolvedValue({ status: 'ok', data: repository })
  ipc.getProviderReference.mockResolvedValue({ status: 'ok', data: { kind: 'issue', issue: { number: 973, id: '973', title: 'Fix issue', author: 'author',
    state: 'closed', assignee: 'reviewer', assignees: ['reviewer'], labels: [], source: 'gitHub', webUrl: 'https://github.com/owner/repo/issues/973',
    updatedAtMillis: null, description: null, commentCount: null } } })
  const workspace = useWorkspaceStore()
  workspace.tabs.push({ id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true,
    review: { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', number: 1 } })
  workspace.activeTabId = 'review'
  await bootstrapProviderAccounts()
  expect(ipc.listProviderAccounts).toHaveBeenCalledTimes(1)
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => h(GcIssueText, { text: 'Fix #973' }),
  } })
  await flushPromises()
  await vi.waitFor(() => expect(wrapper.findAll('.issue-pill')).toHaveLength(1))
  expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo', '1')
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('Fix issue')
  expect(ipc.getProviderReference).toHaveBeenCalledWith(repository, 973, false)
  expect(ipc.listProviderIssues).not.toHaveBeenCalled()
  expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('reviewer')
  expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
  await nextTick()
  wrapper.get<HTMLElement>('.issue-pill').element.blur()
  useIssueTrackerStore().revision += 1
  await nextTick()
  ipc.getProviderReference.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'private provider error' } })
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(ipc.getProviderReference).toHaveBeenCalledTimes(2)
  expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
  expect(useToastStore().items).toEqual([])
  expect(JSON.stringify(useToastStore().items)).not.toContain('private provider error')
  expect(useMessagesStore().items).toEqual([expect.objectContaining({
    failure: expect.objectContaining({ code: 'provider' }),
  })])
})

it('shows a GitHub pull request from a commit message and opens it in the provider', async () => {
  const account = { connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1' }
  const repository = { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo',
    webUrl: 'https://github.com/owner/repo', canWrite: true }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  let completeMapping!: (value: { status: 'ok'; data: typeof repository }) => void
  ipc.mapProviderRepository.mockImplementation(() => new Promise<{ status: 'ok'; data: typeof repository }>(resolve => {
    completeMapping = resolve
  }))
  ipc.getProviderReference.mockResolvedValue({ status: 'ok', data: { kind: 'pullRequest',
    request: { ...reviewDetailFixture.request, number: 2, title: 'Merge mcs', state: 'merged',
      sourceBranch: 'feat/mcs', targetBranch: 'main', webUrl: 'https://github.com/owner/repo/pull/2' },
    checks: { items: [], nextCursor: null, diagnostics: [] },
    statuses: { items: [], nextCursor: null, diagnostics: [] }, reviewDecision: 'approved', diagnostics: [] } })
  ipc.openChangeRequestInBrowser.mockResolvedValue({ status: 'ok', data: null })
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null,
    label: 'PR', available: true, review: { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', number: 1 } }]
  workspace.activeTabId = 'review'
  const earlyReference: IssueReference = { kind: 'provider', issueId: '#2', repository: 'owner/repo',
    start: 0, end: 2, connectionId: 'github' }
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => [h(GcIssueText, { text: '#2', reference: earlyReference }),
      h(GcIssueText, { text: 'Merge pull request #2 from example-org/feat/mcs' })],
  } })
  await flushPromises()
  await vi.waitFor(() => expect(wrapper.findAll('.issue-pill')).toHaveLength(1))
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(ipc.getProviderReference).not.toHaveBeenCalled()
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'issues')).toHaveLength(0)
  completeMapping({ status: 'ok', data: repository })
  await flushPromises()
  expect(wrapper.findAll('.issue-pill')).toHaveLength(2)
  expect(ipc.getProviderReference).toHaveBeenCalledWith(repository, 2, false)
  const panel = document.querySelector<HTMLElement>('[data-ui="issue-hover.pull-request"]')!
  expect(panel.textContent).toContain('Merge mcs')
  expect(panel.textContent).toContain('feat/mcs')
  panel.querySelector<HTMLButtonElement>('[data-ui="issue-hover.open"]')!.click()
  await flushPromises()
  expect(ipc.openChangeRequestInBrowser).toHaveBeenCalledWith('github', '1', 2)
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'issues')).toHaveLength(0)
})

it.each([1, 2])('retries the provider mapping after %i failure(s) before reopening the pull request hover', async failedAttempts => {
  const account = { connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1' }
  const repository = { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo',
    webUrl: 'https://github.com/owner/repo', canWrite: true }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  let mappingAttempts = 0
  ipc.mapProviderRepository.mockImplementation(() => {
    mappingAttempts += 1
    return Promise.resolve(mappingAttempts <= failedAttempts
      ? { status: 'error', error: { code: 'provider', message: 'Mapping failed' } }
      : { status: 'ok', data: repository })
  })
  ipc.getProviderReference.mockResolvedValue({ status: 'ok', data: { kind: 'pullRequest',
    request: { ...reviewDetailFixture.request, number: 2, title: 'Recovered pull request' },
    checks: { items: [], nextCursor: null, diagnostics: [] },
    statuses: { items: [], nextCursor: null, diagnostics: [] }, reviewDecision: null, diagnostics: [] } })
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null,
    label: 'PR', available: true, review: { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', number: 1 } }]
  workspace.activeTabId = 'review'
  const reference: IssueReference = { kind: 'provider', issueId: '#2', repository: 'owner/repo',
    start: 0, end: 2, connectionId: 'github' }
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => h(GcIssueText, { text: '#2', reference }),
  } })
  await flushPromises()
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  const messages = useMessagesStore()
  const mappingFailure = messages.items.find(item => item.key === `issue-source:${JSON.stringify([
    'provider', null, 'github', 'mapping', 'owner/repo',
  ])}`)
  expect(messages.items).toHaveLength(1)
  expect(mappingFailure?.action).toBeDefined()
  expect(ipc.mapProviderRepository).toHaveBeenCalledTimes(1)
  expect(ipc.getProviderReference).not.toHaveBeenCalled()
  for (let attempt = 0; attempt < failedAttempts; attempt += 1) {
    await messages.act(mappingFailure!.id)
    expect(ipc.mapProviderRepository).toHaveBeenCalledTimes(attempt + 2)
    if (attempt + 1 < failedAttempts) expect(ipc.getProviderReference).not.toHaveBeenCalled()
  }
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(ipc.mapProviderRepository).toHaveBeenCalledTimes(failedAttempts + 1)
  expect(ipc.getProviderReference).toHaveBeenCalledWith(repository, 2, false)
  expect(document.querySelector('[data-ui="issue-hover.pull-request"]')?.textContent).toContain('Recovered pull request')
  expect(messages.items.some(item => item.key === mappingFailure?.key)).toBe(false)
})

it('discards account and repository lookups after the issue workspace unmounts', async () => {
  const account = { connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1' }
  let finishAccounts!: (value: { status: 'ok'; data: { accounts: Array<typeof account>; unavailable: [] } }) => void
  ipc.listProviderAccounts.mockImplementation(() => new Promise(done => { finishAccounts = done }))
  ipc.mapProviderRepository.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Old mapping failed' } })
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null,
    label: 'PR', available: true, review: { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', number: 1 } }]
  workspace.activeTabId = 'review'
  const wrapper = mount(GcIssueHoverWorkspace, { props: { view: 'review' } })
  expect(ipc.listProviderAccounts).toHaveBeenCalledTimes(1)
  wrapper.unmount()
  finishAccounts({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  await flushPromises()
  expect(ipc.mapProviderRepository).not.toHaveBeenCalled()
  expect(useMessagesStore().items, messageDiagnostics()).toHaveLength(0)
})

it('keeps a mounted issue workspace failure in its owning message store', async () => {
  ipc.getIssueTrackerPreview.mockRejectedValueOnce({ code: 'provider', message: 'Preview denied' })
  const wrapper = render('NGG-1')
  await flushPromises()
  const ownerMessages = useMessagesStore()
  setActivePinia(createPinia())
  const otherMessages = useMessagesStore()
  try {
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ownerMessages.items).toEqual([expect.objectContaining({
      failure: expect.objectContaining({ kind: 'tracker-issues', code: 'provider' }),
    })])
    expect(otherMessages.items).toHaveLength(0)
  } finally { setActivePinia(testPinia) }
})

it('discards a linked repository lookup after the issue workspace unmounts', async () => {
  let finishLink!: (value: { status: 'error'; error: { code: string; message: string } }) => void
  ipc.resolveRepositoryProviderLink.mockImplementation(() => new Promise(done => { finishLink = done }))
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [], unavailable: [] } })
  const workspace = useWorkspaceStore()
  workspace.tabs = [workspace.tabs[0]!, { id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null,
    localReview: null, label: 'PR', available: true,
    review: { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', number: 1 } }]
  workspace.activeTabId = 'review'
  const wrapper = mount(GcIssueHoverWorkspace, { props: { view: 'review' } })
  expect(ipc.resolveRepositoryProviderLink).toHaveBeenCalled()
  wrapper.unmount()
  finishLink({ status: 'error', error: { code: 'provider', message: 'Old link failed' } })
  await flushPromises()
  expect(useMessagesStore().items, messageDiagnostics()).toHaveLength(0)
})

it.each([
  { code: 'credential_store_pending', rejected: false },
  { code: 'job_cancelled', rejected: true },
  { code: 'scheduler_saturated', rejected: false },
])('handles a %s provider issue read without a premature message', async ({ code, rejected }) => {
  const account = { connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1' }
  const repository = { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', webUrl: 'https://github.com/owner/repo', canWrite: true }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  ipc.mapProviderRepository.mockResolvedValue({ status: 'ok', data: repository })
  const error = { code, message: 'Issue read is waiting' }
  if (rejected) ipc.getProviderReference.mockRejectedValue(error)
  else ipc.getProviderReference.mockResolvedValue({ status: 'error', error })
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true,
    review: { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', number: 1 } }]
  workspace.activeTabId = 'review'
  const messages = useMessagesStore(testPinia)
  expect(messages.items, messageDiagnostics(messages)).toHaveLength(0)
  await bootstrapProviderAccounts()
  expect(ipc.listProviderAccounts).toHaveBeenCalledTimes(1)
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => h(GcIssueText, { text: 'Fix #973' }),
  } })
  await flushPromises()
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo', '1')
  await wrapper.get('.issue-pill').trigger('focus')
  await flushPromises()
  expect(ipc.getProviderReference).toHaveBeenCalledTimes(1)
  expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  expect(messages.items, messageDiagnostics(messages)).toHaveLength(0)
    if (code === TRANSIENT_ERROR_CODE.schedulerSaturated) {
    for (let attempt = 2; attempt <= TRANSIENT_READ_RETRY.attempts; attempt += 1) {
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs
        * TRANSIENT_READ_RETRY.multiplier ** (attempt - 2))
      await flushPromises()
      expect(ipc.getProviderReference).toHaveBeenCalledTimes(attempt)
      expect(messages.items).toHaveLength(0)
    }
    ipc.getProviderReference.mockResolvedValue({ status: 'ok', data: { kind: 'issue', issue: { number: 973, id: '973', title: 'Recovered issue', author: 'author',
      state: 'open', assignee: null, assignees: [], labels: [], source: 'gitHub', webUrl: 'https://github.com/owner/repo/issues/973',
      updatedAtMillis: null, description: null, commentCount: null } } })
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(ipc.getProviderReference).toHaveBeenCalledTimes(TRANSIENT_READ_RETRY.attempts + 1)
    expect(messages.items).toHaveLength(0)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('Recovered issue')
  }
  expect(useToastStore().items).toHaveLength(0)
})

it('resolves a PR issue through its connected account with no repository tab', async () => {
  const account = { connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1' }
  const repository = { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', webUrl: 'https://github.com/owner/repo', canWrite: true }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  ipc.mapProviderRepository.mockResolvedValue({ status: 'ok', data: repository })
  ipc.getProviderReference.mockResolvedValue({ status: 'ok', data: { kind: 'issue', issue: { number: 973, id: '973', title: 'PR repository issue', author: 'author',
    state: 'open', assignee: 'reviewer', assignees: ['reviewer'], labels: [], source: 'gitHub', webUrl: 'https://github.com/owner/repo/issues/973',
    updatedAtMillis: null, description: null, commentCount: null } } })
  ipc.openProviderIssueInBrowser.mockResolvedValue({ status: 'ok', data: null })
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true,
    review: { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', number: 1 } }]
  workspace.activeTabId = 'review'
  await bootstrapProviderAccounts()
  expect(ipc.listProviderAccounts).toHaveBeenCalledTimes(1)
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => h(GcIssueText, { text: 'Fix #973' }),
  } })
  await flushPromises()
  expect(useIssueTrackerStore().repoPath).toBeNull()
  expect(ipc.resolveRepositoryProviderLink).not.toHaveBeenCalled()
  await vi.waitFor(() => expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo', '1'))
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(ipc.getProviderReference).toHaveBeenCalledWith(repository, 973, false)
  expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('PR repository issue')
  document.querySelector<HTMLButtonElement>('[data-ui="issue-hover.open"]')?.click()
  await flushPromises()
  expect(ipc.openProviderIssueInBrowser).toHaveBeenCalledWith(repository, 973)
})

it('shows an unavailable PR issue hover without a toast when its provider repository was deleted', async () => {
  const account = { connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1' }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  ipc.mapProviderRepository.mockResolvedValue({ status: 'error', error: {
    code: 'provider_not_found', message: '404 Project Not Found',
  } })
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true,
    review: { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', number: 1 } }]
  workspace.activeTabId = 'review'
  await bootstrapProviderAccounts()
  expect(ipc.listProviderAccounts).toHaveBeenCalledTimes(1)
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => h(GcIssueText, { text: '#973', reference: unavailableProviderReference }),
  } })
  await flushPromises()
  await vi.waitFor(() => expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo', '1'))
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
  expect(ipc.getProviderReference).not.toHaveBeenCalled()
  expect(useToastStore().items, JSON.stringify(useToastStore().items)).toHaveLength(0)
})

it('shows an unavailable PR issue hover when the old project path now belongs to another project', async () => {
  const account = { connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1' }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  ipc.mapProviderRepository.mockResolvedValue({ status: 'ok', data: {
    connectionId: 'github', remoteId: '43', fullPath: 'owner/repo',
    webUrl: 'https://github.com/owner/repo', canWrite: true,
  } })
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true,
    review: { connectionId: 'github', remoteId: '42', fullPath: 'owner/repo', number: 1 } }]
  workspace.activeTabId = 'review'
  await bootstrapProviderAccounts()
  expect(ipc.listProviderAccounts).toHaveBeenCalledTimes(1)
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => h(GcIssueText, { text: '#973', reference: unavailableProviderReference }),
  } })
  await flushPromises()
  await vi.waitFor(() => expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo', '42'))
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
  expect(ipc.getProviderReference).not.toHaveBeenCalled()
  expect(useToastStore().items, JSON.stringify(useToastStore().items)).toHaveLength(0)
})

it('keeps a linked repository issue unavailable when its numeric project id was reassigned', async () => {
  const account = { connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1' }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  ipc.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: {
    resolution: { kind: 'unverified', repository: { providerAccountId: 'account-1', host: 'github.com', fullPath: 'owner/repo' }, linkedRemoteId: '42' },
    unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  ipc.mapProviderRepository.mockResolvedValue({ status: 'ok', data: {
    connectionId: 'github', remoteId: '43', fullPath: 'owner/repo',
    webUrl: 'https://github.com/owner/repo', canWrite: true,
  } })
  await bootstrapProviderAccounts()
  expect(ipc.listProviderAccounts).toHaveBeenCalledTimes(1)
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' }, slots: {
    default: () => h(GcIssueText, { text: '#973', reference: unavailableProviderReference }),
  } })
  await flushPromises()
  await vi.waitFor(() => expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo', '42'))
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
  expect(ipc.getProviderReference).not.toHaveBeenCalled()
  expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  expect(useToastStore().items, JSON.stringify(useToastStore().items)).toHaveLength(0)
})
