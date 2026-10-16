import { useMessagesStore } from '@/stores/messages'
import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import GcPrCommentThread from '@/components/molecules/GcPrCommentThread.vue'
import { REVIEW_DRAFT_COPY as draftCopy } from '@/constants/reviewDrafts'
import { PROVIDER_COPY as providerCopy, PROVIDER_JOB_LOG_UNAVAILABLE_CODE } from '@/constants/providers'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useToastStore } from '@/stores/toasts'
import { useShellStore } from '@/stores/shell'
import { useAgentBusStore } from '@/stores/agentBus'
import type { ReviewDraftTabState } from '@/stores/reviewDrafts'
import type { ProviderReviewComment, ProviderReviewDetail } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  saveReviewDraft: vi.fn(),
  deleteDraftComment: vi.fn(),
  discardReviewDraft: vi.fn(),
  submitReviewDraft: vi.fn(),
  confirmReviewDraftSubmission: vi.fn(),
  reopenUnconfirmedReviewDraft: vi.fn(),
  reconcileReviewDraftSubmission: vi.fn(),
  computeAnchorContextHash: vi.fn(),
  getProviderJobLog: vi.fn(),
  getCiInsights: vi.fn(),
  bridgeReviewBusComment: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const baseDetail: ProviderReviewDetail = {
  request: { id: '1', number: 7, title: 'Fixture review', body: '', state: 'open', draft: false,
    author: 'author-user', sourceBranch: 'topic', targetBranch: 'main', headOid: 'b'.repeat(40), baseOid: 'a'.repeat(40),
    fromFork: false, webUrl: 'https://github.com/octo/repo/pull/7', updatedAt: '', changedFiles: 0 },
  files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null },
  checks: { items: [], nextCursor: null, diagnostics: [] }, statuses: { items: [], nextCursor: null, diagnostics: [] }, actions: [], diagnostics: [],
}


const NGG_341_LOCAL_REPOSITORY_ID = 'ngg-341-pending-local-repo-id'
const PLACEHOLDER_CONTEXT_HASH = 'placeholder-context-hash'

// see NGG-232 m7: submitDraft now resolves the real ProviderRepository from
// the dashboard store instead of fabricating webUrl/canWrite; seed it here.
function seedProviderRepository(): void {
  usePullRequestDashboardStore().setRepository({
    connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', webUrl: 'https://example.test/octo/repo', canWrite: true,
  })
}

function seedRecord(overrides: Partial<ReviewDraftTabState> = {}): void {
  useReviewDraftsStore().records['tab-1'] = {
    context: { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 7 },
    localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID,
    repoPath: null,
    pullRequestId: 'pr-1',
    draft: null,
    syncState: 'unsynced',
    error: null,
    submitting: false,
    submitError: null,
    receipt: null,
    persistedCommentIds: {},
    saveGeneration: 0,
    draftGeneration: 0,
    sessionDraft: null,
    ...overrides,
  } satisfies ReviewDraftTabState
}

beforeEach(() => {
  vi.resetAllMocks()
  setActivePinia(createPinia())
})

