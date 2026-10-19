import { createPinia, getActivePinia, setActivePinia } from 'pinia'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import GcSurface from '@/components/atoms/GcSurface.vue'
import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import GcReviewWorkspaceContent from '@/components/organisms/GcReviewWorkspaceContent.vue'
import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import GcReviewDetailPane from '@/components/organisms/GcReviewDetailPane.vue'
import GcReviewWorkspaceView from '@/components/views/GcReviewWorkspaceView.vue'
import { REVIEW_DIFF_COPY, REVIEW_OPEN_HUNK_LIMIT, reviewOpenHunkCount } from '@/constants/reviewDiff'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { REVIEW_ANALYSIS_COPY, REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS, REVIEW_CAPTURE_REFUSAL_FIELDS, REVIEW_CAPTURE_REFUSAL_KIND, REVIEW_CONSTELLATION_COPY, REVIEW_RECOVERY_COPY, REVIEW_REPOSITORY_PHASE_COPY } from '@/constants/reviewAnalysis'
import { REVIEW_SHORTCUT_KEYS } from '@/constants/reviewShortcuts'
import { PREVIEW_COPY } from '@/constants/preview'
import { useProvidersStore } from '@/stores/providers'
import { REVIEW_REPOSITORY_LINK_COPY, REVIEW_REPOSITORY_UNAVAILABLE } from '@/constants/reviewRepository'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useStackReviewStore } from '@/stores/stackReview'
import { reviewAnalysisFailureMessageKey, useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { usePreviewStore } from '@/stores/preview'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useWorkspaceStore } from '@/stores/workspace'
import { useShellStore } from '@/stores/shell'
import { reviewAnalysis } from '@/tests/support/reviewAnalysisFixtures'
import type {
  DiffFile, ProviderAccountView, ProviderChangeRequest, ProviderRepository, ProviderReviewDetail,
  ReviewAnalysis, ReviewAnalysisManifest, ReviewAnalysisPage, ReviewPriority,
} from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  resolveReviewTabRepository: vi.fn(),
  resolveReviewPullRequestId: vi.fn(),
  openRepository: vi.fn(),
  resolveRepositoryProviderLink: vi.fn(),
  linkReviewTabRepository: vi.fn(),
  listStacksForRepository: vi.fn(),
  getProviderReview: vi.fn(),
  loadProviderReviewPage: vi.fn(),
  submitProviderReview: vi.fn(),
  syncPullRequests: vi.fn(),
  analyzePullRequest: vi.fn(),
  getReviewAnalysisManifest: vi.fn(),
  getReviewPrecomputeProgress: vi.fn(),
  getReviewAnalysisPage: vi.fn(),
  getReviewDensity: vi.fn(),
  getReviewNodeExpansions: vi.fn(),
  getReviewFileDiff: vi.fn(),
  issueJobSequence: vi.fn(),
  listReviewMarks: vi.fn(),
  setReviewMark: vi.fn(),
  clearReviewMark: vi.fn(),
  resolvePreviewIdentity: vi.fn(),
  getPreviewConfiguration: vi.fn(),
  getPreviewSession: vi.fn(),
  startPreview: vi.fn(),
  stopPreview: vi.fn(),
}))
vi.mock('@tauri-apps/api/core', () => ({ Channel: class { onmessage = vi.fn() }, isTauri: () => false }))
enableAutoUnmount(afterEach)
const fixtureAnalysis = vi.hoisted(() => vi.fn())

vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))

const HEAD = 'a'.repeat(40)
const ZERO_PROGRESS_FILE_COUNT = 2122
const TEST_FILE_SCROLL_PX = 48
const account: ProviderAccountView = { connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' }
const repository: ProviderRepository = { connectionId: account.connectionId, remoteId: '42', fullPath: 'group/project', webUrl: 'https://github.com/group/project', canWrite: true }

function request(): ProviderChangeRequest {
  return { id: '7', number: 7, title: 'Review 7', body: 'Description', state: 'open', draft: false, author: 'author',
    sourceBranch: 'topic', targetBranch: 'main', headOid: HEAD, baseOid: null, fromFork: false,
    webUrl: 'https://github.com/group/project/pull/7', updatedAt: '2026-09-06T12:00:00Z', changedFiles: null }
}
function review(): ProviderReviewDetail {
  return { request: request(), files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null },
    checks: { items: [], nextCursor: null, diagnostics: [] }, statuses: { items: [], nextCursor: null, diagnostics: [] }, actions: ['comment', 'approve', 'requestChanges'], diagnostics: [] }
}

const baseOid = 'b'.repeat(40)
const digest = 'c'.repeat(64)
let reviewPages: ReviewAnalysisPage[] = []

function range(filePath: string, lineStart: number, lineEnd: number) {
  return { filePath, side: 'new' as const, lineStart, lineEnd, baseOid, headOid: HEAD, contextHash: digest, targetHash: digest }
}

function analysis(): ReviewAnalysis {
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: account.providerAccountId, providerRepositoryId: repository.remoteId, pullRequestId: '7', baseOid, headOid: HEAD },
    intent: 'Confirm the request path before its documentation.',
    summary: 'Runtime first, then the guide, then the bundle.',
    confidence: 0.8,
    stacks: [{ id: 'request-path', title: 'Request path', explanation: 'Runtime first.', fileIds: ['runtime', 'guide', 'bundle'] }],
    files: [
      { id: 'runtime', path: 'src/request.ts', previousPath: null, reviewPriority: 'primary', changeKind: 'runtime',
        explanation: 'The request flow changes here.', lineCoverage: { kind: 'complete' },
        sectionTree: { sections: [{ id: 'handler', title: 'Request handler', reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Check the changed branch.', changedLineRanges: [range('src/request.ts', 14, 16)] }], branches: [] } },
      { id: 'guide', path: 'docs/request.md', previousPath: 'docs/legacy.md', reviewPriority: 'secondary', changeKind: 'docs',
        explanation: 'The guide follows the runtime change.', lineCoverage: { kind: 'complete' },
        sectionTree: { sections: [{ id: 'guide-body', title: 'Guide', reviewPriority: 'secondary', changeKind: 'docs', explanation: 'Confirm the guide matches.', changedLineRanges: [range('docs/request.md', 3, 8)] }], branches: [] } },
      { id: 'bundle', path: 'dist/request.js', previousPath: null, reviewPriority: 'skim', changeKind: 'generated',
        explanation: 'The bundle is regenerated.', lineCoverage: { kind: 'complete' },
        sectionTree: { sections: [{ id: 'output', title: 'Output', reviewPriority: 'skim', changeKind: 'generated', explanation: 'Regenerated output.', changedLineRanges: [range('dist/request.js', 1, 40)] }], branches: [] } },
    ],
    fileTree: [{ stackId: 'request-path', tree: { branches: [] } }],
  })
}

function routedAnalysis(): ReviewAnalysis {
  const plan = analysis()
  const first = plan.stacks[0]
  if (first === undefined) throw new Error('Analysis fixture declares no stack')
  return {
    ...plan,
    stacks: [
      { ...first, id: 'runtime-path', title: 'Runtime path', explanation: 'Runtime first.', fileIds: ['runtime'] },
      { ...first, id: 'documentation', title: 'Documentation', explanation: 'The guide follows.', fileIds: ['guide', 'bundle'] },
    ],
    fileTree: [
      { stackId: 'runtime-path', tree: { branches: [] } },
      { stackId: 'documentation', tree: { branches: [] } },
    ],
  }
}

function reviewWithFiles(plan: ReviewAnalysis): ProviderReviewDetail {
  const detail = review()
  detail.files.items = plan.files.map(file => ({ path: file.path, previousPath: file.previousPath,
    kind: 'modified', additions: 1, deletions: 0, binary: false, patch: null }))
  return detail
}

function openReviewWorkspace(): string {
  return useWorkspaceStore().openReviewTab(
    { connectionId: account.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, number: 7 },
    '#7 Review 7',
  )
}

function paged(plan: ReviewAnalysis): ReviewAnalysisManifest {
  reviewPages = plan.stacks.map((stack, ordinal) => ({
    generation: 'test-generation', ordinal, nextOrdinal: ordinal + 1 < plan.stacks.length ? ordinal + 1 : null,
    stack, files: plan.files.filter(file => stack.fileIds.includes(file.id)),
    fileTree: plan.fileTree.find(tree => tree.stackId === stack.id) ?? { stackId: stack.id, tree: { branches: [] } },
    relations: plan.relations.filter(relation => stack.fileIds.includes(relation.fromNodeId.fileId)),
  }))
  return {
    schemaVersion: plan.schemaVersion, generation: 'test-generation', scope: plan.scope, intent: plan.intent, summary: plan.summary,
    confidence: plan.confidence, orderRuleVersion: plan.orderRuleVersion,
    orderRuleDigest: plan.orderRuleDigest, relationsTruncated: plan.relationsTruncated,
    stackIds: plan.stacks.map(stack => stack.id), fileIds: plan.files.map(file => file.id),
    stackSummaries: plan.stacks.map(stack => ({ id: stack.id, title: stack.title, fileCount: stack.fileIds.length })),
    fileTreeStackIds: plan.stacks.map(stack => stack.id),
    pendingStackIds: [], complete: true,
  }
}

beforeEach(() => {
  setActivePinia(createPinia())
  vi.resetAllMocks()
  let sequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence }))
  useProvidersStore().accounts = [account]
  fixtureAnalysis.mockReset()
  commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'local', repoPath: '/repo' } })
  commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pull-request-7' })
  commands.getProviderReview.mockResolvedValue({ status: 'ok', data: review() })
  fixtureAnalysis.mockResolvedValue({ status: 'ok', data: null })
  reviewPages = []
  commands.getReviewAnalysisManifest.mockImplementation(async (...args) => {
    const result = await fixtureAnalysis(...args)
    if (result.status !== 'ok' || result.data === null) return result
    return { status: 'ok', data: paged(result.data as ReviewAnalysis) }
  })
  commands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => ({ status: 'ok', data: reviewPages[ordinal] }))
  commands.getReviewPrecomputeProgress.mockResolvedValue({ status: 'ok', data: null })
  commands.getReviewDensity.mockResolvedValue({ status: 'ok', data: '1x' })
  commands.getReviewPrecomputeProgress.mockResolvedValue({ status: 'ok', data: null })
  commands.getReviewNodeExpansions.mockResolvedValue({ status: 'ok', data: [] })
  commands.listReviewMarks.mockResolvedValue({ status: 'ok', data: { current: [], olderHead: [] } })
  commands.resolvePreviewIdentity.mockResolvedValue({ status: 'ok', data: { kind: 'unavailable', value: 'configuration' } })
})

