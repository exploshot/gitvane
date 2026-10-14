import { createPinia, setActivePinia } from 'pinia'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { h, nextTick } from 'vue'
import GcIssueHoverWorkspace from '@/components/organisms/GcIssueHoverWorkspace.vue'
import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import GcCommitGraphRow from '@/components/organisms/GcCommitGraphRow.vue'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import { childCommit, FIXTURE_NOW_MS, makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { useWorkspaceStore } from '@/stores/workspace'
import { useRepositoryStore } from '@/stores/repository'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useProvidersStore } from '@/stores/providers'
import { ISSUE_HOVER } from '@/constants/issueHover'
import { ISSUE_HOVER_COPY } from '@/constants/issueHover'
import { COMMIT_HOVER } from '@/constants/commitHover'
import { REPOSITORY_ISSUES_COPY, TRACKER_HOVER_LOOKUP_CONCURRENCY } from '@/constants/repositoryIssues'
import { useToastStore } from '@/stores/toasts'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import type { IssueReference } from '@/composables/issueReferences'
import type { ProviderReviewDetail, TrackerIssueOutcome } from '@/types/generated/bindings'
const unavailableProviderReference: IssueReference = {
  kind: 'provider', issueId: '#973', repository: 'owner/repo', start: 0, end: 4, connectionId: 'github',
}
const reviewDetailFixture: ProviderReviewDetail = {
  request: { id: '1', number: 7, title: 'Fixture review', body: '', state: 'open', draft: false, author: 'author-user', sourceBranch: 'topic', targetBranch: 'main', headOid: 'b'.repeat(40), baseOid: 'a'.repeat(40), fromFork: false, webUrl: 'https://github.com/octo/repo/pull/7', updatedAt: '', changedFiles: null },
  files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null }, checks: { items: [], nextCursor: null, diagnostics: [] }, statuses: { items: [], nextCursor: null, diagnostics: [] }, actions: [], diagnostics: [],
}
const ipc = vi.hoisted(() => ({ listIssueTrackerConnections: vi.fn(), getIssueTrackerBindings: vi.fn(), getIssueTrackerPreview: vi.fn(), openIssueTrackerIssue: vi.fn(), resolveRepositoryProviderLink: vi.fn(), listProviderAccounts: vi.fn(), mapProviderRepository: vi.fn(), getProviderIssue: vi.fn(), listProviderIssues: vi.fn(), openProviderIssueInBrowser: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: ipc, ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 } }))
enableAutoUnmount(afterEach)
beforeEach(() => {
  vi.useFakeTimers(); setActivePinia(createPinia()); vi.resetAllMocks(); resetProviderAccountsBootstrap()
  vi.spyOn(useProvidersStore(), 'getIssue').mockImplementation((target, number) => ipc.getProviderIssue(target, number))
  vi.spyOn(useIssueTrackerStore(), 'listConnections').mockImplementation(() => ipc.listIssueTrackerConnections())
  vi.stubGlobal('ResizeObserver', class { observe() {} disconnect() {} })
  ipc.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [{ connectionId: 'work', baseUrl: 'https://tracker.example/', label: 'Work' }] })
  ipc.getIssueTrackerBindings.mockImplementation((repoPath: string) => Promise.resolve({ status: 'ok', data: { bindings: [{ repositoryPath: repoPath, connectionId: 'work', prefixes: ['NGG'] }], lookupFailures: [] } }))
  ipc.getIssueTrackerPreview.mockImplementation((_repo: string, connectionId: string, issueId: string) => Promise.resolve({ status: 'ok', data: { kind: 'notFound', connectionId, issueId } }))
  ipc.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: { resolution: { kind: 'noRemote' }, unrecognizedRemotes: [], unconnectedHosts: [] } })
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'one', kind: 'repository', repoPath: '/one', label: 'One', available: true }, { id: 'two', kind: 'repository', repoPath: '/two', label: 'Two', available: true }]
  workspace.activeTabId = 'one'
})
afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals() })
function render() { return mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' }, slots: { default: () => h(GcIssueText, { text: 'Fix NGG-1 then NGG-2' }) } }) }
describe('workspace issue integration', () => {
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
  it('toasts a failed detected tracker lookup without a verified issue binding', async () => {
    ipc.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [], lookupFailures: [
      { connectionId: 'work', projectKey: 'NGG', reason: 'signInRequired' },
    ] } })
    const wrapper = render()
    await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(0)
    expect(useToastStore().items).toContainEqual(expect.objectContaining({
      message: REPOSITORY_ISSUES_COPY.trackerFailed,
      details: REPOSITORY_ISSUES_COPY.signInRequired,
    }))
  })
  it('toasts an oversized tracker response while keeping its NGG issue chip', async () => {
    ipc.getIssueTrackerBindings.mockImplementation((repositoryPath: string) => Promise.resolve({ status: 'ok', data: { bindings: [{
      repositoryPath, connectionId: 'work', prefixes: ['NGG', ...Array.from({ length: 16 }, (_, index) => `A${index}`)],
    }], lookupFailures: [] } }))
    const wrapper = render()
    await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(2)
    expect(useToastStore().items).toContainEqual(expect.objectContaining({
      message: REPOSITORY_ISSUES_COPY.trackerFailed,
      details: REPOSITORY_ISSUES_COPY.invalidResponse,
    }))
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
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'work', 'NGG-1')
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'personal', 'NGG-1')
  })
  it('reports provider-link lookup failures while resolving a review repository', async () => {
    ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [{
      connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
      apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1',
    }], unavailable: [] } })
    ipc.mapProviderRepository.mockResolvedValue({ status: 'ok', data: {
      connectionId: 'github', remoteId: '1', fullPath: 'owner/repo',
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

    const toasts = useToastStore().items
    expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo')
    expect(toasts).toEqual([expect.objectContaining({
      message: REPOSITORY_ISSUES_COPY.loadFailed,
      details: REPOSITORY_ISSUES_COPY.providerUnavailable,
    })])
    expect(useIssueTrackerStore().repoPath).toBeNull()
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
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/rebound', 'work', 'NGG-978')
  })
  it('maps preview failure into an unavailable state and open failure into a toast', async () => {
    ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Preview denied by tracker' } })
    const wrapper = render()
    await flushPromises()
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).not.toContain(ISSUE_HOVER_COPY.unavailable)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).not.toContain('Preview denied by tracker')
    expect(useToastStore().items).toEqual([])
    ipc.getIssueTrackerPreview.mockResolvedValueOnce({ status: 'ok', data: { kind: 'found', issue: {
      connectionId: 'work', issueId: 'NGG-2', summary: 'Issue', project: { key: 'NGG', name: 'GitVane', icon: null },
      issueType: null, state: null, priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null,
    } } })
    ipc.openIssueTrackerIssue.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'Issue URL was rejected' } })
    await wrapper.findAll('.issue-pill')[1]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    await flushPromises()
    document.querySelector<HTMLButtonElement>('[data-ui="issue-hover.open"]')!.click()
    await flushPromises()
    expect(useToastStore().items).toHaveLength(1)
    expect(useToastStore().items.every(toast => !JSON.stringify(toast).includes('Issue URL was rejected'))).toBe(true)
    expect(useToastStore().items.some(toast => toast.message === REPOSITORY_ISSUES_COPY.trackerFailed)).toBe(true)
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
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).not.toContain(ISSUE_HOVER_COPY.unavailable)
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
    const wrapper = render(); await flushPromises()
    const pills = wrapper.findAll('.issue-pill'); expect(pills).toHaveLength(2)
    await pills[0].trigger('mouseenter'); await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs - 1)
    expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(1); await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'work', 'NGG-1')
    await pills[1].trigger('focus'); await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(document.querySelectorAll('[data-issue-hovercard]')).toHaveLength(1)
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('NGG-2')
    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' })); await nextTick()
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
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
      issueType: null, state: null, priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null,
    } } }))
    const wrapper = render(); await flushPromises()
    expect(wrapper.findAll('.issue-pill')).toHaveLength(2)
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'work', 'NGG-1')
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'personal', 'NGG-1')
    const choices = document.querySelectorAll<HTMLButtonElement>('[data-ui="issue-hover.open"]')
    expect(choices).toHaveLength(2)
    expect(choices[0]?.textContent).toContain('Work')
    expect(choices[1]?.textContent).toContain('Personal')
    choices[1]?.click(); await flushPromises()
    expect(ipc.openIssueTrackerIssue).toHaveBeenCalledWith('/one', 'personal', 'NGG-1')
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
        issueType: null, state: null, priority: null, assignees: [], labels: [], dueDateMillis: null, resolvedAtMillis: null, descriptionExcerpt: null, reporter: null, createdAtMillis: null, updatedAtMillis: null, linkedIssues: [], subtaskProgress: null, estimateMinutes: null, spentMinutes: null, commentCount: null, latestComment: null,
      } },
    }))
    const wrapper = render(); await flushPromises()
    await wrapper.get('.issue-pill').trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('Personal issue')
    document.querySelector<HTMLButtonElement>('[data-ui="issue-hover.open"]')?.click(); await flushPromises()
    expect(ipc.openIssueTrackerIssue).toHaveBeenCalledWith('/one', 'personal', 'NGG-1')
    ipc.getIssueTrackerPreview.mockImplementation((_path: string, connectionId: string, issueId: string) => Promise.resolve({ status: 'ok', data: { kind: 'notFound', connectionId, issueId } }))
    await wrapper.findAll('.issue-pill')[1]!.trigger('focus')
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(document.querySelector('[data-issue-hovercard]')?.textContent).not.toContain(ISSUE_HOVER_COPY.notFound)
    expect(useMessagesStore().items.some(item => item.text === ISSUE_HOVER_COPY.notFound)).toBe(true)
  })
  it('discards a pending preview on repository and configuration changes', async () => {
    let resolve!: (value: { status: 'ok'; data: TrackerIssueOutcome }) => void
    ipc.getIssueTrackerPreview.mockImplementationOnce(() => new Promise(done => { resolve = done }))
    const wrapper = render(); await flushPromises()
    await wrapper.get('.issue-pill').trigger('focus'); await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
    useWorkspaceStore().activeTabId = 'two'; await flushPromises()
    resolve({ status: 'ok', data: { kind: 'notFound', connectionId: 'work', issueId: 'NGG-1' } }); await flushPromises()
    expect(document.querySelector('[data-issue-hovercard]')).toBeNull()
    await wrapper.get('.issue-pill').trigger('focus'); await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenLastCalledWith('/two', 'work', 'NGG-1')
    useIssueTrackerStore().revision += 1; await nextTick()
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
    const selected = vi.fn()
    const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' }, slots: { default: () => h(GcCommitGraphRow, { commit: { ...childCommit, summary: 'Fix NGG-1' }, refs: [], selected: false, now: FIXTURE_NOW_MS, onSelect: selected }) } })
    await flushPromises()
    const pill = wrapper.get<HTMLElement>('.issue-pill')
    expect(pill.element.parentElement?.closest('button')).toBeNull()
    await pill.trigger('keydown', { key: 'Enter' }); expect(selected).not.toHaveBeenCalled()
    await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs); await flushPromises()
    expect(ipc.getIssueTrackerPreview).toHaveBeenCalledWith('/one', 'work', 'NGG-1')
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
  ipc.getProviderIssue.mockResolvedValue({ status: 'ok', data: { number: 973, id: '973', title: 'Fix issue', author: 'author',
    state: 'closed', assignee: 'reviewer', assignees: ['reviewer'], labels: [], source: 'gitHub', webUrl: 'https://github.com/owner/repo/issues/973',
    updatedAtMillis: null, description: null, commentCount: null } })
  const workspace = useWorkspaceStore()
  workspace.tabs.push({ id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true,
    review: { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', number: 1 } })
  workspace.activeTabId = 'review'
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => h(GcIssueText, { text: 'Fix #973' }),
  } })
  await flushPromises()
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('Fix issue')
  expect(useProvidersStore().getIssue).toHaveBeenCalledWith(repository, 973)
  expect(ipc.listProviderIssues).not.toHaveBeenCalled()
  expect(document.querySelector('[data-issue-hovercard]')?.textContent).toContain('reviewer')
  expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape' }))
  await nextTick()
  ipc.getProviderIssue.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'private provider error' } })
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')?.textContent).not.toContain(ISSUE_HOVER_COPY.unavailable)
  expect(document.querySelector('[data-issue-hovercard]')?.textContent).not.toContain('private provider error')
  expect(useToastStore().items).toEqual([])
  expect(JSON.stringify(useToastStore().items)).not.toContain('private provider error')
})