describe('GcProviderReview comments tab grouping', () => {
  it('maps a provider thread into one bus bridge and opens agent messages', async () => {
    const comments: ProviderReviewComment[] = [
      { id: 'comment-a', author: 'reviewer', body: 'first', createdAt: '2024-01-01T00:00:00Z', path: null,
        line: null, headOid: null, threadId: 'provider-thread', resolved: false },
      { id: 'comment-b', author: 'author', body: 'second', createdAt: '2024-01-02T00:00:00Z', path: null,
        line: null, headOid: null, threadId: 'provider-thread', resolved: false },
    ]
    commands.bridgeReviewBusComment.mockResolvedValue({ status: 'ok', data: {
      principalId: 'review-principal', threadId: 'bus-thread', reviewRef: `${baseDetail.request.webUrl}#thread=provider-thread`,
    } })
    const detail: ProviderReviewDetail = { ...baseDetail, comments: { items: comments, nextCursor: null } }
    const wrapper = mount(GcProviderReview, { props: {
      id: 'tab-1', detail, draft: '', action: 'comment', kind: 'gitHub', busy: false,
      submitting: false, receipt: null, section: 'comments',
    } })
    await wrapper.get('[data-ui="review-bus.open.provider-thread"]').trigger('click')
    await vi.waitFor(() => expect(commands.bridgeReviewBusComment).toHaveBeenCalledTimes(2))
    expect(commands.bridgeReviewBusComment).toHaveBeenNthCalledWith(1,
      `${baseDetail.request.webUrl}#thread=provider-thread`, 'comment-a', 'first')
    expect(commands.bridgeReviewBusComment).toHaveBeenNthCalledWith(2,
      `${baseDetail.request.webUrl}#thread=provider-thread`, 'comment-b', 'second')
    await vi.waitFor(() => expect(useShellStore().activeView).toBe('agents'))
    expect(useAgentBusStore().reviewBridge?.principalId).toBe('review-principal')
    wrapper.unmount()
  })
  it('publishes one bridge failure from the agent bus store', async () => {
    const failure = 'Bridge unavailable'
    commands.bridgeReviewBusComment.mockRejectedValue(new Error(failure))
    const comments: ProviderReviewComment[] = [
      { id: 'comment-a', author: 'reviewer', body: 'first', createdAt: '2024-01-01T00:00:00Z', path: null,
        line: null, headOid: null, threadId: 'provider-thread', resolved: false },
    ]
    const detail: ProviderReviewDetail = { ...baseDetail, comments: { items: comments, nextCursor: null } }
    const wrapper = mount(GcProviderReview, { props: {
      id: 'tab-1', detail, draft: '', action: 'comment', kind: 'gitHub', busy: false,
      submitting: false, receipt: null, section: 'comments',
    } })
    await wrapper.get('[data-ui="review-bus.open.provider-thread"]').trigger('click')
    await vi.waitFor(() => expect(useMessagesStore().items.filter(item => item.text === failure)).toHaveLength(1))
    expect(useShellStore().activeView).not.toBe('agents')
  })
  it('groups published comments by threadId and disables resolve/reply with the honest reasons', async () => {
    const comments: ProviderReviewComment[] = [
      { id: 'c1', author: 'octocat', body: 'first note', createdAt: '2024-01-01T00:00:00Z',
        path: 'src/a.ts', line: 3, headOid: 'b'.repeat(40), threadId: 'thread-1', resolved: false },
      { id: 'c2', author: 'author-user', body: 'reply note', createdAt: '2024-01-01T01:00:00Z',
        path: 'src/a.ts', line: 3, headOid: 'b'.repeat(40), threadId: 'thread-1', resolved: false },
      { id: 'c3', author: 'octocat', body: 'unrelated note', createdAt: '2024-01-02T00:00:00Z',
        path: 'src/b.ts', line: 1, headOid: 'b'.repeat(40), threadId: null, resolved: true },
    ]
    const detail: ProviderReviewDetail = { ...baseDetail, comments: { items: comments, nextCursor: null } }
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null, section: 'comments' },
    })

    const threads = wrapper.findAllComponents(GcPrCommentThread)
    expect(threads).toHaveLength(2)
    expect(threads[0]!.props('comments')).toHaveLength(2)
    expect(threads[1]!.props('comments')).toHaveLength(1)
    for (const thread of threads) {
      expect(thread.props('resolveDisabled')).toBe(true)
      expect(thread.props('replyDisabled')).toBe(true)
      expect(thread.text()).not.toContain(draftCopy.resolveUnsupported)
      expect(thread.text()).not.toContain(draftCopy.replyRequiresDiff)
    }
    wrapper.unmount()
  })
})