function mountWorkspace() {
  const pinia = getActivePinia()
  if (!pinia) throw new Error('Pinia fixture missing')
  return mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
}

async function openRepositoryPickerFromMessage(): Promise<void> {
  const entries = useMessagesStore().items.filter(item => item.action?.label === REVIEW_ANALYSIS_COPY.linkLocalRepository)
  expect(entries).toHaveLength(1)
  await useMessagesStore().act(entries[0]!.id)
}

function syncFailureEntry() {
  const store = useReviewAnalysisStore()
  const current = store.activeReview
  if (current === null) throw new Error('Review fixture missing')
  store.active.failures[JSON.stringify(['analysis', null])] = {
    message: 'Review sync required', details: 'Review sync required', code: 'store',
    recovery: 'syncAndRetry', repositoryRefusal: null, repositoryUnavailable: false,
  }
  // see NGG-1964
  store.publishToastFailure({ kind: 'failure', review: current, headOid: store.activeHeadOid,
    retry: () => store.retryTrackedAnalysis(current, store.activeHeadOid) })
  const entries = useMessagesStore().items.filter(item => item.failure?.kind === 'review-analysis')
  expect(entries).toHaveLength(1)
  expect(entries[0]?.action?.label).toBe(REVIEW_RECOVERY_COPY.syncAndRetry)
  return entries[0]!
}

function shortcutKey(id: keyof typeof REVIEW_SHORTCUT_KEYS): string {
  const key = REVIEW_SHORTCUT_KEYS[id][0]
  if (key === undefined) throw new Error(`Shortcut ${id} declares no key`)
  return key
}

function press(key: string): void {
  window.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }))
}

async function mountConstellationWorkspace() {
  fixtureAnalysis.mockResolvedValue({ status: 'ok', data: analysis() })
  openReviewWorkspace()
  const wrapper = mountWorkspace()
  await flushPromises()
  await wrapper.get('[data-review-mode="constellation"]').trigger('click')
  await flushPromises()
  return wrapper
}