it('resolves a PR issue through its connected account with no repository tab', async () => {
  const account = { connectionId: 'github', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
    apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId: 'account-1' }
  const repository = { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', webUrl: 'https://github.com/owner/repo', canWrite: true }
  ipc.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account], unavailable: [] } })
  ipc.mapProviderRepository.mockResolvedValue({ status: 'ok', data: repository })
  ipc.getProviderIssue.mockResolvedValue({ status: 'ok', data: { number: 973, id: '973', title: 'PR repository issue', author: 'author',
    state: 'open', assignee: 'reviewer', assignees: ['reviewer'], labels: [], source: 'gitHub', webUrl: 'https://github.com/owner/repo/issues/973',
    updatedAtMillis: null, description: null, commentCount: null } })
  ipc.openProviderIssueInBrowser.mockResolvedValue({ status: 'ok', data: null })
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'review', kind: 'review', reviewSource: 'provider', repoPath: null, localReview: null, label: 'PR', available: true,
    review: { connectionId: 'github', remoteId: '1', fullPath: 'owner/repo', number: 1 } }]
  workspace.activeTabId = 'review'
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => h(GcIssueText, { text: 'Fix #973' }),
  } })
  await flushPromises()
  expect(useIssueTrackerStore().repoPath).toBeNull()
  expect(ipc.resolveRepositoryProviderLink).not.toHaveBeenCalled()
  expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo')
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(useProvidersStore().getIssue).toHaveBeenCalledWith(repository, 973)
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
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => h(GcIssueText, { text: '#973', reference: unavailableProviderReference }),
  } })
  await flushPromises()
  expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo')
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')?.textContent).not.toContain(ISSUE_HOVER_COPY.unavailable)
  expect(ipc.getProviderIssue).not.toHaveBeenCalled()
  expect(useToastStore().items).toHaveLength(0)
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
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'review' }, slots: {
    default: () => h(GcIssueText, { text: '#973', reference: unavailableProviderReference }),
  } })
  await flushPromises()
  expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo')
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')?.textContent).not.toContain(ISSUE_HOVER_COPY.unavailable)
  expect(ipc.getProviderIssue).not.toHaveBeenCalled()
  expect(useToastStore().items).toHaveLength(0)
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
  const wrapper = mount(GcIssueHoverWorkspace, { attachTo: document.body, props: { view: 'repository' }, slots: {
    default: () => h(GcIssueText, { text: '#973', reference: unavailableProviderReference }),
  } })
  await flushPromises()
  expect(ipc.mapProviderRepository).toHaveBeenCalledWith('github', 'owner/repo')
  expect(wrapper.findAll('.issue-pill')).toHaveLength(1)
  await wrapper.get('.issue-pill').trigger('focus')
  await vi.advanceTimersByTimeAsync(ISSUE_HOVER.delayMs)
  await flushPromises()
  expect(document.querySelector('[data-issue-hovercard]')?.textContent).not.toContain(ISSUE_HOVER_COPY.unavailable)
  expect(ipc.getProviderIssue).not.toHaveBeenCalled()
  expect(ipc.getIssueTrackerPreview).not.toHaveBeenCalled()
  expect(useToastStore().items).toHaveLength(0)
})