describe('GcProviderReview CI log', () => {
  it('groups checks by workflow and orders failed and pending rows first', () => {
    const detail: ProviderReviewDetail = { ...baseDetail,
      checks: { items: [
        { id: 'check-2', name: 'build', workflow: 'CI', jobId: '902', status: 'completed', conclusion: 'success',
          headOid: baseDetail.request.headOid, webUrl: null, startedAt: '2026-10-14T10:00:00Z', completedAt: '2026-10-14T10:01:10Z' },
        { id: 'check-1', name: 'cargo-deny', workflow: 'CI', jobId: '901', status: 'completed', conclusion: 'failure',
          headOid: baseDetail.request.headOid, webUrl: null, startedAt: null, completedAt: null },
        { id: 'check-3', name: 'typecheck', workflow: 'CI', jobId: '903', status: 'queued', conclusion: null,
          headOid: baseDetail.request.headOid, webUrl: null, startedAt: null, completedAt: null },
      ], nextCursor: null, diagnostics: [] },
      statuses: { items: [
        { id: 'status-1', name: 'integration', workflow: 'Quality', jobId: null, status: 'queued', conclusion: null,
          headOid: baseDetail.request.headOid, webUrl: null, startedAt: null, completedAt: null },
      ], nextCursor: null, diagnostics: [] },
    }
    const wrapper = mount(GcProviderReview, { props: {
      id: 'tab-1', detail, draft: '', action: 'comment', kind: 'gitHub', busy: false,
      submitting: false, receipt: null, section: 'checks',
    } })
    const groups = wrapper.findAll('[data-ui="provider-check.group"]')
    const rows = wrapper.findAll('[data-ui="provider-check.row"]')
    expect(groups.length).toBeGreaterThan(0)
    expect(rows.length).toBeGreaterThan(0)
    expect(groups).toHaveLength(2)
    expect(groups[0]!.get('summary').text()).toContain('CI')
    expect(groups[1]!.get('summary').text()).toContain(providerCopy.providerStatusChecks)
    expect(rows.map(row => [row.get('.check-name').text(), row.attributes('data-state')])).toEqual([
      ['cargo-deny', 'failure'], ['typecheck', 'pending'], ['build', 'success'], ['integration', 'pending'],
    ])
    expect(rows[2]!.text()).toContain('1m 10s')
    expect(rows[1]!.find('[data-ui="provider-check.open-log"]').exists()).toBe(false)
    expect(rows[3]!.find('[data-ui="provider-check.open-log"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('offers logs only after GitLab jobs have started', () => {
    const states = [
      { name: 'manual', status: 'manual', conclusion: 'action_required' },
      { name: 'created', status: 'queued', conclusion: null },
      { name: 'scheduled', status: 'queued', conclusion: null },
      { name: 'waiting_for_resource', status: 'queued', conclusion: null },
      { name: 'running', status: 'running', conclusion: null },
      { name: 'failed', status: 'completed', conclusion: 'failure' },
    ] as const
    const detail: ProviderReviewDetail = { ...baseDetail, checks: { items: states.map((state, index) => ({
      id: `check-${index}`, name: state.name, workflow: 'Pipeline', jobId: `${index + 1}`,
      status: state.status, conclusion: state.conclusion, headOid: baseDetail.request.headOid, webUrl: null,
      startedAt: index < 4 ? null : '2026-10-14T10:00:00Z', completedAt: null,
    })), nextCursor: null, diagnostics: [] } }
    const wrapper = mount(GcProviderReview, { props: {
      id: 'tab-1', detail, draft: '', action: 'comment', kind: 'gitLab', busy: false,
      submitting: false, receipt: null, section: 'checks',
    } })
    const rows = wrapper.findAll('[data-ui="provider-check.row"]')
    expect(rows).toHaveLength(6)
    const logRows = rows.filter(row => row.find('[data-ui="provider-check.open-log"]').exists())
    expect(logRows).toHaveLength(2)
    expect(logRows.map(row => row.get('.check-name').text()).sort()).toEqual(['failed', 'running'])
    wrapper.unmount()
  })

  it('opens repository CI trends from the checks section', async () => {
    useReviewTabsStore().register('tab-1', { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 7 })
    commands.getCiInsights.mockResolvedValue({ status: 'ok', data: {
      kind: 'unavailable', data: { reason: 'noCheckHistory' },
    } })
    const wrapper = mount(GcProviderReview, { props: {
      id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false,
      submitting: false, receipt: null, section: 'checks',
    } })
    const trends = wrapper.find('[data-ui="review.ci-trends"]')
    expect(trends.exists()).toBe(true)
    expect(wrapper.find('[data-ui="ci-insights"]').exists()).toBe(false)
    const trendDetails = trends.element as HTMLDetailsElement
    trendDetails.open = true
    await trends.trigger('toggle')
    expect(wrapper.find('[data-ui="ci-insights"]').exists()).toBe(true)
    await vi.waitFor(() => expect(commands.getCiInsights).toHaveBeenCalledWith({
      connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', webUrl: '', canWrite: false,
    }, 7))
    wrapper.unmount()
  })

  it('opens a completed check log as escaped text through the review store', async () => {
    const reviews = useReviewTabsStore()
    reviews.register('tab-1', { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 7 })
    const logText = '<img src=x onerror=alert(1)>'
    commands.getProviderJobLog.mockResolvedValue({ status: 'ok', data: {
      checkId: '901', lines: [{ number: 1, text: logText }], truncated: false,
      byteLength: logText.length, ansiStripped: true, searchHits: [], searchHitsTruncated: false,
    } })
    const detail: ProviderReviewDetail = { ...baseDetail, checks: { items: [{
      id: 'check-1', name: 'Build', workflow: 'CI', jobId: '901', status: 'completed', conclusion: 'failure',
      headOid: baseDetail.request.headOid, webUrl: null, startedAt: null, completedAt: null,
    }], nextCursor: null, diagnostics: [] } }
    const wrapper = mount(GcProviderReview, { props: {
      id: 'tab-1', detail, draft: '', action: 'comment', kind: 'gitHub', busy: false,
      submitting: false, receipt: null, section: 'checks',
    } })
    await wrapper.get('[data-ui="provider-check.open-log"]').trigger('click')
    expect(wrapper.findAll('[data-ui="provider-check.row"]').length).toBeGreaterThan(0)
    await vi.waitFor(() => expect(wrapper.get('[data-ui="provider-check.log-text"]').text()).toBe(logText))
    expect(wrapper.find('[data-ui="provider-check.log"] img').exists()).toBe(false)
    expect(commands.getProviderJobLog).toHaveBeenCalledWith({ repository: {
      connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', webUrl: '', canWrite: false,
    }, checkId: '901', searchQuery: null })
    wrapper.unmount()
  })

  it('links job-log failures in Background jobs and the message centre', async () => {
    const reviews = useReviewTabsStore()
    reviews.register('tab-1', { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 7 })
    commands.getProviderJobLog.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'Log unavailable' } })
    const detail: ProviderReviewDetail = { ...baseDetail, checks: { items: [{
      id: 'check-1', name: 'Build', workflow: 'CI', jobId: '901', status: 'completed', conclusion: 'failure',
      headOid: baseDetail.request.headOid, webUrl: null, startedAt: null, completedAt: null,
    }], nextCursor: null, diagnostics: [] } }
    const wrapper = mount(GcProviderReview, { props: {
      id: 'tab-1', detail, draft: '', action: 'comment', kind: 'gitHub', busy: false,
      submitting: false, receipt: null, section: 'checks',
    } })
    const rows = wrapper.findAll('[data-ui="provider-check.row"]')
    expect(rows.length).toBeGreaterThan(0)
    await rows[0]!.get('[data-ui="provider-check.open-log"]').trigger('click')
    await vi.waitFor(() => expect(useMessagesStore().items.some(item => item.text === 'Log unavailable')).toBe(true))
    const failure = useBackgroundTasksStore().failures.find(item => item.message === 'Log unavailable')
    const message = useMessagesStore().items.find(item => item.text === 'Log unavailable')
    expect(failure).toBeDefined()
    expect(failure?.messageKey).toBe(message?.key)
    expect(failure?.retry?.available()).toBe(true)
    expect(message?.action?.disabled?.()).toBe(false)
    expect(wrapper.find('[data-ui="provider-check.log-text"]').exists()).toBe(false)
    expect(rows[0]!.get('[data-ui="provider-check.open-log"]').attributes('disabled')).toBeUndefined()
    expect(useToastStore().items).toHaveLength(0)
    wrapper.unmount()
  })

  it('disables an unavailable log per job and does not retry it', async () => {
    const reviews = useReviewTabsStore()
    reviews.register('tab-1', { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 7 })
    commands.getProviderJobLog.mockResolvedValue({ status: 'error', error: {
      code: PROVIDER_JOB_LOG_UNAVAILABLE_CODE, message: 'Log unavailable',
    } })
    const detail: ProviderReviewDetail = { ...baseDetail, checks: { items: ['901', '902'].map(jobId => ({
      id: `check-${jobId}`, name: `Build ${jobId}`, workflow: 'CI', jobId,
      status: 'completed', conclusion: 'failure', headOid: baseDetail.request.headOid,
      webUrl: null, startedAt: null, completedAt: null,
    })), nextCursor: null, diagnostics: [] } }
    const wrapper = mount(GcProviderReview, { props: {
      id: 'tab-1', detail, draft: '', action: 'comment', kind: 'gitHub', busy: false,
      submitting: false, receipt: null, section: 'checks',
    } })
    const rows = wrapper.findAll('[data-ui="provider-check.row"]')
    expect(rows).toHaveLength(2)
    await rows[0]!.get('[data-ui="provider-check.open-log"]').trigger('click')
    await vi.waitFor(() => expect(reviews.records['tab-1']?.unavailableJobLogs['901']).toBe(true))
    const unavailable = rows[0]!.get('[data-ui="provider-check.open-log"]')
    expect(unavailable.attributes('disabled')).toBeDefined()
    expect(unavailable.attributes('aria-label')).toBe(providerCopy.jobLogUnavailable)
    await unavailable.trigger('click')
    expect(commands.getProviderJobLog).toHaveBeenCalledTimes(1)
    expect(rows[1]!.get('[data-ui="provider-check.open-log"]').attributes('disabled')).toBeUndefined()
    expect(useMessagesStore().items.filter(item => item.text === 'Log unavailable')).toHaveLength(1)
    expect(useToastStore().items).toHaveLength(0)
    wrapper.unmount()
  })

  it('publishes a job log failure after the review unmounts', async () => {
    const reviews = useReviewTabsStore()
    reviews.register('tab-1', { connectionId: 'conn-1', remoteId: 'remote-1', fullPath: 'octo/repo', number: 7 })
    let finish!: (value: { status: 'error'; error: { code: string; message: string } }) => void
    commands.getProviderJobLog.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const detail: ProviderReviewDetail = { ...baseDetail, checks: { items: [{
      id: 'check-1', name: 'Build', workflow: 'CI', jobId: '901', status: 'completed', conclusion: 'failure',
      headOid: baseDetail.request.headOid, webUrl: null,
    }], nextCursor: null, diagnostics: [] } }
    const wrapper = mount(GcProviderReview, { props: {
      id: 'tab-1', detail, draft: '', action: 'comment', kind: 'gitHub', busy: false,
      submitting: false, receipt: null, section: 'checks',
    } })
    expect(wrapper.findAll('[data-ui="provider-check.row"]')).toHaveLength(1)
    await wrapper.get('[data-ui="provider-check.open-log"]').trigger('click')
    wrapper.unmount()
    finish({ status: 'error', error: { code: 'provider', message: 'log unavailable' } })
    await flushPromises()
    expect(reviews.jobLogs['tab-1']?.error).toBe('log unavailable')
    const published = useMessagesStore().items.filter(item => item.text === 'log unavailable')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })
})