describe('GcReviewWorkspaceView', () => {
  it('loads one plan after the review detail supplies its head', async () => {
    const plan = analysis()
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: plan })
    let finishReview!: (value: { status: 'ok'; data: ProviderReviewDetail }) => void
    commands.getProviderReview.mockReturnValue(new Promise(resolve => { finishReview = resolve }))
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    expect(commands.getReviewAnalysisManifest).not.toHaveBeenCalled()
    expect(commands.analyzePullRequest).not.toHaveBeenCalled()

    finishReview({ status: 'ok', data: review() })
    await flushPromises()
    expect(commands.getReviewAnalysisManifest).toHaveBeenCalledTimes(1)
    expect(commands.analyzePullRequest).not.toHaveBeenCalled()
    expect(useReviewAnalysisStore().active.analysis?.scope.headOid).toBe(HEAD)
    wrapper.unmount()
  })

  it('opens a Constellation file in Files changed at its selected hunk', async () => {
    const plan = analysis()
    expect(plan.files.length).toBeGreaterThan(0)
    const detail = reviewWithFiles(plan)
    detail.request.baseOid = baseOid
    const runtime = detail.files.items.find(file => file.path === 'src/request.ts')
    if (runtime === undefined) throw new Error('Runtime file missing from review fixture')
    runtime.patch = '@@ -1,1 +1,1 @@\n-old\n+first\n@@ -13,1 +14,1 @@\n-old\n+target\n'
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: detail })
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: plan })
    const id = openReviewWorkspace()
    const pinia = getActivePinia()
    if (pinia === undefined) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { attachTo: document.body, global: { plugins: [pinia] } })
    await flushPromises()
    await wrapper.get('[data-review-mode="constellation"]').trigger('click')
    await flushPromises()
    const anchor = range('src/request.ts', 14, 16)
    wrapper.getComponent(GcReviewConstellation).vm.$emit('openFullDiff', { path: anchor.filePath, anchor })
    await flushPromises()
    const record = useReviewTabsStore().records[id]
    expect(record?.section).toBe('files')
    expect(record?.selectedPath).toBe(anchor.filePath)
    expect(wrapper.getComponent(GcProviderReview).props('selectedAnchor')).toEqual(anchor)
    expect(wrapper.getComponent(GcProviderReview).props('stackScope')).toBeNull()
    expect(wrapper.find('[data-review-mode="files"][aria-selected="true"]').exists()).toBe(true)
    const summaries = wrapper.findAll('.diff-hunk-summary')
    expect(summaries.length).toBeGreaterThan(0)
    expect(summaries).toHaveLength(2)
    expect(document.activeElement).toBe(summaries[1]?.element)
  })

  it('shows keychain approval as a waiting background job', async () => {
    fixtureAnalysis.mockResolvedValue({ status: 'error', error: {
      code: CREDENTIAL_STORE_PENDING_CODE, message: CREDENTIAL_STORE_COPY.unavailable,
    } })
    const id = openReviewWorkspace()
    useReviewTabsStore().records[id]!.detail = review()
    const wrapper = mountWorkspace()
    await vi.waitFor(() => expect(useBackgroundTasksStore().queued.some(task =>
      task.kind === 'credential-approval')).toBe(true))
    expect(wrapper.find('[data-ui="review.credential-store-unavailable"]').exists()).toBe(false)
    expect(useMessagesStore().items.filter(item => item.failure?.code === CREDENTIAL_STORE_PENDING_CODE)).toHaveLength(0)
    expect(useBackgroundTasksStore().tasks.some(task => task.kind === 'review-analysis')).toBe(false)
  })
  it('opens preview explicitly without starting execution or changing file selection', async () => {
    const id = openReviewWorkspace()
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { attachTo: document.body, global: { plugins: [pinia] } })
    await flushPromises()
    const record = useReviewTabsStore().records[id]
    if (record === undefined) throw new Error('Review fixture did not load')
    record.selectedPath = 'src/request.ts'
    const trigger = wrapper.get('[data-ui="preview.action"]')
    const button = trigger.element as HTMLButtonElement
    button.focus()
    await trigger.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="preview.panel"]').exists()).toBe(true)
    expect(record.selectedPath).toBe('src/request.ts')
    expect(commands.startPreview).not.toHaveBeenCalled()
    await wrapper.get('[data-ui="preview.panel"] button[aria-label="Close preview"]').trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="preview.panel"]').exists()).toBe(false)
    expect(document.activeElement).toBe(trigger.element)
  })

  it('keeps comparison retry available when switching review tabs cannot stop a guest', async () => {
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    await wrapper.get('[data-ui="preview.action"]').trigger('click')
    await flushPromises()

    const preview = usePreviewStore()
    const headId = `${id}:preview:after:${HEAD}`
    const head = preview.records[headId]
    if (head === undefined) throw new Error('Preview fixture did not open')
    head.starting = true
    const stop = vi.spyOn(preview, 'stop').mockResolvedValueOnce(false).mockResolvedValueOnce(true)
    const comparison = wrapper.get('[data-ui="preview.comparison"]')

    useWorkspaceStore().openReviewTab(
      { connectionId: account.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, number: 8 },
      '#8 Review 8',
    )
    await flushPromises()

    expect(stop).toHaveBeenCalledWith(headId)
    expect(wrapper.get('[data-ui="preview.comparison"]').element).toBe(comparison.element)
    expect(useMessagesStore().items.some(item => item.text === PREVIEW_COPY.stopRequired)).toBe(true)
    expect(wrapper.find('[data-ui="preview.stop-required"]').exists()).toBe(false)

    const stopFailure = useMessagesStore().items.find(item => item.text === PREVIEW_COPY.stopRequired)
    expect(stopFailure?.action).toBeDefined()
    await stopFailure?.action?.run()
    await flushPromises()

    expect(stop).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-ui="preview.comparison"]').exists()).toBe(false)
  })

  it('warns when the open comparison no longer matches the live PR revisions', async () => {
    const initial = review()
    initial.request.baseOid = baseOid
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: initial })
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    await wrapper.get('[data-ui="preview.action"]').trigger('click')
    await flushPromises()

    const record = useReviewTabsStore().records[id]
    if (record?.detail === null || record === undefined) throw new Error('Review fixture did not load')
    const nextBase = 'e'.repeat(40)
    const nextHead = 'd'.repeat(40)
    record.detail = { ...record.detail, request: { ...record.detail.request,
      baseOid: nextBase, headOid: nextHead } }
    await flushPromises()

    expect(useMessagesStore().items.some(item => item.text === PREVIEW_COPY.stalePair)).toBe(true)
    expect(wrapper.find('[data-ui="preview.stale-pair"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="preview.refresh-pair"]').exists()).toBe(true)
    await wrapper.get('[data-ui="preview.refresh-pair"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-ui="preview.stale-pair"]').exists()).toBe(false)
    expect(commands.resolvePreviewIdentity).toHaveBeenCalledWith('/repo', 'pull-request-7', nextBase)
    expect(commands.resolvePreviewIdentity).toHaveBeenCalledWith('/repo', 'pull-request-7', nextHead)
  })

  it('reconciles pending drafts when the provider head moves and shows orphaned locations', async () => {
    const initial = review()
    initial.request.baseOid = baseOid
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: initial })
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    const drafts = useReviewDraftsStore()
    const reconcile = vi.spyOn(drafts, 'reconcileOnHeadMove').mockResolvedValue(true)
    const nextHead = 'd'.repeat(40)
    const record = useReviewTabsStore().records[id]
    if (record?.detail === null || record === undefined) throw new Error('Review fixture did not load')
    record.detail = { ...record.detail, request: { ...record.detail.request, headOid: nextHead } }
    await flushPromises()
    expect(reconcile).toHaveBeenCalledWith(id, baseOid, nextHead)
    drafts.orphanedAnchors[id] = ['comment-1']
    if (drafts.records[id] !== undefined) drafts.records[id].draft = {
      id: 'draft-1', pullRequestId: 'pull-request-7', localRepositoryId: 'local', worktreeId: null,
      baseOid, headOid: nextHead, state: 'drafting', verdict: 'pending', body: '', updatedAt: 0,
      comments: [{ id: 'comment-1', reviewDraftId: 'draft-1', path: 'src/review.ts', side: 'new',
        lineStart: 1, lineEnd: 1, contextHash: 'hash', body: 'pending', anchorHeadOid: HEAD,
        anchorState: 'stale', updatedAt: 0 }],
    }
    await flushPromises()
    expect(drafts.orphanedAnchors[id]).toContain('comment-1')
    expect(wrapper.find('[data-ui="review-draft.orphaned"]').exists()).toBe(false)
    wrapper.unmount()
  })
  it('toasts a lost review progress channel once without inline error text', async () => {
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    vi.useFakeTimers()
    try {
      commands.getReviewAnalysisManifest.mockImplementation(() => new Promise(() => {}))
      const store = useReviewAnalysisStore()
      const loading = store.load(useReviewTabsStore().records[id].context, HEAD, true)
      expect(store.active.phase).toBe('resolving')
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await loading
      await wrapper.vm.$nextTick()
      expect(store.active.loading).toBe(false)
      expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.connectionFailed)
      const toasts = useToastStore().items
      expect(toasts).toHaveLength(1)
      const [toast] = toasts
      expect(toast).toMatchObject({
        kind: 'error',
        message: REVIEW_ANALYSIS_COPY.connectionFailed,
      })
      expect(toast?.details).toBe(REVIEW_ANALYSIS_COPY.progressLost)
      expect(wrapper.find('.review-analysis-panel').exists()).toBe(true)
      expect(wrapper.find('.review-analysis-error').exists()).toBe(false)
      expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.progressLost)
      expect(wrapper.text()).not.toContain(REVIEW_ANALYSIS_COPY.connectionFailed)
    } finally {
      vi.useRealTimers()
      wrapper.unmount()
    }
  })

  it('renders an already-open PR from cached detail without an inline loading state', async () => {
    const id = openReviewWorkspace()
    const reviews = useReviewTabsStore()
    const detail = reviewWithFiles(analysis())
    const cached = { ...detail, request: { ...detail.request, changedFiles: 3145 } }
    reviews.records[id]!.detail = cached
    reviews.records[id]!.filesTruncated = 145
    reviews.records[id]!.selectedPath = 'docs/request.md'
    useProvidersStore().accounts = []
    useProvidersStore().accountsLoading = true
    const wrapper = mountWorkspace()
    await flushPromises()

    expect(wrapper.text()).toContain('Review 7')
    expect(wrapper.text()).toContain('Files changed3145')
    expect(wrapper.text()).toContain(`${cached.request.changedFiles! - cached.files.items.length} files not shown`)
    expect(wrapper.find('[data-file-index="1"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.text()).not.toContain('Loading...')
    expect(commands.getProviderReview).not.toHaveBeenCalled()
    wrapper.unmount()
  })

  it('renders provider files and a diff while analysis has zero progress', async () => {
    const id = openReviewWorkspace()
    const detail = reviewWithFiles(analysis())
    detail.files.items[0]!.patch = '@@ -1,1 +1,1 @@\n-old\n+ready now\n'
    useReviewTabsStore().records[id]!.detail = detail
    const wrapper = mountWorkspace()
    await flushPromises()
    const state = useReviewAnalysisStore().active
    state.analysis = null
    state.analyzing = true
    state.progress = { phase: 'analyzing', filesDone: 0, filesTotal: ZERO_PROGRESS_FILE_COUNT,
      stacksDone: 0, stacksTotal: 0, stacksPersisted: 0 }
    await wrapper.vm.$nextTick()

    expect(wrapper.findAll('[data-file-index]').length).toBeGreaterThan(0)
    expect(useReviewTabsStore().records[id]!.section).toBe('files')
    expect(wrapper.get('[data-ui="pr-diff-pane"]').text()).toContain('ready now')
    expect(wrapper.find('.review-analysis-panel').exists()).toBe(false)
    expect(wrapper.find('.gc-skeleton').exists()).toBe(false)
    wrapper.unmount()
  })

  it('keeps Constellation open with a Background jobs task before a manifest exists', async () => {
    const id = openReviewWorkspace()
    useReviewTabsStore().records[id]!.detail = review()
    const wrapper = mountWorkspace()
    await flushPromises()
    commands.analyzePullRequest.mockReturnValue(new Promise(() => {}))
    await wrapper.find(`[aria-label="${REVIEW_DIFF_COPY.actions}"]`).trigger('click')
    await flushPromises()
    Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'))
      .find(button => button.textContent === REVIEW_ANALYSIS_COPY.analyze)!.click()
    await flushPromises()
    const state = useReviewAnalysisStore().active
    state.analysis = null
    state.manifest = null
    state.analyzing = true
    state.phase = 'analyzing'
    state.progress = { phase: 'analyzing', stage: 'buildingStacks', filesDone: 1200, filesTotal: 3145,
      stacksDone: 2, stacksTotal: 8, stacksPersisted: 1 }

    await wrapper.get('[data-review-mode="constellation"]').trigger('click')
    await flushPromises()

    expect(useReviewTabsStore().records[id]!.section).toBe('constellation')
    expect(wrapper.get('[data-review-mode="constellation"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.find('.review-constellation-host').exists()).toBe(true)
    expect(useBackgroundTasksStore().tasks.some(task => task.kind === 'review-analysis' && task.phase === 'running')).toBe(true)
    expect(wrapper.find('[data-ui="review-constellation.progress"]').exists()).toBe(false)
    expect(wrapper.get('.review-canvas').text()).not.toContain(REVIEW_ANALYSIS_COPY.analyzing)
    expect(commands.analyzePullRequest).toHaveBeenCalled()
    wrapper.unmount()
  })

  it('layers persisted stacks over the directory list without resetting the open diff', async () => {
    const id = openReviewWorkspace()
    const plan = routedAnalysis()
    const detail = reviewWithFiles(plan)
    detail.files.items[1]!.patch = '@@ -1,1 +1,1 @@\n-old\n+selected diff\n'
    const reviews = useReviewTabsStore()
    reviews.records[id]!.detail = detail
    reviews.records[id]!.selectedPath = 'docs/request.md'
    const wrapper = mountWorkspace()
    await flushPromises()
    const list = wrapper.get('.diff-file-scroll').element as HTMLElement
    const pane = wrapper.get('[data-ui="pr-diff-pane"]').element
    list.scrollTop = TEST_FILE_SCROLL_PX
    await wrapper.get('.diff-file-scroll').trigger('scroll')
    const state = useReviewAnalysisStore().active
    state.manifest = paged(plan)
    state.analysis = { ...plan, stacks: plan.stacks.slice(0, 1),
      files: plan.files.filter(file => plan.stacks[0]!.fileIds.includes(file.id)),
      fileTree: plan.fileTree.slice(0, 1) }
    await wrapper.vm.$nextTick()

    expect(wrapper.get('.review-analysis-panel').text()).toContain('Runtime path')
    state.analysis = plan
    await wrapper.vm.$nextTick()

    expect(wrapper.get('.diff-file-scroll').element).toBe(list)
    expect(list.scrollTop).toBe(TEST_FILE_SCROLL_PX)
    expect(wrapper.get('[data-ui="pr-diff-pane"]').element).toBe(pane)
    expect(wrapper.get('[data-file-index="1"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.get('[data-ui="pr-diff-pane"]').text()).toContain('selected diff')
    expect(wrapper.get('.review-analysis-panel').text()).toContain('Documentation')
    wrapper.unmount()
  })

  it('reports review analysis start and failure in the background task footer store', async () => {
    const id = openReviewWorkspace()
    useReviewTabsStore().records[id]!.detail = review()
    let finish!: (value: { status: 'error'; error: { code: string; message: string } }) => void
    commands.analyzePullRequest.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const wrapper = mountWorkspace()
    await flushPromises()

    await wrapper.find(`[aria-label="${REVIEW_DIFF_COPY.actions}"]`).trigger('click')
    await flushPromises()
    const action = Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'))
      .find(button => button.textContent === REVIEW_ANALYSIS_COPY.analyze)!
    action.click()
    await flushPromises()
    expect(useBackgroundTasksStore().tasks.some(task => task.kind === 'review-analysis')).toBe(true)
    expect(useBackgroundTasksStore().tasks.find(task => task.kind === 'review-analysis')?.detail).toBe('Resolving repository')

    finish({ status: 'error', error: { code: 'transport', message: 'Analysis unavailable' } })
    await flushPromises()
    expect(useBackgroundTasksStore().failures.some(failure => failure.kind === 'review-analysis')).toBe(true)
    wrapper.unmount()
  })

  it('keeps one footer task attached to analysis across a view switch', async () => {
    const id = openReviewWorkspace()
    useReviewTabsStore().records[id]!.detail = review()
    let finish!: (value: { status: 'error'; error: { code: string; message: string } }) => void
    commands.analyzePullRequest.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const firstView = mountWorkspace()
    await flushPromises()
    await firstView.find(`[aria-label="${REVIEW_DIFF_COPY.actions}"]`).trigger('click')
    await flushPromises()
    Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'))
      .find(button => button.textContent === REVIEW_ANALYSIS_COPY.analyze)!.click()
    await flushPromises()

    const tasks = useBackgroundTasksStore()
    const taskId = tasks.tasks.find(task => task.kind === 'review-analysis')?.id
    expect(taskId).toBeDefined()
    const progress = commands.analyzePullRequest.mock.calls[0]?.[1] as {
      onmessage: (value: { phase: 'preparingRepository' | 'analyzing'; stage?: 'buildingStacks';
        filesDone?: number; filesTotal?: number; stacksDone?: number; stacksTotal?: number; stacksPersisted?: number }) => void
    } | undefined
    if (progress === undefined) throw new Error('Analysis progress channel missing')
    firstView.unmount()

    const returnedView = mountWorkspace()
    await flushPromises()
    expect(commands.analyzePullRequest).toHaveBeenCalledTimes(1)
    expect(tasks.tasks.filter(task => task.kind === 'review-analysis').map(task => task.id)).toEqual([taskId])
    progress.onmessage({ phase: 'preparingRepository' })
    await flushPromises()
    expect(tasks.tasks.find(task => task.id === taskId)?.detail)
      .toBe(REVIEW_REPOSITORY_PHASE_COPY.preparingRepository)
    progress.onmessage({ phase: 'analyzing', stage: 'buildingStacks', filesDone: 1200, filesTotal: 3145,
      stacksDone: 2, stacksTotal: 8, stacksPersisted: 1 })
    await flushPromises()
    expect(tasks.tasks.find(task => task.id === taskId)?.progress).toEqual({ completed: 48, total: 100 })
    expect(tasks.tasks.find(task => task.id === taskId)?.detail).toContain('1200 / 3145 files')

    finish({ status: 'error', error: { code: 'transport', message: 'Analysis unavailable' } })
    await flushPromises()
    expect(tasks.tasks.filter(task => task.kind === 'review-analysis')).toHaveLength(0)
    expect(tasks.failures.filter(failure => failure.kind === 'review-analysis')).toHaveLength(1)
    returnedView.unmount()
  })

  it('restarts a mounted review when its detail head changes during analysis and keeps the background job', async () => {
    const id = openReviewWorkspace()
    const reviews = useReviewTabsStore()
    reviews.records[id]!.detail = review()
    let finishFirst!: (value: { status: 'ok'; data: ReviewAnalysisManifest }) => void
    let finishNext!: (value: { status: 'ok'; data: ReviewAnalysisManifest }) => void
    commands.analyzePullRequest.mockImplementationOnce(() => new Promise(resolve => { finishFirst = resolve }))
      .mockImplementationOnce(() => new Promise(resolve => { finishNext = resolve }))
    const wrapper = mountWorkspace()
    await flushPromises()
    await wrapper.find(`[aria-label="${REVIEW_DIFF_COPY.actions}"]`).trigger('click')
    await flushPromises()
    Array.from(document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]'))
      .find(button => button.textContent === REVIEW_ANALYSIS_COPY.analyze)!.click()
    await flushPromises()

    const tasks = useBackgroundTasksStore()
    const taskId = tasks.tasks.find(task => task.kind === 'review-analysis')?.id
    expect(taskId).toBeDefined()
    expect(commands.analyzePullRequest).toHaveBeenCalledTimes(1)
    const nextHead = 'd'.repeat(HEAD.length)
    const record = reviews.records[id]
    if (record?.detail === null || record?.detail === undefined) throw new Error('Review fixture did not load')
    record.detail = { ...record.detail, request: { ...record.detail.request, headOid: nextHead } }
    await flushPromises()

    expect(commands.analyzePullRequest).toHaveBeenCalledTimes(2)
    expect(tasks.tasks.filter(task => task.kind === 'review-analysis').map(task => task.id)).toEqual([taskId])
    expect(tasks.tasks.find(task => task.id === taskId)?.detail).toContain(REVIEW_ANALYSIS_COPY.headRestarted)
    expect(useReviewAnalysisStore().activeHeadOid).toBe(nextHead)
    expect(useMessagesStore().items).toHaveLength(0)
    finishFirst({ status: 'ok', data: paged(analysis()) })
    await flushPromises()
    expect(tasks.tasks.filter(task => task.kind === 'review-analysis').map(task => task.id)).toEqual([taskId])

    const currentPlan = analysis()
    const nextPlan = { ...currentPlan, scope: { ...currentPlan.scope, headOid: nextHead } }
    finishNext({ status: 'ok', data: paged(nextPlan) })
    await flushPromises()
    expect(useReviewAnalysisStore().active.analysis?.scope.headOid).toBe(nextHead)
    expect(useReviewAnalysisStore().active.analysis?.stacks.length).toBeGreaterThan(0)
    expect(tasks.tasks.filter(task => task.kind === 'review-analysis')).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    wrapper.unmount()
  })

  it('keeps the background job and restart count when the head changes during manifest loading', async () => {
    const id = openReviewWorkspace()
    const reviews = useReviewTabsStore()
    reviews.records[id]!.detail = review()
    let finishManifest!: (value: { status: 'ok'; data: null }) => void
    let finishAnalysis!: (value: { status: 'ok'; data: ReviewAnalysisManifest }) => void
    commands.getReviewAnalysisManifest.mockImplementationOnce(() => new Promise(resolve => { finishManifest = resolve }))
    commands.analyzePullRequest.mockImplementationOnce(() => new Promise(resolve => { finishAnalysis = resolve }))
    const wrapper = mountWorkspace()
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    const taskId = tasks.tasks.find(task => task.kind === 'review-analysis')?.id
    expect(taskId).toBeDefined()
    expect(commands.getReviewAnalysisManifest).toHaveBeenCalledTimes(1)
    const nextHead = 'd'.repeat(HEAD.length)
    const record = reviews.records[id]
    if (record?.detail === null || record?.detail === undefined) throw new Error('Review fixture did not load')
    record.detail = { ...record.detail, request: { ...record.detail.request, headOid: nextHead } }
    await flushPromises()

    const store = useReviewAnalysisStore()
    expect(commands.analyzePullRequest).toHaveBeenCalledTimes(1)
    expect(store.active.headRestartCount).toBe(1)
    expect(store.activeHeadOid).toBe(nextHead)
    expect(tasks.tasks.filter(task => task.kind === 'review-analysis').map(task => task.id)).toEqual([taskId])
    expect(tasks.tasks.find(task => task.id === taskId)?.detail).toContain(REVIEW_ANALYSIS_COPY.headRestarted)
    expect(useMessagesStore().items).toHaveLength(0)

    const nextPlan = analysis()
    finishAnalysis({ status: 'ok', data: paged({ ...nextPlan, scope: { ...nextPlan.scope, headOid: nextHead } }) })
    await flushPromises()
    expect(store.active.analysis?.scope.headOid).toBe(nextHead)
    expect(store.active.headRestartCount).toBe(1)
    expect(tasks.tasks.filter(task => task.kind === 'review-analysis')).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    finishManifest({ status: 'ok', data: null })
    await flushPromises()
    expect(store.active.analysis?.scope.headOid).toBe(nextHead)
    wrapper.unmount()
  })

  it('loads PR B while PR A analysis is pending and ignores A when it finishes', async () => {
    const first = openReviewWorkspace()
    const workspace = useWorkspaceStore()
    const reviews = useReviewTabsStore()
    reviews.records[first]!.detail = review()
    let finishFirst!: (value: { status: 'ok'; data: ReviewAnalysis }) => void
    const firstAnalysis = new Promise<{ status: 'ok'; data: ReviewAnalysis }>(resolve => { finishFirst = resolve })
    fixtureAnalysis.mockImplementation((context: { number: number }) => {
      if (context.number === 7) return firstAnalysis
      const plan = analysis()
      return Promise.resolve({ status: 'ok', data: { ...plan, scope: { ...plan.scope, pullRequestId: '8' } } })
    })
    const wrapper = mountWorkspace()
    await vi.waitFor(() => expect(useBackgroundTasksStore().tasks.some(task => task.kind === 'review-analysis')).toBe(true))
    const second = workspace.openReviewTab(
      { connectionId: account.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, number: 8 },
      '#8 Review 8',
    )
    reviews.records[second]!.detail = { ...review(), request: { ...request(), id: '8', number: 8, title: 'Review 8' } }
    workspace.activateTab(second)
    await vi.waitFor(() => expect(useReviewAnalysisStore().active.analysis?.scope.pullRequestId).toBe('8'))
    expect(wrapper.text()).toContain('Review 8')
    expect(commands.getReviewAnalysisManifest.mock.calls.some(([context]) => context.number === 8)).toBe(true)
    finishFirst({ status: 'ok', data: analysis() })
    await flushPromises()
    expect(useReviewAnalysisStore().active.analysis?.scope.pullRequestId).toBe('8')
    expect(wrapper.text()).toContain('Review 8')
    expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'review-analysis')).toHaveLength(0)
    wrapper.unmount()
  })

  it('runs sync and retry from the message centre while background analysis remains pending', async () => {
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: analysis() })
    const id = openReviewWorkspace()
    useReviewTabsStore().records[id]!.detail = review()
    const wrapper = mountWorkspace()
    await flushPromises()
    const reviews = useReviewTabsStore()
    const recovery = syncFailureEntry()
    vi.spyOn(reviews, 'sync').mockResolvedValue(true)
    vi.spyOn(reviews, 'load').mockResolvedValue(true)
    let finishAnalysis!: (value: { status: 'ok'; data: ReviewAnalysisManifest }) => void
    commands.analyzePullRequest.mockReturnValue(new Promise(resolve => { finishAnalysis = resolve }))
    expect(wrapper.find('[data-review-recover]').exists()).toBe(false)
    const recoveryAttempt = useMessagesStore().act(recovery.id)
    await vi.waitFor(() => expect(commands.analyzePullRequest).toHaveBeenCalledOnce())
    expect(commands.analyzePullRequest).toHaveBeenCalledOnce()
    expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'review-analysis')).toHaveLength(1)
    finishAnalysis({ status: 'ok', data: paged(analysis()) })
    await recoveryAttempt
    await flushPromises()
    wrapper.unmount()
  })

  it('stops PR recovery after sync when its tab is no longer active', async () => {
    const first = openReviewWorkspace()
    const workspace = useWorkspaceStore()
    const reviews = useReviewTabsStore()
    reviews.records[first]!.detail = review()
    const wrapper = mountWorkspace()
    await flushPromises()
    const analysisStore = useReviewAnalysisStore()
    const recovery = syncFailureEntry()
    let finishSync!: (result: boolean) => void
    vi.spyOn(reviews, 'sync').mockImplementation(() => new Promise(resolve => { finishSync = resolve }))
    const load = vi.spyOn(reviews, 'load').mockResolvedValue(true)
    const attempt = useMessagesStore().act(recovery.id)
    await flushPromises()
    const second = workspace.openReviewTab(
      { connectionId: account.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, number: 8 },
      '#8 Review 8',
    )
    reviews.records[second]!.detail = { ...review(), request: { ...request(), id: '8', number: 8, title: 'Review 8' } }
    workspace.activateTab(second)
    await reviews.load(second)
    await flushPromises()
    finishSync(true)
    await attempt
    await flushPromises()
    const loadCalls = load.mock.calls
    expect(loadCalls.length).toBeGreaterThanOrEqual(1)
    expect(loadCalls.filter(([id]) => id === first)).toHaveLength(0)
    expect(analysisStore.active.analysis?.scope.pullRequestId).not.toBe('7')
    wrapper.unmount()
  })

  it('stops PR recovery when its tab is no longer active after loading', async () => {
    const first = openReviewWorkspace()
    const workspace = useWorkspaceStore()
    const reviews = useReviewTabsStore()
    reviews.records[first]!.detail = review()
    const wrapper = mountWorkspace()
    await flushPromises()
    const initialFirstManifests = commands.getReviewAnalysisManifest.mock.calls
      .filter(([context]) => context.number === 7).length
    expect(initialFirstManifests).toBeGreaterThanOrEqual(1)
    const analysisStore = useReviewAnalysisStore()
    const recovery = syncFailureEntry()
    vi.spyOn(reviews, 'sync').mockResolvedValue(true)
    let finishLoad!: (result: boolean) => void
    vi.spyOn(reviews, 'load').mockImplementation((id) => id === first
      ? new Promise(resolve => { finishLoad = resolve })
      : Promise.resolve(true))
    const attempt = useMessagesStore().act(recovery.id)
    await flushPromises()
    const second = workspace.openReviewTab(
      { connectionId: account.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, number: 8 },
      '#8 Review 8',
    )
    reviews.records[second]!.detail = { ...review(), request: { ...request(), id: '8', number: 8, title: 'Review 8' } }
    workspace.activateTab(second)
    await flushPromises()
    finishLoad(true)
    await attempt
    await flushPromises()
    const firstManifests = commands.getReviewAnalysisManifest.mock.calls
      .filter(([context]) => context.number === 7).length
    expect(firstManifests).toBe(initialFirstManifests)
    expect(analysisStore.active.analysis?.scope.pullRequestId).not.toBe('7')
    wrapper.unmount()
  })

  it('refetches a mismatched page while the first preference read is pending', async () => {
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: analysis() })
    let finishRead!: (value: { status: 'ok'; data: '1x' }) => void
    commands.getReviewDensity.mockImplementationOnce(() => new Promise(resolve => { finishRead = resolve }))
    const id = openReviewWorkspace()
    const store = useReviewAnalysisStore()
    const context = useReviewTabsStore().records[id].context
    const initialLoad = store.load(context, HEAD)
    await vi.waitFor(() => expect(store.active.preferencesLoading).toBe(true))
    await vi.waitFor(() => expect(store.active.pages[0]).toBeDefined())
    const original = store.active.manifest
    const page = store.active.pages[0]
    expect(original).not.toBeNull()
    expect(page).toBeDefined()
    if (original === null || page === undefined) throw new Error('Initial analysis fixture is missing')
    const replacementGeneration = 'replacement-generation'
    const replacement = { ...original, generation: replacementGeneration }
    const replacementPage = { ...page, generation: replacementGeneration }
    store.active.pages = {}
    store.active.analysis = null
    commands.getReviewAnalysisManifest.mockResolvedValueOnce({ status: 'ok', data: replacement })
    commands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'ok', data: replacementPage })
      .mockResolvedValueOnce({ status: 'ok', data: replacementPage })
    const manifestReads = commands.getReviewAnalysisManifest.mock.calls.length
    await store.requestPage(0, true)
    expect(commands.getReviewAnalysisManifest).toHaveBeenCalledTimes(manifestReads + 1)
    expect(store.active.manifest?.generation).toBe(replacementGeneration)
    expect(store.active.pages[0]?.generation).toBe(replacementGeneration)
    expect(store.active.pageErrors[0]).toBeUndefined()
    expect(store.active.preferencesLoading).toBe(false)
    finishRead({ status: 'ok', data: '1x' })
    await initialLoad
    expect(store.active.pages[0]?.generation).toBe(replacementGeneration)
  })

  it('reloads the manifest and discards a page from an older analysis generation', async () => {
    const plan = analysis()
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: plan })
    const id = openReviewWorkspace()
    const store = useReviewAnalysisStore()
    const context = useReviewTabsStore().records[id].context
    await store.load(context, HEAD)
    const original = store.active.manifest
    expect(original).not.toBeNull()
    if (original === null) throw new Error('Manifest fixture is missing')
    const stalePage = reviewPages[0]
    expect(stalePage).toBeDefined()
    if (stalePage === undefined) throw new Error('Page fixture is missing')
    const nextGeneration = 'next-generation'
    const replacement = { ...original, generation: nextGeneration }
    store.active.manifest = replacement
    store.active.pages = {}
    store.active.analysis = null
    commands.getReviewAnalysisManifest.mockResolvedValue({ status: 'ok', data: replacement })
    commands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'ok', data: stalePage })
      .mockResolvedValueOnce({ status: 'ok', data: { ...stalePage, generation: nextGeneration } })
    const initialManifests = commands.getReviewAnalysisManifest.mock.calls.length
    await store.requestPage(0, true)
    expect(commands.getReviewAnalysisManifest.mock.calls.length).toBe(initialManifests + 1)
    expect(store.active.manifest?.generation).toBe(nextGeneration)
    expect(store.active.pages[0]?.generation).toBe(nextGeneration)
    expect(store.active.pageErrors[0]).toBeUndefined()
  })

  it('file_switch_during_running_analysis_neither_cancels_nor_restarts', async () => {
    const plan = analysis()
    expect(plan.files.length).toBeGreaterThan(1)
    const detail = review()
    detail.files.items = plan.files.map(file => ({ path: file.path, previousPath: file.previousPath,
      kind: 'modified', additions: 1, deletions: 0, binary: false, patch: null }))
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: detail })
    let finish!: (value: { status: 'ok'; data: ReviewAnalysisManifest }) => void
    commands.analyzePullRequest.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    const store = useReviewAnalysisStore()
    const record = useReviewTabsStore().records[id]
    const pending = store.analyze(record.context, HEAD)
    const generation = store.requestGeneration
    const loads = fixtureAnalysis.mock.calls.length
    expect(loads).toBeGreaterThan(0)
    const clear = vi.spyOn(store, 'clearSelectedDiff')
    for (const file of detail.files.items) {
      wrapper.getComponent(GcProviderReview).vm.$emit('selectedPath', file.path)
      await flushPromises()
      expect(record.selectedPath).toBe(file.path)
      expect(store.active.analyzing).toBe(true)
      expect(store.requestGeneration).toBe(generation)
    }
    record.detail = { ...detail, request: { ...detail.request } }
    await flushPromises()
    await store.load(record.context, HEAD)
    await store.analyze(record.context, HEAD)
    expect(store.requestGeneration).toBe(generation)
    expect(clear).not.toHaveBeenCalled()
    expect(fixtureAnalysis).toHaveBeenCalledTimes(loads)
    expect(commands.analyzePullRequest).toHaveBeenCalledTimes(1)
    finish({ status: 'ok', data: paged(plan) })
    await pending
    expect(store.active.analysis?.scope.headOid).toBe(HEAD)
    expect(store.active.analyzing).toBe(false)
    wrapper.unmount()
  })

  it('analysis_failure_is_visible_before_switching_files', async () => {
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    let finish!: (value: { status: 'error'; error: { code: string; message: string } }) => void
    commands.analyzePullRequest.mockReturnValue(new Promise(resolve => { finish = resolve }))
    const store = useReviewAnalysisStore()
    const pending = store.analyze(useReviewTabsStore().records[id].context, HEAD)
    await flushPromises()
    expect(wrapper.find('.review-analysis-panel').exists()).toBe(false)
    finish({ status: 'error', error: { code: 'not_found', message: 'Opaque failure' } })
    await pending
    await flushPromises()
    expect(wrapper.find('.review-analysis-panel').exists()).toBe(true)
    expect(wrapper.text()).not.toContain('Opaque failure')
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({
      failure: { kind: 'review-analysis', code: 'not_found' },
      text: REVIEW_REPOSITORY_UNAVAILABLE,
      action: { label: REVIEW_ANALYSIS_COPY.linkLocalRepository },
    })
    expect(messages[0]?.action?.run).toEqual(expect.any(Function))
    expect(store.active.repositoryUnavailable).toBe(true)
    expect(store.active.analyzing).toBe(false)
    expect(store.active.recovery).toBe('linkLocalRepository')
    expect(useReviewTabsStore().records[id].selectedPath).toBeNull()
    expect(commands.analyzePullRequest).toHaveBeenCalledOnce()
    commands.openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path: '/selected' } })
    commands.linkReviewTabRepository.mockResolvedValue({ status: 'ok', data: null })
    useMessagesStore().dismiss(messages[0]!.id)
    expect(useMessagesStore().items).toHaveLength(0)
    expect(store.active.error).toBeNull()
    expect(store.active.recovery).toBeNull()
    commands.analyzePullRequest.mockResolvedValueOnce({ status: 'ok', data: paged(analysis()) })
    await wrapper.get('.review-header [data-ui="menu-button.trigger"]').trigger('click')
    const action = [...document.body.querySelectorAll<HTMLButtonElement>('[data-ui="menu-button.panel"] [role="menuitem"]')]
      .find(item => item.textContent === REVIEW_ANALYSIS_COPY.analyze)
    expect(action).toBeDefined()
    expect(action?.disabled).toBe(false)
    action?.click()
    await flushPromises()
    expect(commands.openRepository).not.toHaveBeenCalled()
    expect(commands.linkReviewTabRepository).not.toHaveBeenCalled()
    expect(commands.analyzePullRequest).toHaveBeenCalledTimes(2)
    wrapper.unmount()
  })

  it('starts analysis after repository-link recovery when no manifest exists', async () => {
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    commands.analyzePullRequest.mockResolvedValueOnce({ status: 'error', error: {
      code: 'not_found', message: 'Repository unavailable',
    } }).mockResolvedValueOnce({ status: 'ok', data: paged(analysis()) })
    const store = useReviewAnalysisStore()
    await store.analyze(useReviewTabsStore().records[id]!.context, HEAD)
    expect(store.active.manifest).toBeNull()
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    commands.openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path: '/selected' } })
    commands.linkReviewTabRepository.mockResolvedValue({ status: 'ok', data: null })

    await messages[0]!.action!.run()
    await flushPromises()

    expect(commands.linkReviewTabRepository).toHaveBeenCalledOnce()
    expect(commands.analyzePullRequest).toHaveBeenCalledTimes(2)
    expect(store.active.manifest).not.toBeNull()
    expect(store.active.analysis).not.toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(wrapper.text()).not.toContain('Repository unavailable')
    wrapper.unmount()
  })

  it('keeps the header Analyze action after a failure message is dismissed and retries analysis', async () => {
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    commands.analyzePullRequest.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Analysis unavailable',
    } }).mockResolvedValueOnce({ status: 'ok', data: paged(analysis()) })
    const store = useReviewAnalysisStore()
    await store.analyze(useReviewTabsStore().records[id]!.context, HEAD)
    await flushPromises()
    expect(wrapper.find('.review-analysis-panel').exists()).toBe(true)
    expect(wrapper.text()).not.toContain('Analysis unavailable')
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    messages.dismiss(messages.items[0]!.id)
    expect(messages.items).toHaveLength(0)
    await wrapper.get('.review-header [data-ui="menu-button.trigger"]').trigger('click')
    const action = [...document.body.querySelectorAll<HTMLButtonElement>('[data-ui="menu-button.panel"] [role="menuitem"]')]
      .find(item => item.textContent === REVIEW_ANALYSIS_COPY.analyze)
    expect(action).toBeDefined()
    expect(action?.disabled).toBe(false)
    action?.click()
    await flushPromises()
    expect(commands.analyzePullRequest).toHaveBeenCalledTimes(2)
    expect(store.active.analysis).not.toBeNull()
    wrapper.unmount()
  })

  it.each(['header', 'panel'] as const)(
    'retries analysis from cached review details through the %s action after account loss and message dismissal', async surface => {
      const id = openReviewWorkspace()
      const wrapper = mountWorkspace()
      await flushPromises()
      const reviews = useReviewTabsStore()
      expect(reviews.records[id]?.detail?.request.headOid).toBe(HEAD)
      const providers = useProvidersStore()
      providers.accounts = []
      providers.unavailable = [{ connectionId: account.connectionId, detail: 'waiting for approval',
        errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true }]
      await flushPromises()
      expect(wrapper.find('[data-ui="review.credential-store-unavailable"]').exists()).toBe(false)
      commands.analyzePullRequest.mockResolvedValueOnce({ status: 'error', error: {
        code: 'transport', message: 'Analysis unavailable',
      } }).mockResolvedValueOnce({ status: 'ok', data: paged(analysis()) })
      const store = useReviewAnalysisStore()
      await store.analyze(reviews.records[id]!.context, HEAD)
      await flushPromises()
      const messages = useMessagesStore()
      expect(messages.items).toHaveLength(1)
      expect(wrapper.text()).not.toContain('Analysis unavailable')
      messages.dismiss(messages.items[0]!.id)
      expect(messages.items).toHaveLength(0)
      if (surface === 'header') {
        await wrapper.get('.review-header [data-ui="menu-button.trigger"]').trigger('click')
        const action = [...document.body.querySelectorAll<HTMLButtonElement>('[data-ui="menu-button.panel"] [role="menuitem"]')]
          .find(item => item.textContent === REVIEW_ANALYSIS_COPY.analyze)
        expect(action).toBeDefined()
        expect(action?.disabled).toBe(false)
        action?.click()
      } else {
        const action = wrapper.get('.review-analysis-actions button')
        expect(action.attributes('disabled')).toBeUndefined()
        await action.trigger('click')
      }
      await flushPromises()
      expect(commands.analyzePullRequest).toHaveBeenCalledTimes(2)
      expect(store.active.analysis).not.toBeNull()
      expect(useProvidersStore().accounts).toHaveLength(0)
      wrapper.unmount()
    })

  it('syncs the provider before retrying a recoverable analysis failure from Messages', async () => {
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    commands.analyzePullRequest.mockResolvedValueOnce({ status: 'error', error: {
      code: 'provider', message: 'Head changed', refusal: {
        [REVIEW_CAPTURE_REFUSAL_FIELDS.kind]: REVIEW_CAPTURE_REFUSAL_KIND,
        [REVIEW_CAPTURE_REFUSAL_FIELDS.reason]: 'changeRequestMismatch',
      },
    } }).mockResolvedValue({ status: 'ok', data: paged(analysis()) })
    const reviews = useReviewTabsStore()
    await useReviewAnalysisStore().analyze(reviews.records[id]!.context, HEAD)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]?.action?.label).toBe(REVIEW_RECOVERY_COPY.syncAndRetry)
    const sync = vi.spyOn(reviews, 'sync').mockResolvedValue(true)
    const load = vi.spyOn(reviews, 'load').mockResolvedValue(true)
    await useMessagesStore().act(messages[0]!.id)
    await flushPromises()
    expect(sync).toHaveBeenCalledWith(id)
    expect(load).toHaveBeenCalledWith(id, undefined, { suppressFailureMessage: true })
    expect(commands.analyzePullRequest).toHaveBeenCalledTimes(2)
    expect(sync.mock.invocationCallOrder[0]!).toBeLessThan(load.mock.invocationCallOrder[0]!)
    expect(load.mock.invocationCallOrder[0]!).toBeLessThan(commands.analyzePullRequest.mock.invocationCallOrder[1]!)
    wrapper.unmount()
  })

  it('keeps a sync recovery failure in Messages when provider reload fails', async () => {
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    commands.analyzePullRequest.mockResolvedValueOnce({ status: 'error', error: {
      code: 'provider', message: 'Head changed', refusal: {
        [REVIEW_CAPTURE_REFUSAL_FIELDS.kind]: REVIEW_CAPTURE_REFUSAL_KIND,
        [REVIEW_CAPTURE_REFUSAL_FIELDS.reason]: 'changeRequestMismatch',
      },
    } })
    const reviews = useReviewTabsStore()
    await useReviewAnalysisStore().analyze(reviews.records[id]!.context, HEAD)
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    const sync = vi.spyOn(reviews, 'sync').mockResolvedValue(true)
    const load = vi.spyOn(reviews, 'load')
    commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: { code: 'transport', message: 'Reload failed' } })
    await messages.act(messages.items[0]!.id)
    expect(sync).toHaveBeenCalledOnce()
    expect(load).toHaveBeenCalledWith(id, undefined, { suppressFailureMessage: true })
    expect(commands.analyzePullRequest).toHaveBeenCalledOnce()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.action?.label).toBe(REVIEW_RECOVERY_COPY.syncAndRetry)
    expect(messages.items[0]?.action?.disabled?.()).toBe(false)
    wrapper.unmount()
  })

  it('opens repository picker from the message centre for an unlinked review', async () => {
    const refusal = { status: 'error', error: { code: 'not_found', message: 'Opaque diagnostic' } }
    commands.resolveReviewTabRepository.mockResolvedValue(refusal)
    fixtureAnalysis.mockResolvedValue({ status: 'error', error: { code: 'repository_not_in_session', message: refusal.error.message } })
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    const drafts = useReviewDraftsStore()
    const stacks = useStackReviewStore()
    await expect(stacks.discover(id)).resolves.toBeUndefined()
    const record = useReviewTabsStore().records[id]
    await expect(drafts.register(id, record.context)).resolves.toBeUndefined()
    expect(drafts.records[id].syncState).toBe('unavailable')
    expect(drafts.records[id].error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
    expect(drafts.isDurable(id)).toBe(false)
    expect(stacks.records[id].repositoryUnavailable).toBe(true)
    expect(stacks.records[id].error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
    expect(commands.listStacksForRepository).not.toHaveBeenCalled()
    const store = useReviewAnalysisStore()
    expect(store.active.recovery).toBe('linkLocalRepository')
    expect(store.active.analysis).toBeNull()
    const messages = useMessagesStore().items.filter(item => item.failure?.kind === 'review-analysis')
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({
      // see NGG-1964
      key: reviewAnalysisFailureMessageKey(record.context, store.activeScopeKey, store.activeHeadOid),
      text: REVIEW_REPOSITORY_UNAVAILABLE,
      action: { label: REVIEW_ANALYSIS_COPY.linkLocalRepository },
    })
    expect(wrapper.text()).not.toContain(refusal.error.message)
    const resolutions = commands.resolveReviewTabRepository.mock.calls.length
    const loads = fixtureAnalysis.mock.calls.length
    expect(resolutions).toBeGreaterThan(0)
    expect(loads).toBeGreaterThan(0)
    wrapper.getComponent(GcProviderReview).vm.$emit('selectedPath', 'another.ts')
    await flushPromises()
    expect(commands.resolveReviewTabRepository).toHaveBeenCalledTimes(resolutions)
    expect(fixtureAnalysis).toHaveBeenCalledTimes(loads)
    wrapper.unmount()
  })

  it('publishes a rejected coupling repository lookup from the review store', async () => {
    openReviewWorkspace()
    const failure = REVIEW_REPOSITORY_LINK_COPY.resolveFailed
    commands.resolveReviewTabRepository.mockRejectedValue(new Error('Private repository detail'))
    const wrapper = mountWorkspace()
    await flushPromises()

    const entries = useMessagesStore().items.filter(item => item.text === failure)
    expect(commands.resolveReviewTabRepository.mock.calls.length).toBeGreaterThan(0)
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
    expect(wrapper.text()).not.toContain('Private repository detail')
    wrapper.unmount()
  })

  it('does not publish an old coupling lookup failure after switching reviews', async () => {
    const first = openReviewWorkspace()
    const workspace = useWorkspaceStore()
    const reviews = useReviewTabsStore()
    const resolveLookup = reviews.resolveCouplingRepositoryPath
    let finish!: (value: { status: 'error'; error: { code: 'internal'; message: string } }) => void
    const pending = new Promise<{ status: 'error'; error: { code: 'internal'; message: string } }>(resolve => { finish = resolve })
    let firstLookup = true
    const lookup = vi.spyOn(reviews, 'resolveCouplingRepositoryPath').mockImplementation((connectionId, remoteId, current) => {
      if (firstLookup) {
        firstLookup = false
        commands.resolveReviewTabRepository.mockReturnValueOnce(pending)
      }
      return resolveLookup(connectionId, remoteId, current)
    })
    const wrapper = mountWorkspace()
    await vi.waitFor(() => expect(lookup).toHaveBeenCalled())

    const second = workspace.openReviewTab(
      { connectionId: account.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, number: 8 },
      '#8 Review 8',
    )
    workspace.activateTab(second)
    await flushPromises()
    finish({ status: 'error', error: { code: 'internal', message: 'Old review failure' } })
    await flushPromises()

    expect(workspace.tabs).toHaveLength(2)
    expect(workspace.activeTabId).toBe(second)
    expect(first).not.toBe(second)
    expect(useMessagesStore().items.filter(item => item.text === REVIEW_REPOSITORY_LINK_COPY.resolveFailed)).toHaveLength(0)
    wrapper.unmount()
  })

  it('clears the draft warning when a review without a loaded list is auto-linked', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { code: 'not_found', message: 'Unlinked' } })
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    expect(wrapper.find('.review-draft-warning').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(REVIEW_DRAFT_COPY.unavailable)
    expect(useMessagesStore().items.some(item => item.text === REVIEW_REPOSITORY_UNAVAILABLE)).toBe(true)
    expect(useReviewDraftsStore().isDurable(id)).toBe(false)

    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'local', repoPath: '/repo' } })
    await useReviewDraftsStore().refreshRepository(id)
    await flushPromises()

    expect(useReviewDraftsStore().records[id]?.pullRequestId).toBe('pull-request-7')
    expect(useReviewDraftsStore().isDurable(id)).toBe(true)
    expect(wrapper.find('.review-draft-warning').exists()).toBe(false)
    wrapper.unmount()
  })

  it.each([
    { failure: 'picker', expected: REVIEW_REPOSITORY_LINK_COPY.pickerFailed },
    { failure: 'link', expected: REVIEW_REPOSITORY_LINK_COPY.failed },
  ])('shows mapped toast copy for a $failure failure', async ({ failure, expected }) => {
    fixtureAnalysis.mockResolvedValue({ status: 'error', error: { code: 'repository_not_in_session', message: 'Unlinked' } })
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { code: 'not_found', message: 'Unlinked' } })
    const rawMessage = 'Internal repository path /private/secret'
    commands.openRepository.mockResolvedValue(failure === 'picker'
      ? { status: 'error', error: { code: 'internal', message: rawMessage } }
      : { status: 'ok', data: { kind: 'local', path: '/selected' } })
    commands.linkReviewTabRepository.mockResolvedValue({ status: 'error', error: { code: 'internal', message: rawMessage } })
    openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()

    await openRepositoryPickerFromMessage()
    await flushPromises()

    const scope = JSON.stringify([account.connectionId, repository.remoteId, repository.fullPath, 7])
    const key = failure === 'picker'
      ? JSON.stringify([REVIEW_REPOSITORY_LINK_COPY.toastKey, scope, 'picker', null])
      : JSON.stringify([REVIEW_REPOSITORY_LINK_COPY.toastKey, scope, 'link', '/selected'])
    expect(useToastStore().items.find(item => item.key === key)?.message).toBe(expected)
    expect(wrapper.text()).not.toContain(rawMessage)
    expect(useToastStore().items.find(item => item.key === key)?.message).not.toContain(rawMessage)
    wrapper.unmount()
  })

  it('uses a PR-specific link command and maps a mismatched selection to a toast', async () => {
    fixtureAnalysis.mockResolvedValue({ status: 'error', error: { code: 'repository_not_in_session', message: 'Unlinked' } })
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { code: 'not_found', message: 'Unlinked' } })
    commands.openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path: '/other' } })
    commands.linkReviewTabRepository.mockResolvedValue({ status: 'error', error: { code: 'not_found', message: 'Mismatched' } })
    openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()

    await openRepositoryPickerFromMessage()
    await flushPromises()

    expect(commands.linkReviewTabRepository).toHaveBeenCalledWith('/other', account.connectionId, repository.remoteId)
    expect(commands.resolveRepositoryProviderLink).not.toHaveBeenCalled()
    const scope = JSON.stringify([account.connectionId, repository.remoteId, repository.fullPath, 7])
    const key = JSON.stringify([REVIEW_REPOSITORY_LINK_COPY.toastKey, scope, 'link', '/other'])
    expect(useToastStore().items.find(item => item.key === key)?.message).toBe(REVIEW_REPOSITORY_LINK_COPY.noMatch)
    wrapper.unmount()
  })

  it('reloads an existing manifest after linking a repository without restarting analysis', async () => {
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: analysis() })
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { code: 'not_found', message: 'Unlinked' } })
    commands.openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path: '/selected' } })
    commands.linkReviewTabRepository.mockResolvedValue({ status: 'ok', data: null })
    openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    expect(useReviewAnalysisStore().active.manifest).not.toBeNull()
    const manifestReads = commands.getReviewAnalysisManifest.mock.calls.length

    wrapper.getComponent(GcReviewWorkspaceContent).vm.$emit('linkRepository')
    await flushPromises()

    expect(commands.linkReviewTabRepository).toHaveBeenCalledOnce()
    expect(commands.getReviewAnalysisManifest).toHaveBeenCalledTimes(manifestReads + 1)
    expect(commands.analyzePullRequest).not.toHaveBeenCalled()
    expect(useReviewAnalysisStore().active.analysis).not.toBeNull()
    wrapper.unmount()
  })

  it('releases the repository picker while linked analysis remains pending in Background jobs', async () => {
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: analysis() })
    fixtureAnalysis.mockResolvedValueOnce({ status: 'error', error: { code: 'repository_not_in_session', message: 'Unlinked' } })
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { code: 'not_found', message: 'Unlinked' } })
    commands.openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path: '/selected' } })
    commands.linkReviewTabRepository.mockResolvedValue({ status: 'ok', data: null })
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()
    let finishDraftRefresh!: () => void
    vi.spyOn(useReviewDraftsStore(), 'refreshRepository').mockReturnValue(new Promise<void>(resolve => { finishDraftRefresh = resolve }))
    let finishAnalysis!: (value: { status: 'ok'; data: ReviewAnalysisManifest }) => void
    commands.analyzePullRequest.mockReturnValue(new Promise(resolve => { finishAnalysis = resolve }))

    wrapper.getComponent(GcReviewWorkspaceContent).vm.$emit('linkRepository')
    await vi.waitFor(() => expect(commands.analyzePullRequest).toHaveBeenCalledOnce())
    await flushPromises()
    expect(commands.linkReviewTabRepository).toHaveBeenCalledWith('/selected', account.connectionId, repository.remoteId)
    expect(useWorkspaceStore().activeTabId).toBe(id)
    expect(useReviewAnalysisStore().active.analyzing).toBe(true)
    expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'review-analysis')).toHaveLength(1)
    expect(useShellStore().repositoryPickerOpen).toBe(false)

    finishDraftRefresh()
    finishAnalysis({ status: 'ok', data: paged(analysis()) })
    await flushPromises()
    wrapper.unmount()
  })

  it('shows the branch comparison once the review loads', async () => {
    openReviewWorkspace()
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.findAll('h1')).toHaveLength(1)
    expect(wrapper.get('h1').text()).toBe('#7 Review 7')
    expect(wrapper.get('.review-meta').text()).toContain('topic → main')
    wrapper.unmount()
  })

  it('renders the file workspace only while the files section is active', async () => {
    const id = openReviewWorkspace()
    const reviews = useReviewTabsStore()
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(reviews.records[id]?.section).toBe('files')
    expect(wrapper.findAllComponents(GcSurface)).toHaveLength(2)
    expect(wrapper.find('[data-ui="pr-diff-pane"]').exists()).toBe(true)

    wrapper.getComponent(GcProviderReview).vm.showSection('comments')
    await flushPromises()
    expect(reviews.records[id]?.section).toBe('comments')
    expect(wrapper.findAllComponents(GcSurface)).toHaveLength(0)
    expect(wrapper.find('[data-ui="pr-diff-pane"]').exists()).toBe(false)
    wrapper.unmount()
  })

  it('hands the diff viewer one review priority per analyzed path, old name included', async () => {
    const plan = analysis()
    const renamed = plan.files.filter((file) => file.previousPath !== null)
    expect(plan.files.length).toBeGreaterThan(1)
    expect(renamed.length).toBeGreaterThan(0)
    expect(plan.files.some((file) => file.reviewPriority === 'skim')).toBe(true)
    expect(plan.files.some((file) => file.reviewPriority !== 'skim' && file.reviewPriority !== 'primary')).toBe(true)
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: plan })
    openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()

    const priorities = wrapper.getComponent(GcProviderReview).props('priorityByPath')
    if (priorities === undefined) throw new Error('priorityByPath was left unbound')
    const expected: Record<string, ReviewPriority> = {}
    for (const file of plan.files) {
      expected[file.path] = file.reviewPriority
      if (file.previousPath !== null) expected[file.previousPath] = file.reviewPriority
    }
    expect(Object.keys(priorities)).toHaveLength(plan.files.length + renamed.length)
    expect(priorities).toEqual(expected)

    const hunks = REVIEW_OPEN_HUNK_LIMIT + 1
    const opened = plan.files.map((file) => reviewOpenHunkCount(hunks, priorities[file.path] ?? null))
    expect(opened.filter((count) => count === 0)).toHaveLength(plan.files.filter((file) => file.reviewPriority === 'skim').length)
    expect(opened.filter((count) => count === REVIEW_OPEN_HUNK_LIMIT))
      .toHaveLength(plan.files.filter((file) => file.reviewPriority === 'secondary').length)
    wrapper.unmount()
  })

  it('keeps review priority for a file named __proto__', async () => {
    const plan = analysis()
    const firstFile = plan.files[0]
    if (firstFile === undefined) throw new Error('Analysis fixture declares no files')
    const priority = firstFile.reviewPriority
    const protoFile = { ...firstFile, path: '__proto__' }
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: { ...plan, files: [protoFile, ...plan.files.slice(1)] } })
    openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()

    const priorities = wrapper.getComponent(GcProviderReview).props('priorityByPath')
    if (priorities === undefined) throw new Error('priorityByPath was left unbound')
    expect(Object.hasOwn(priorities, '__proto__')).toBe(true)
    expect(priorities['__proto__']).toBe(priority)
    expect(reviewOpenHunkCount(REVIEW_OPEN_HUNK_LIMIT + 1, priorities['__proto__'] ?? null))
      .toBe(reviewOpenHunkCount(REVIEW_OPEN_HUNK_LIMIT + 1, priority))
    wrapper.unmount()
  })

  it('keeps one tab strip with Constellation available in Files mode', async () => {
    const id = openReviewWorkspace()
    const reviews = useReviewTabsStore()
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: analysis() })
    const wrapper = mountWorkspace()
    await flushPromises()
    expect(reviews.records[id]?.section).toBe('files')
    expect(wrapper.findAll('.review-tabs')).toHaveLength(1)
    expect(wrapper.find('.review-header [role="tablist"]').exists()).toBe(false)
    expect(wrapper.findAll('[data-review-mode="constellation"]')).toHaveLength(1)
    expect(wrapper.findAll('.review-analysis-panel')).toHaveLength(1)
    expect(wrapper.find('.review-constellation-host').exists()).toBe(false)

    await wrapper.get('[data-review-mode="constellation"]').trigger('click')
    await flushPromises()
    expect(reviews.records[id]?.section).toBe('constellation')
    expect(wrapper.findAll('.review-constellation-host')).toHaveLength(1)
    expect(wrapper.find('.review-analysis-panel').exists()).toBe(false)
    expect(wrapper.get('[data-review-mode="constellation"]').attributes('aria-selected')).toBe('true')
    wrapper.unmount()
  })

  it('selects the first stack of the plan and hands it to the constellation', async () => {
    const plan = analysis()
    expect(plan.stacks.length).toBeGreaterThan(0)
    const wrapper = await mountConstellationWorkspace()
    expect(wrapper.getComponent(GcReviewConstellation).props('selectedStackId')).toBe(plan.stacks[0]?.id)
    wrapper.unmount()
  })

  it('advances one card per ArrowDown, j, or n while the canvas controls stay fixed', async () => {
    commands.getReviewDensity.mockResolvedValue({ status: 'ok', data: '10x' })
    const plan = analysis()
    const population = plan.files.flatMap(file => file.sectionTree?.sections ?? [])
    expect(population.length).toBeGreaterThan(2)
    const wrapper = await mountConstellationWorkspace()
    const counter = () => wrapper.get('.review-constellation-step').text()
    expect(counter()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(1, population.length))
    press('ArrowDown')
    await flushPromises()
    expect(counter()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(2, population.length))
    press('j')
    await flushPromises()
    expect(counter()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(3, population.length))
    press('k')
    await flushPromises()
    expect(counter()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(2, population.length))
    press('n')
    await flushPromises()
    expect(counter()).toBe(REVIEW_CONSTELLATION_COPY.stepCounter(3, population.length))
    const controls = wrapper.get('.review-canvas-overlay')
    expect(controls.find('.review-canvas-toolbar').exists()).toBe(true)
    expect(controls.find('[data-review-canvas-pill]').exists()).toBe(true)
    expect(controls.element.closest('.review-canvas-stage')).toBeNull()
    wrapper.unmount()
  })

  it('collapses the exact diff until a change is selected', async () => {
    const wrapper = await mountConstellationWorkspace()
    expect(wrapper.findComponent(GcReviewDetailPane).exists()).toBe(false)

    const tabId = useWorkspaceStore().activeTab?.id
    expect(tabId).toBeDefined()
    const node = { kind: 'section' as const, fileId: 'runtime', sectionId: 'handler' }
    wrapper.getComponent(GcReviewConstellation).vm.$emit('selectNode', node)
    await flushPromises()
    const pane = wrapper.getComponent(GcReviewDetailPane)
    expect(pane.props('viewerKey')).toBe(tabId)
    expect(pane.props('reviewNodeId')).toEqual(node)
    expect(wrapper.get('.review-detail-column').element.contains(pane.element)).toBe(true)
    wrapper.unmount()
  })

  it('reopens the context pane on card selection after closing it', async () => {
    const wrapper = await mountConstellationWorkspace()
    const node = { kind: 'section' as const, fileId: 'runtime', sectionId: 'handler' }
    wrapper.getComponent(GcReviewConstellation).vm.$emit('selectNode', node)
    await flushPromises()
    wrapper.getComponent(GcReviewDetailPane).vm.$emit('close')
    await flushPromises()
    expect(wrapper.findComponent(GcReviewDetailPane).exists()).toBe(false)
    wrapper.getComponent(GcReviewConstellation).vm.$emit('selectNode', node)
    await flushPromises()
    expect(wrapper.getComponent(GcReviewDetailPane).props('reviewNodeId')).toEqual(node)
    expect(wrapper.getComponent(GcReviewDetailPane).props('maximizeOnMount')).toBe(false)
    wrapper.unmount()
  })

  it('retries an errored node diff on selection and renders its preview', async () => {
    commands.getReviewFileDiff.mockRejectedValue(new Error('Diff request failed'))
    const wrapper = await mountConstellationWorkspace()
    const store = useReviewAnalysisStore()
    store.active.density = '10x'
    await flushPromises()
    await store.requestVisibleFileDiffs(['runtime'])
    await store.requestVisibleFileDiffs(['runtime'])
    expect(store.active.fileDiffs.runtime?.error).toBe(REVIEW_ANALYSIS_COPY.loadFailed)
    const runtimeRequests = () => commands.getReviewFileDiff.mock.calls.filter(call => call[1] === 'runtime')
    expect(runtimeRequests()).toHaveLength(1)

    const recovered: DiffFile = {
      context: { id: 'runtime-context', target: { kind: 'treeToTree', oldSha: baseOid, newSha: HEAD },
        oldPathBytes: null, newPathBytes: null, oldLineCount: 1, newLineCount: 1 },
      contextUnavailableReason: null,
      oldPath: 'src/request.ts', newPath: 'src/request.ts', status: 'modified', binary: false,
      hunks: [{ selection: null, header: '@@ -13,1 +14,1 @@', oldStart: 13, oldLines: 1, newStart: 14, newLines: 1,
        lines: [{ origin: 'addition', oldLineno: null, newLineno: 14, content: 'retry works', rawContent: [] }] }],
    }
    let finishDiff!: (result: { status: 'ok'; data: DiffFile }) => void
    commands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finishDiff = resolve }))
    const node = { kind: 'section' as const, fileId: 'runtime', sectionId: 'handler' }
    wrapper.getComponent(GcReviewConstellation).vm.$emit('selectNode', node)
    wrapper.getComponent(GcReviewConstellation).vm.$emit('selectNode', node)
    await flushPromises()
    expect(runtimeRequests()).toHaveLength(2)
    expect(store.active.fileDiffs.runtime?.error).toBeNull()
    finishDiff({ status: 'ok', data: recovered })
    await flushPromises()

    expect(store.active.fileDiffs.runtime?.error).toBeNull()
    expect(wrapper.get('[data-review-canvas-card="handler"] .diff-line-body').text()).toContain('retry works')
    wrapper.unmount()
  })

  it('counts unknown older sections once and preserves current reads without claiming changes', async () => {
    const wrapper = await mountConstellationWorkspace()
    const marks = useReviewMarksStore()
    const node = { kind: 'section' as const, fileId: 'runtime', sectionId: 'handler' }
    const readNode = { kind: 'section' as const, fileId: 'guide', sectionId: 'guide-body' }
    marks.marks = {
      current: [{ headOid: HEAD, nodeId: readNode, contentAnchor: null }],
      olderHead: [
        { headOid: 'c'.repeat(40), nodeId: node, contentAnchor: null },
        { headOid: 'd'.repeat(40), nodeId: node, contentAnchor: null },
        { headOid: 'c'.repeat(40), nodeId: readNode, contentAnchor: null },
      ],
    }
    await flushPromises()
    const banner = wrapper.get('.review-rereview-banner')
    expect(banner.text()).toContain('1 section needs re-check')
    expect(banner.text()).toContain('changes since that read are unknown')
    expect(banner.findAll('button').map(button => button.text())).toEqual(['Show section to recheck'])
    expect(marks.status(readNode)).toBe('reviewed')
    expect(marks.status(node)).toBe('olderHead')
    await banner.get('button').trigger('click')
    await flushPromises()
    expect(wrapper.getComponent(GcReviewDetailPane).props('reviewNodeId')).toEqual(node)
    marks.marks.current.push({ headOid: HEAD, nodeId: node, contentAnchor: null })
    await flushPromises()
    expect(wrapper.find('.review-rereview-banner').exists()).toBe(false)
    wrapper.unmount()
  })

  it('opens the changed section from the re-review banner', async () => {
    const wrapper = await mountConstellationWorkspace()
    const marks = useReviewMarksStore()
    const node = { kind: 'section' as const, fileId: 'runtime', sectionId: 'handler' }
    marks.marks = {
      current: [],
      olderHead: [{ headOid: 'c'.repeat(40), nodeId: node, contentAnchor: 'e'.repeat(64) }],
    }
    await flushPromises()
    expect(marks.marks.olderHead.length).toBeGreaterThanOrEqual(1)
    expect(marks.status(node)).toBe('changed')
    const banner = wrapper.get('.review-rereview-banner')
    expect(banner.text()).toContain('1 section has changed since your review')
    await banner.get('button').trigger('click')
    await flushPromises()
    expect(wrapper.getComponent(GcReviewDetailPane).props('reviewNodeId')).toEqual(node)
    wrapper.unmount()
  })

  it('drops the detail pane and the selected diff when the review leaves constellation mode', async () => {
    const wrapper = await mountConstellationWorkspace()
    press(shortcutKey('toggleDetailPane'))
    await flushPromises()
    expect(wrapper.findComponent(GcReviewDetailPane).exists()).toBe(true)

    const cleared = vi.spyOn(useReviewAnalysisStore(), 'clearSelectedDiff')
    await wrapper.get('[data-review-mode="files"]').trigger('click')
    await flushPromises()

    expect(cleared).toHaveBeenCalledTimes(1)
    expect(wrapper.findComponent(GcReviewDetailPane).exists()).toBe(false)
    wrapper.unmount()
  })

  it('opens the shortcut sheet on its key and closes it on Escape', async () => {
    const wrapper = await mountConstellationWorkspace()
    expect(document.body.querySelector('[role="dialog"]')).toBeNull()

    press(shortcutKey('openShortcutSheet'))
    await vi.waitFor(() => expect(document.body.querySelectorAll('[role="dialog"]')).toHaveLength(1))
    expect(document.body.querySelectorAll('[role="dialog"]')).toHaveLength(1)

    press(shortcutKey('closePaneOrComposer'))
    await flushPromises()
    expect(document.body.querySelector('[role="dialog"]')).toBeNull()
    wrapper.unmount()
  })
  it('scopes the files view to the review route entry chosen in the plan rail', async () => {
    const plan = routedAnalysis()
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: reviewWithFiles(plan) })
    fixtureAnalysis.mockResolvedValue({ status: 'ok', data: plan })
    const id = openReviewWorkspace()
    const wrapper = mountWorkspace()
    await flushPromises()

    const [entry, scoped] = plan.stacks
    if (entry === undefined || scoped === undefined) throw new Error('Routed fixture declares fewer than two stacks')
    const scopedIds = new Set(scoped.fileIds)
    const included = plan.files.filter(file => scopedIds.has(file.id))
    const excluded = plan.files.filter(file => !scopedIds.has(file.id))
    expect(included.length).toBeGreaterThan(0)
    expect(excluded.length).toBeGreaterThan(0)
    expect(included.length + excluded.length).toBe(plan.files.length)

    const listed = (): string[] => wrapper.findAll('[data-file-index]').map(row => row.attributes('title') ?? '')
    const lists = (path: string): boolean => listed().some(title => title.includes(path))
    expect(listed()).toHaveLength(plan.files.length)
    for (const file of plan.files) expect(lists(file.path)).toBe(true)
    expect(useReviewTabsStore().records[id]?.selectedPath).toBeNull()
    expect(wrapper.get(`[data-review-stack="${entry.id}"]`).attributes('aria-current')).toBe('true')

    await wrapper.get(`[data-review-stack="${scoped.id}"]`).trigger('click')
    await flushPromises()

    expect(listed()).toHaveLength(included.length)
    for (const file of included) expect(lists(file.path)).toBe(true)
    for (const file of excluded) expect(lists(file.path)).toBe(false)
    expect(useReviewTabsStore().records[id]?.selectedPath).toBe(included[0]?.path)

    await wrapper.get('.review-analysis-route-header button').trigger('click')
    await flushPromises()

    expect(listed()).toHaveLength(plan.files.length)
    for (const file of plan.files) expect(lists(file.path)).toBe(true)
    expect(useReviewTabsStore().records[id]?.selectedPath).toBe(included[0]?.path)
    wrapper.unmount()
  })
})
