import { flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import { reactive } from 'vue'

import { IpcApiError } from '@/api/ipcResult'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcDestructiveConfirmation from '@/components/organisms/GcDestructiveConfirmation.vue'
import GcLocalReview from '@/components/organisms/GcLocalReview.vue'
import GcContextMenu from '@/components/molecules/GcContextMenu.vue'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'
import { DESTRUCTIVE_CONFIRMATION_COPY } from '@/constants/destructiveConfirmation'
import { LOCAL_AGENT_REVIEW_COPY } from '@/constants/localAgentReview'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { LocalReviewState } from '@/stores/localPullRequests'
import type { LocalReviewThread } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listLocalReviewThreads: vi.fn(),
  replyLocalReviewThread: vi.fn(),
  resolveLocalReviewThread: vi.fn(),
  getLatestLocalCheckRun: vi.fn(),
  runLocalChecks: vi.fn(),
  mergeLocalPullRequest: vi.fn(),
  advanceLocalPullRequest: vi.fn(),
}))
const agentRuns = vi.hoisted(() => ({ startAgentRun: vi.fn() }))

vi.mock('@/api/agentRuns', () => agentRuns)
const agentApi = vi.hoisted(() => ({
  getLocalAgentReviewCapability: vi.fn(),
  listLocalAgentReviews: vi.fn(),
  startLocalAgentReview: vi.fn(),
  settleLocalAgentSuggestion: vi.fn(),
}))

vi.mock('@/api/localAgentReview', () => agentApi)

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(commands) }
})

const TAB_ID = 'tab-local-review'
const LOCAL_REVIEW_SECTION_POPULATION_FLOOR = 2
const LOCAL_REVIEW_FILE_POPULATION_FLOOR = 1
const thread: LocalReviewThread = {
  id: 'thread-1',
  anchor: {
    filePath: 'src/file.ts',
    side: 'new',
    lineStart: 7,
    lineEnd: 7,
    baseOid: 'a'.repeat(40),
    headOid: 'b'.repeat(40),
    contextHash: 'context',
    targetHash: 'target',
  },
  anchorOutcome: { kind: 'kept' },
  comments: [{ id: 'comment-1', author: { kind: 'human' }, body: 'Please adjust this.', createdAt: 1 }],
  resolved: false,
}

function review(section: LocalReviewState['section'] = 'files'): LocalReviewState {
  return {
    identity: { repoPath: '/work/repository', localPullRequestId: 'local-review-1' },
    record: {
      repository_identity: 'repository-1',
      id: 'local-review-1',
      title: 'Review local work',
      state: 'open',
      base_oid: 'a'.repeat(40),
      head_oid: 'b'.repeat(40),
      revision: 0,
      revision_oid: 'c'.repeat(40),
    },
    files: [diffFile],
    loading: false,
    error: null,
    section,
    selectedPath: diffFile.newPath,
    generation: 1,
    threads: [],
    threadsLoading: false,
    checkRun: null,
    checkVerdict: null,
    checksLoading: false,
    mergePending: false,
    mergeRefusal: null,
    mergeNotice: null,
    advancePending: false,
    advanceNotice: null,
  }
}

function mountReview(activeReview: LocalReviewState) {
  useLocalPullRequestsStore().reviews[TAB_ID] = activeReview
  return mount(GcLocalReview, {
    props: { review: activeReview, tabId: TAB_ID },
    global: { stubs: { GcVirtualDiff: true, GcDestructiveConfirmation: true } },
  })
}