describe('GcProviderReview finish review wiring', () => {
  it('keeps a mounted draft progress view to one store-published save failure', async () => {
    seedRecord({ draft: {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'drafting', verdict: 'pending', body: '',
      updatedAt: 0, comments: [],
    } })
    commands.saveReviewDraft.mockResolvedValueOnce({ status: 'error', error: { code: 'storage', message: 'Save failed' } })
    const wrapper = mount(GcProviderReview, { props: {
      id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false,
      submitting: false, receipt: null, section: 'comments',
    } })

    expect(await useReviewDraftsStore().saveDraftNow('tab-1')).toBe(false)
    await flushPromises()

    const messages = useMessagesStore().items.filter(item => item.text === 'Save failed')
    expect(messages).toHaveLength(1)
    expect(messages[0]?.count).toBe(1)
    wrapper.unmount()
  })

  it('opens the finish review modal with pending draft comments and submits the chosen verdict', async () => {
    seedRecord({ draft: {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'drafting', verdict: 'pending', body: '', updatedAt: 0,
      comments: [{ id: 'comment-1', reviewDraftId: 'draft-1', path: 'src/a.ts', side: 'new', lineStart: 3, lineEnd: 3,
        contextHash: PLACEHOLDER_CONTEXT_HASH, body: 'left a note', anchorHeadOid: 'b'.repeat(40), anchorState: 'fresh', updatedAt: 0 }],
    } })
    seedProviderRepository()
    commands.saveReviewDraft.mockResolvedValue({ status: 'ok', data: useReviewDraftsStore().records['tab-1']!.draft })
    commands.submitReviewDraft.mockResolvedValue({ status: 'ok', data: { confirmed: true, receiptId: 'r1', detail: 'submitted' } })

    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
      global: { stubs: { teleport: true } },
    })

    wrapper.vm.focusReview()
    await wrapper.vm.$nextTick()
    const modal = wrapper.get('[data-ui="pr-finish-review-modal"]')
    expect(modal.text()).toContain(draftCopy.pendingComments(1))

    const submitButton = wrapper.findAll('[role="dialog"] .gc-modal-actions button').find(button => button.text() === draftCopy.submit)!
    await submitButton.trigger('click')
    await flushPromises()

    expect(commands.submitReviewDraft).toHaveBeenCalledWith(expect.objectContaining({ reviewDraftId: 'draft-1', number: 7 }))
    expect(useReviewDraftsStore().records['tab-1']?.draft).toBeNull()
    wrapper.unmount()
  })
})

