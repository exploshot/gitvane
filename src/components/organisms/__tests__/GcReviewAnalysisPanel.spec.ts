import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick, reactive } from 'vue'

import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import { getOwnershipGaps, type OwnershipGaps } from '@/api/ownershipGaps'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useReviewHotspotsStore } from '@/stores/reviewHotspots'
import { commands, type IpcError, type ReviewAnalysis, type ReviewAnalysisManifest, type ReviewDensity, type ReviewNodeId, type SetReviewNodesExpandedRequest } from '@/types/generated/bindings'
import { expansionNodeKey } from '@/composables/useReviewDensity'
import {
  OWNERSHIP_SYNTAX_UNKNOWN_REASON,
  REVIEW_ANALYSIS_COPY,
  REVIEW_DENSITY_OPTIONS,
  REVIEW_HOTSPOT_INDEX_POLL_MS,
  REVIEW_READ_BUSY_BACKOFF_MS,
  REVIEW_READ_BUSY_MAX_ATTEMPTS,
  REVIEW_READ_BUSY_RETRY_MULTIPLIER,
  REVIEW_NODE_EXPANSION_BATCH_LIMIT,
  REVIEW_ROUTE_FILE_ROW_HEIGHT_PX,
  REVIEW_ROUTE_FILE_LIST_MAX_HEIGHT_PX,
  REVIEW_ROUTE_FILE_WINDOW_THRESHOLD,
  REVIEW_STACK_LIST_MAX_HEIGHT_PX,
  REVIEW_VIRTUAL_LIST_MAX_VIEWPORT_HEIGHT,
} from '@/constants/reviewAnalysis'
import { REPOSITORY_REFRESH } from '@/constants/repositoryRefresh'
import { IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { reviewAnalysis, reviewFile, reviewStack } from '@/tests/support/reviewAnalysisFixtures'

const baseOid = '1'.repeat(40)
vi.mock('@/api/ownershipGaps', () => ({
  getOwnershipGaps: vi.fn(async () => ({ state: 'unavailable', reason: 'unavailable' })),
}))
const headOid = '2'.repeat(40)
const digest = 'a'.repeat(64)
const densityCases = [
  ['0.1x', '0.1x'], ['0.1x', '1x'], ['0.1x', '10x'],
  ['1x', '0.1x'], ['1x', '1x'], ['1x', '10x'],
  ['10x', '0.1x'], ['10x', '1x'], ['10x', '10x'],
] as const satisfies readonly (readonly [ReviewDensity, ReviewDensity])[]

function analysis(): ReviewAnalysis {
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pull-request-1', baseOid, headOid },
    intent: 'Confirm the request path before its asset update.',
    summary: 'Start with the request path, then verify the binary asset has no line evidence.',
    confidence: 0.9,
    stacks: [{ id: 'request-path', title: 'Request path', explanation: 'The runtime path establishes the expected behavior.', fileIds: ['runtime', 'asset'] }],
    files: [
      { id: 'runtime', path: 'src/request.ts', previousPath: null, reviewPriority: 'primary', changeKind: 'runtime', explanation: 'The request flow changes here.', lineCoverage: { kind: 'complete' }, sectionTree: { sections: [{ id: 'handler', title: 'Request handler', reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Check the changed validation branch.', changedLineRanges: [{ filePath: 'src/request.ts', side: 'new', lineStart: 14, lineEnd: 16, baseOid, headOid, contextHash: digest, targetHash: digest }] }, { id: 'validation', title: 'Validation', reviewPriority: 'secondary', changeKind: 'runtime', explanation: 'Check the validation outcome.', changedLineRanges: [{ filePath: 'src/request.ts', side: 'new', lineStart: 21, lineEnd: 21, baseOid, headOid, contextHash: digest, targetHash: digest }] }], branches: [{ parentId: 'handler', childId: 'validation', order: 0, explanation: 'Review validation after the request handler.' }] } },
      { id: 'asset', path: 'assets/logo.png', previousPath: null, reviewPriority: 'skim', changeKind: 'generated', explanation: 'The file is binary.', lineCoverage: { kind: 'unavailable', reason: 'providerOmitted' }, sectionTree: null },
    ],
    fileTree: [{ stackId: 'request-path', tree: { branches: [{ parentId: 'runtime', childId: 'asset', order: 0, explanation: 'Inspect the asset after the request path.' }] } }],
  })
}

function twoStackAnalysis(): ReviewAnalysis {
  const current = analysis()
  return {
    ...current,
    stacks: [
      reviewStack({ id: 'request-path', title: 'Request path', explanation: 'The runtime path establishes the expected behavior.', fileIds: ['runtime'] }),
      reviewStack({ id: 'asset-path', title: 'Asset path', explanation: 'The asset follows the request path.', fileIds: ['asset'] }),
    ],
    fileTree: [],
  }
}

function noTextualChangesAnalysis(): ReviewAnalysis {
  const current = analysis()
  return {
    ...current,
    files: current.files.map((file) => file.id === 'asset'
      ? { ...file, lineCoverage: { kind: 'noTextualChanges', reason: 'renameOnly' }, sectionTree: null }
      : file),
  }
}

function disconnectedAnalysis(): ReviewAnalysis {
  return { ...analysis(), fileTree: [] }
}

function expandedNodeKeysByStackId(expandedNodes: readonly ReviewNodeId[], plan = analysis()): Map<string, Set<string>> {
  const expandedNodeKeysByStackId = new Map<string, Set<string>>()
  for (const node of expandedNodes) {
    const stackId = plan.stacks.find(stack => stack.fileIds.includes(node.fileId))?.id
    if (stackId === undefined) throw new Error(`no stack for ${node.fileId}`)
    const keys = expandedNodeKeysByStackId.get(stackId) ?? new Set<string>()
    keys.add(expansionNodeKey(node))
    expandedNodeKeysByStackId.set(stackId, keys)
  }
  return expandedNodeKeysByStackId
}

function panel(density: ReviewDensity = '10x', expandedNodes: readonly ReviewNodeId[] = [], plan = analysis()) {
  return mount(GcReviewAnalysisPanel, { props: {
    analysis: plan, density, expandedNodeKeysByStackId: expandedNodeKeysByStackId(expandedNodes, plan),
  } })
}

function densityButton(wrapper: ReturnType<typeof panel>, density: ReviewDensity) {
  const label = REVIEW_DENSITY_OPTIONS.find((option) => option.value === density)?.label
  const match = wrapper.findAll(`[aria-label="${REVIEW_ANALYSIS_COPY.density}"] button`)
    .find((button) => button.text() === label)
  if (match === undefined) throw new Error(`no density control for ${density}`)
  return match
}

enableAutoUnmount(afterEach)

beforeEach(() => {
  setActivePinia(createPinia())
  vi.mocked(getOwnershipGaps).mockReset().mockResolvedValue({ state: 'unavailable', reason: 'unavailable' })
})
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks() })

describe('GcReviewAnalysisPanel', () => {
  it('hides the load page action while a files mode page waits for approval', async () => {
    const plan = analysis()
    const manifest: ReviewAnalysisManifest = {
      schemaVersion: plan.schemaVersion, generation: 'pending-page', scope: plan.scope,
      intent: plan.intent, summary: plan.summary, confidence: plan.confidence,
      orderRuleVersion: plan.orderRuleVersion, orderRuleDigest: plan.orderRuleDigest,
      relationsTruncated: plan.relationsTruncated, stackIds: ['request-path', 'waiting-stack'],
      stackSummaries: [], fileIds: plan.files.map(file => file.id),
      fileTreeStackIds: ['request-path', 'waiting-stack'], pendingStackIds: [], complete: true,
    }
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: plan, manifest, density: '10x', pageWaiting: { 1: true },
    } })
    const waiting = wrapper.get('[data-review-stack="waiting-stack"]')
    expect(waiting.attributes('aria-disabled')).toBe('true')
    expect(waiting.find('.review-stack-counts').exists()).toBe(false)
    await waiting.trigger('click')
    expect(wrapper.emitted('requestOrdinal')).toBeUndefined()
  })

  it('keeps the header above the full review route in one panel scroller', () => {
    const wrapper = panel()
    const scrollers = wrapper.findAll('.review-analysis-panel')
    expect(scrollers.length).toBeGreaterThan(0)
    expect(scrollers).toHaveLength(1)
    expect(scrollers[0]!.find('.review-analysis-header').exists()).toBe(true)
    expect(scrollers[0]!.find('.review-analysis-actions').exists()).toBe(true)
    expect(scrollers[0]!.find('.review-analysis-route').exists()).toBe(true)
    expect(scrollers[0]!.find('.review-analysis-files').exists()).toBe(true)
  })

  it('offers one show-every-stack control in the route header', async () => {
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: twoStackAnalysis(), density: '10x', selectedStackId: 'request-path',
    } })
    const controls = wrapper.findAll('button').filter(button => button.text() === REVIEW_ANALYSIS_COPY.clearStack)
    expect(controls.length).toBeGreaterThan(0)
    expect(controls).toHaveLength(1)
    expect(wrapper.get('.review-analysis-route-header').element.contains(controls[0]!.element)).toBe(true)
    await controls[0]!.trigger('click')
    expect(wrapper.emitted('selectStack')?.[0]).toEqual([null])
  })

  it('renders one absent CODEOWNERS hint without messages after repeated refreshes', async () => {
    const repository = useRepositoryStore()
    repository.registerTab('ownership-review')
    repository.$patch({ repoPath: '/repository', loadState: 'ready' })
    vi.mocked(getOwnershipGaps).mockResolvedValue({ state: 'absent' })
    vi.spyOn(commands, 'getFileHotspots').mockResolvedValue({
      status: 'ok', data: { state: 'available', since: 0, files: [] },
    })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repository',
    } })
    await flushPromises()
    const refreshCount = 3
    const hintElement = wrapper.get('.review-analysis-inline-hint').element
    let resolveRefresh: ((value: OwnershipGaps) => void) | undefined
    vi.mocked(getOwnershipGaps).mockImplementationOnce(() => new Promise<OwnershipGaps>(resolve => {
      resolveRefresh = resolve
    }))
    repository.refreshRevision += 1
    await nextTick()
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.get('.review-analysis-inline-hint').element).toBe(hintElement)
    if (resolveRefresh === undefined) throw new Error('Expected ownership refresh to start')
    resolveRefresh({ state: 'absent' })
    await flushPromises()
    for (let refresh = 1; refresh < refreshCount; refresh += 1) {
      repository.refreshRevision += 1
      await flushPromises()
      expect(wrapper.get('.review-analysis-inline-hint').element).toBe(hintElement)
    }
    expect(getOwnershipGaps).toHaveBeenCalledTimes(refreshCount + 1)
    const hints = wrapper.findAll('.review-analysis-inline-hint')
    expect(hints.length).toBeGreaterThan(0)
    expect(hints).toHaveLength(1)
    expect(hints[0]!.attributes('role')).toBe('status')
    expect(hints[0]!.text()).toBe(REVIEW_ANALYSIS_COPY.ownersAbsent)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('shows repository owner coverage gaps and clears them when the repository disappears', async () => {
    vi.mocked(getOwnershipGaps).mockResolvedValueOnce({
      state: 'available', since: 0, codeownersPath: 'CODEOWNERS',
      files: [{ path: 'src/request.ts', commitCount: 3, insertions: 19, deletions: 7 }],
      directories: [{ path: 'src/', uncoveredHotspotFiles: 1 }],
    })
    vi.spyOn(commands, 'getFileHotspots').mockResolvedValue({
      status: 'ok', data: { state: 'available', since: 0, files: [] },
    })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repository',
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-owners').exists()).toBe(true)
    expect(wrapper.find('.review-analysis-owners').text()).toContain('src/request.ts')
    expect(wrapper.find('.review-analysis-owners').text()).toContain('src/')
    await wrapper.setProps({ repositoryPath: null })
    await nextTick()
    expect(wrapper.find('.review-analysis-owners').exists()).toBe(false)
    expect(wrapper.find('.review-analysis-inline-hint').exists()).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('shows ownership as unavailable when the watched repository disappears without changing its path', async () => {
    const repository = useRepositoryStore()
    repository.registerTab('ownership-review')
    repository.$patch({ repoPath: '/repository', loadState: 'ready' })
    vi.mocked(getOwnershipGaps).mockResolvedValueOnce({
      state: 'available', since: 0, codeownersPath: 'CODEOWNERS',
      files: [{ path: 'src/request.ts', commitCount: 3, insertions: 19, deletions: 7 }],
      directories: [{ path: 'src/', uncoveredHotspotFiles: 1 }],
    })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repository',
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-owners').exists()).toBe(true)

    repository.$patch({ refreshState: 'error', refreshError: {
      code: 'repository_path_unavailable', message: 'The repository directory is missing.',
    } })
    await nextTick()
    expect(repository.repoPath).toBe('/repository')
    expect(wrapper.find('.review-analysis-owners').exists()).toBe(false)
    expect(wrapper.find('.review-analysis-owners-unavailable[role="status"]').exists()).toBe(false)
    expect(getOwnershipGaps).toHaveBeenCalledTimes(1)
  })

  it('reloads ownership coverage after a CODEOWNERS watch revision at the same path', async () => {
    const repository = useRepositoryStore()
    repository.registerTab('ownership-review')
    repository.$patch({ repoPath: '/repository', loadState: 'ready' })
    repository.registerTab('other-review')
    repository.activateTab('other-review')
    const watched = repository.resolveTab('ownership-review')
    if (watched === null) throw new Error('Expected the linked repository tab to resolve')
    vi.mocked(getOwnershipGaps)
      .mockResolvedValueOnce({
        state: 'available', since: 0, codeownersPath: 'CODEOWNERS',
        files: [{ path: 'src/request.ts', commitCount: 3, insertions: 19, deletions: 7 }],
        directories: [{ path: 'src/', uncoveredHotspotFiles: 1 }],
      })
      .mockResolvedValueOnce({
        state: 'available', since: 0, codeownersPath: '.github/CODEOWNERS',
        files: [{ path: 'src/review.ts', commitCount: 2, insertions: 8, deletions: 1 }],
        directories: [{ path: 'src/', uncoveredHotspotFiles: 1 }],
      })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repository',
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-owners').text()).toContain('src/request.ts')

    watched.state.refreshRevision += 1
    await flushPromises()
    expect(watched.state.repoPath).toBe('/repository')
    expect(getOwnershipGaps).toHaveBeenCalledTimes(2)
    expect(wrapper.find('.review-analysis-owners').text()).toContain('src/review.ts')
    expect(wrapper.find('.review-analysis-owners').text()).not.toContain('src/request.ts')
  })

  it('reports one ownership read failure outside the panel', async () => {
    vi.mocked(getOwnershipGaps).mockRejectedValueOnce(new Error('session closed'))
    vi.spyOn(commands, 'getFileHotspots').mockResolvedValue({
      status: 'ok', data: { state: 'available', since: 0, files: [] },
    })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repository',
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-owners').exists()).toBe(false)
    expect(wrapper.find('.review-analysis-inline-hint').exists()).toBe(false)
    expect(getOwnershipGaps).toHaveBeenCalledOnce()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.key).toBe('review-ownership:/repository')
  })

  it('keeps a typed unavailable hotspot visible while a changed analysis loads', async () => {
    vi.spyOn(commands, 'getFileHotspots')
      .mockResolvedValueOnce({ status: 'ok', data: { state: 'unavailable', reason: 'repository' } })
      .mockImplementationOnce(() => new Promise<never>(() => {}))
    const current = analysis()
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: current, density: '10x', repositoryPath: '/repo',
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-unavailable').exists()).toBe(true)
    await wrapper.setProps({ analysis: { ...current, scope: { ...current.scope, headOid: '3'.repeat(40) } } })
    expect(wrapper.find('.review-analysis-unavailable').exists()).toBe(true)
  })

  it('shows a typed hotspot scope refusal as an error', async () => {
    const createSession = vi.spyOn(useReviewHotspotsStore(), 'createSession')
    const repository = useRepositoryStore()
    repository.registerTab('hotspot-scope-refusal')
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    vi.spyOn(commands, 'getFileHotspots').mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Repository is not open in this session',
    } })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo',
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-panel > .review-analysis-unavailable').exists()).toBe(false)
    expect(wrapper.find('.review-analysis-error').exists()).toBe(false)
    expect(commands.getFileHotspots).toHaveBeenCalledOnce()
    expect(createSession).toHaveBeenCalledOnce()
    const failures = useMessagesStore().items.filter(item => item.text.includes('not open in this session'))
    expect(failures).toHaveLength(1)
    expect(failures[0]?.count).toBe(1)
  })

  it('disables a failed hotspot retry after its panel unmounts', async () => {
    const repository = useRepositoryStore()
    repository.registerTab('hotspot-unmount-retry')
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    const request = vi.spyOn(commands, 'getFileHotspots').mockResolvedValue({ status: 'error', error: {
      code: 'repository_not_in_session', message: 'Repository is not open in this session',
    } })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo',
    } })
    await flushPromises()
    const failures = useBackgroundTasksStore().failures.filter(item => item.message.includes('not open in this session'))
    expect(failures.length).toBeGreaterThan(0)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.retry?.available()).toBe(true)

    wrapper.unmount()
    expect(failures[0]?.retry?.available()).toBe(false)
    useBackgroundTasksStore().retry(failures[0]!.id)
    await flushPromises()
    expect(request).toHaveBeenCalledOnce()
  })

  it('keeps concurrent repository hotspot results in their own panels', async () => {
    type Reply = Awaited<ReturnType<typeof commands.getFileHotspots>>
    let finishFirst!: (reply: Reply) => void
    let finishSecond!: (reply: Reply) => void
    vi.spyOn(commands, 'getFileHotspots').mockImplementation(repositoryPath =>
      new Promise<Reply>(resolve => {
        if (repositoryPath === '/repo-a') finishFirst = resolve
        else finishSecond = resolve
      }))
    const first = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo-a',
    } })
    const second = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo-b',
    } })
    expect(commands.getFileHotspots).toHaveBeenCalledTimes(2)
    finishSecond({ status: 'ok', data: { state: 'available', since: 0, files: [{
      path: 'src/request.ts', insertions: 2, deletions: 1, commitCount: 2, lastTouch: 1_700_000_100, hotspot: true,
    }] } })
    await flushPromises()
    expect(second.get('.review-analysis-hotspot').text()).toContain('2 commits')
    expect(first.find('.review-analysis-hotspot').exists()).toBe(false)
    finishFirst({ status: 'ok', data: { state: 'available', since: 0, files: [{
      path: 'src/request.ts', insertions: 3, deletions: 1, commitCount: 3, lastTouch: 1_700_000_100, hotspot: true,
    }] } })
    await flushPromises()
    expect(first.get('.review-analysis-hotspot').text()).toContain('3 commits')
    expect(second.get('.review-analysis-hotspot').text()).toContain('2 commits')
  })

  it('retries busy hotspot reads before publishing a failure', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const repository = useRepositoryStore()
      repository.registerTab('hotspot-busy-recovery')
      repository.$patch({ repoPath: '/repo', loadState: 'ready' })
      const request = vi.spyOn(commands, 'getFileHotspots')
        .mockResolvedValueOnce({ status: 'error', error: { code: 'scheduler_saturated', message: 'Workers busy' } })
        .mockResolvedValueOnce({ status: 'ok', data: { state: 'available', since: 0, files: [] } })
      mount(GcReviewAnalysisPanel, { props: { analysis: analysis(), density: '10x', repositoryPath: '/repo' } })
      await flushPromises()
      expect(useMessagesStore().items.filter(item => item.text === 'Workers busy')).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(REVIEW_READ_BUSY_BACKOFF_MS)
      await flushPromises()
      expect(request).toHaveBeenCalledTimes(2)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it.each(['returned', 'rejected'] as const)('publishes one exhausted %s busy hotspot failure with retry', async outcome => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const repository = useRepositoryStore()
      repository.registerTab('hotspot-busy-exhaustion')
      repository.$patch({ repoPath: '/repo', loadState: 'ready' })
      const error: IpcError = { code: 'scheduler_saturated', message: 'Workers busy' }
      const request = vi.spyOn(commands, 'getFileHotspots')
      if (outcome === 'returned') request.mockResolvedValue({ status: 'error', error })
      else request.mockRejectedValue(error)
      mount(GcReviewAnalysisPanel, { props: { analysis: analysis(), density: '10x', repositoryPath: '/repo' } })
      await flushPromises()
      for (let attempt = 1; attempt < REVIEW_READ_BUSY_MAX_ATTEMPTS; attempt += 1) {
        await vi.advanceTimersByTimeAsync(REVIEW_READ_BUSY_BACKOFF_MS
          * REVIEW_READ_BUSY_RETRY_MULTIPLIER ** (attempt - 1))
      }
      await flushPromises()
      expect(request).toHaveBeenCalledTimes(REVIEW_READ_BUSY_MAX_ATTEMPTS)
      const messages = useMessagesStore().items.filter(item => item.text === 'Workers busy')
      expect(messages).toHaveLength(1)
      expect(messages[0]?.action?.disabled?.()).toBe(false)
      const failures = useBackgroundTasksStore().failures.filter(item => item.message === 'Workers busy')
      expect(failures).toHaveLength(1)
      expect(failures[0]?.retry?.available()).toBe(true)
      request.mockResolvedValue({ status: 'ok', data: { state: 'available', since: 0, files: [] } })
      await useMessagesStore().act(messages[0]!.id)
      await flushPromises()
      expect(useMessagesStore().items.filter(item => item.text === 'Workers busy')).toHaveLength(0)
      expect(useBackgroundTasksStore().failures.filter(item => item.message === 'Workers busy')).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it.each(['returned', 'rejected'] as const)('keeps a %s superseded hotspot silent', async outcome => {
    const repository = useRepositoryStore()
    repository.registerTab('hotspot-superseded')
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    const failure: IpcError = { code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older hotspot read was superseded' }
    const request = vi.spyOn(commands, 'getFileHotspots')
    if (outcome === 'returned') request.mockResolvedValueOnce({ status: 'error', error: failure })
    else request.mockRejectedValueOnce(failure)
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo',
    } })
    await flushPromises()
    expect(request).toHaveBeenCalledOnce()
    expect(wrapper.find('.review-analysis-error').exists()).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('shows rejected hotspot reads as errors', async () => {
    const repository = useRepositoryStore()
    repository.registerTab('hotspot-read-errors')
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    const cases = [
      'repository_not_found', 'repository_path_unavailable', 'worktree_not_a_working_tree',
      'remote_peer_closed', 'transport', 'remote_connect', 'remote_protocol', 'remote_protocol_version_mismatch',
    ] as const
    expect(cases.length).toBeGreaterThan(0)
    for (const code of cases) {
      vi.spyOn(commands, 'getFileHotspots').mockResolvedValue({ status: 'error', error: {
        code, message: 'insight source unavailable',
      } })
      const wrapper = mount(GcReviewAnalysisPanel, { props: {
        analysis: analysis(), density: '10x', repositoryPath: '/repo',
      } })
      await flushPromises()
      expect(wrapper.find('.review-analysis-error').exists()).toBe(false)
      expect(wrapper.find('.review-analysis-panel > .review-analysis-unavailable').exists()).toBe(false)
      wrapper.unmount()
      vi.restoreAllMocks()
    }
  })

  it('badges a changed hotspot with commit and line counts', async () => {
    const hotspot = { path: 'src/request.ts', insertions: 19, deletions: 7,
      commitCount: 3, lastTouch: 1_700_000_100, hotspot: true }
    const request = vi.spyOn(commands, 'getFileHotspots').mockResolvedValueOnce({
      status: 'ok', data: { state: 'available', since: 1_700_000_000, files: [hotspot] },
    })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo',
    } })
    await flushPromises()
    expect(request).toHaveBeenCalledTimes(1)
    expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(true)
    expect(wrapper.find('.review-analysis-hotspot').text()).toContain('3 commits')
    expect(wrapper.find('.review-analysis-hotspot').attributes('title')).toContain('+19 −7')
  })

  it('keeps hotspot badges when ownership syntax is unknown', async () => {
    vi.mocked(getOwnershipGaps).mockResolvedValueOnce({
      state: 'unavailable', reason: OWNERSHIP_SYNTAX_UNKNOWN_REASON,
    })
    const request = vi.spyOn(commands, 'getFileHotspots').mockResolvedValueOnce({
      status: 'ok', data: { state: 'available', since: 0, files: [{
        path: 'src/request.ts', insertions: 19, deletions: 7,
        commitCount: 3, lastTouch: 1_700_000_100, hotspot: true,
      }] },
    })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo',
    } })
    await flushPromises()
    expect(request).toHaveBeenCalledTimes(1)
    expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(true)
    expect(wrapper.find('.review-analysis-owners-unavailable[role="status"]').exists()).toBe(true)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('clears hotspot data when its repository becomes unavailable at the same path', async () => {
    const repository = useRepositoryStore()
    repository.registerTab('hotspot-review')
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    const request = vi.spyOn(commands, 'getFileHotspots').mockResolvedValue({
      status: 'ok', data: { state: 'available', since: 0, files: [{
        path: 'src/request.ts', insertions: 19, deletions: 7,
        commitCount: 3, lastTouch: 1_700_000_100, hotspot: true,
      }] },
    })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo',
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(true)

    repository.$patch({ refreshState: 'error', refreshError: {
      code: 'repository_path_unavailable', message: 'The repository directory is missing.',
    } })
    await nextTick()

    expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(false)
    expect(wrapper.find('.review-analysis-unavailable[role="status"]').exists()).toBe(true)
    expect(request).toHaveBeenCalledTimes(1)
  })

  it('clears hotspot data when a periodic ownership read finds repository loss during remotes lookup', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    vi.mocked(getOwnershipGaps)
      .mockResolvedValueOnce({ state: 'available', since: 0, codeownersPath: 'CODEOWNERS', files: [], directories: [] })
      .mockResolvedValueOnce({ state: 'repositoryUnavailable', reason: 'ownership insights unavailable: repository is unavailable' })
    const request = vi.spyOn(commands, 'getFileHotspots').mockResolvedValue({
      status: 'ok', data: { state: 'available', since: 0, files: [{
        path: 'src/request.ts', insertions: 19, deletions: 7,
        commitCount: 3, lastTouch: 1_700_000_100, hotspot: true,
      }] },
    })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo',
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(true)
    expect(request).toHaveBeenCalledTimes(1)

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    await flushPromises()

    expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(false)
    expect(wrapper.find('.review-analysis-unavailable[role="status"]').exists()).toBe(true)
    expect(request).toHaveBeenCalledTimes(1)
  })

  it('keeps hotspot badges and retries when a periodic ownership read loses its session', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    vi.mocked(getOwnershipGaps)
      .mockResolvedValueOnce({ state: 'available', since: 0, codeownersPath: 'CODEOWNERS', files: [], directories: [] })
      .mockRejectedValueOnce(new Error('session closed'))
      .mockResolvedValueOnce({ state: 'available', since: 0, codeownersPath: 'CODEOWNERS', files: [], directories: [] })
    const request = vi.spyOn(commands, 'getFileHotspots').mockResolvedValue({
      status: 'ok', data: { state: 'available', since: 0, files: [{
        path: 'src/request.ts', insertions: 19, deletions: 7,
        commitCount: 3, lastTouch: 1_700_000_100, hotspot: true,
      }] },
    })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo',
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(true)
    expect(request).toHaveBeenCalledTimes(1)

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    await flushPromises()

    expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(true)
    expect(wrapper.find('.review-analysis-inline-hint').exists()).toBe(false)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.key).toBe('review-ownership:/repo')
    expect(request).toHaveBeenCalledTimes(1)

    await vi.advanceTimersByTimeAsync(REPOSITORY_REFRESH.intervalMs)
    await flushPromises()
    expect(getOwnershipGaps).toHaveBeenCalledTimes(3)
    expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(true)
    expect(wrapper.find('.review-analysis-inline-hint').exists()).toBe(false)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(request).toHaveBeenCalledTimes(1)
  })

  it('reloads hotspot data after a repository watch revision at the same path', async () => {
    const repository = useRepositoryStore()
    repository.registerTab('hotspot-review')
    repository.$patch({ repoPath: '/repo', loadState: 'ready' })
    const request = vi.spyOn(commands, 'getFileHotspots')
      .mockResolvedValueOnce({ status: 'ok', data: { state: 'available', since: 0, files: [{
        path: 'src/request.ts', insertions: 19, deletions: 7,
        commitCount: 3, lastTouch: 1_700_000_100, hotspot: true,
      }] } })
      .mockResolvedValueOnce({ status: 'ok', data: { state: 'available', since: 0, files: [{
        path: 'src/request.ts', insertions: 8, deletions: 1,
        commitCount: 2, lastTouch: 1_700_000_200, hotspot: true,
      }] } })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/repo',
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-hotspot').text()).toContain('3 commits')

    const watched = repository.resolveTab('hotspot-review')
    if (watched === null) throw new Error('Expected the linked repository tab to resolve')
    watched.state.refreshRevision += 1
    await flushPromises()

    expect(request).toHaveBeenCalledTimes(2)
    expect(wrapper.find('.review-analysis-hotspot').text()).toContain('2 commits')
    expect(wrapper.find('.review-analysis-hotspot').text()).not.toContain('3 commits')
  })

  it('shows an unavailable state without a hotspot badge when the repository is missing', async () => {
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: null,
    } })
    await flushPromises()
    expect(wrapper.find('.review-analysis-unavailable[role="status"]').exists()).toBe(true)
    expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(false)
  })

  const hotspotReadCases = [
    { status: 'building', reads: ['indexBuilding', 'available'] },
    { status: 'complete', reads: ['indexBuilding', 'snapshotReplaced', 'available'] },
    { status: 'building', reads: ['snapshotReplaced', 'indexBuilding', 'available'] },
    { status: 'complete', reads: ['snapshotReplaced', 'available'] },
    { status: 'building', reads: ['available'] },
    { status: 'complete', reads: ['available'] },
    { status: 'building', reads: ['unavailable'] },
    { status: 'complete', reads: ['unavailable'] },
    { status: 'building', reads: ['indexBuilding', 'unavailable'] },
    { status: 'complete', reads: ['snapshotReplaced', 'unavailable'] },
  ] as const
  expect(hotspotReadCases.length).toBeGreaterThan(0)

  it.each(hotspotReadCases)(
    'uses hotspot reads when status is $status and reads are $reads',
    async ({ status: indexState, reads }) => {
      vi.useFakeTimers()
      const hotspot = { path: 'src/request.ts', insertions: 19, deletions: 7,
        commitCount: 3, lastTouch: 1_700_000_100, hotspot: true }
      const request = vi.spyOn(commands, 'getFileHotspots')
      for (const state of reads) {
        const data = state === 'available'
          ? { state, since: 0, files: [hotspot] }
          : state === 'unavailable'
            ? { state, reason: 'repository is unavailable' }
            : { state }
        request.mockResolvedValueOnce({ status: 'ok', data })
      }
      const status = vi.spyOn(commands, 'getCommitIndexStatus').mockResolvedValue({
        status: 'ok', data: {
          snapshot: 'observed', refs: [], indexedCount: indexState === 'complete' ? 2 : 1,
          totalCount: 2, isComplete: indexState === 'complete',
        },
      })
      const progress = vi.spyOn(commands, 'getCommitIndexProgress')
      const wrapper = mount(GcReviewAnalysisPanel, { props: {
        analysis: analysis(), density: '10x', repositoryPath: '/repo',
      } })

      await Promise.resolve()
      await Promise.resolve()
      await nextTick()
      for (let index = 1; index < reads.length; index += 1) {
        await vi.advanceTimersByTimeAsync(REVIEW_HOTSPOT_INDEX_POLL_MS)
      }
      await nextTick()
      expect(request).toHaveBeenCalledTimes(reads.length)
      expect(status).not.toHaveBeenCalled()
      expect(progress).not.toHaveBeenCalled()
      if (reads[reads.length - 1] === 'available') {
        expect(wrapper.find('.review-analysis-hotspot').text()).toContain('3 commits')
        expect(wrapper.find('.review-analysis-panel > .review-analysis-unavailable').exists()).toBe(false)
      } else {
        expect(wrapper.find('.review-analysis-unavailable[role="status"]').exists()).toBe(true)
        expect(wrapper.find('.review-analysis-hotspot').exists()).toBe(false)
      }
      await vi.advanceTimersByTimeAsync(REVIEW_HOTSPOT_INDEX_POLL_MS)
      expect(request).toHaveBeenCalledTimes(reads.length)
      wrapper.unmount()
    },
  )

  it('cancels a pending hotspot refresh when the repository changes', async () => {
    vi.useFakeTimers()
    const request = vi.spyOn(commands, 'getFileHotspots')
      .mockResolvedValueOnce({ status: 'ok', data: { state: 'indexBuilding' } })
      .mockResolvedValueOnce({ status: 'ok', data: { state: 'available', since: 0, files: [] } })
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '10x', repositoryPath: '/old',
    } })
    await Promise.resolve()
    await Promise.resolve()
    await wrapper.setProps({ repositoryPath: '/new' })
    await vi.advanceTimersByTimeAsync(REVIEW_HOTSPOT_INDEX_POLL_MS)

    expect(request).toHaveBeenCalledTimes(2)
    expect(request.mock.calls.map(([path]) => path)).toEqual(['/old', '/new'])
    expect(wrapper.find('.review-analysis-panel > .review-analysis-unavailable').exists()).toBe(false)
    wrapper.unmount()
  })

  it('mounts a bounded route window for more than 3,000 files and 256 stack slots', async () => {
    const fileCount = 3_145
    const stackCount = 300
    const plan = analysis()
    plan.files = Array.from({ length: fileCount }, (_, index) => reviewFile({
      id: `file-${index}`, path: `src/file-${index}.ts`, previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
      lineCoverage: { kind: 'complete' }, sectionTree: null,
    }))
    plan.stacks = [reviewStack({ id: 'request-path', title: 'Request path', explanation: '', fileIds: plan.files.map(file => file.id) })]
    plan.fileTree = [{ stackId: 'request-path', tree: { branches: [] } }]
    const manifest: ReviewAnalysisManifest = {
      schemaVersion: plan.schemaVersion, generation: 'test-generation', scope: plan.scope, intent: plan.intent,
      summary: plan.summary, confidence: plan.confidence, orderRuleVersion: plan.orderRuleVersion,
      orderRuleDigest: plan.orderRuleDigest, relationsTruncated: plan.relationsTruncated,
      stackIds: [plan.stacks[0]!.id, ...Array.from({ length: stackCount - 1 }, (_, index) => `stack-${index + 1}`)],
      stackSummaries: [],
      fileIds: plan.files.map(file => file.id),
      fileTreeStackIds: [plan.stacks[0]!.id, ...Array.from({ length: stackCount - 1 }, (_, index) => `stack-${index + 1}`)],
      pendingStackIds: [], complete: true,
    }
    expect(plan.files.length).toBeGreaterThan(3_000)
    expect(manifest.stackIds.length).toBeGreaterThan(256)
    const wrapper = mount(GcReviewAnalysisPanel, { props: { analysis: plan, manifest, density: '10x', selectedStackId: 'request-path' } })
    const mountedFiles = wrapper.findAll('[data-review-analysis-file]')
    const mountedStacks = wrapper.findAll('[data-review-stack]')
    expect(mountedFiles.length).toBeGreaterThan(0)
    expect(mountedFiles.length).toBeLessThan(plan.files.length)
    expect(mountedStacks.length).toBeGreaterThan(0)
    expect(mountedStacks.length).toBeLessThan(manifest.stackIds.length)
    expect(wrapper.get('.review-analysis-files').attributes('style')).toContain(`max-height: min(${REVIEW_ROUTE_FILE_LIST_MAX_HEIGHT_PX}px, ${REVIEW_VIRTUAL_LIST_MAX_VIEWPORT_HEIGHT})`)
    expect(wrapper.get('.review-stack-list').attributes('style')).toContain(`max-height: min(${REVIEW_STACK_LIST_MAX_HEIGHT_PX}px, ${REVIEW_VIRTUAL_LIST_MAX_VIEWPORT_HEIGHT})`)
    await wrapper.get('[data-review-stack="stack-1"]').trigger('click')
    expect(wrapper.emitted('requestOrdinal')?.[0]).toEqual([1])
  })

  it('orders a deep file tree without exhausting the call stack', () => {
    const fileCount = 12_000
    const plan = analysis()
    plan.files = Array.from({ length: fileCount }, (_, index) => reviewFile({
      id: `file-${index}`, path: `src/file-${index}.ts`, previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
      lineCoverage: { kind: 'complete' }, sectionTree: null,
    }))
    plan.stacks = [reviewStack({
      id: 'request-path', title: 'Request path', explanation: '',
      fileIds: plan.files.map(file => file.id),
    })]
    plan.fileTree = [{ stackId: 'request-path', tree: { branches: Array.from({ length: fileCount - 1 }, (_, index) => ({
      parentId: `file-${index}`, childId: `file-${index + 1}`, order: 0, explanation: '',
    })) } }]
    expect(plan.files.length).toBeGreaterThan(10_000)
    const wrapper = mount(GcReviewAnalysisPanel, { props: { analysis: plan, density: '10x' } })
    expect(wrapper.get('.review-analysis-virtual-route').attributes('style'))
      .toContain(`height: ${fileCount * REVIEW_ROUTE_FILE_ROW_HEIGHT_PX}px`)
  })

  it('keeps every viewport row positioned on a fixed grid with long transitions and sections', async () => {
    const rowCount = 120
    const rowHeight = REVIEW_ROUTE_FILE_ROW_HEIGHT_PX
    const first = analysis().files[0]!
    const plan = analysis()
    plan.files = [first, ...Array.from({ length: rowCount - 1 }, (_, index) => reviewFile({
      id: `file-${index}`, path: `src/file-${index}.ts`, previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Long explanation '.repeat(12),
      lineCoverage: { kind: 'complete' }, sectionTree: null,
    }))]
    plan.stacks = [reviewStack({ id: 'request-path', title: 'Request path', explanation: '', fileIds: plan.files.map(file => file.id) })]
    plan.fileTree = [{ stackId: 'request-path', tree: { branches: plan.files.slice(1).map((file, order) => ({
      parentId: first.id, childId: file.id, order, explanation: 'Long transition '.repeat(12),
    })) } }]
    expect(plan.files.length).toBeGreaterThan(100)
    const wrapper = mount(GcReviewAnalysisPanel, { props: { analysis: plan, density: '10x' } })
    const viewport = wrapper.get('.review-analysis-files').element as HTMLElement
    Object.defineProperty(viewport, 'clientHeight', { value: rowHeight * 4 })
    viewport.scrollTop = rowHeight * 110
    await wrapper.get('.review-analysis-files').trigger('scroll')
    expect(wrapper.get('.review-analysis-virtual-route').attributes('style')).toContain(`height: ${rowCount * rowHeight}px`)
    for (let ordinal = 110; ordinal < 114; ordinal += 1) {
      const row = wrapper.get(`[data-route-ordinal="${ordinal}"]`)
      expect(row.attributes('style')).toContain(`top: ${ordinal * rowHeight}px`)
      expect(row.attributes('style')).toContain(`height: ${rowHeight}px`)
      expect(row.find('[data-review-analysis-file]').exists()).toBe(true)
    }
    expect(wrapper.get('[data-route-ordinal="110"] [data-review-file-transition]').text()).toContain('Long transition')
  })

  it('renders an expanded large-route file outside the fixed-height window', async () => {
    const rowCount = 120
    const rowHeight = REVIEW_ROUTE_FILE_ROW_HEIGHT_PX
    const plan = analysis()
    const first = plan.files[0]!
    plan.files = [first, ...Array.from({ length: rowCount - 1 }, (_, index) => reviewFile({
      id: `file-${index}`, path: `src/file-${index}.ts`, previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
      lineCoverage: { kind: 'complete' }, sectionTree: null,
    }))]
    plan.stacks = [reviewStack({ id: 'request-path', title: 'Request path', explanation: '', fileIds: plan.files.map(file => file.id) })]
    plan.fileTree = [{ stackId: 'request-path', tree: { branches: [] } }]
    expect(plan.files.length).toBeGreaterThan(100)
    expect(first.sectionTree?.sections).toHaveLength(2)
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: plan, density: '10x',
      expandedNodeKeysByStackId: expandedNodeKeysByStackId([{ kind: 'file', fileId: first.id }], plan),
    } })
    expect(wrapper.find('[data-route-ordinal="0"] .review-analysis-sections').exists()).toBe(false)
    expect(wrapper.get('.review-analysis-expanded-file').findAll('.review-analysis-section')).toHaveLength(2)
    const viewport = wrapper.get('.review-analysis-files').element as HTMLElement
    Object.defineProperty(viewport, 'clientHeight', { value: rowHeight * 4 })
    viewport.scrollTop = rowHeight * 110
    await wrapper.get('.review-analysis-files').trigger('scroll')
    expect(wrapper.find('[data-route-ordinal="0"]').exists()).toBe(false)
    expect(wrapper.get('.review-analysis-expanded-file').findAll('.review-analysis-section')).toHaveLength(2)
    expect(wrapper.get('[data-route-ordinal="110"]').attributes('style')).toContain(`height: ${rowHeight}px`)
  })

  it('keeps another expanded file in the large-route detail when the active file collapses', async () => {
    const fileCount = REVIEW_ROUTE_FILE_WINDOW_THRESHOLD + 1
    const plan = analysis()
    plan.files = Array.from({ length: fileCount }, (_, index) => reviewFile({
      id: `file-${index}`, path: `src/file-${index}.ts`, previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
      lineCoverage: { kind: 'complete' }, sectionTree: null,
    }))
    plan.stacks = [reviewStack({ id: 'request-path', title: 'Request path', explanation: '', fileIds: plan.files.map(file => file.id) })]
    plan.fileTree = [{ stackId: 'request-path', tree: { branches: [] } }]
    const first = plan.files[0]
    const last = plan.files[fileCount - 1]
    if (first === undefined || last === undefined) throw new Error('large-route fixture is missing files')
    const keys = reactive(expandedNodeKeysByStackId([
      { kind: 'file', fileId: first.id }, { kind: 'file', fileId: last.id },
    ], plan))
    const wrapper = mount(GcReviewAnalysisPanel, { props: { analysis: plan, density: '10x', expandedNodeKeysByStackId: keys } })
    const detail = () => wrapper.get('.review-analysis-expanded-file-header').text()
    expect(plan.files.length).toBeGreaterThan(REVIEW_ROUTE_FILE_WINDOW_THRESHOLD)
    expect(keys.get('request-path')?.size).toBe(2)
    expect(detail()).toContain(first.path)

    keys.get('request-path')?.delete(expansionNodeKey({ kind: 'file', fileId: first.id }))
    await nextTick()
    expect(detail()).toContain(last.path)

    keys.get('request-path')?.add(expansionNodeKey({ kind: 'file', fileId: first.id }))
    await nextTick()
    expect(keys.get('request-path')?.size).toBe(2)
    await wrapper.get('.review-analysis-expanded-file-header button').trigger('click')
    expect(wrapper.emitted('setNodeExpanded')?.at(-1)?.[0]).toEqual({
      scope: plan.scope, nodeId: { kind: 'file', fileId: last.id }, expanded: false,
    })
    expect(detail()).toContain(first.path)
  })

  it('keeps failed stack pages free of inline recovery', async () => {
    const plan = analysis()
    const manifest: ReviewAnalysisManifest = {
      schemaVersion: plan.schemaVersion, generation: 'test-generation', scope: plan.scope, intent: plan.intent,
      summary: plan.summary, confidence: plan.confidence, orderRuleVersion: plan.orderRuleVersion,
      orderRuleDigest: plan.orderRuleDigest, relationsTruncated: plan.relationsTruncated,
      stackIds: ['request-path', 'missing-stack'], fileIds: plan.files.map(file => file.id),
      stackSummaries: [],
      fileTreeStackIds: ['request-path', 'missing-stack'],
      pendingStackIds: [], complete: true,
    }
    expect(manifest.stackIds).toHaveLength(2)
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: plan, manifest, density: '10x', selectedStackId: 'missing-stack',
      pageErrors: { 1: 'The saved page is missing.' }, pageRecoveries: { 1: 'reanalyze' },
    } })
    expect(wrapper.find('.review-analysis-files [role="status"]').exists()).toBe(false)
    const failedRow = wrapper.get('[data-review-stack="missing-stack"]')
    expect(failedRow.attributes('disabled')).toBeDefined()
    await failedRow.trigger('click')
    expect(wrapper.text()).not.toContain('The saved page is missing.')
    expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.retry)
    expect(wrapper.emitted('requestOrdinal')).toBeUndefined()
    await wrapper.setProps({ pageErrors: { 1: 'Network unavailable.' }, pageRecoveries: { 1: 'retry' } })
    expect(wrapper.get('[data-review-stack="missing-stack"]').attributes('disabled')).toBeDefined()
    expect(wrapper.find('.review-analysis-files [role="status"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Network unavailable.')
    expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.retry)
  })
  it('disables density selection while preferences load', async () => {
    const wrapper = mount(GcReviewAnalysisPanel, { props: { analysis: analysis(), density: '1x', densityBusy: true } })
    const controls = wrapper.findAll(`[aria-label="${REVIEW_ANALYSIS_COPY.density}"] button`)
    expect(controls.every((control) => control.attributes('disabled') !== undefined)).toBe(true)
    await densityButton(wrapper, '10x').trigger('click')
    expect(wrapper.emitted('setDensity')).toBeUndefined()
  })

  it.each(densityCases)('uses the frozen density request for %s to %s', async (current, selected) => {
    const wrapper = panel(current)
    await densityButton(wrapper, selected).trigger('click')
    if (current === selected) expect(wrapper.emitted('setDensity')).toBeUndefined()
    else expect(wrapper.emitted('setDensity')?.[0]).toEqual([{ providerAccountId: 'account-1', density: selected }])
  })

  it('offers one control per declared density', () => {
    const controls = panel().findAll(`[aria-label="${REVIEW_ANALYSIS_COPY.density}"] button`)
    expect(REVIEW_DENSITY_OPTIONS.length).toBeGreaterThanOrEqual(3)
    expect(controls).toHaveLength(REVIEW_DENSITY_OPTIONS.length)
  })

  it('selects a stack', async () => {
    const wrapper = panel()
    await wrapper.get('[data-review-stack="request-path"]').trigger('click')
    expect(wrapper.emitted('selectStack')?.[0]?.[0]).toEqual(analysis().stacks[0])
  })

  it('emits exact expansion and anchor DTOs without offering anchors for unavailable evidence', async () => {
    const wrapper = panel('10x', [{ kind: 'file', fileId: 'runtime' }, { kind: 'section', fileId: 'runtime', sectionId: 'handler' }])
    expect(wrapper.get('[data-review-analysis-file="assets/logo.png"]').attributes('style')).toContain('margin-left: 12px')
    expect(wrapper.get('[data-review-file-transition="asset"]').text()).toBe('Inspect the asset after the request path.')
    expect(wrapper.get('[data-review-section-transition="validation"]').text()).toBe('Review validation after the request handler.')
    expect(wrapper.text().indexOf('Inspect the asset after the request path.')).toBeLessThan(wrapper.text().indexOf('assets/logo.png'))
    expect(wrapper.text().indexOf('Review validation after the request handler.')).toBeLessThan(wrapper.text().indexOf('Validation'))
    await wrapper.get('[aria-label="Go to lines 14 through 16"]').trigger('click')
    expect(wrapper.emitted('selectAnchor')?.[0]?.[0]).toEqual(analysis().files[0]?.sectionTree?.sections[0]?.changedLineRanges[0])
    await wrapper.get('[aria-label="Collapse src/request.ts"]').trigger('click')
    expect(wrapper.emitted('setNodeExpanded')?.[0]?.[0]).toEqual({ scope: analysis().scope, nodeId: { kind: 'file', fileId: 'runtime' }, expanded: false })
    await wrapper.get('[aria-label="Collapse Request handler"]').trigger('click')
    expect(wrapper.emitted('setNodeExpanded')?.[1]?.[0]).toEqual({ scope: analysis().scope, nodeId: { kind: 'section', fileId: 'runtime', sectionId: 'handler' }, expanded: false })
    expect(wrapper.get('[data-review-analysis-file="assets/logo.png"]').text()).toContain('Line evidence is unavailable for this file.')
    expect(wrapper.find('[data-review-analysis-file="assets/logo.png"] [aria-label^="Go to line"]').exists()).toBe(false)
  })

  it('states no-textual-change evidence without a section tree or anchor controls', () => {
    const wrapper = mount(GcReviewAnalysisPanel, { props: { analysis: noTextualChangesAnalysis(), density: '10x' } })
    const asset = wrapper.get('[data-review-analysis-file="assets/logo.png"]')
    expect(asset.text()).toContain('This file has no textual changes to inspect. This change only renames the file.')
    expect(asset.find('[aria-label^="Go to line"]').exists()).toBe(false)
    expect(asset.find('.review-analysis-sections').exists()).toBe(false)
  })

  it('folds a skim file without a primary neighbor and unfolds every node behind the card', async () => {
    const plan = disconnectedAnalysis()
    const foldable = plan.files.filter((file) => file.reviewPriority === 'skim')
    expect(foldable).toHaveLength(1)
    const wrapper = panel('1x', [], plan)
    expect(wrapper.find('[data-review-analysis-file="assets/logo.png"]').exists()).toBe(false)
    const card = wrapper.get('[data-review-fold="request-path:request-path"]')
    expect(card.get('.review-fold-summary').text()).toBe(REVIEW_ANALYSIS_COPY.foldCardSummary(0, 0))
    await card.trigger('click')
    const batches = (wrapper.emitted('setNodesExpanded') ?? []) as [SetReviewNodesExpandedRequest][]
    expect(batches.length).toBeGreaterThan(0)
    expect(batches).toHaveLength(1)
    const batch = batches[0]?.[0]
    expect(batch?.nodeIds.length).toBeGreaterThan(0)
    expect(batch).toEqual({ scope: analysis().scope,
      nodeIds: foldable.map((file) => ({ kind: 'file', fileId: file.id })), expanded: true })
    await wrapper.setProps({ expandedNodeKeysByStackId: expandedNodeKeysByStackId(
      foldable.map((file) => ({ kind: 'file' as const, fileId: file.id })),
      plan,
    ) })
    expect(wrapper.find('[data-review-analysis-file="assets/logo.png"]').exists()).toBe(true)
    expect(wrapper.find('[data-review-fold]').exists()).toBe(false)
  })

  it('splits a large fold group into bounded expansion requests', async () => {
    const plan = analysis()
    const fileCount = REVIEW_NODE_EXPANSION_BATCH_LIMIT + 1
    plan.files = Array.from({ length: fileCount }, (_, index) => reviewFile({
      id: `file-${index}`, path: `src/file-${index}.ts`, previousPath: null,
      reviewPriority: 'skim', changeKind: 'runtime', explanation: '',
      lineCoverage: { kind: 'complete' }, sectionTree: null,
    }))
    plan.stacks = [reviewStack({ id: 'request-path', title: 'Request path', explanation: '', fileIds: plan.files.map(file => file.id) })]
    plan.fileTree = []
    const wrapper = panel('1x', [], plan)
    await wrapper.get('[data-review-fold="request-path:request-path"]').trigger('click')

    const batches = (wrapper.emitted('setNodesExpanded') ?? []) as [SetReviewNodesExpandedRequest][]
    expect(batches).toHaveLength(2)
    expect(batches[0]?.[0]?.nodeIds).toHaveLength(REVIEW_NODE_EXPANSION_BATCH_LIMIT)
    expect(batches[1]?.[0]?.nodeIds).toHaveLength(1)
    expect(batches.flatMap(batch => batch[0].nodeIds.map(node => node.fileId))).toEqual(plan.files.map(file => file.id))
  })

  it('keeps a skim file adjacent to a primary node visible at Standard', () => {
    const wrapper = panel('1x')
    expect(wrapper.find('[data-review-analysis-file="assets/logo.png"]').exists()).toBe(true)
    expect(wrapper.find('[data-review-fold]').exists()).toBe(false)
  })

  it('keeps a per-node unfold visible above its density rule', () => {
    const wrapper = panel('1x', [{ kind: 'file', fileId: 'asset' }], disconnectedAnalysis())
    expect(wrapper.find('[data-review-analysis-file="assets/logo.png"]').exists()).toBe(true)
    expect(wrapper.find('[data-review-fold="request-path:request-path"]').exists()).toBe(false)
  })

  it('announces the visible and folded node counts', () => {
    const detailed = panel('10x').get('[aria-live="polite"]').text()
    const balanced = panel('1x').get('[aria-live="polite"]').text()
    expect(detailed).toBe(REVIEW_ANALYSIS_COPY.densityAnnouncement('Everything', 3, 0))
    expect(balanced).toBe(REVIEW_ANALYSIS_COPY.densityAnnouncement('Standard', 3, 0))
    const disconnected = panel('1x', [], disconnectedAnalysis()).get('[aria-live="polite"]').text()
    expect(disconnected).toBe(REVIEW_ANALYSIS_COPY.densityAnnouncement('Standard', 2, 1))
  })

  it('shows only the selected stack', () => {
    const every = mount(GcReviewAnalysisPanel, { props: { analysis: twoStackAnalysis(), density: '10x' } })
    expect(every.findAll('[data-review-analysis-file]')).toHaveLength(2)
    const one = mount(GcReviewAnalysisPanel, { props: { analysis: twoStackAnalysis(), density: '10x', selectedStackId: 'asset-path' } })
    const files = one.findAll('[data-review-analysis-file]')
    expect(files).toHaveLength(1)
    expect(files[0]?.attributes('data-review-analysis-file')).toBe('assets/logo.png')
  })

  it('keeps the empty plan neutral with an Analyze action', async () => {
    const empty = mount(GcReviewAnalysisPanel, { props: { analysis: null, density: '1x' } })
    expect(empty.text()).toContain(REVIEW_ANALYSIS_COPY.noPlanTitle)
    expect(empty.text()).toContain(REVIEW_ANALYSIS_COPY.analyze)
    expect(empty.find('.review-analysis-error').exists()).toBe(false)
    expect(empty.find('[role="alert"]').exists()).toBe(false)
    await empty.get('.review-analysis-actions button').trigger('click')
    expect(empty.emitted('analyze')).toHaveLength(1)
  })

  it('keeps a failed empty plan free of inline error and retry controls', async () => {
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: null, density: '1x', pageErrors: { 0: 'Invalid review data.' },
    } })
    expect(wrapper.text()).not.toContain('Invalid review data.')
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.retry)
    await wrapper.get('.review-analysis-actions button').trigger('click')
    expect(wrapper.emitted('analyze')).toHaveLength(1)
  })

  it('renders no inline repository link when the local clone is unavailable', () => {
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: null, density: '1x', repositoryUnavailable: true,
    } })
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(wrapper.findAll('.review-analysis-empty button')).toHaveLength(0)
    expect(wrapper.find('.review-analysis-actions button').exists()).toBe(false)
  })

  it('keeps retained analysis and Reanalyze visible with a failed page', async () => {
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: twoStackAnalysis(), density: '1x',
    } })
    expect(wrapper.text()).toContain('Start with the request path, then verify the binary asset has no line evidence.')
    await wrapper.setProps({ pageErrors: { 0: 'Link a local repository.' } })
    expect(wrapper.text()).not.toContain('Link a local repository.')
    expect(wrapper.text()).toContain('Start with the request path, then verify the binary asset has no line evidence.')
    expect(wrapper.get('.review-analysis-actions button').text()).toBe(REVIEW_ANALYSIS_COPY.reanalyze)
  })

  it.each(['over-budget preparation', 'inventory refusal'])('keeps retained analysis visible for %s', error => {
    const wrapper = mount(GcReviewAnalysisPanel, { props: {
      analysis: twoStackAnalysis(), density: '1x', pageErrors: { 0: error },
    } })
    expect(wrapper.get('.review-analysis-intent').text()).toContain('Start with the request path')
    expect(wrapper.find('.review-analysis-empty').exists()).toBe(false)
    expect(wrapper.findAll('.review-analysis-actions button')).toHaveLength(1)
    expect(wrapper.text()).not.toContain(error)
    expect(wrapper.emitted('linkRepository')).toBeUndefined()
  })

  it('keeps the normal Reanalyze action beside a loaded plan', () => {
    const labels = panel().findAll('button').map((button) => button.text())
    expect(labels.length).toBeGreaterThan(0)
    expect(labels).toContain(REVIEW_ANALYSIS_COPY.reanalyze)
  })

  it('omits inline analysis progress while preserving available stacks', () => {
    const preparing = mount(GcReviewAnalysisPanel, { props: { analysis: null, density: '1x', analyzing: true } })
    expect(preparing.find('.review-analysis-busy').exists()).toBe(false)
    expect(preparing.text()).not.toContain(REVIEW_ANALYSIS_COPY.analyzing)
    const available = mount(GcReviewAnalysisPanel, { props: {
      analysis: analysis(), density: '1x', analyzing: true,
    } })
    expect(available.find('.review-analysis-stack-name').exists()).toBe(true)
    expect(available.find('.review-analysis-busy').exists()).toBe(false)
  })

})