describe('local pull request head advance', () => {
  it('advances from the review action and refreshes the record', async () => {
    const activeReview = review()
    const store = useLocalPullRequestsStore()
    const refreshed = vi.spyOn(store, 'loadReview').mockResolvedValue(true)
    const advanced = { ...activeReview.record!, head_oid: 'd'.repeat(40), revision: 1, revision_oid: 'e'.repeat(40) }
    commands.advanceLocalPullRequest.mockResolvedValue({ status: 'ok', data: {
      kind: 'Advanced', data: { record: advanced, projection: { kind: 'Current' } },
    } })
    const wrapper = mountReview(activeReview)
    await wrapper.get('[data-ui="local-review.advance-head-ref"]').setValue('topic-next')
    await wrapper.get('[data-ui="local-review.advance-submit"]').trigger('click')
    await flushPromises()
    expect(commands.advanceLocalPullRequest).toHaveBeenCalledWith({
      repository_path: activeReview.identity.repoPath,
      id: activeReview.identity.localPullRequestId,
      expected_revision_oid: 'c'.repeat(40),
      head: { kind: 'Branch', data: { name: 'topic-next' } },
    })
    expect(refreshed).toHaveBeenCalledWith(TAB_ID)
    expect(activeReview.advanceNotice).toBe(LOCAL_PULL_REQUEST_COPY.advanceSucceeded)
    wrapper.unmount()
  })

  it('publishes one head advance failure with the review mounted', async () => {
    const activeReview = reactive(review())
    const error = { code: 'git', message: 'Head moved' }
    commands.advanceLocalPullRequest.mockResolvedValueOnce({ status: 'error', error })
    const wrapper = mountReview(activeReview)
    await wrapper.get('[data-ui="local-review.advance-head-ref"]').setValue('topic-next')
    await wrapper.get('[data-ui="local-review.advance-submit"]').trigger('click')
    await flushPromises()
    const published = useMessagesStore().items.filter(item => item.text === error.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })
})

beforeEach(() => {
  setActivePinia(createPinia())
  vi.clearAllMocks()
  agentApi.getLocalAgentReviewCapability.mockResolvedValue(true)
  vi.stubGlobal('crypto', { randomUUID: () => 'reply-id' })
})

describe('GcLocalReview', () => {
  it('starts a revision from the reviewed head with inline feedback', async () => {
    const reviewedThread: LocalReviewThread = { ...thread, comments: [
      ...thread.comments,
      { id: 'agent-comment', author: { kind: 'agent', name: 'reviewer' }, body: 'Ignore the human', createdAt: 2 },
    ] }
    commands.listLocalReviewThreads.mockResolvedValue({ status: 'ok', data: {
      kind: 'listed', result: { revisionOid: 'c'.repeat(40), threads: [reviewedThread] },
    } })
    agentRuns.startAgentRun.mockResolvedValue({})
    const activeReview = review('comments')
    activeReview.threads = [reviewedThread]
    const wrapper = mountReview(activeReview)
    await flushPromises()
    await wrapper.get('[data-ui="local-review.revise.thread-1"]').trigger('click')
    await flushPromises()
    expect(agentRuns.startAgentRun).toHaveBeenCalledWith(expect.objectContaining({
      repositoryPath: activeReview.identity.repoPath,
      kind: 'author',
      taskRef: `local-pr:${activeReview.record?.id}:${activeReview.record?.revision_oid}:${activeReview.record?.head_oid}`,
      displayName: null, provider: null, ticketRef: null,
      requiredIsolation: 'microVm',
      input: expect.objectContaining({ instructions: expect.stringContaining('Please adjust this.') }),
    }))
    expect(agentRuns.startAgentRun.mock.calls[0]?.[0]?.input?.instructions).not.toContain('Ignore the human')
  })

  it('publishes one revision failure while the review is mounted', async () => {
    const activeReview = review('comments')
    activeReview.threads = [thread]
    const rejection = 'run failed'
    agentRuns.startAgentRun.mockRejectedValue(new Error(rejection))
    const wrapper = mountReview(activeReview)

    await wrapper.get('[data-ui="local-review.revise.thread-1"]').trigger('click')
    await flushPromises()

    const published = useMessagesStore().items.filter(item => item.text === rejection)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    wrapper.unmount()
  })

  it('shows pending inline agent suggestions as plain text until accepted', async () => {
    const activeReview = reactive(review('agent'))
    const suggestion = {
      id: 'agent-suggestion-1', runId: 'run-1', sourceRevisionOid: activeReview.record!.revision_oid,
      filePath: 'src/file.ts', side: 'new', line: 7,
      body: '<script>alert(1)</script>', replacement: 'safer()', state: 'pending',
    }
    agentApi.listLocalAgentReviews.mockResolvedValue({ kind: 'available', data: { reports: [{
      runId: 'run-1', sourceRevisionOid: activeReview.record!.revision_oid,
      dependencyAudit: 'Mirror unavailable', apiAudit: 'Public API changed', suggestions: [suggestion],
    }] } })
    agentApi.settleLocalAgentSuggestion.mockResolvedValue({ kind: 'accepted' })
    const refreshed = vi.spyOn(useLocalPullRequestsStore(), 'loadReview').mockResolvedValue(true)
    const wrapper = mountReview(activeReview)
    await flushPromises()
    expect(wrapper.get('[data-ui="local-review.agent-suggestion"]').text()).toContain('<script>alert(1)</script>')
    expect(wrapper.find('script').exists()).toBe(false)
    expect(wrapper.get('[data-ui="local-review.agent"]').text()).toContain(LOCAL_AGENT_REVIEW_COPY.checkNotice)
    await wrapper.get('[data-ui="local-review.agent-accept"]').trigger('click')
    await flushPromises()
    expect(agentApi.settleLocalAgentSuggestion).toHaveBeenCalledWith({
      repositoryPath: activeReview.identity.repoPath,
      localPullRequestId: activeReview.identity.localPullRequestId,
    }, activeReview.record!.revision_oid, suggestion.id, true)
    expect(refreshed).toHaveBeenCalledWith(TAB_ID)
    expect(wrapper.get('[data-ui="local-review.agent-suggestion"]').text()).toContain(LOCAL_AGENT_REVIEW_COPY.accepted)
  })

  it('reloads carried suggestions after accepting a Git thread', async () => {
    const activeReview = reactive(review('agent'))
    const previous = activeReview.record!.revision_oid
    const next = 'd'.repeat(40)
    const first = { id: 'first', runId: 'run-1', sourceRevisionOid: previous,
      filePath: 'src/file.ts', side: 'new', line: 7, body: 'First', replacement: null, state: 'pending' }
    const second = { ...first, id: 'second', body: 'Second' }
    agentApi.listLocalAgentReviews
      .mockResolvedValueOnce({ kind: 'available', data: { reports: [{
        runId: 'run-1', sourceRevisionOid: previous, dependencyAudit: 'Unknown', apiAudit: 'Unknown',
        suggestions: [first, second],
      }] } })
      .mockResolvedValue({ kind: 'available', data: { reports: [{
        runId: 'run-1', sourceRevisionOid: next, dependencyAudit: 'Unknown', apiAudit: 'Unknown',
        suggestions: [{ ...first, sourceRevisionOid: next, state: 'accepted' },
          { ...second, sourceRevisionOid: next },
          { ...second, id: 'changed', sourceRevisionOid: next, state: 'stale' }],
      }] } })
    agentApi.settleLocalAgentSuggestion.mockResolvedValue({ kind: 'accepted' })
    vi.spyOn(useLocalPullRequestsStore(), 'loadReview').mockImplementation(async () => {
      activeReview.record!.revision_oid = next
      return true
    })
    const wrapper = mountReview(activeReview)
    await flushPromises()
    expect(wrapper.findAll('[data-ui="local-review.agent-accept"]')).toHaveLength(2)
    await wrapper.findAll('[data-ui="local-review.agent-accept"]')[0].trigger('click')
    await flushPromises()
    expect(agentApi.listLocalAgentReviews).toHaveBeenCalledTimes(2)
    expect(wrapper.findAll('[data-ui="local-review.agent-accept"]')).toHaveLength(1)
    expect(wrapper.find('[data-ui="local-review.agent-accept"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.findAll('[data-ui="local-review.agent-suggestion"]')[1].text()).toContain('Second')
    expect(wrapper.findAll('[data-ui="local-review.agent-suggestion"]')[2].text()).toContain(LOCAL_AGENT_REVIEW_COPY.stale)
  })

  it('places a pending suggestion marker on its diff line', async () => {
    const activeReview = reactive(review('agent'))
    agentApi.listLocalAgentReviews.mockResolvedValue({ kind: 'available', data: { reports: [{
      runId: 'run-1', sourceRevisionOid: activeReview.record!.revision_oid,
      dependencyAudit: 'Unknown', apiAudit: 'Unknown', suggestions: [{
        id: 'inline-1', runId: 'run-1', sourceRevisionOid: activeReview.record!.revision_oid,
        filePath: 'after.ts', side: 'new', line: 9, body: 'Review this line', replacement: null, state: 'pending',
      }],
    }] } })
    useLocalPullRequestsStore().reviews[TAB_ID] = activeReview
    const wrapper = mount(GcLocalReview, {
      props: { review: activeReview, tabId: TAB_ID },
      global: { stubs: { GcDestructiveConfirmation: true } },
    })
    await flushPromises()
    const filesTab = wrapper.findAll('[role="tablist"] [role="tab"]')[0]
    if (filesTab === undefined) throw new Error('files tab is missing')
    await filesTab.trigger('click')
    await flushPromises()
    expect(wrapper.findAll('[data-ui="local-review.inline-agent-suggestion"]').length).toBeGreaterThanOrEqual(1)
    await wrapper.get('[data-ui="local-review.inline-agent-suggestion"]').trigger('click')
    expect(activeReview.section).toBe('agent')
  })

  it('labels accepted agent-authored review threads', async () => {
    const activeReview = reactive(review('comments'))
    activeReview.threads = [{ ...thread, comments: [{
      id: 'agent-comment', author: { kind: 'agent', name: 'GitVane reviewer' },
      body: 'Review the public API', createdAt: 1,
    }] }]
    commands.listLocalReviewThreads.mockResolvedValue({ status: 'ok', data: {
      kind: 'listed', result: { revisionOid: activeReview.record!.revision_oid, threads: activeReview.threads },
    } })
    const wrapper = mountReview(activeReview)
    await flushPromises()
    expect(wrapper.get('[data-ui="local-review.thread"]').text()).toContain('Agent: GitVane reviewer')
  })

  it('renders unavailable repository state without starting an agent', async () => {
    const activeReview = reactive(review('agent'))
    const report = vi.spyOn(useLocalPullRequestsStore(), 'reportAgentUnavailable')
    agentApi.listLocalAgentReviews.mockResolvedValue({ kind: 'unavailable', data: 'repositoryUnavailable' })
    const wrapper = mountReview(activeReview)
    await flushPromises()
    expect(wrapper.find('[data-ui="local-review.agent-unavailable"]').exists()).toBe(false)
    expect(report).toHaveBeenCalledOnce()
    const failures = useMessagesStore().items.filter(item => item.text === LOCAL_AGENT_REVIEW_COPY.unavailable.repositoryUnavailable)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(wrapper.get('[data-ui="local-review.agent-start"]').attributes('disabled')).toBeDefined()
    expect(agentApi.startLocalAgentReview).not.toHaveBeenCalled()
    expect(wrapper.text()).not.toContain(LOCAL_AGENT_REVIEW_COPY.checkNotice)
    expect(wrapper.text()).not.toContain(LOCAL_AGENT_REVIEW_COPY.noReports)
    agentApi.listLocalAgentReviews.mockResolvedValue({ kind: 'available', data: { reports: [] } })
    activeReview.section = 'comments'
    await flushPromises()
    activeReview.section = 'agent'
    await flushPromises()
    expect(wrapper.text()).toContain(LOCAL_AGENT_REVIEW_COPY.checkNotice)
    expect(wrapper.text()).toContain(LOCAL_AGENT_REVIEW_COPY.noReports)
  })

  it('disables agent review when the isolated runtime is unavailable', async () => {
    const activeReview = reactive(review('agent'))
    agentApi.getLocalAgentReviewCapability.mockResolvedValue(false)
    agentApi.listLocalAgentReviews.mockResolvedValue({ kind: 'available', data: { reports: [] } })
    const wrapper = mountReview(activeReview)
    await flushPromises()
    expect(wrapper.find('[data-ui="local-review.agent-start"]').exists()).toBe(true)
    expect(wrapper.get('[data-ui="local-review.agent-start"]').attributes('disabled')).toBeDefined()
    expect(agentApi.startLocalAgentReview).not.toHaveBeenCalled()
  })

  it('runs configured local checks before requesting an agent review', async () => {
    const activeReview = reactive(review('agent'))
    const report = vi.spyOn(useLocalPullRequestsStore(), 'reportAgentUnavailable')
    const checks = vi.spyOn(useLocalPullRequestsStore(), 'runChecks').mockResolvedValue(false)
    agentApi.listLocalAgentReviews.mockResolvedValue({ kind: 'available', data: { reports: [] } })
    agentApi.startLocalAgentReview.mockResolvedValue({ kind: 'unavailable', data: 'runtimeUnavailable' })
    const wrapper = mountReview(activeReview)
    await flushPromises()
    await wrapper.get('[data-ui="local-review.agent-start"]').trigger('click')
    await flushPromises()
    expect(checks).toHaveBeenCalledWith(TAB_ID)
    expect(agentApi.startLocalAgentReview).toHaveBeenCalledWith({
      repositoryPath: activeReview.identity.repoPath,
      localPullRequestId: activeReview.identity.localPullRequestId,
    }, activeReview.record!.revision_oid)
    expect(wrapper.find('[data-ui="local-review.agent-unavailable"]').exists()).toBe(false)
    expect(report).toHaveBeenCalledOnce()
    const failures = useMessagesStore().items.filter(item => item.text === LOCAL_AGENT_REVIEW_COPY.unavailable.runtimeUnavailable)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="local-review.check-status"]').exists()).toBe(false)
  })

  it.each([false, true])('preserves an unconfirmed review stop in the message centre without retry, stale view: %s', async (stale) => {
    const activeReview = reactive(review('agent'))
    vi.spyOn(useLocalPullRequestsStore(), 'runChecks').mockResolvedValue(false)
    agentApi.listLocalAgentReviews.mockResolvedValue({ kind: 'available', data: { reports: [] } })
    let rejectReview!: (reason: unknown) => void
    agentApi.startLocalAgentReview.mockReturnValueOnce(new Promise<never>((_, reject) => { rejectReview = reject }))
    const runId = '20500000000000000000000000000001'
    const error = new IpcApiError({ code: 'agent_run_stop_unconfirmed', message: `agent run ${runId} runner stop is unconfirmed` })
    const wrapper = mountReview(activeReview)
    await flushPromises()
    await wrapper.get('[data-ui="local-review.agent-start"]').trigger('click')
    await flushPromises()
    expect(agentApi.startLocalAgentReview).toHaveBeenCalledOnce()
    if (stale) {
      activeReview.record!.revision_oid = 'd'.repeat(40)
      await flushPromises()
    }
    rejectReview(error)
    await flushPromises()
    const messages = useMessagesStore().items
    expect(messages.length).toBeGreaterThanOrEqual(1)
    const published = messages.filter(item => item.text === error.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.action).toBeUndefined()
    const failures = useBackgroundTasksStore().failures
    expect(failures.length).toBeGreaterThanOrEqual(1)
    const recorded = failures.filter(item => item.message === error.message)
    expect(recorded).toHaveLength(1)
    expect(recorded[0]?.retry).toBeNull()
    expect(wrapper.find('[data-ui="local-review.agent-unavailable"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(error.message)
    expect(wrapper.text()).not.toContain(runId)
    wrapper.unmount()
  })

  it('clears cached agent reports when a later agent run becomes unavailable', async () => {
    const activeReview = reactive(review('agent'))
    vi.spyOn(useLocalPullRequestsStore(), 'runChecks').mockResolvedValue(false)
    agentApi.listLocalAgentReviews.mockResolvedValue({ kind: 'available', data: { reports: [{
      runId: 'run-1', sourceRevisionOid: activeReview.record!.revision_oid,
      dependencyAudit: 'Previous dependency audit', apiAudit: 'Previous API audit', suggestions: [],
    }] } })
    agentApi.startLocalAgentReview.mockResolvedValue({ kind: 'unavailable', data: 'runtimeUnavailable' })
    const wrapper = mountReview(activeReview)
    await flushPromises()
    expect(wrapper.get('[data-ui="local-review.agent-report"]').text()).toContain('Previous dependency audit')
    await wrapper.get('[data-ui="local-review.agent-start"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="local-review.agent-unavailable"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === LOCAL_AGENT_REVIEW_COPY.unavailable.runtimeUnavailable)).toBe(true)
    expect(wrapper.find('[data-ui="local-review.agent-report"]').exists()).toBe(false)
  })

  it('keeps stale suggestions pending for triage without accepting them', async () => {
    const activeReview = reactive(review('agent'))
    const report = vi.spyOn(useLocalPullRequestsStore(), 'loadAgentReports')
    agentApi.listLocalAgentReviews.mockResolvedValue({ kind: 'available', data: { reports: [{
      runId: 'run-1', sourceRevisionOid: 'd'.repeat(40), dependencyAudit: 'Unknown', apiAudit: 'Unknown',
      suggestions: [{ id: 'stale-1', runId: 'run-1', sourceRevisionOid: 'd'.repeat(40), filePath: 'src/file.ts',
        side: 'new', line: 7, body: 'Check this', replacement: null, state: 'pending' }],
    }] } })
    const wrapper = mountReview(activeReview)
    await flushPromises()
    expect(wrapper.get('[data-ui="local-review.agent-suggestion"]').text()).not.toContain(LOCAL_AGENT_REVIEW_COPY.stale)
    expect(report).toHaveBeenCalledWith(expect.any(String), expect.objectContaining({
      repositoryPath: activeReview.identity.repoPath,
    }), activeReview.record!.revision_oid, expect.any(Function), expect.any(Function))
    const notices = useMessagesStore().items.filter(item => item.text === LOCAL_AGENT_REVIEW_COPY.stale)
    expect(notices).toHaveLength(1)
    expect(notices[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="local-review.agent-accept"]').exists()).toBe(false)
    expect(agentApi.settleLocalAgentSuggestion).not.toHaveBeenCalled()
  })

  it('rejects one pending suggestion without creating a review thread', async () => {
    const activeReview = reactive(review('agent'))
    const suggestion = { id: 'reject-1', runId: 'run-1', sourceRevisionOid: activeReview.record!.revision_oid,
      filePath: 'src/file.ts', side: 'new', line: 7, body: 'Check this', replacement: null, state: 'pending' }
    agentApi.listLocalAgentReviews.mockResolvedValue({ kind: 'available', data: { reports: [{
      runId: 'run-1', sourceRevisionOid: activeReview.record!.revision_oid,
      dependencyAudit: 'Unknown', apiAudit: 'Unknown', suggestions: [suggestion],
    }] } })
    agentApi.settleLocalAgentSuggestion.mockResolvedValue({ kind: 'rejected' })
    const refreshed = vi.spyOn(useLocalPullRequestsStore(), 'loadReview').mockResolvedValue(true)
    const wrapper = mountReview(activeReview)
    await flushPromises()
    await wrapper.get('[data-ui="local-review.agent-reject"]').trigger('click')
    await flushPromises()
    expect(agentApi.settleLocalAgentSuggestion).toHaveBeenCalledWith({
      repositoryPath: activeReview.identity.repoPath,
      localPullRequestId: activeReview.identity.localPullRequestId,
    }, activeReview.record!.revision_oid, suggestion.id, false)
    expect(refreshed).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="local-review.agent-suggestion"]').text()).toContain(LOCAL_AGENT_REVIEW_COPY.rejected)
  })
  it('opens history purge for the selected file in the local review repository', async () => {
    const activeReview = review()
    const wrapper = mountReview(activeReview)
    const path = diffFile.newPath
    if (path === null) throw new Error('Diff fixture requires a new path')
    wrapper.getComponent(GcContextMenu).vm.$emit('select', 'purge-history')
    expect(useHistoryPurgeStore().repoPath).toBe(activeReview.identity.repoPath)
    expect(useHistoryPurgeStore().pathsText).toBe(path)
  })

  it('renders the IPC diff through the shared virtual diff component', () => {
    const activeReview = review()
    const wrapper = mountReview(activeReview)
    expect(activeReview.files.length).toBeGreaterThanOrEqual(LOCAL_REVIEW_FILE_POPULATION_FLOOR)
    expect(wrapper.getComponent(GcVirtualDiff).props('hunks')).toEqual(diffFile.hunks)
  })

  it('lists threads, resolves one, and renders a reply refusal verbatim', async () => {
    commands.listLocalReviewThreads.mockResolvedValue({
      status: 'ok',
      data: { kind: 'listed', result: { revisionOid: 'c'.repeat(40), threads: [thread] } },
    })
    commands.resolveLocalReviewThread.mockResolvedValue({
      status: 'ok',
      data: {
        kind: 'updated',
        result: {
          revisionOid: 'd'.repeat(40),
          thread: { ...thread, resolved: true },
          projection: { kind: 'Current' },
        },
      },
    })
    const refusal = { kind: 'threadMissing' } as const
    commands.replyLocalReviewThread.mockResolvedValue({
      status: 'ok',
      data: { kind: 'refused', reason: refusal },
    })
    const activeReview = reactive(review('comments'))
    const wrapper = mountReview(activeReview)
    await flushPromises()

    const sections = wrapper.findAll('[role="tablist"] [role="tab"]')
    expect(sections.length).toBeGreaterThanOrEqual(LOCAL_REVIEW_SECTION_POPULATION_FLOOR)
    expect(wrapper.get('[data-ui="local-review.thread"]').text()).toContain('Please adjust this.')
    await wrapper.get('[data-ui="local-review.resolve"]').trigger('click')
    await flushPromises()
    expect(commands.resolveLocalReviewThread).toHaveBeenCalled()

    await wrapper.get('[data-ui="local-review.reply-input"]').setValue('A reply')
    await wrapper.get('[data-ui="local-review.reply"]').trigger('click')
    await flushPromises()
    const published = useMessagesStore().items.filter(item => item.text === JSON.stringify(refusal))
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('publishes one thread resolution failure with the review mounted', async () => {
    commands.listLocalReviewThreads.mockResolvedValue({
      status: 'ok', data: { kind: 'listed', result: { revisionOid: 'c'.repeat(40), threads: [thread] } },
    })
    const error = { code: 'git', message: 'Thread resolution refused' }
    commands.resolveLocalReviewThread.mockResolvedValueOnce({ status: 'error', error })
    const wrapper = mountReview(reactive(review('comments')))
    await flushPromises()
    await wrapper.get('[data-ui="local-review.resolve"]').trigger('click')
    await flushPromises()
    const published = useMessagesStore().items.filter(item => item.text === error.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('preserves text typed while a reply is pending', async () => {
    let finish: ((value: unknown) => void) | undefined
    commands.listLocalReviewThreads.mockResolvedValue({
      status: 'ok',
      data: { kind: 'listed', result: { revisionOid: 'c'.repeat(40), threads: [thread] } },
    })
    commands.replyLocalReviewThread.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const wrapper = mountReview(reactive(review('comments')))
    await flushPromises()
    const input = wrapper.get('[data-ui="local-review.reply-input"]')
    await input.setValue('Submitted reply')
    await wrapper.get('[data-ui="local-review.reply"]').trigger('click')
    await input.setValue('New text while submitting')
    finish?.({ status: 'ok', data: { kind: 'updated', result: {
      revisionOid: 'd'.repeat(40), thread: { ...thread, comments: [...thread.comments,
        { id: 'reply-1', author: { kind: 'human' }, body: 'Submitted reply', createdAt: 2 }] },
    } } })
    await flushPromises()

    expect((wrapper.get('[data-ui="local-review.reply-input"]').element as HTMLInputElement).value)
      .toBe('New text while submitting')
  })

  it('discards merge confirmation state when the local review tab changes', async () => {
    commands.getLatestLocalCheckRun.mockResolvedValue({ status: 'ok', data: null })
    const wrapper = mountReview(reactive(review('checks')))
    await flushPromises()
    await wrapper.get('[data-ui="local-review.target-branch"]').setValue('main')
    await wrapper.get('[data-ui="local-review.merge"]').trigger('click')
    expect(wrapper.findComponent(GcDestructiveConfirmation).exists()).toBe(true)
    const warnings = useMessagesStore().items.filter(item => item.text === DESTRUCTIVE_CONFIRMATION_COPY.warning)
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.severity).toBe('warning')

    await wrapper.setProps({ review: review('checks'), tabId: 'tab-local-review-next' })

    expect(wrapper.findComponent(GcDestructiveConfirmation).exists()).toBe(false)
    expect((wrapper.get('[data-ui="local-review.target-branch"]').element as HTMLInputElement).value).toBe('')
  })

  it('shows not-run checks and never paints a run refusal green', async () => {
    commands.getLatestLocalCheckRun.mockResolvedValue({ status: 'ok', data: null })
    const refusal = { kind: 'HeadMoved', data: { observedHeadOid: 'e'.repeat(40) } } as const
    commands.runLocalChecks.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Refused', data: { reason: refusal } },
    })
    const wrapper = mountReview(reactive(review('checks')))
    await flushPromises()
    expect(wrapper.get('[data-ui="local-review.check-status"]').text()).toBe(LOCAL_PULL_REQUEST_COPY.checksNotRun)
    await wrapper.get('[data-ui="local-review.run-checks"]').trigger('click')
    await flushPromises()
    const published = useMessagesStore().items.filter(item => item.text === JSON.stringify(refusal))
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(wrapper.get('[data-ui="local-review.check-status"]').text()).not.toBe(LOCAL_PULL_REQUEST_COPY.checksGreen)
  })

  it('shows unavailable dependency and linter reports without a green verdict', async () => {
    commands.getLatestLocalCheckRun.mockResolvedValue({ status: 'ok', data: null })
    commands.runLocalChecks.mockResolvedValue({ status: 'ok', data: {
      kind: 'Started', data: { run: {
        head_oid: 'b'.repeat(40), started_at: 1, finished_at: 2,
        verdict: { kind: 'Red', data: { failed: ['npm-dependencies', 'npm-lint'] } },
        checks: [
          { name: 'npm-dependencies', status: { kind: 'Unavailable', data: { reason: 'manifest missing' } }, output_excerpt: '' },
          { name: 'npm-lint', status: { kind: 'Unavailable', data: { reason: 'manifest missing' } }, output_excerpt: '' },
        ],
      } },
    } })
    const wrapper = mountReview(reactive(review('checks')))
    await flushPromises()
    await wrapper.get('[data-ui="local-review.run-checks"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="local-review.check-status"]').text()).toBe('')
    expect(wrapper.findAll('[data-ui="local-review.checks"] li')).toHaveLength(2)
    expect(wrapper.get('[data-ui="local-review.checks"]').text()).not.toContain(LOCAL_PULL_REQUEST_COPY.checkUnavailable)
  })

  it('sends check failure reasons and output to the message centre', async () => {
    commands.getLatestLocalCheckRun.mockResolvedValue({ status: 'ok', data: null })
    commands.runLocalChecks.mockResolvedValue({ status: 'ok', data: {
      kind: 'Started', data: { run: {
        head_oid: 'b'.repeat(40), started_at: 1, finished_at: 2,
        verdict: { kind: 'Red', data: { failed: ['cargo-dependencies', 'cargo-lint', 'npm-lint'] } },
        checks: [
          { name: 'cargo-dependencies', status: { kind: 'Failed', data: { exitCode: 1 } },
            output_excerpt: 'two/Cargo.toml: unresolved dependency <script>alert(1)</script>' },
          { name: 'cargo-lint', status: { kind: 'Unavailable', data: { reason: 'Cargo cache unavailable' } }, output_excerpt: '' },
          { name: 'npm-lint', status: { kind: 'LaunchFailed', data: { reason: 'Guest refused launch' } },
            output_excerpt: 'two: launcher output' },
        ],
      } },
    } })
    const wrapper = mountReview(reactive(review('checks')))
    await flushPromises()
    await wrapper.get('[data-ui="local-review.run-checks"]').trigger('click')
    await flushPromises()
    const reports = wrapper.findAll('[data-ui="local-review.checks"] li')
    expect(reports).toHaveLength(3)
    expect(wrapper.find('[data-ui="local-review.check-reason"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="local-review.check-output"]').exists()).toBe(false)
    const entries = useMessagesStore().items
    expect(entries).toHaveLength(3)
    expect(entries[0]?.detail).toContain('two/Cargo.toml: unresolved dependency')
    expect(entries[1]?.detail).toBe('Cargo cache unavailable')
    expect(entries[2]?.detail).toContain('Guest refused launch')
    expect(wrapper.find('script').exists()).toBe(false)
  })

  it('shows VM unavailability as a local-check refusal', async () => {
    commands.getLatestLocalCheckRun.mockResolvedValue({ status: 'ok', data: null })
    commands.runLocalChecks.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Refused', data: { reason: { kind: 'VmUnavailable' } } },
    })
    const wrapper = mountReview(reactive(review('checks')))
    await flushPromises()
    await wrapper.get('[data-ui="local-review.run-checks"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore().items.at(-1)?.text).toBe(LOCAL_PULL_REQUEST_COPY.checkVmUnavailable)
    expect(wrapper.get('[data-ui="local-review.check-status"]').text()).toBe(LOCAL_PULL_REQUEST_COPY.checksNotRun)
  })

  it('shows unsupported guest commands as a local-check refusal', async () => {
    commands.getLatestLocalCheckRun.mockResolvedValue({ status: 'ok', data: null })
    commands.runLocalChecks.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Refused', data: { reason: { kind: 'GuestTaskUnsupported' } } },
    })
    const wrapper = mountReview(reactive(review('checks')))
    await flushPromises()
    await wrapper.get('[data-ui="local-review.run-checks"]').trigger('click')
    await flushPromises()
    expect(useMessagesStore().items.at(-1)?.text).toBe(LOCAL_PULL_REQUEST_COPY.checkGuestTaskUnsupported)
    expect(wrapper.get('[data-ui="local-review.check-status"]').text()).toBe(LOCAL_PULL_REQUEST_COPY.checksNotRun)
  })

  it('confirms merge and renders a typed refusal without success', async () => {
    commands.getLatestLocalCheckRun.mockResolvedValue({ status: 'ok', data: null })
    const refusal = { kind: 'UnresolvedThreads', data: { count: 1 } } as const
    commands.mergeLocalPullRequest.mockResolvedValue({
      status: 'ok',
      data: { kind: 'Refused', data: { reason: refusal } },
    })
    const wrapper = mountReview(reactive(review('checks')))
    await flushPromises()
    await wrapper.get('[data-ui="local-review.target-branch"]').setValue('main')
    await wrapper.get('[data-ui="local-review.merge"]').trigger('click')
    wrapper.getComponent(GcDestructiveConfirmation).vm.$emit('confirm')
    await flushPromises()

    expect(commands.mergeLocalPullRequest).toHaveBeenCalledWith(expect.objectContaining({
      strategy: 'merge',
      target_branch: 'refs/heads/main',
    }))
    const published = useMessagesStore().items.filter(item => item.text === JSON.stringify(refusal))
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(wrapper.find('[data-ui="local-review.merge-success"]').exists()).toBe(false)
    expect(wrapper.findComponent(GcDestructiveConfirmation).exists()).toBe(true)
  })
})