describe('GcProviderReview single submit surface (NGG-232 M6)', () => {
  it('leaves header actions and stack navigation to the workspace', () => {
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
    })
    expect(wrapper.find('.review-actions-bar').exists()).toBe(false)
    expect(wrapper.find('[data-ui="review.action"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('opens and closes the legacy form without losing the tab draft', async () => {
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: 'Preserved draft', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
      attachTo: document.body,
    })

    expect(wrapper.find('form.review-submit').exists()).toBe(false)
    wrapper.vm.focusReview()
    await wrapper.vm.$nextTick()
    expect(wrapper.find('form.review-submit').exists()).toBe(true)
    expect(wrapper.get('textarea').element.value).toBe('Preserved draft')
    expect(document.activeElement).toBe(wrapper.get('textarea').element)
    const textarea = wrapper.get('textarea').element
    const cancelButton = wrapper.findAll('button').find(button => button.text() === draftCopy.cancel)!
    await cancelButton.trigger('click')
    await wrapper.vm.$nextTick()
    expect(wrapper.find('form.review-submit').exists()).toBe(false)
    expect(document.activeElement).not.toBe(textarea)
    expect(wrapper.findAll('button').find(button => button.text() === draftCopy.finishReview)).toBeUndefined()
    expect(wrapper.findAll('button').find(button => button.text() === draftCopy.discardReview)).toBeUndefined()
    wrapper.unmount()
  })

  it('shows only the legacy form when localRepositoryId resolves but pullRequestId does not (session-restore/global-search tabs, NGG-232 round3)', () => {
    seedRecord({ pullRequestId: null })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
    })

    expect(wrapper.find('form.review-submit').exists()).toBe(false)
    expect(wrapper.findAll('button').find(button => button.text() === draftCopy.finishReview)).toBeUndefined()
    expect(wrapper.findAll('button').find(button => button.text() === draftCopy.discardReview)).toBeUndefined()
    wrapper.unmount()
  })

  it('opens the finish-review modal from the workspace action', async () => {
    seedRecord()
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
      global: { stubs: { teleport: true } },
    })

    expect(wrapper.find('form.review-submit').exists()).toBe(false)
    wrapper.vm.focusReview()
    await wrapper.vm.$nextTick()
    expect(wrapper.find('[data-ui="pr-finish-review-modal"]').exists()).toBe(true)
    wrapper.unmount()
  })

  it('offers to discard the draft review only once a comment or verdict exists', async () => {
    seedRecord()
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
    })
    expect(wrapper.findAll('button').find(button => button.text() === draftCopy.discardReview)).toBeUndefined()

    wrapper.vm.focusReview()
    await wrapper.vm.$nextTick()
    const draftId = useReviewDraftsStore().records['tab-1']?.draft?.id
    expect(draftId).toBeDefined()

    commands.discardReviewDraft.mockResolvedValue({ status: 'ok', data: null })
    wrapper.vm.requestDiscardReview()
    await wrapper.vm.$nextTick()
    expect(wrapper.get('.gc-modal-actions').findAll('button').map(button => button.text())).toEqual([
      draftCopy.keepEditing, draftCopy.discardReviewConfirm,
    ])
    const confirmButton = wrapper.get('.discard-review-confirm').findAll('button').find(button => button.text() === draftCopy.discardReviewConfirm)!
    await confirmButton.trigger('click')
    await Promise.resolve()

    expect(commands.discardReviewDraft).toHaveBeenCalledWith(draftId)
    wrapper.unmount()
  })
})

describe('GcProviderReview finish review guard (NGG-232 m8)', () => {
  it('does not open the finish review modal when the pull request has no baseOid', async () => {
    seedRecord()
    const detail: ProviderReviewDetail = { ...baseDetail, request: { ...baseDetail.request, baseOid: null } }
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
    })

    wrapper.vm.focusReview()
    await wrapper.vm.$nextTick()

    expect(wrapper.find('[data-ui="pr-finish-review-modal"]').exists()).toBe(false)
    expect(useReviewDraftsStore().records['tab-1']?.draft).toBeNull()
    wrapper.unmount()
  })

  it('keeps the finish review modal closed when local draft persistence is unavailable', async () => {
    seedRecord({ localRepositoryId: null, pullRequestId: null, sessionDraft: {
      baseOid: baseDetail.request.baseOid!,
      headOid: baseDetail.request.headOid,
      comments: [{ id: 'session-comment', path: 'src/a.ts', side: 'new', lineStart: 3, lineEnd: 3,
        anchorHeadOid: baseDetail.request.headOid, body: 'session only', updatedAt: 0 }],
    } })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
    })

    wrapper.vm.focusReview()
    await wrapper.vm.$nextTick()

    expect(wrapper.find('[data-ui="pr-finish-review-modal"]').exists()).toBe(false)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === draftCopy.unavailable)).toHaveLength(1)
    wrapper.unmount()
  })

  it('explains when the pull request is not linked for local draft persistence', async () => {
    seedRecord({ pullRequestId: null, sessionDraft: {
      baseOid: baseDetail.request.baseOid!,
      headOid: baseDetail.request.headOid,
      comments: [{ id: 'session-comment', path: 'src/a.ts', side: 'new', lineStart: 3, lineEnd: 3,
        anchorHeadOid: baseDetail.request.headOid, body: 'session only', updatedAt: 0 }],
    } })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
    })

    wrapper.vm.focusReview()
    await wrapper.vm.$nextTick()

    expect(wrapper.find('[data-ui="pr-finish-review-modal"]').exists()).toBe(false)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.text === draftCopy.pullRequestUnavailable)).toHaveLength(1)
    wrapper.unmount()
  })
})

describe('GcProviderReview unconfirmed submission exit path (NGG-232 M2)', () => {
  it('keeps recovery actions hidden while this tab is actively submitting', () => {
    seedRecord({ submitting: true, draft: {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'submitting', verdict: 'commented', body: 'summary', updatedAt: 0,
      comments: [],
    } })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitLab', busy: false, submitting: false, receipt: null },
    })

    expect(wrapper.find('[data-ui="review-draft.check-interrupted"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="review-draft.discard-interrupted"]').exists()).toBe(false)
    const buttons = wrapper.findAll('button')
    expect(buttons.length).toBeGreaterThan(0)
    expect(buttons.some(button => button.text().startsWith(draftCopy.finishReview))).toBe(false)
    wrapper.unmount()
  })

  it('hides interrupted recovery actions when discard loses the repository', async () => {
    seedRecord({ draft: {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'submitting', verdict: 'commented', body: 'summary', updatedAt: 0,
      comments: [],
    } })
    commands.discardReviewDraft.mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_found', message: 'Repository is unavailable',
    } })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitLab', busy: false, submitting: false, receipt: null },
    })

    await wrapper.get('[data-ui="review-draft.discard-interrupted"]').trigger('click')
    const buttons = wrapper.get('[role="alertdialog"]').findAll('button')
    expect(buttons.length).toBeGreaterThan(0)
    const confirm = buttons.find(button => button.text() === draftCopy.discardReviewConfirm)
    expect(confirm).toBeDefined()
    await confirm!.trigger('click')
    await vi.waitFor(() => expect(wrapper.find('[data-ui="review-draft.unavailable"]').exists()).toBe(false))
    expect(useReviewDraftsStore().records['tab-1']?.draft?.state).toBe('submitting')
    expect(wrapper.find('[data-ui="review-draft.discard-interrupted"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="review-draft.check-interrupted"]').exists()).toBe(false)
    expect(commands.discardReviewDraft).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })

  it('closes an open discard confirmation when repository access fails', async () => {
    seedProviderRepository()
    seedRecord({ draft: {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'submitting', verdict: 'commented', body: 'summary', updatedAt: 0,
      comments: [],
    } })
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is missing',
    } })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitLab', busy: false, submitting: false, receipt: null },
    })

    await wrapper.get('[data-ui="review-draft.discard-interrupted"]').trigger('click')
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(true)
    const store = useReviewDraftsStore()
    expect(await store.reconcileSubmission('tab-1')).toBe(false)
    await wrapper.vm.$nextTick()

    expect(wrapper.find('[data-ui="review-draft.unavailable"]').exists()).toBe(false)
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(commands.discardReviewDraft).not.toHaveBeenCalled()
    store.records['tab-1']!.syncState = 'unsynced'
    await wrapper.vm.$nextTick()
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('hides provider recovery actions after an unavailable repository response', async () => {
    seedProviderRepository()
    seedRecord({ draft: {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'submitting', verdict: 'commented', body: 'summary', updatedAt: 0,
      comments: [],
    } })
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository folder is missing',
    } })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitLab', busy: false, submitting: false, receipt: null },
    })

    await wrapper.get('[data-ui="review-draft.check-interrupted"]').trigger('click')
    await vi.waitFor(() => expect(wrapper.find('[data-ui="review-draft.unavailable"]').exists()).toBe(false))
    expect(wrapper.find('[data-ui="review-draft.check-interrupted"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="review-draft.discard-interrupted"]').exists()).toBe(false)
    expect(useReviewDraftsStore().records['tab-1']?.syncState).toBe('unavailable')
    wrapper.unmount()
  })

  it('shows an unavailable state without unconfirmed recovery actions', () => {
    seedRecord({
      draft: {
        id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
        baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'unconfirmed', verdict: 'commented', body: 'summary', updatedAt: 0,
        comments: [],
      },
      syncState: 'unavailable', error: 'Repository folder is missing',
    })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitLab', busy: false, submitting: false, receipt: null },
    })

    expect(wrapper.find('[data-ui="review-draft.unavailable"]').exists()).toBe(false)
    expect(wrapper.find(`[aria-label="${draftCopy.unconfirmedTitle}"]`).exists()).toBe(false)
    const buttons = wrapper.findAll('button')
    expect(buttons.length).toBeGreaterThan(0)
    expect(buttons.some(button => button.text().startsWith(draftCopy.finishReview))).toBe(false)
    wrapper.unmount()
  })

  it('checks a CLI submission stranded while the GUI owns the store and then discards it', async () => {
    seedProviderRepository()
    seedRecord({ repoPath: '/repository', draft: {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'submitting', verdict: 'commented', body: 'summary', updatedAt: 0,
      comments: [],
    } })
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'ok', data: {
      status: 'partial', posted: 1, expected: 2, detail: 'partial',
    } })
    commands.discardReviewDraft.mockResolvedValue({ status: 'ok', data: null })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitLab', busy: false, submitting: false, receipt: null },
    })

    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    await wrapper.get('[data-ui="review-draft.check-interrupted"]').trigger('click')
    await vi.waitFor(() => expect(commands.reconcileReviewDraftSubmission).toHaveBeenCalledWith(expect.objectContaining({ reviewDraftId: 'draft-1' })))
    await vi.waitFor(() => expect(useReviewDraftsStore().records['tab-1']?.draft?.state).toBe('unconfirmed'))
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    const buttons = wrapper.get('.discard-review-confirm').findAll('button')
    expect(buttons.length).toBeGreaterThan(0)
    const discard = buttons.find(button => button.text() === draftCopy.discardReview)
    expect(discard).toBeDefined()
    await vi.waitFor(() => expect(discard?.attributes('disabled')).toBeUndefined())
    await discard!.trigger('click')
    const confirmationButtons = wrapper.get('[role="alertdialog"]').findAll('button')
    expect(confirmationButtons.length).toBeGreaterThan(0)
    const confirm = confirmationButtons.find(button => button.text() === draftCopy.discardReviewConfirm)
    expect(confirm).toBeDefined()
    await confirm!.trigger('click')
    await vi.waitFor(() => expect(commands.discardReviewDraft).toHaveBeenCalledWith('draft-1'))
    await vi.waitFor(() => expect(useReviewDraftsStore().records['tab-1']?.draft).toBeNull())
    wrapper.unmount()
  })

  it('checks a partial submission and discards the stranded draft', async () => {
    seedProviderRepository()
    seedRecord({ draft: {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'unconfirmed', verdict: 'commented', body: 'summary', updatedAt: 0,
      comments: [],
    } })
    commands.reconcileReviewDraftSubmission.mockResolvedValue({ status: 'ok', data: {
      status: 'partial', posted: 1, expected: 2, detail: 'partial',
    } })
    commands.discardReviewDraft.mockResolvedValue({ status: 'ok', data: null })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitLab', busy: false, submitting: false, receipt: null },
    })

    const banner = wrapper.get('.discard-review-confirm')
    const check = banner.findAll('button').find(button => button.text() === draftCopy.reconcileSubmission)!
    await check.trigger('click')
    await vi.waitFor(() => expect(commands.reconcileReviewDraftSubmission).toHaveBeenCalledTimes(1))
    await vi.waitFor(() => expect(useMessagesStore().items.some(item => item.text === draftCopy.reconcilePartial(1, 2))).toBe(true))

    const discard = banner.findAll('button').find(button => button.text() === draftCopy.discardReview)!
    await vi.waitFor(() => expect(discard.attributes('disabled')).toBeUndefined())
    await discard.trigger('click')
    const confirmation = wrapper.get('[role="alertdialog"]')
    const confirm = confirmation.findAll('button').find(button => button.text() === draftCopy.discardReviewConfirm)!
    await confirm.trigger('click')
    await vi.waitFor(() => expect(commands.discardReviewDraft).toHaveBeenCalledWith('draft-1'))
    await vi.waitFor(() => expect(useReviewDraftsStore().records['tab-1']?.draft).toBeNull())
    wrapper.unmount()
  })

  it('shows the unconfirmed banner and reopens the draft for editing', async () => {
    seedRecord({ draft: {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'unconfirmed', verdict: 'approved', body: '', updatedAt: 0,
      comments: [],
    }, submitError: draftCopy.submitUncertain })
    commands.reopenUnconfirmedReviewDraft.mockResolvedValue({ status: 'ok', data: useReviewDraftsStore().records['tab-1']!.draft })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
    })

    const banner = wrapper.get('.discard-review-confirm')
    expect(banner.text()).toContain(draftCopy.unconfirmedBody)
    expect(wrapper.find('.review-actions-bar').exists()).toBe(false)

    const reopenButton = banner.findAll('button').find(button => button.text() === draftCopy.reopenSubmission)!
    await reopenButton.trigger('click')
    await Promise.resolve()

    expect(commands.reopenUnconfirmedReviewDraft).toHaveBeenCalledWith('draft-1')
    expect(useReviewDraftsStore().records['tab-1']?.draft?.state).toBe('drafting')
    wrapper.unmount()
  })

  it('confirms the submission went through and clears the draft', async () => {
    seedRecord({ draft: {
      id: 'draft-1', pullRequestId: 'pr-1', localRepositoryId: NGG_341_LOCAL_REPOSITORY_ID, worktreeId: null,
      baseOid: 'a'.repeat(40), headOid: 'b'.repeat(40), state: 'unconfirmed', verdict: 'approved', body: '', updatedAt: 0,
      comments: [],
    }, submitError: draftCopy.submitUncertain })
    commands.confirmReviewDraftSubmission.mockResolvedValue({ status: 'ok', data: null })
    const wrapper = mount(GcProviderReview, {
      props: { id: 'tab-1', detail: baseDetail, draft: '', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null },
    })

    const banner = wrapper.get('.discard-review-confirm')
    const confirmButton = banner.findAll('button').find(button => button.text() === draftCopy.confirmSubmitted)!
    await confirmButton.trigger('click')
    await Promise.resolve()

    expect(commands.confirmReviewDraftSubmission).toHaveBeenCalledWith('draft-1')
    expect(useReviewDraftsStore().records['tab-1']?.draft).toBeNull()
    wrapper.unmount()
  })
})
