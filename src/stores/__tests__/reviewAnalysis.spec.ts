import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { defineComponent, h, watch } from 'vue'
import { enableAutoUnmount, flushPromises, mount, shallowMount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import ts from 'typescript'

import { ReviewAnalysisApiError } from '@/api/reviewAnalysis'
import { expansionNodeKey } from '@/composables/useReviewDensity'
import { REVIEW_REPOSITORY_UNAVAILABLE } from '@/constants/reviewRepository'
import { BACKGROUND_TASK_JOB_POLL_MS } from '@/constants/backgroundTasks'
import { CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { INDEX_BUSY_ERROR_CODE } from '@/constants/indexedHistory'
import { REVIEW_DETAIL_PANE_COPY } from '@/constants/reviewDetailPane'
import {
  REVIEW_ANALYSIS_COPY,
  REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS,
  REVIEW_REPOSITORY_BUDGET_RECOVERY_COPY,
  REVIEW_CAPTURE_COPY,
  REVIEW_CAPTURE_REFUSAL_FIELDS,
  REVIEW_CAPTURE_REFUSAL_KIND,
  REVIEW_CAPTURE_SYNC_REFUSALS,
  REVIEW_RECOVERY_COPY,
  REVIEW_FIRST_PAGE_ORDINAL,
  REVIEW_READ_BUSY_MAX_ATTEMPTS,
  REVIEW_READ_BUSY_BACKOFF_MS,
  REVIEW_READ_BUSY_RETRY_MULTIPLIER,
  REVIEW_HEAD_RESTART_LIMIT,
  REVIEW_SECOND_PAGE_ORDINAL,
  REVIEW_PRECOMPUTE_POLL_MS,
  reviewTaskProgress,
} from '@/constants/reviewAnalysis'
import type { ReviewCaptureRefusal } from '@/constants/reviewAnalysis'
import { REVIEW_FAILURE_SOURCE, REVIEW_PAGE_PIN_LIMIT, REVIEW_RECORD_LIMIT, reviewAnalysisFailureMessageKey, reviewAnalysisMessage, reviewAnalysisScopeKey, useReviewAnalysisStore, validManifest, validPage } from '@/stores/reviewAnalysis'
import type { ReviewAnalysisRecovery, ReviewPageRecovery } from '@/stores/reviewAnalysis'
import { REVIEW_PAGE_WINDOW_RADIUS } from '@/constants/reviewAnalysis'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { useProvidersStore } from '@/stores/providers'
import { IPC_SCHEDULER_SATURATED_ERROR_CODE } from '@/constants/ipcContract'
import GcReviewWorkspaceView from '@/components/views/GcReviewWorkspaceView.vue'
import GcMessages from '@/components/organisms/GcMessages.vue'
import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import GcReviewDetailPane from '@/components/organisms/GcReviewDetailPane.vue'
import { providerReviewTaskKey, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { reviewAnalysis, reviewFile, reviewSection, reviewStack } from '@/tests/support/reviewAnalysisFixtures'
import type { DiffFile, DiffTarget, IpcError, ProviderAccountUnavailable, ProviderAccountView, ProviderReviewDetail, ReviewAnalysis, ReviewAnalysisManifest, ReviewAnalysisPage, ReviewAnalysisScope, ReviewAnchor, ReviewRepositoryProgress, WorkspaceReview } from '@/types/generated/bindings'

const mockCommands = vi.hoisted(() => ({
  analyzePullRequest: vi.fn(),
  fixtureAnalysis: vi.fn(),
  getReviewAnalysisManifest: vi.fn(),
  getReviewPrecomputeProgress: vi.fn(),
  getReviewAnalysisPage: vi.fn(),
  getReviewDensity: vi.fn(),
  setReviewDensity: vi.fn(),
  getReviewNodeExpansions: vi.fn(),
  setReviewNodeExpanded: vi.fn(),
  setReviewNodesExpanded: vi.fn(),
  listProviderAccounts: vi.fn(),
  rankPullRequestInbox: vi.fn(),
  getReviewFileDiff: vi.fn(),
  getJobProgress: vi.fn(),
  issueJobSequence: vi.fn(),
  resolveReviewTabRepository: vi.fn(),
}))

vi.mock('@tauri-apps/api/core', () => ({ Channel: class { onmessage = vi.fn() } }))

vi.mock('@/types/generated/bindings', async () => {
  const { buildIpcCommands } = await import('@/tests/harness/ipcHarness')
  return { commands: buildIpcCommands(mockCommands) }
})

const ok = <T>(data: T) => ({ status: 'ok' as const, data })
const review: WorkspaceReview = { connectionId: 'connection-1', remoteId: 'remote-1', fullPath: 'team/project', number: 4 }
const baseOid = '1'.repeat(40)
const headOid = '2'.repeat(40)
let pages: ReviewAnalysisPage[] = []

function activeAnalysisHeadOid(): string | undefined {
  return useReviewAnalysisStore().active.analysis?.scope.headOid
}

function paged(plan: ReviewAnalysis): ReviewAnalysisManifest {
  const stacks = plan.stacks.length > 0 || plan.files.length === 0 ? plan.stacks
    : [reviewStack({ id: 'test-stack', title: 'Test stack', explanation: '', fileIds: plan.files.map(file => file.id) })]
  pages = stacks.map((stack, ordinal) => ({
    generation: 'test-generation',
    ordinal,
    nextOrdinal: ordinal + 1 < stacks.length ? ordinal + 1 : null,
    stack,
    files: stack.fileIds.map(id => {
      const file = plan.files.find(candidate => candidate.id === id)
      if (file === undefined) throw new Error(id)
      return file
    }),
    fileTree: plan.fileTree.find(tree => tree.stackId === stack.id) ?? { stackId: stack.id, tree: { branches: [] } },
    relations: plan.relations.filter(relation => stack.fileIds.includes(relation.fromNodeId.fileId)),
  }))
  return {
    schemaVersion: plan.schemaVersion, generation: 'test-generation', scope: plan.scope, intent: plan.intent, summary: plan.summary,
    confidence: plan.confidence, orderRuleVersion: plan.orderRuleVersion,
    orderRuleDigest: plan.orderRuleDigest, relationsTruncated: plan.relationsTruncated,
    stackIds: stacks.map(stack => stack.id), fileIds: plan.files.map(file => file.id),
    stackSummaries: stacks.every(stack => stack.fileIds.length > 0)
      ? stacks.map(stack => ({ id: stack.id, title: stack.title, fileCount: stack.fileIds.length })) : [],
    fileTreeStackIds: stacks.map(stack => stack.id),
    pendingStackIds: [], complete: true,
  }
}

function analysis(head: string = headOid): ReviewAnalysis {
  return reviewAnalysis({
    scope: { providerKind: 'gitHub', providerAccountId: 'account-1', providerRepositoryId: 'repository-1', pullRequestId: 'pr-1', baseOid, headOid: head },
    intent: 'Review request handling.', summary: 'Inspect the changed request path.', confidence: null,
    stacks: [], files: [], fileTree: [],
  })
}

function analysisWithFile(): ReviewAnalysis {
  const plan = analysis()
  plan.files = [reviewFile({
    id: 'request', path: 'src/request.ts', previousPath: null,
    reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
    lineCoverage: { kind: 'complete' }, sectionTree: null,
  })]
  return plan
}

function anchor(overrides: Partial<ReviewAnchor> = {}): ReviewAnchor {
  return {
    filePath: 'src/request.ts',
    side: 'new',
    lineStart: 1,
    lineEnd: 1,
    baseOid,
    headOid,
    contextHash: 'a'.repeat(64),
    targetHash: 'b'.repeat(64),
    ...overrides,
  }
}

function diffFile(target: DiffTarget): DiffFile {
  return {
    context: { id: 'context-1', target, oldPathBytes: null, newPathBytes: null, oldLineCount: 1, newLineCount: 1 },
    contextUnavailableReason: null,
    oldPath: 'src/request.ts',
    newPath: 'src/request.ts',
    status: 'modified',
    binary: false,
    hunks: [],
  }
}

async function mountedFailure(routeControlled = false, persisted = false) {
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(persisted ? analysisWithFile() : null))
  mockCommands.analyzePullRequest.mockRejectedValue(new ReviewAnalysisApiError({ code: 'transport', message: 'Connection lost' }))
  if (persisted) mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error',
    error: { code: 'validation', message: REVIEW_ANALYSIS_COPY.invalidPayload } })
  const pinia = createPinia()
  setActivePinia(pinia)
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'provider-tab', kind: 'review', reviewSource: 'provider', repoPath: null,
    review, localReview: null, label: 'Provider review', available: true }]
  workspace.activeTabId = 'provider-tab'
  useShellStore().activeView = 'review'
  useProvidersStore().accountsLoading = true
  const routedView = defineComponent({
    setup() {
      const shell = useShellStore()
      return () => shell.activeView === 'review' ? h(GcReviewWorkspaceView) : h('div')
    },
  })
  const wrapper = routeControlled
    ? mount(routedView, { global: { plugins: [pinia] } })
    : shallowMount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
  await flushPromises()
  const store = useReviewAnalysisStore()
  if (persisted) await store.load(review, headOid)
  else await store.analyze(review, headOid)
  const toast = useToastStore().items[0]
  expect(toast).toBeDefined()
  return { wrapper, store, toast }
}

beforeEach(() => {
  setActivePinia(createPinia())
  useReviewAnalysisStore().publishToastFailure({ kind: 'mount' })
  for (const command of Object.values(mockCommands)) command.mockReset()
  let sequence = 0
  mockCommands.issueJobSequence.mockImplementation(async () => ok(++sequence))
  mockCommands.getReviewDensity.mockResolvedValue(ok('1x'))
  mockCommands.getReviewNodeExpansions.mockResolvedValue(ok([]))
  mockCommands.getReviewFileDiff.mockResolvedValue(ok(null))
  mockCommands.getReviewPrecomputeProgress.mockResolvedValue(ok(null))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(null))
  mockCommands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: {
    code: 'not_found', message: REVIEW_REPOSITORY_UNAVAILABLE,
  } })
  pages = []
  mockCommands.getReviewAnalysisManifest.mockImplementation(async (...args) => {
    const result = await mockCommands.fixtureAnalysis(...args)
    return result.data === null ? ok(null) : ok(paged(result.data as ReviewAnalysis))
  })
  mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => ok(pages[ordinal]))
})

enableAutoUnmount(afterEach)
afterEach(() => vi.unstubAllGlobals())

it('publishes a missing review account explanation to the message centre', async () => {
  const explanation = 'Saved account credentials are unavailable.'
  mockCommands.listProviderAccounts.mockResolvedValue(ok({ accounts: [], unavailable: [
    { connectionId: review.connectionId, detail: explanation, canDisconnect: true },
  ] }))
  const pinia = createPinia()
  setActivePinia(pinia)
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'provider-tab', kind: 'review', reviewSource: 'provider', repoPath: null,
    review, localReview: null, label: 'Provider review', available: true }]
  workspace.activeTabId = 'provider-tab'
  const providers = useProvidersStore()
  providers.accountsLoading = true
  useReviewTabsStore().register('provider-tab', review)
  const wrapper = shallowMount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
  await providers.loadAccounts()
  await flushPromises()
  expect(mockCommands.listProviderAccounts).toHaveBeenCalledTimes(1)
  expect(wrapper.find('.recovery[role="alert"]').exists()).toBe(false)
  expect(useMessagesStore().items).toHaveLength(1)
  expect(useMessagesStore().items[0]?.detail).toBe(explanation)
  wrapper.unmount()
})

it('retries review analysis and clears resolved messages when a pending credential becomes available', async () => {
  const pinia = createPinia()
  setActivePinia(pinia)
  const workspace = useWorkspaceStore()
  workspace.tabs = [{ id: 'provider-tab', kind: 'review', reviewSource: 'provider', repoPath: null,
    review, localReview: null, label: 'Provider review', available: true }]
  workspace.activeTabId = 'provider-tab'
  const providers = useProvidersStore()
  providers.accountsLoading = true
  const unavailable: ProviderAccountUnavailable = { connectionId: review.connectionId, detail: 'waiting for approval',
    errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true }
  providers.unavailable = [unavailable]
  providers.accountStates = [{ kind: 'credentialPending', account: unavailable }]
  const messages = useMessagesStore()
  messages.add({ key: `provider-account:${review.connectionId}`,
    identity: { kind: 'provider-account', subject: review.connectionId },
    failure: { kind: 'provider-account', code: CREDENTIAL_STORE_UNAVAILABLE_CODE, provider: review.connectionId },
    severity: 'warning', source: 'Provider', text: 'Keychain access is waiting for approval.' })
  const tabs = useReviewTabsStore()
  tabs.register('provider-tab', review)
  tabs.records['provider-tab']!.busy = true
  tabs.records['provider-tab']!.detail = {
    request: { id: review.remoteId, number: review.number, title: 'Provider review', body: '', state: 'open', draft: false,
      author: 'reviewer', sourceBranch: 'topic', targetBranch: 'main', headOid, baseOid: null, fromFork: false,
      webUrl: 'https://github.com/team/project/pull/4', updatedAt: '', changedFiles: null },
    files: { items: [], nextCursor: null }, comments: { items: [], nextCursor: null },
    checks: { items: [], nextCursor: null, diagnostics: [] }, statuses: { items: [], nextCursor: null, diagnostics: [] },
    actions: [], diagnostics: [],
  } satisfies ProviderReviewDetail
  mockCommands.fixtureAnalysis.mockRejectedValueOnce(new ReviewAnalysisApiError({
    code: CREDENTIAL_STORE_PENDING_CODE, message: 'waiting for approval',
  }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
  const wrapper = shallowMount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
  await flushPromises()
  const analysisStore = useReviewAnalysisStore()
  expect(analysisStore.active.errorCode).toBe(CREDENTIAL_STORE_PENDING_CODE)
  expect(analysisStore.active.error).toBeNull()
  expect(analysisStore.active.recovery).toBeNull()
  // see NGG-1964
  const analysisMessageKey = reviewAnalysisFailureMessageKey(review, null, headOid)
  expect(messages.items.filter(item => item.key === analysisMessageKey)).toHaveLength(0)
  expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval', identityKey: review.connectionId }])
  expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis')).toHaveLength(0)
  const account: ProviderAccountView = { connectionId: review.connectionId, kind: 'gitHub', deployment: 'cloud',
    accountId: 'account-1', login: 'reviewer', apiOrigin: 'https://api.github.com:443',
    webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' }
  mockCommands.listProviderAccounts.mockResolvedValue(ok({ accounts: [account], unavailable: [] }))
  await providers.loadAccounts()
  await flushPromises()
  expect(mockCommands.fixtureAnalysis).toHaveBeenCalledTimes(2)
  expect(analysisStore.active.error).toBeNull()
  expect(analysisStore.active.manifest).not.toBeNull()
  expect(messages.items.filter(item => item.key === analysisMessageKey)).toHaveLength(0)
  expect(useBackgroundTasksStore().queued).toHaveLength(0)
  expect(messages.items.some(item => item.key === `provider-account:${review.connectionId}`
    || item.identity.kind === 'review-analysis')).toBe(false)
  expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis')).toHaveLength(0)
  wrapper.unmount()
})

describe('review analysis store', () => {
  it('keeps pending manifest loading out of the active error', async () => {
    mockCommands.fixtureAnalysis.mockRejectedValueOnce(new ReviewAnalysisApiError({
      code: CREDENTIAL_STORE_PENDING_CODE, message: 'waiting for approval',
    }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(mockCommands.fixtureAnalysis).toHaveBeenCalledTimes(1)
    expect(store.active.error).toBeNull()
    expect(store.active.recovery).toBeNull()
    expect(store.active.errorCode).toBe(CREDENTIAL_STORE_PENDING_CODE)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps pending analysis capture out of the active error', async () => {
    mockCommands.analyzePullRequest.mockRejectedValueOnce(new ReviewAnalysisApiError({
      code: CREDENTIAL_STORE_PENDING_CODE, message: 'waiting for approval',
    }))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
    expect(store.active.error).toBeNull()
    expect(store.active.recovery).toBeNull()
    expect(store.active.errorCode).toBe(CREDENTIAL_STORE_PENDING_CODE)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps pending publication polling out of the active error', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
      const store = useReviewAnalysisStore()
      await store.load(review, headOid)
      store.active.analyzing = true
      mockCommands.getReviewPrecomputeProgress.mockRejectedValueOnce(new ReviewAnalysisApiError({
        code: CREDENTIAL_STORE_PENDING_CODE, message: 'waiting for approval',
      }))
      const following = store.followPublication(review, headOid, store.activeKey!, store.requestGeneration, store.active)
      await vi.advanceTimersByTimeAsync(REVIEW_PRECOMPUTE_POLL_MS)
      await following
      expect(mockCommands.getReviewPrecomputeProgress).toHaveBeenCalledTimes(2)
      expect(store.active.error).toBeNull()
      expect(store.active.errorCode).toBe(CREDENTIAL_STORE_PENDING_CODE)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('keeps pending preference loading out of the active error', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewDensity.mockRejectedValueOnce(new ReviewAnalysisApiError({
      code: CREDENTIAL_STORE_PENDING_CODE, message: 'waiting for approval',
    }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(mockCommands.getReviewDensity).toHaveBeenCalledTimes(1)
    expect(store.active.error).toBeNull()
    expect(store.active.errorCode).toBe(CREDENTIAL_STORE_PENDING_CODE)
    expect(useMessagesStore().items).toHaveLength(0)
    await store.restorePreferences(analysis().scope, store.activeKey!, store.requestGeneration)
    expect(mockCommands.getReviewDensity).toHaveBeenCalledTimes(2)
    expect(store.active.errorCode).toBeNull()
  })

  it('keeps pending density updates out of the active error', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    mockCommands.setReviewDensity.mockRejectedValueOnce(new ReviewAnalysisApiError({
      code: CREDENTIAL_STORE_PENDING_CODE, message: 'waiting for approval',
    }))
    await store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    expect(mockCommands.setReviewDensity).toHaveBeenCalledTimes(1)
    expect(store.active.error).toBeNull()
    expect(store.active.errorCode).toBe(CREDENTIAL_STORE_PENDING_CODE)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps pending file diffs out of inline and active errors', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysisWithFile()))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    mockCommands.getReviewFileDiff.mockRejectedValueOnce(new ReviewAnalysisApiError({
      code: CREDENTIAL_STORE_PENDING_CODE, message: 'waiting for approval',
    }))
    const diff = await store.ensureFileDiff('request', true)
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(diff.error).toBeNull()
    expect(store.active.error).toBeNull()
    expect(store.active.errorCode).toBe(CREDENTIAL_STORE_PENDING_CODE)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps a pending selected diff out of inline and background failures', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysisWithFile()))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    mockCommands.getReviewFileDiff.mockRejectedValueOnce(new ReviewAnalysisApiError({
      code: CREDENTIAL_STORE_PENDING_CODE, message: 'waiting for approval',
    }))
    await store.selectAnchor(anchor(), 'request')
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.diffError).toBeNull()
    expect(store.active.error).toBeNull()
    expect(store.active.errorCode).toBe(CREDENTIAL_STORE_PENDING_CODE)
    expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-file-diff')).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each(['single', 'batch'] as const)('keeps pending %s expansion out of the active error', async kind => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysisWithFile()))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const pending = new ReviewAnalysisApiError({ code: CREDENTIAL_STORE_PENDING_CODE, message: 'waiting for approval' })
    const nodeId = { kind: 'file' as const, fileId: 'request' }
    if (kind === 'single') {
      mockCommands.setReviewNodeExpanded.mockRejectedValueOnce(pending)
      await store.updateNodeExpanded({ scope: analysis().scope, nodeId, expanded: true })
      expect(mockCommands.setReviewNodeExpanded).toHaveBeenCalledTimes(1)
    } else {
      mockCommands.setReviewNodesExpanded.mockRejectedValueOnce(pending)
      await store.updateNodesExpanded({ scope: analysis().scope, nodeIds: [nodeId], expanded: true })
      expect(mockCommands.setReviewNodesExpanded).toHaveBeenCalledTimes(1)
    }
    expect(store.active.error).toBeNull()
    expect(store.active.errorCode).toBe(CREDENTIAL_STORE_PENDING_CODE)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keys file diffs by operation, repository, review scope, and file', async () => {
    const plan = visibleDiffAnalysis()
    const otherReview = { ...review, number: review.number + 1 }
    const otherRepositoryReview = { ...review, number: review.number + 2 }
    const otherScope = { ...plan, scope: { ...plan.scope, pullRequestId: 'pr-2' } }
    const otherRepositoryScope = { ...plan, scope: { ...plan.scope, providerRepositoryId: 'repository-2' } }
    mockCommands.fixtureAnalysis
      .mockResolvedValueOnce(ok(plan))
      .mockResolvedValueOnce(ok(otherScope))
      .mockResolvedValueOnce(ok(otherRepositoryScope))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(null))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.ensureFileDiff('a')
    await store.ensureFileDiff('b')
    await store.ensureFileDiff('a', true)
    await store.load(otherReview, headOid)
    await store.ensureFileDiff('a')
    await store.load(otherRepositoryReview, headOid)
    await store.ensureFileDiff('a')
    const keys = mockCommands.getReviewFileDiff.mock.calls.map((call) => call[2].queryKey as string)
    expect(keys).toHaveLength(5)
    expect(keys[0]).toBe(keys[2])
    expect(new Set(keys).size).toBe(4)
    expect(keys.every(key => JSON.parse(key)[0] === 'review-card-diff:')).toBe(true)
  })

  it('reports precompute detail and percentage on the existing analysis task', () => {
    mockCommands.fixtureAnalysis.mockImplementation(() => new Promise(() => {}))
    const store = useReviewAnalysisStore()
    const tasks = useBackgroundTasksStore()
    const ownerKey = providerReviewTaskKey(review, null)
    const id = tasks.begin({ kind: 'review-analysis', identityKey: ownerKey })
    store.registerAnalysisTask(ownerKey, { taskId: id, headOid, promise: Promise.resolve() })
    void store.load(review, headOid)
    const key = store.activeKey
    expect(key).not.toBeNull()
    if (key === null) throw new Error('Missing review analysis key')
    store.updateProgress(key, store.requestGeneration, {
      phase: 'analyzing', stage: 'processingFiles', filesDone: 5, filesTotal: 10,
      stacksDone: 1, stacksTotal: 2, stacksPersisted: 0,
    })
    const task = tasks.tasks.find(candidate => candidate.id === id)
    expect(task?.detail).toContain('5 / 10 files')
    expect(task?.progress?.completed).toBeGreaterThan(0)
    expect(task?.progress?.total).toBe(100)
    expect(tasks.tasks.filter(candidate => candidate.kind === 'review-analysis')).toHaveLength(1)
    tasks.abandon(id)
  })

  it('keeps unresolved and unmeasured stages indeterminate', () => {
    expect(reviewTaskProgress({ phase: 'resolving' }, 'resolving')).toBeNull()
    expect(reviewTaskProgress({ phase: 'preparingRepository' }, 'preparingRepository')).toBeNull()
    expect(reviewTaskProgress({ phase: 'analyzing', stage: 'grouping' }, 'analyzing')).toBeNull()
    expect(reviewTaskProgress({ phase: 'analyzing' }, 'analyzing')).toBeNull()
    expect(reviewTaskProgress({ phase: 'analyzing', stage: 'saving', stacksTotal: 0 }, 'analyzing')).toBeNull()
    expect(reviewTaskProgress({ phase: 'analyzing', stage: 'processingFiles', filesDone: 0, filesTotal: 10 }, 'analyzing')).toBeNull()
    expect(reviewTaskProgress({ phase: 'analyzing', stage: 'processingFiles', filesDone: 1, filesTotal: 10 }, 'analyzing'))
      .toBeGreaterThan(0)
  })


  it('leaves the resolving phase after a reloaded webview loses its progress channel', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.fixtureAnalysis.mockImplementation(() => new Promise(() => {}))
      const store = useReviewAnalysisStore()
      const loading = store.load(review, headOid)
      expect(store.active.phase).toBe('resolving')
      expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await loading
      expect(store.active.loading).toBe(false)
      expect(store.active.phase).toBeNull()
      expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.connectionFailed)
    } finally {
      vi.useRealTimers()
    }
  })

  it('finishes an analysis request whose progress channel stops responding', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.analyzePullRequest.mockImplementation(() => new Promise(() => {}))
      const store = useReviewAnalysisStore()
      const analyzing = store.analyze(review, headOid)
      expect(store.active.analyzing).toBe(true)
      expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await analyzing
      expect(store.active.analyzing).toBe(false)
      expect(store.active.phase).toBeNull()
      expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.connectionFailed)
    } finally {
      vi.useRealTimers()
    }
  })

  it('uses the stored expansion list after false removes an override', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysisWithFile()))
    mockCommands.getReviewNodeExpansions.mockResolvedValue(ok([{ kind: 'file', fileId: 'request' }]))
    mockCommands.setReviewNodeExpanded.mockResolvedValue(ok({ nodeId: { kind: 'file', fileId: 'request' }, expanded: false }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(store.active.pageExpansions[0]?.has(expansionNodeKey({ kind: 'file', fileId: 'request' }))).toBe(true)
    await store.updateNodeExpanded({ scope: analysis().scope, nodeId: { kind: 'file', fileId: 'request' }, expanded: false })
    expect(store.active.pageExpansions[0]?.has(expansionNodeKey({ kind: 'file', fileId: 'request' }))).toBe(false)
  })

  it('maps an unrecognised failure to stable copy with no recovery', () => {
    expect(captureVariants).not.toContain('somethingElse')
    expect(reviewAnalysisMessage(captureRefusal('somethingElse')))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.providerFailed, recovery: null })
    expect(reviewAnalysisMessage(new Error('The provider is unreachable.')))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.loadFailed, recovery: null })
    expect(reviewAnalysisMessage('not an error'))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.loadFailed, recovery: null })
  })

  it('retains a failed review when its view unmounts', async () => {
    const { wrapper, store, toast } = await mountedFailure()
    const update = vi.spyOn(store, 'publishToastFailure')
    wrapper.unmount()
    expect(update).toHaveBeenCalledWith({ kind: 'unmount' })
    expect(useToastStore().items).toHaveLength(1)
    await store.analyze(review, headOid)
    expect(useToastStore().items).toHaveLength(1)
    await toast?.action?.run()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(2)
  })

  it.each(['dismiss', 'clear'] as const)('clears review failure state through the message %s action', async operation => {
    const { wrapper, store } = await mountedFailure(true, true)
    const messages = useMessagesStore()
    expect(Object.keys(store.active.pageErrors).length).toBeGreaterThanOrEqual(1)
    expect(messages.items.filter(item => item.identity.kind === 'review-analysis')).toHaveLength(1)
    const failedScopeKey = store.activeScopeKey
    expect(failedScopeKey).not.toBeNull()
    if (failedScopeKey === null) throw new Error('Failed review scope is missing')
    const panel = mount(GcMessages, { attachTo: document.body })
    await panel.get('[data-ui="messages.trigger"]').trigger('click')
    await flushPromises()
    const button = document.body.querySelector<HTMLButtonElement>(`[data-ui="messages.${operation}"]`)
    expect(button).not.toBeNull()
    button?.click()
    await flushPromises()
    expect(Object.keys(store.active.failures)).toHaveLength(0)
    expect(Object.keys(store.active.pageErrors)).toHaveLength(0)
    expect(store.active.error).toBeNull()
    store.publishToastFailure({ kind: 'mount' })
    expect(messages.items.filter(item => item.identity.kind === 'review-analysis')).toHaveLength(0)
    for (let index = 0; index <= REVIEW_RECORD_LIMIT; index += 1) {
      store.activate({ ...analysis().scope, pullRequestId: `dismissed-${index}` })
    }
    expect(Object.keys(store.records).length).toBeGreaterThan(0)
    expect(Object.keys(store.records)).toHaveLength(REVIEW_RECORD_LIMIT)
    expect(store.records[failedScopeKey]).toBeUndefined()
    panel.unmount()
    wrapper.unmount()
  })

  it('dismisses a failed review when navigation leaves the review route', async () => {
    const { wrapper, store, toast } = await mountedFailure(true)
    const update = vi.spyOn(store, 'publishToastFailure')
    const shell = useShellStore()
    shell.navigate({ view: 'settings', surface: shell.repositorySurface })
    await flushPromises()
    expect(shell.activeView).toBe('settings')
    expect(update).toHaveBeenCalledWith({ kind: 'unmount' })
    expect(useToastStore().items).toHaveLength(1)
    await toast?.action?.run()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
    wrapper.unmount()
  })

  it('dismisses a failure when the same head subsequently loads a file diff', async () => {
    const plan = analysis()
    plan.files = [reviewFile({ id: 'runtime', path: 'src/request.ts', previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Request',
      lineCoverage: { kind: 'complete' }, sectionTree: null })]
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    mockCommands.getReviewFileDiff.mockRejectedValueOnce(new ReviewAnalysisApiError({ code: 'transport', message: 'Connection lost' }))
    await store.ensureFileDiff('runtime')
    expect(useToastStore().items).toHaveLength(1)
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    const update = vi.spyOn(store, 'publishToastFailure')
    const state = await store.ensureFileDiff('runtime', true)
    expect(state.diff).not.toBeNull()
    expect(update).toHaveBeenCalledWith({ kind: 'success', review, headOid,
      source: JSON.stringify(['fileDiff', 'runtime']) })
    expect(useToastStore().items).toHaveLength(0)
  })

  it('keeps a failed file diff toast when another file diff succeeds', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
    const raw = "store operation 'review_analysis_save' has no column"
    mockCommands.getReviewFileDiff.mockRejectedValueOnce(new ReviewAnalysisApiError({ code: 'store', message: raw }))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.ensureFileDiff('a')
    const toast = useToastStore().items[0]
    expect(toast).toMatchObject({ kind: 'error', message: REVIEW_ANALYSIS_COPY.storageFailed })

    await store.ensureFileDiff('b')
    expect(store.active.fileDiffs.b?.diff).not.toBeNull()
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.storageFailed)
    expect(useToastStore().items).toHaveLength(1)
    expect(useToastStore().items[0]?.id).toBe(toast?.id)
  })

  it('keeps a failed density save toast when a file diff succeeds', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
    const raw = "store operation 'review_analysis_save' has no column"
    mockCommands.setReviewDensity.mockRejectedValue(new ReviewAnalysisApiError({ code: 'store', message: raw }))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    const toast = useToastStore().items[0]
    expect(toast).toMatchObject({ kind: 'error', message: REVIEW_ANALYSIS_COPY.storageFailed })

    await store.ensureFileDiff('a')
    expect(store.active.fileDiffs.a?.diff).not.toBeNull()
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.storageFailed)
    expect(useToastStore().items).toHaveLength(1)
    expect(useToastStore().items[0]?.id).toBe(toast?.id)
  })

  it('keeps earlier file diff failures until each failed file succeeds', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
    mockCommands.getReviewFileDiff
      .mockRejectedValueOnce(new ReviewAnalysisApiError({ code: 'transport', message: 'First diff failed' }))
      .mockRejectedValueOnce(new ReviewAnalysisApiError({ code: 'transport', message: 'Second diff failed' }))
      .mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.ensureFileDiff('a')
    await store.ensureFileDiff('b')
    expect(store.active.errorDetails).toBe('Second diff failed')
    expect(useToastStore().items).toHaveLength(2)
    expect(useToastStore().items[1]?.details).toBe('Second diff failed')

    await store.ensureFileDiff('b', true)
    expect(useToastStore().items).toHaveLength(1)
    expect(store.active.errorDetails).toBe('First diff failed')
    expect(useToastStore().items[0]?.details).toBe('First diff failed')
    await store.ensureFileDiff('a', true)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('dismisses the page failure when its page retry succeeds', async () => {
    const plan = analysis()
    plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: { code: 'transport', message: 'Page unavailable' } })
    await store.focusStack(2)
    expect(store.active.pageErrors[2]).toBeDefined()
    expect(useToastStore().items).toHaveLength(1)
    const update = vi.spyOn(store, 'publishToastFailure')
    await store.requestPage(2, true)
    expect(store.active.pageErrors[2]).toBeUndefined()
    expect(update).toHaveBeenCalledWith({ kind: 'success', review, headOid,
      source: JSON.stringify(['page', '2']) })
    expect(useToastStore().items).toHaveLength(0)
  })

  it('keeps pending page credentials out of page errors and messages', async () => {
    const plan = analysis()
    plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    mockCommands.getReviewAnalysisPage.mockRejectedValueOnce(new ReviewAnalysisApiError({
      code: CREDENTIAL_STORE_PENDING_CODE, message: 'waiting for approval',
    }))
    await store.focusStack(2)
    expect(store.active.pageWaiting[2]).toBe(true)
    expect(store.active.pageErrors[2]).toBeUndefined()
    expect(store.active.pageRecoveries[2]).toBeUndefined()
    expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    await store.requestPage(2)
    expect(store.active.pageWaiting[2]).toBeUndefined()
    expect(store.active.pages[2]).toBeDefined()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('retries a busy page without a focus event and loads it', async () => {
    const plan = analysis()
    plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    let attempts = 0
    mockCommands.getReviewAnalysisPage.mockImplementation(async (_context: WorkspaceReview, ordinal: number) => {
      if (ordinal === 2 && attempts++ === 0) return { status: 'error', error: { code: INDEX_BUSY_ERROR_CODE, message: 'Workers busy' } }
      return ok(pages[ordinal])
    })
    vi.useFakeTimers()
    try {
      const loading = store.focusStack(2)
      await vi.advanceTimersByTimeAsync(0)
      expect(store.active.pageWaiting[2]).toBeUndefined()
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'review-analysis-page')).toHaveLength(1)
      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(REVIEW_READ_BUSY_BACKOFF_MS)
      await loading
      expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 2)).toHaveLength(2)
      expect(store.active.pages[2]).toBeDefined()
      expect(store.active.pageErrors[2]).toBeUndefined()
      expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('keeps a busy node expansion queued past its retry bound and loads its page', async () => {
    const plan = analysis()
    plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    let attempts = 0
    mockCommands.getReviewNodeExpansions.mockImplementation(async (_scope: ReviewAnalysisScope, ordinal: number) => {
      if (ordinal === 2 && attempts++ < REVIEW_READ_BUSY_MAX_ATTEMPTS + 1) {
        return { status: 'error', error: { code: IPC_SCHEDULER_SATURATED_ERROR_CODE, message: 'Workers busy' } }
      }
      return ok([])
    })
    vi.useFakeTimers()
    try {
      const loading = store.focusStack(2)
      await vi.advanceTimersByTimeAsync(0)
      expect(store.active.pageWaiting[2]).toBeUndefined()
      expect(useMessagesStore().items).toHaveLength(0)
      for (let attempt = 1; attempt < REVIEW_READ_BUSY_MAX_ATTEMPTS; attempt += 1) {
        await vi.advanceTimersByTimeAsync(REVIEW_READ_BUSY_BACKOFF_MS * REVIEW_READ_BUSY_RETRY_MULTIPLIER ** (attempt - 1))
      }
      expect(mockCommands.getReviewNodeExpansions.mock.calls.filter(([, ordinal]) => ordinal === 2))
        .toHaveLength(REVIEW_READ_BUSY_MAX_ATTEMPTS)
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'review-analysis-page')).toHaveLength(1)
      expect(useMessagesStore().items).toHaveLength(0)
      const cappedDelay = REVIEW_READ_BUSY_BACKOFF_MS
        * REVIEW_READ_BUSY_RETRY_MULTIPLIER ** (REVIEW_READ_BUSY_MAX_ATTEMPTS - 2)
      await vi.advanceTimersByTimeAsync(cappedDelay * 2)
      await loading
      expect(mockCommands.getReviewNodeExpansions.mock.calls.filter(([, ordinal]) => ordinal === 2))
        .toHaveLength(REVIEW_READ_BUSY_MAX_ATTEMPTS + 2)
      expect(store.active.pages[2]).toBeDefined()
      expect(store.active.pageErrors[2]).toBeUndefined()
      expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it.each([
    ['cancelled', 'cancelled'],
    ['job cancelled', 'job_cancelled'],
    ['superseded', 'superseded'],
    ['job superseded', 'job_superseded'],
  ])('settles a %s page read as cancelled and lets a new read own the unit', async (_name, code) => {
    const plan = analysis()
    plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    let attempts = 0
    mockCommands.getReviewAnalysisPage.mockImplementation(async (_context: WorkspaceReview, ordinal: number) => {
      if (ordinal === 2 && attempts++ === 0) return { status: 'error', error: { code, message: 'Read stopped' } }
      return ok(pages[ordinal])
    })
    await store.focusStack(2)
    expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 2)).toHaveLength(1)
    expect(store.active.pageWaiting[2]).toBeUndefined()
    expect(store.active.pageErrors[2]).toBeUndefined()
    expect(useBackgroundTasksStore().completed.filter(task => task.kind === 'review-analysis-page'))
      .toMatchObject([{ outcome: 'cancelled' }])
    expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'credential-approval')).toHaveLength(0)
    expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
    await store.requestPage(2)
    expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 2)).toHaveLength(2)
    expect(store.active.pages[2]).toBeDefined()
    expect(store.active.pageWaiting[2]).toBeUndefined()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps the superseding page read active after the older read is cancelled', async () => {
    const plan = analysis()
    plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    let finishOld!: (value: unknown) => void
    let attempts = 0
    mockCommands.getReviewAnalysisPage.mockImplementation(async (_context: WorkspaceReview, ordinal: number) => {
      if (ordinal === 2 && attempts++ === 0) return new Promise(resolve => { finishOld = resolve })
      return ok(pages[ordinal])
    })
    const old = store.requestPage(2)
    await flushPromises()
    expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 2)).toHaveLength(1)
    store.invalidatePageRequests(store.active)
    expect(useBackgroundTasksStore().completed.filter(task => task.kind === 'review-analysis-page'))
      .toMatchObject([{ outcome: 'cancelled' }])
    const replacement = store.requestPage(2, true)
    await replacement
    finishOld({ status: 'error', error: { code: 'job_superseded', message: 'Older read stopped' } })
    await old
    expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 2)).toHaveLength(2)
    expect(store.active.pages[2]).toBeDefined()
    expect(store.active.pageWaiting[2]).toBeUndefined()
    expect(store.active.pageErrors[2]).toBeUndefined()
    expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps a busy page queued past its retry bound and loads it without a failure', async () => {
    const plan = analysis()
    plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    let attempts = 0
    mockCommands.getReviewAnalysisPage.mockImplementation(async (_context: WorkspaceReview, ordinal: number) => ordinal === 2
      && attempts++ < REVIEW_READ_BUSY_MAX_ATTEMPTS + 1
      ? { status: 'error', error: { code: INDEX_BUSY_ERROR_CODE, message: 'Workers busy' } } : ok(pages[ordinal]))
    vi.useFakeTimers()
    try {
      const loading = store.focusStack(2)
      await vi.advanceTimersByTimeAsync(0)
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'review-analysis-page')).toHaveLength(1)
      expect(useMessagesStore().items).toHaveLength(0)
      for (let attempt = 1; attempt < REVIEW_READ_BUSY_MAX_ATTEMPTS; attempt += 1) {
        await vi.advanceTimersByTimeAsync(REVIEW_READ_BUSY_BACKOFF_MS * REVIEW_READ_BUSY_RETRY_MULTIPLIER ** (attempt - 1))
      }
      expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 2))
        .toHaveLength(REVIEW_READ_BUSY_MAX_ATTEMPTS)
      expect(store.active.pageWaiting[2]).toBeUndefined()
      expect(store.active.pageErrors[2]).toBeUndefined()
      expect(useBackgroundTasksStore().tasks.filter(task => task.kind === 'review-analysis-page')).toHaveLength(1)
      expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
      const cappedDelay = REVIEW_READ_BUSY_BACKOFF_MS
        * REVIEW_READ_BUSY_RETRY_MULTIPLIER ** (REVIEW_READ_BUSY_MAX_ATTEMPTS - 2)
      await vi.advanceTimersByTimeAsync(cappedDelay * 2)
      await loading
      expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 2))
        .toHaveLength(REVIEW_READ_BUSY_MAX_ATTEMPTS + 2)
      expect(store.active.pages[2]).toBeDefined()
      expect(store.active.pageErrors[2]).toBeUndefined()
      expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('abandons a busy page read after its scope expires without a failure', async () => {
    const plan = analysis()
    plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    mockCommands.getReviewAnalysisPage.mockImplementation(async (_context: WorkspaceReview, ordinal: number) => ordinal === 2
      ? { status: 'error', error: { code: INDEX_BUSY_ERROR_CODE, message: 'Workers busy' } } : ok(pages[ordinal]))
    vi.useFakeTimers()
    try {
      const loading = store.focusStack(2)
      await vi.advanceTimersByTimeAsync(0)
      expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 2)).toHaveLength(1)
      store.invalidatePageRequests(store.active)
      await vi.advanceTimersByTimeAsync(REVIEW_READ_BUSY_BACKOFF_MS)
      await loading
      expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 2)).toHaveLength(1)
      expect(store.active.pageErrors[2]).toBeUndefined()
      expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('retains the failed head when a new head becomes active', async () => {
    mockCommands.analyzePullRequest.mockRejectedValue(new ReviewAnalysisApiError({ code: 'transport', message: 'Connection lost' }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis('3'.repeat(headOid.length))))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    expect(useToastStore().items).toHaveLength(1)
    const update = vi.spyOn(store, 'publishToastFailure')
    await store.load(review, '3'.repeat(headOid.length))
    expect(update).toHaveBeenCalledWith({ kind: 'switch', review })
    expect(useToastStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
  })

  it('retains the failed review when its tab closes', async () => {
    mockCommands.analyzePullRequest.mockRejectedValue(new ReviewAnalysisApiError({ code: 'transport', message: 'Connection lost' }))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    expect(useToastStore().items).toHaveLength(1)
    const update = vi.spyOn(store, 'publishToastFailure')
    store.closeReview(review)
    expect(update).toHaveBeenCalledWith({ kind: 'close', review })
    expect(useToastStore().items).toHaveLength(1)
  })

  it('retains the failed review when another PR becomes active', async () => {
    mockCommands.analyzePullRequest.mockRejectedValue(new ReviewAnalysisApiError({ code: 'transport', message: 'Connection lost' }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    expect(useToastStore().items).toHaveLength(1)
    const nextReview = { ...review, number: review.number + 1 }
    const update = vi.spyOn(store, 'publishToastFailure')
    await store.load(nextReview, headOid)
    expect(update).toHaveBeenCalledWith({ kind: 'switch', review: nextReview })
    expect(useToastStore().items).toHaveLength(1)
  })

  it('renders committed stack pages while publication continues', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const plan = visibleDiffAnalysis()
      plan.stacks = [
        reviewStack({ id: 'first-stack', title: 'First', explanation: '', fileIds: ['a'] }),
        reviewStack({ id: 'second-stack', title: 'Second', explanation: '', fileIds: ['b', 'c'] }),
      ]
      plan.fileTree = plan.stacks.map(stack => ({ stackId: stack.id, tree: { branches: [] } }))
      const complete = paged(plan)
      const snapshots = [
        { ...complete, pendingStackIds: [...complete.stackIds], complete: false },
        { ...complete, pendingStackIds: [complete.stackIds[1]!], complete: false },
        complete,
      ]
      let reads = 0
      mockCommands.getReviewAnalysisManifest.mockImplementation(async () => ok(snapshots[Math.min(reads++, snapshots.length - 1)]))
      mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => ok(pages[ordinal]))
      mockCommands.getReviewPrecomputeProgress.mockImplementation(async () => ok(reads >= snapshots.length - 1 ? null : {
        phase: 'analyzing', filesDone: 3, filesTotal: 3,
        stacksDone: 2, stacksTotal: 2, stacksPersisted: 1,
      }))
      const store = useReviewAnalysisStore()
      await store.load(review, headOid)
      expect(store.active.analysis?.stacks).toHaveLength(0)
      expect(store.active.analyzing).toBe(true)
      await vi.advanceTimersByTimeAsync(REVIEW_PRECOMPUTE_POLL_MS)
      await flushPromises()
      expect(store.active.analysis?.stacks.map(stack => stack.id)).toEqual(['first-stack'])
      expect(store.active.analyzing).toBe(true)
      expect(store.active.progress?.stacksPersisted).toBe(1)
      await vi.advanceTimersByTimeAsync(REVIEW_PRECOMPUTE_POLL_MS)
      await flushPromises()
      expect(store.active.analysis?.stacks.map(stack => stack.id)).toEqual(['first-stack', 'second-stack'])
      expect(store.active.analyzing).toBe(false)
    } finally {
      vi.useRealTimers()
    }
  })

  it('polls the manifest after analysis admission returns before precompute finishes', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      mockCommands.analyzePullRequest.mockResolvedValue(ok(null))
      mockCommands.getReviewAnalysisManifest.mockResolvedValueOnce(ok(null))
        .mockResolvedValueOnce(ok(paged(analysis())))
      mockCommands.getReviewPrecomputeProgress.mockResolvedValueOnce(ok({
        phase: 'analyzing', filesDone: 1, filesTotal: 3,
        stacksDone: 0, stacksTotal: 1, stacksPersisted: 0,
      })).mockResolvedValue(ok(null))
      const store = useReviewAnalysisStore()
      const pending = store.analyze(review, headOid)
      await vi.advanceTimersByTimeAsync(0)
      expect(store.active.analyzing).toBe(true)
      expect(store.active.error).toBeNull()
      expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledTimes(1)
      await vi.advanceTimersByTimeAsync(REVIEW_PRECOMPUTE_POLL_MS)
      await pending
      expect(store.active.manifest?.scope.headOid).toBe(headOid)
      expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledTimes(2)
    } finally {
      vi.useRealTimers()
    }
  })

  it('waits for a running precompute and then reads the persisted manifest', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
      mockCommands.getReviewAnalysisManifest.mockResolvedValueOnce(ok(null))
      mockCommands.getReviewPrecomputeProgress.mockResolvedValueOnce(ok({
        phase: 'analyzing', filesDone: 1200, filesTotal: 3145,
        stacksDone: 2, stacksTotal: 8, stacksPersisted: 1,
      })).mockResolvedValue(ok(null))
      const store = useReviewAnalysisStore()
      const loading = store.load(review, headOid)
      await vi.advanceTimersByTimeAsync(0)
      expect(store.active.loading).toBe(true)
      expect(store.active.progress?.filesDone).toBe(1200)
      expect(mockCommands.getReviewPrecomputeProgress).toHaveBeenCalledWith(review, headOid)
      await vi.advanceTimersByTimeAsync(REVIEW_PRECOMPUTE_POLL_MS)
      await loading
      expect(store.active.manifest?.scope.headOid).toBe(headOid)
      expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledTimes(2)
    } finally {
      vi.useRealTimers()
    }
  })

  it('keeps waiting beyond the progress timeout while precompute remains active', async () => {
    vi.useFakeTimers()
    try {
      let manifestReady = false
      mockCommands.getReviewAnalysisManifest.mockImplementation(async () => manifestReady
        ? ok(paged(analysis()))
        : ok(null))
      mockCommands.getReviewPrecomputeProgress.mockResolvedValue(ok({
        phase: 'analyzing', filesDone: 1200, filesTotal: 3145,
        stacksDone: 2, stacksTotal: 8, stacksPersisted: 1,
      }))
      const store = useReviewAnalysisStore()
      const loading = store.load(review, headOid)
      await Promise.resolve()
      await Promise.resolve()
      await vi.advanceTimersByTimeAsync(
        REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS + REVIEW_PRECOMPUTE_POLL_MS * 2,
      )
      expect(store.active.loading).toBe(true)
      expect(store.active.error).toBeNull()
      expect(store.active.progress?.filesDone).toBe(1200)
      manifestReady = true
      await vi.advanceTimersByTimeAsync(REVIEW_PRECOMPUTE_POLL_MS)
      await loading
      expect(store.active.manifest?.scope.headOid).toBe(headOid)
      expect(store.active.error).toBeNull()
    } finally {
      vi.useRealTimers()
    }
  })

  it('subscribes retry to a sync job while the automatic manifest load is in flight', async () => {
    let releaseLoad!: (value: unknown) => void
    mockCommands.getReviewAnalysisManifest.mockImplementationOnce(() => new Promise(resolve => { releaseLoad = resolve }))
    mockCommands.analyzePullRequest.mockRejectedValueOnce(captureRefusal('headMoved'))
      .mockResolvedValueOnce(ok(paged(analysis())))
    const store = useReviewAnalysisStore()
    const opening = store.load(review, headOid)
    expect(store.active.loading).toBe(true)
    await store.analyze(review, headOid)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(2)
    expect(store.active.error).toBeNull()
    expect(store.active.analysis?.scope.headOid).toBe(headOid)
    releaseLoad(ok(paged(analysis())))
    await opening
    expect(store.active.error).toBeNull()
  })

  it('keeps analyzing progress monotonic when a manifest poll reports resolving', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      mockCommands.getReviewAnalysisManifest.mockImplementation(async (_review, channel) => {
        channel.onmessage({ phase: 'resolving' })
        channel.onmessage({
          phase: 'analyzing', filesDone: 1, filesTotal: 10,
          stacksDone: 0, stacksTotal: 3, stacksPersisted: 0,
        })
        return ok(null)
      })
      mockCommands.getReviewPrecomputeProgress.mockResolvedValue(ok({
        phase: 'analyzing', filesDone: 7, filesTotal: 10,
        stacksDone: 1, stacksTotal: 3, stacksPersisted: 0,
      }))
      const store = useReviewAnalysisStore()
      const loading = store.load(review, headOid)
      await vi.advanceTimersByTimeAsync(0)
      expect(store.active.progress?.filesDone).toBe(7)
      vi.advanceTimersByTime(REVIEW_PRECOMPUTE_POLL_MS)
      await Promise.resolve()
      await Promise.resolve()
      expect(store.active.phase).toBe('analyzing')
      expect(store.active.progress?.filesDone).toBe(7)
      store.closeReview(review)
      await loading
    } finally {
      vi.useRealTimers()
    }
  })

  it('reports the precompute diagnostic when its progress query fails', async () => {
    mockCommands.getReviewAnalysisManifest.mockResolvedValue(ok(null))
    mockCommands.getReviewPrecomputeProgress.mockResolvedValue({
      status: 'error', error: { code: 'validation', message: 'authoritative diff failed' },
    })
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.invalidPayload)
    expect(useToastStore().items[0]?.details).toBe('authoritative diff failed')
    expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledTimes(1)
  })

  it('restores persisted density and expansion overrides from the returned local scope', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysisWithFile()))
    mockCommands.getReviewDensity.mockResolvedValue(ok('10x'))
    mockCommands.getReviewNodeExpansions.mockResolvedValue(ok([{ kind: 'file', fileId: 'request' }]))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledWith(review, expect.objectContaining({ onmessage: expect.any(Function) }))
    expect(mockCommands.getReviewDensity).toHaveBeenCalledWith('account-1')
    expect(mockCommands.getReviewNodeExpansions).toHaveBeenCalledWith(analysis().scope, 0)
    expect(store.active.density).toBe('10x')
    expect(store.active.pageExpansions[0]?.has(expansionNodeKey({ kind: 'file', fileId: 'request' }))).toBe(true)
  })

  it('settles lost preference reads and allows a later load to retry', async () => {
    vi.useFakeTimers()
    try {
      mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysisWithFile()))
      mockCommands.getReviewDensity.mockImplementationOnce(() => new Promise(() => {}))
      mockCommands.getReviewNodeExpansions.mockImplementationOnce(() => new Promise(() => {}))
      const store = useReviewAnalysisStore()
      const loading = store.load(review, headOid)
      await vi.advanceTimersByTimeAsync(0)
      expect(store.active.preferencesLoading).toBe(true)
      expect(mockCommands.getReviewDensity).toHaveBeenCalledTimes(1)
      expect(mockCommands.getReviewNodeExpansions).toHaveBeenCalledTimes(1)

      await vi.advanceTimersByTimeAsync(REVIEW_ANALYSIS_PROGRESS_TIMEOUT_MS)
      await loading
      expect(store.active.preferencesLoading).toBe(false)
      const failures = useToastStore().items
      expect(failures).toHaveLength(2)
      expect(failures.some(item => item.kind === 'error' && item.message === REVIEW_ANALYSIS_COPY.connectionFailed)).toBe(true)

      await store.load(review, headOid)
      expect(mockCommands.getReviewDensity).toHaveBeenCalledTimes(2)
      expect(mockCommands.getReviewNodeExpansions).toHaveBeenCalledTimes(2)
      expect(store.active.preferencesLoading).toBe(false)
      expect(useToastStore().items).toEqual([])
    } finally {
      vi.useRealTimers()
    }
  })

  it('blocks density changes until the persisted preference has loaded', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let finishRead!: (value: unknown) => void
    mockCommands.getReviewDensity.mockImplementation(() => new Promise((resolve) => { finishRead = resolve }))
    mockCommands.setReviewDensity.mockResolvedValue(ok('10x'))
    const store = useReviewAnalysisStore()
    const loading = store.load(review, headOid)
    await vi.waitFor(() => expect(store.active.preferencesLoading).toBe(true))

    await store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    expect(store.active.density).toBe('1x')
    expect(mockCommands.setReviewDensity).not.toHaveBeenCalled()

    finishRead(ok('0.1x'))
    await loading
    expect(store.active.preferencesLoading).toBe(false)
    expect(store.active.density).toBe('0.1x')
    await store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    expect(store.active.density).toBe('10x')
    expect(mockCommands.setReviewDensity).toHaveBeenCalledTimes(1)
  })

  it('selects density while saving and restores it when saving fails', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let rejectDensity!: (reason: Error) => void
    mockCommands.setReviewDensity.mockImplementation(() => new Promise((_resolve, reject) => { rejectDensity = reject }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)

    const saving = store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    expect(store.active.density).toBe('10x')

    rejectDensity(new Error('save failed'))
    await saving
    expect(store.active.density).toBe('1x')
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.loadFailed)
    expect(useToastStore().items[0]).toMatchObject({ kind: 'error', message: REVIEW_ANALYSIS_COPY.loadFailed })
  })

  it('restores the confirmed density after two pending selections both fail', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.setReviewDensity.mockRejectedValue(new Error('save failed'))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)

    const first = store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    const second = store.updateDensity({ providerAccountId: 'account-1', density: '0.1x' })
    expect(store.active.density).toBe('0.1x')

    await Promise.all([first, second])
    expect(store.active.density).toBe('1x')
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.loadFailed)
    expect(useToastStore().items).toHaveLength(1)
  })

  it('waits for the earlier density write before persisting a later selection', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let finishFirst!: (value: unknown) => void
    mockCommands.setReviewDensity
      .mockImplementationOnce(() => new Promise((resolve) => { finishFirst = resolve }))
      .mockResolvedValueOnce(ok('0.1x'))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)

    const first = store.updateDensity({ providerAccountId: 'account-1', density: '10x' })
    const second = store.updateDensity({ providerAccountId: 'account-1', density: '0.1x' })
    expect(store.active.density).toBe('0.1x')
    expect(mockCommands.setReviewDensity).toHaveBeenCalledTimes(1)

    finishFirst(ok('10x'))
    await Promise.all([first, second])
    expect(mockCommands.setReviewDensity.mock.calls.map(([request]) => request.density)).toEqual(['10x', '0.1x'])
    expect(store.active.density).toBe('0.1x')
  })

  it('collapses a section by updating only its page expansion Set', async () => {
    const expandedSectionCount = 256
    const plan = analysisWithFile()
    const file = plan.files[0]
    if (file === undefined) throw new Error('review file fixture is missing')
    file.sectionTree = {
      sections: Array.from({ length: expandedSectionCount }, (_, ordinal) => reviewSection({
        id: `section-${ordinal}`, title: `Section ${ordinal}`, reviewPriority: 'primary' as const,
        changeKind: 'runtime' as const, explanation: '', changedLineRanges: [],
      })),
      branches: [],
    }
    const expandedSections = Array.from({ length: expandedSectionCount }, (_, ordinal) => ({
      kind: 'section' as const, fileId: 'request', sectionId: `section-${ordinal}`,
    }))
    const nodeId = expandedSections[0]
    if (nodeId === undefined) throw new Error('expanded section fixture is missing')
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    mockCommands.getReviewNodeExpansions.mockResolvedValue(ok(expandedSections))
    mockCommands.setReviewNodeExpanded.mockResolvedValue(ok({ nodeId, expanded: false }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const pageExpansions = store.active.pageExpansions[0]
    expect(pageExpansions).toBeInstanceOf(Set)
    expect(pageExpansions?.size).toBe(expandedSectionCount)
    expect('expandedNodes' in store.active).toBe(false)
    const reads = mockCommands.getReviewNodeExpansions.mock.calls.length
    await store.updateNodeExpanded({ scope: plan.scope, nodeId, expanded: false })
    expect(store.active.pageExpansions[0]).toBe(pageExpansions)
    expect(pageExpansions?.size).toBe(expandedSectionCount - 1)
    expect(pageExpansions?.has(expansionNodeKey(nodeId))).toBe(false)
    expect(mockCommands.getReviewNodeExpansions).toHaveBeenCalledTimes(reads)
  })

  it('toggles a section without scanning a large loaded stack', async () => {
    const fileCount = 3_145
    const plan = analysis()
    plan.files = Array.from({ length: fileCount }, (_, ordinal) => reviewFile({
      id: `file-${ordinal}`, path: `src/file-${ordinal}.ts`, previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
      lineCoverage: { kind: 'complete' }, sectionTree: ordinal === fileCount - 1 ? {
        sections: [{ id: 'section-main', title: 'Main', reviewPriority: 'primary',
          changeKind: 'runtime', explanation: '', changedLineRanges: [] }], branches: [],
      } : null,
    }))
    plan.stacks = [reviewStack({ id: 'stack-main', title: 'Main', explanation: '', fileIds: plan.files.map(file => file.id) })]
    const nodeId = { kind: 'section' as const, fileId: `file-${fileCount - 1}`, sectionId: 'section-main' }
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    mockCommands.getReviewNodeExpansions.mockResolvedValue(ok([nodeId]))
    mockCommands.setReviewNodeExpanded.mockResolvedValue(ok({ nodeId, expanded: false }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const page = store.active.pages[0]
    if (page === undefined) throw new Error('review page fixture is missing')
    expect(page.stack.fileIds).toHaveLength(fileCount)
    const includes = vi.spyOn(page.stack.fileIds, 'includes')
    await store.updateNodeExpanded({ scope: plan.scope, nodeId, expanded: false })
    expect(includes).not.toHaveBeenCalled()
    expect(store.active.pageExpansions[0]?.has(expansionNodeKey(nodeId))).toBe(false)
  })

  it('records a failed expansion write and shows a mapped toast', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysisWithFile()))
    mockCommands.getReviewNodeExpansions.mockResolvedValue(ok([]))
    mockCommands.setReviewNodeExpanded.mockRejectedValue(new Error('storage unavailable'))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)

    await store.updateNodeExpanded({ scope: analysis().scope, nodeId: { kind: 'file', fileId: 'request' }, expanded: true })

    expect(store.active.pageExpansions[0]?.size).toBe(0)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.loadFailed)
    expect(useToastStore().items).toEqual([expect.objectContaining({
      kind: 'error', message: REVIEW_ANALYSIS_COPY.loadFailed,
    })])
  })

  it('keeps failed expansion nodes separate until each node succeeds', async () => {
    const plan = analysisWithFile()
    plan.files.push(reviewFile({ id: 'guide', path: 'docs/guide.md', previousPath: null,
      reviewPriority: 'secondary', changeKind: 'docs', explanation: '',
      lineCoverage: { kind: 'complete' }, sectionTree: null }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    mockCommands.getReviewNodeExpansions.mockResolvedValue(ok([]))
    mockCommands.setReviewNodesExpanded.mockRejectedValue(new Error('storage unavailable'))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const first = { kind: 'file' as const, fileId: 'request' }
    const second = { kind: 'file' as const, fileId: 'guide' }

    await store.updateNodesExpanded({ scope: plan.scope, nodeIds: [first, second], expanded: true })
    const messages = useMessagesStore()
    const failures = messages.items.filter(item => item.failure?.kind === 'review-analysis')
    expect(failures).toHaveLength(2)
    expect(new Set(failures.map(item => item.identity.subject)).size).toBe(2)
    expect(Object.keys(store.active.failures)).toHaveLength(2)
    const retained = failures.find(item => item.identity.subject.includes('guide'))
    expect(retained).toBeDefined()

    mockCommands.setReviewNodeExpanded.mockResolvedValueOnce(ok({ nodeId: first, expanded: true }))
      .mockResolvedValueOnce(ok({ nodeId: second, expanded: true }))
    await store.updateNodeExpanded({ scope: plan.scope, nodeId: first, expanded: true })
    expect(messages.items.filter(item => item.failure?.kind === 'review-analysis')).toMatchObject([{ id: retained?.id }])
    expect(Object.keys(store.active.failures)).toHaveLength(1)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.loadFailed)

    await store.updateNodeExpanded({ scope: plan.scope, nodeId: second, expanded: true })
    expect(messages.items.filter(item => item.failure?.kind === 'review-analysis')).toHaveLength(0)
    expect(Object.keys(store.active.failures)).toHaveLength(0)
    expect(store.active.error).toBeNull()
  })

  it('reads expansion overrides by loaded stack and drops evicted stack overrides', async () => {
    const stackCount = REVIEW_PAGE_WINDOW_RADIUS * 2 + 3
    const plan = analysis()
    plan.files = Array.from({ length: stackCount }, (_, ordinal) => reviewFile({
      id: `file-${ordinal}`, path: `src/file-${ordinal}.ts`, previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
      lineCoverage: { kind: 'complete' }, sectionTree: null,
    }))
    plan.stacks = plan.files.map((file, ordinal) => reviewStack({
      id: `stack-${ordinal}`, title: `Stack ${ordinal}`, explanation: '', fileIds: [file.id],
    }))
    expect(plan.stacks.length).toBeGreaterThan(REVIEW_PAGE_WINDOW_RADIUS * 2 + 1)
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    mockCommands.getReviewNodeExpansions.mockImplementation(async (_scope, ordinal: number) =>
      ok([{ kind: 'file', fileId: `file-${ordinal}` }]))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(mockCommands.getReviewNodeExpansions.mock.calls.map(([, ordinal]) => ordinal)).toEqual([0, 1])
    expect(Object.values(store.active.pageExpansions).flatMap(nodes => [...nodes]).sort())
      .toEqual(['file-0', 'file-1'].map(fileId => expansionNodeKey({ kind: 'file', fileId })).sort())

    await store.focusStack(stackCount - 1)
    expect(Object.keys(store.active.pageExpansions).map(Number).sort()).toEqual([stackCount - 2, stackCount - 1])
    expect(Object.values(store.active.pageExpansions).flatMap(nodes => [...nodes]).sort())
      .toEqual([stackCount - 2, stackCount - 1].map(ordinal => expansionNodeKey({ kind: 'file', fileId: `file-${ordinal}` })).sort())

    const reads = mockCommands.getReviewNodeExpansions.mock.calls.length
    const nodeId = { kind: 'file' as const, fileId: `file-${stackCount - 1}` }
    mockCommands.setReviewNodeExpanded.mockResolvedValue(ok({ nodeId, expanded: false }))
    await store.updateNodeExpanded({ scope: plan.scope, nodeId, expanded: false })
    expect(mockCommands.getReviewNodeExpansions).toHaveBeenCalledTimes(reads)
    expect(Object.values(store.active.pageExpansions).flatMap(nodes => [...nodes]))
      .toEqual([expansionNodeKey({ kind: 'file', fileId: `file-${stackCount - 2}` })])
  })

  it('drops a late response for a previous review head', async () => {
    let resolveFirst!: (value: unknown) => void
    mockCommands.fixtureAnalysis.mockImplementationOnce(() => new Promise((resolve) => { resolveFirst = resolve }))
    mockCommands.fixtureAnalysis.mockResolvedValueOnce(ok(analysis('3'.repeat(40))))
    const store = useReviewAnalysisStore()
    const first = store.load(review, headOid)
    const second = store.load(review, '3'.repeat(40))
    resolveFirst(ok(analysis()))
    await Promise.all([first, second])
    expect(store.active.analysis?.scope.headOid).toBe('3'.repeat(40))
  })

  it('restarts a saved plan whose head differs from the open review', async () => {
    const nextHeadOid = '3'.repeat(headOid.length)
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis(nextHeadOid)))
    mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(analysis(nextHeadOid))))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
    expect(store.active.analysis?.scope.headOid).toBe(nextHeadOid)
    expect(store.active.error).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('restarts when a manifest read reports a head move', async () => {
    const nextHeadOid = '3'.repeat(headOid.length)
    mockCommands.getReviewAnalysisManifest.mockRejectedValueOnce(captureRefusal('headMoved'))
    mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(analysis(nextHeadOid))))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
    expect(store.active.analysis?.scope.headOid).toBe(nextHeadOid)
    expect(store.active.headRestartCount).toBe(1)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('restarts on a new head found by a publication manifest with the same generation', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const nextHeadOid = '3'.repeat(headOid.length)
      const first = paged(analysis())
      first.complete = false
      first.pendingStackIds = [...first.stackIds]
      const replacement = paged(analysis(nextHeadOid))
      expect(replacement.generation).toBe(first.generation)
      mockCommands.getReviewAnalysisManifest.mockResolvedValueOnce(ok(first)).mockResolvedValueOnce(ok(replacement))
      mockCommands.analyzePullRequest.mockResolvedValue(ok(replacement))
      const store = useReviewAnalysisStore()
      await store.load(review, headOid)
      expect(store.active.analyzing).toBe(true)
      await vi.advanceTimersByTimeAsync(REVIEW_PRECOMPUTE_POLL_MS)
      await flushPromises()
      expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
      expect(store.active.analysis?.scope.headOid).toBe(nextHeadOid)
      expect(store.active.headRestartCount).toBe(1)
      expect(useMessagesStore().items).toHaveLength(0)
    } finally {
      vi.useRealTimers()
    }
  })

  it('restarts when a page generation reveals a manifest for a new head', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysisWithFile()))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const originalPage = store.active.pages[REVIEW_FIRST_PAGE_ORDINAL]
    expect(originalPage).toBeDefined()
    if (originalPage === undefined) throw new Error('Initial page fixture is missing')
    const nextHeadOid = '3'.repeat(headOid.length)
    const replacement = paged(analysis(nextHeadOid))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis(nextHeadOid)))
    mockCommands.analyzePullRequest.mockResolvedValue(ok(replacement))
    mockCommands.getReviewAnalysisPage.mockResolvedValueOnce(ok({ ...originalPage, generation: 'replacement-generation' }))
    store.active.pages = {}
    store.active.analysis = null
    await store.requestPage(REVIEW_FIRST_PAGE_ORDINAL, true)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
    expect(activeAnalysisHeadOid()).toBe(nextHeadOid)
    expect(store.active.headRestartCount).toBe(1)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('restarts when a page chunk reports a head move', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysisWithFile()))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const nextHeadOid = '3'.repeat(headOid.length)
    mockCommands.getReviewAnalysisPage.mockRejectedValueOnce(captureRefusal('headMoved'))
    mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(analysis(nextHeadOid))))
    store.active.pages = {}
    store.active.analysis = null
    await store.requestPage(REVIEW_FIRST_PAGE_ORDINAL, true)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
    expect(activeAnalysisHeadOid()).toBe(nextHeadOid)
    expect(store.active.headRestartCount).toBe(1)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('restarts analysis when capture returns a newer head and completes its background job', async () => {
    const nextHeadOid = '3'.repeat(headOid.length)
    let releaseRestart!: (value: unknown) => void
    mockCommands.analyzePullRequest.mockResolvedValueOnce(ok(paged(analysis(nextHeadOid))))
      .mockImplementationOnce(() => new Promise(resolve => { releaseRestart = resolve }))
    const store = useReviewAnalysisStore()
    const running = store.retryTrackedAnalysis(review, headOid)
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(2)
    expect(store.active.analyzing).toBe(true)
    expect(store.activeHeadOid).toBe(nextHeadOid)
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.detail).toContain(REVIEW_ANALYSIS_COPY.headRestarted)
    expect(useMessagesStore().items).toHaveLength(0)
    releaseRestart(ok(paged(analysis(nextHeadOid))))
    await running
    expect(store.active.analyzing).toBe(false)
    expect(store.active.analysis?.scope.headOid).toBe(nextHeadOid)
    expect(store.active.error).toBeNull()
    expect(tasks.tasks).toHaveLength(0)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('retains the old head failure when a replacement head starts', async () => {
    const nextHeadOid = '3'.repeat(headOid.length)
    const plan = analysisWithFile()
    const nextPlan = { ...plan, scope: { ...plan.scope, headOid: nextHeadOid } }
    let finishRetry!: (value: unknown) => void
    let finishReplacement!: (value: unknown) => void
    let finishPage!: (value: unknown) => void
    mockCommands.analyzePullRequest.mockRejectedValueOnce(new ReviewAnalysisApiError({ code: 'transport', message: 'Connection lost' }))
      .mockImplementationOnce(() => new Promise(resolve => { finishRetry = resolve }))
      .mockImplementationOnce(() => new Promise(resolve => { finishReplacement = resolve }))
    mockCommands.getReviewAnalysisPage.mockImplementationOnce(() => new Promise(resolve => { finishPage = resolve }))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    const message = useMessagesStore().items[0]
    expect(message?.action?.label).toBe(REVIEW_ANALYSIS_COPY.retry)
    const retry = message?.action?.run()
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    const taskId = tasks.tasks.find(task => task.kind === 'review-analysis')?.id
    expect(taskId).toBeDefined()

    const replacement = store.restartForNewHead(review, nextHeadOid)
    // see NGG-1964
    expect(useMessagesStore().items).toMatchObject([{ id: message?.id }])
    expect(message?.action?.disabled?.()).toBe(true)
    finishRetry(ok(paged(analysis())))
    await flushPromises()
    expect(store.active.analyzing).toBe(true)
    expect(store.active.headRestartCount).toBe(1)
    expect(tasks.tasks.filter(task => task.kind === 'review-analysis').map(task => task.id)).toEqual([taskId])
    expect(tasks.tasks.find(task => task.id === taskId)?.detail).toContain(REVIEW_ANALYSIS_COPY.headRestarted)
    expect(useMessagesStore().items).toMatchObject([{ id: message?.id }])

    finishReplacement(ok(paged(nextPlan)))
    await flushPromises()
    expect(store.active.analyzing).toBe(true)
    expect(store.active.pageLoading[REVIEW_FIRST_PAGE_ORDINAL]).toBe(true)
    expect(tasks.tasks.filter(task => task.kind === 'review-analysis').map(task => task.id)).toEqual([taskId])

    finishPage(ok(pages[REVIEW_FIRST_PAGE_ORDINAL]))
    await Promise.all([retry, replacement])
    expect(store.active.analysis?.scope.headOid).toBe(nextHeadOid)
    expect(tasks.tasks.filter(task => task.kind === 'review-analysis')).toHaveLength(0)
    expect(useMessagesStore().items).toMatchObject([{ id: message?.id }])
  })

  it('ignores late progress from a superseded capture attempt', async () => {
    const reviewAnalysisApi = await import('@/api/reviewAnalysis')
    const nextHeadOid = '4'.repeat(headOid.length)
    const progressCallbacks: Array<(progress: ReviewRepositoryProgress) => void> = []
    let failFirst!: (reason: unknown) => void
    let finishNext!: (manifest: ReviewAnalysisManifest) => void
    const capture = vi.spyOn(reviewAnalysisApi, 'analyzePullRequest').mockImplementation((_review, onProgress) => {
      progressCallbacks.push(onProgress)
      return progressCallbacks.length === 1
        ? new Promise<ReviewAnalysisManifest>((_resolve, reject) => { failFirst = reject })
        : new Promise<ReviewAnalysisManifest>(resolve => { finishNext = resolve })
    })
    try {
      const store = useReviewAnalysisStore()
      const running = store.retryTrackedAnalysis(review, headOid)
      failFirst(captureRefusal('headMoved'))
      await flushPromises()
      expect(progressCallbacks).toHaveLength(2)
      progressCallbacks[1]?.({ phase: 'analyzing', stage: 'processingFiles', filesDone: 5, filesTotal: 10,
        stacksDone: 1, stacksTotal: 2, stacksPersisted: 0 })
      const tasks = useBackgroundTasksStore()
      const taskId = tasks.tasks.find(task => task.kind === 'review-analysis')?.id
      const detail = tasks.tasks.find(task => task.id === taskId)?.detail
      progressCallbacks[0]?.({ phase: 'analyzing', stage: 'processingFiles', filesDone: 9, filesTotal: 10,
        stacksDone: 2, stacksTotal: 2, stacksPersisted: 0 })
      expect(store.active.progress?.filesDone).toBe(5)
      expect(tasks.tasks.find(task => task.id === taskId)?.detail).toBe(detail)
      finishNext(paged(analysis(nextHeadOid)))
      await running
      expect(store.active.analysis?.scope.headOid).toBe(nextHeadOid)
    } finally {
      capture.mockRestore()
    }
  })

  it('restarts after a capture fence changes and publishes the new head without a message', async () => {
    const nextHeadOid = '4'.repeat(headOid.length)
    mockCommands.analyzePullRequest.mockRejectedValueOnce(captureRefusal('fenceChangedDuringCapture'))
      .mockResolvedValueOnce(ok(paged(analysis(nextHeadOid))))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(REVIEW_HEAD_RESTART_LIMIT)
    expect(store.active.analysis?.scope.headOid).toBe(nextHeadOid)
    expect(store.active.error).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('invalidates a deferred local diff when analysis scope changes', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let resolveDiff!: (value: unknown) => void
    mockCommands.getReviewFileDiff.mockImplementation(() => new Promise((resolve) => { resolveDiff = resolve }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const selected = store.selectAnchor({ filePath: 'src/old-name.ts', side: 'old', lineStart: 1, lineEnd: 1, baseOid, headOid, contextHash: 'a'.repeat(64), targetHash: 'b'.repeat(64) }, 'rename')
    await flushPromises()
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis('3'.repeat(40))))
    await store.load(review, '3'.repeat(40))
    resolveDiff(ok(null))
    await selected
    expect(store.selectedAnchor).toBeNull()
    expect(store.selectedDiff).toBeNull()
    expect(store.active.fileDiffs).toEqual({})
  })

  it('shares an in-flight file request between section selections', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let resolveDiff!: (value: unknown) => void
    mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { resolveDiff = resolve }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const first = store.selectAnchor(anchor(), 'runtime')
    const lastAnchor = anchor({ lineStart: 3, lineEnd: 4 })
    const second = store.selectAnchor(lastAnchor, 'runtime')
    await flushPromises()
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
    resolveDiff(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    await Promise.all([first, second])
    expect(store.selectedAnchor).toEqual(lastAnchor)
    expect(store.selectedDiff).not.toBeNull()
  })

  it('reuses a loaded exact file diff when another section in that file is selected', async () => {
    const plan = analysis()
    plan.files = [reviewFile({ id: 'runtime', path: 'src/request.ts', previousPath: null,
      reviewPriority: 'primary', changeKind: 'runtime', explanation: 'Request',
      lineCoverage: { kind: 'complete' }, sectionTree: null })]
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor(), 'runtime')
    await store.selectAnchor(anchor({ lineStart: 3, lineEnd: 4 }), 'runtime')
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.selectedAnchor?.lineStart).toBe(3)
    expect(store.selectedDiff).not.toBeNull()
  })

  it('states why an anchor from an earlier revision cannot load', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor({ baseOid: '9'.repeat(40) }), 'runtime')
    expect(mockCommands.getReviewFileDiff).not.toHaveBeenCalled()
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorScopeMismatch)
    expect(useToastStore().items).toMatchObject([{
      kind: 'error',
      message: REVIEW_ANALYSIS_COPY.anchorScopeMismatch,
    }])
    expect(useToastStore().sequence).toBe(1)
  })

  it('states a missing provider diff instead of staying blank', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(null))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor(), 'runtime')
    expect(store.selectedDiff).toBeNull()
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorDiffMissing)
    expect(useToastStore().items).toMatchObject([{
      kind: 'error',
      message: REVIEW_ANALYSIS_COPY.anchorDiffMissing,
    }])
    expect(useToastStore().sequence).toBe(1)
  })

  it('reports selected file diff failures as scoped background jobs', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let finishDiff!: (value: unknown) => void
    mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finishDiff = resolve }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const selected = store.selectAnchor(anchor(), 'runtime')
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    const active = [...tasks.running, ...tasks.queued].filter(task => task.kind === 'review-file-diff')
    expect(active.length).toBe(1)
    expect(active[0]).toMatchObject({ subject: 'runtime', revealed: true })
    finishDiff(ok(null))
    await selected
    const failures = tasks.failures.filter(task => task.kind === 'review-file-diff')
    expect(failures.length).toBe(1)
    expect(failures[0]).toMatchObject({
      kind: 'review-file-diff',
      subject: 'runtime',
      identityKey: JSON.stringify([reviewAnalysisScopeKey(analysis().scope), 'runtime']),
      message: REVIEW_ANALYSIS_COPY.anchorDiffMissing,
    })
    const messages = useMessagesStore().items.filter(item => item.text === REVIEW_ANALYSIS_COPY.anchorDiffMissing)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.failure?.kind).toBe('review-analysis')
    expect(messages[0]?.text).toBe(REVIEW_ANALYSIS_COPY.anchorDiffMissing)
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorDiffMissing)
  })

  it('polls selected file diff progress before the diff request completes', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let finishDiff!: (value: unknown) => void
    mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finishDiff = resolve }))
    mockCommands.getJobProgress
      .mockResolvedValueOnce({ status: 'error', error: { code: 'job_not_found', message: 'Pending' } })
      .mockImplementation(async job => ok({
        job, phase: { kind: 'running' }, completedUnits: 1, totalUnits: 2,
      }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const selected = store.selectAnchor(anchor(), 'runtime')
    await flushPromises()
    const tasks = useBackgroundTasksStore()
    const task = tasks.tasks.find(candidate => candidate.kind === 'review-file-diff')
    expect(task?.job).toEqual(mockCommands.getReviewFileDiff.mock.calls[0]?.[2])
    await new Promise(resolve => setTimeout(resolve, BACKGROUND_TASK_JOB_POLL_MS * 3))
    expect(mockCommands.getJobProgress).toHaveBeenCalledWith(task?.job)
    expect(tasks.tasks.find(candidate => candidate.id === task?.id)?.progress).toEqual({ completed: 1, total: 2 })
    expect(tasks.failures.filter(candidate => candidate.kind === 'review-file-diff')).toHaveLength(0)
    finishDiff(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    await selected
    expect(tasks.tasks.some(candidate => candidate.id === task?.id)).toBe(false)
  })

  it('states a returned diff that does not match the analyzed revision', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: '9'.repeat(40) })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor(), 'runtime')
    expect(store.selectedDiff).toBeNull()
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorTargetMismatch)
    expect(useToastStore().items).toMatchObject([{
      kind: 'error',
      message: REVIEW_ANALYSIS_COPY.anchorTargetMismatch,
    }])
    expect(useToastStore().sequence).toBe(1)
  })

  it('toasts a missing diff once when prefetch and selection share the request', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
    let finishDiff!: (value: unknown) => void
    mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finishDiff = resolve }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const prefetch = store.requestVisibleFileDiffs(['a'])
    await flushPromises()
    const selected = store.selectAnchor(anchor({ filePath: 'src/a.ts' }), 'a')
    finishDiff(ok(null))
    await Promise.all([prefetch, selected])
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorDiffMissing)
    expect(useToastStore().items).toMatchObject([{ message: REVIEW_ANALYSIS_COPY.anchorDiffMissing }])
    expect(useToastStore().sequence).toBe(1)
  })

  it('toasts each wrong revision response when the file diff is retried', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: '9'.repeat(40) })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor(), 'runtime')
    await store.selectAnchor(anchor(), 'runtime')
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(2)
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorTargetMismatch)
    const messages = useMessagesStore().items.filter(item => item.text === REVIEW_ANALYSIS_COPY.anchorTargetMismatch)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.count).toBe(2)
  })

  it('clears the anchor failure once a matching diff arrives', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor({ baseOid: '9'.repeat(40) }), 'runtime')
    expect(store.diffError).toBe(REVIEW_ANALYSIS_COPY.anchorScopeMismatch)
    await store.selectAnchor(anchor(), 'runtime')
    expect(store.diffError).toBeNull()
    expect(store.selectedDiff?.context?.id).toBe('context-1')
    expect(useToastStore().items).toEqual([])
  })

  it('clears an earlier anchor failure when a cached diff matches the scope', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.ensureFileDiff('runtime')
    await store.selectAnchor(anchor({ baseOid: '9'.repeat(40) }), 'runtime')
    expect(useToastStore().items).toHaveLength(1)
    await store.selectAnchor(anchor(), 'runtime')
    expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
    expect(store.diffError).toBeNull()
    expect(useToastStore().items).toEqual([])
  })

  it('accepts a diff with no context when the provider gave a reason', async () => {
    const warning = vi.spyOn(useBackgroundTasksStore(), 'warn')
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewFileDiff.mockResolvedValue(ok({
      context: null,
      contextUnavailableReason: 'Added file: no surrounding context.',
      oldPath: null,
      newPath: 'src/added.ts',
      status: 'added',
      binary: false,
      hunks: [],
    }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    await store.selectAnchor(anchor(), 'added')
    expect(store.diffError).toBeNull()
    expect(store.selectedDiff?.context).toBeNull()
    const pane = mount(GcReviewDetailPane, { props: {
      diff: store.selectedDiff, anchor: anchor(), failed: false, viewerKey: 'added-file',
    } })
    expect(warning).toHaveBeenCalledOnce()
    const notices = useMessagesStore().items.filter(item =>
      item.text === REVIEW_DETAIL_PANE_COPY.contextUnavailable('Added file: no surrounding context.'))
    expect(notices).toHaveLength(1)
    expect(notices[0]?.count).toBe(1)
    pane.unmount()
  })

  it('reports an error only after the head restart limit is exhausted', async () => {
    mockCommands.analyzePullRequest.mockRejectedValue(captureRefusal('headMoved'))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(REVIEW_HEAD_RESTART_LIMIT + 1)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.headRestartLimit)
    expect(store.active.recovery).toBeNull()
    expect(store.active.analyzing).toBe(false)
    expect(useToastStore().items[0]).toMatchObject({ kind: 'error', message: REVIEW_ANALYSIS_COPY.headRestartLimit,
      action: { label: REVIEW_ANALYSIS_COPY.retry } })
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ text: REVIEW_ANALYSIS_COPY.headRestartLimit,
      action: { label: REVIEW_ANALYSIS_COPY.retry } })
    const oldId = messages.items[0]!.id
    const backendText = "store operation 'review_analysis_save' failed: review_analysis has no column"
    mockCommands.analyzePullRequest.mockRejectedValueOnce(new ReviewAnalysisApiError({ code: 'store', message: backendText }))
    await store.analyze(review, headOid)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.storageFailed)
    // see NGG-1964
    expect(messages.items).toHaveLength(2)
    expect(messages.items.find(item => item.id === oldId)).toBeDefined()
    const currentFailure = messages.items.find(item => item.text === REVIEW_ANALYSIS_COPY.storageFailed)
    expect(currentFailure).toMatchObject({ text: REVIEW_ANALYSIS_COPY.storageFailed,
      count: 1, action: { label: REVIEW_ANALYSIS_COPY.retry } })
    expect(currentFailure?.id).not.toBe(oldId)
    expect(useToastStore().items).toHaveLength(2)
    expect(useToastStore().items.find(item => item.message === REVIEW_ANALYSIS_COPY.storageFailed)).toMatchObject({ kind: 'error', message: REVIEW_ANALYSIS_COPY.storageFailed,
      action: { label: REVIEW_ANALYSIS_COPY.retry } })
    mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(analysis())))
    await currentFailure?.action?.run()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(REVIEW_HEAD_RESTART_LIMIT + 3)
    expect(store.active.analysis).not.toBeNull()
  })

  it('reports an exhausted restart before starting another capture', async () => {
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid, REVIEW_HEAD_RESTART_LIMIT + 1)
    expect(mockCommands.analyzePullRequest).not.toHaveBeenCalled()
    expect(store.active.analyzing).toBe(false)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.headRestartLimit)
  })

  it('keeps distinct analysis operations on one review until each operation succeeds', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const operations = ['analysis', 'preferences', 'density', 'expansion'] as const
    const sources = operations.map(operation => JSON.stringify([operation,
      operation === 'expansion' ? expansionNodeKey({ kind: 'file', fileId: 'request' }) : null]))
    for (const [index, source] of sources.entries()) store.active.failures[source] = {
      message: `${operations[index]} failed`, details: `${operations[index]} detail`, code: 'store',
      recovery: null, repositoryRefusal: null, repositoryUnavailable: false,
    }
    for (const source of sources) store.publishToastFailure({ kind: 'failure', review, headOid,
      source, retry: async () => {} })
    // see NGG-1964
    const key = reviewAnalysisFailureMessageKey(review, store.activeScopeKey, headOid)
    const entries = useMessagesStore().items.filter(item => item.key.startsWith(key))
    expect(entries).toHaveLength(operations.length)
    expect(new Set(entries.map(item => item.id)).size).toBe(operations.length)
    const retained = new Map(entries.filter(item => !item.key.includes('preferences')).map(item => [item.key, item.id]))

    delete store.active.failures[sources[1]!]
    store.publishToastFailure({ kind: 'success', review, headOid, source: sources[1] })
    const remaining = useMessagesStore().items.filter(item => item.key.startsWith(key))
    expect(remaining).toHaveLength(operations.length - 1)
    expect(remaining.map(item => item.key)).toEqual([...retained.keys()])
    expect(remaining.map(item => item.id)).toEqual([...retained.values()])
    useMessagesStore().dismissKey(remaining[0]!.key)
    store.publishToastFailure({ kind: 'failure', review, headOid, source: sources[2], retry: async () => {} })
    expect(useMessagesStore().items.filter(item => item.key.startsWith(key))).toHaveLength(operations.length - 2)
    expect(useMessagesStore().items.some(item => item.key === remaining[0]!.key)).toBe(false)
  })

  // see NGG-1964
  it('declares a recovery action for every review failure publisher', async () => {
    const cases = [
      { kind: REVIEW_FAILURE_SOURCE.analysis, subject: null },
      { kind: REVIEW_FAILURE_SOURCE.preferences, subject: null },
      { kind: REVIEW_FAILURE_SOURCE.density, subject: null },
      { kind: REVIEW_FAILURE_SOURCE.fileDiff, subject: 'request' },
      { kind: REVIEW_FAILURE_SOURCE.page, subject: '0' },
      { kind: REVIEW_FAILURE_SOURCE.expansion, subject: expansionNodeKey({ kind: 'file', fileId: 'request' }) },
    ] as const
    const publishers = Object.values(REVIEW_FAILURE_SOURCE)
    expect(publishers.length).toBeGreaterThan(0)
    expect(new Set(cases.map(item => item.kind))).toEqual(new Set(publishers))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    for (const entry of cases) {
      const source = JSON.stringify([entry.kind, entry.subject])
      store.active.failures[source] = {
        message: `${entry.kind} failed`, details: `${entry.kind} detail`, code: 'store',
        recovery: null, repositoryRefusal: null, repositoryUnavailable: false,
      }
      store.publishToastFailure({ kind: 'failure', review, headOid, source, retry: async () => {} })
    }
    const entries = useMessagesStore().items.filter(item => item.failure?.kind === 'review-analysis')
    expect(entries).toHaveLength(cases.length)
    expect(entries.map(item => item.action?.label)).toEqual(cases.map(() => REVIEW_ANALYSIS_COPY.retry))
  })

  // see NGG-1964
  it('requires every review failure publication site to declare its own retry', () => {
    const text = readFileSync(resolve(process.cwd(), 'src/stores/reviewAnalysis.ts'), 'utf8')
    const source = ts.createSourceFile('reviewAnalysis.ts', text, ts.ScriptTarget.Latest, true)
    const publishers: ts.ObjectLiteralExpression[] = []
    const visit = (node: ts.Node): void => {
      if (ts.isCallExpression(node) && ts.isPropertyAccessExpression(node.expression)
        && node.expression.name.text === 'publishToastFailure') {
        const argument = node.arguments[0]
        if (argument !== undefined && ts.isObjectLiteralExpression(argument)
          && argument.properties.some(property => ts.isPropertyAssignment(property)
            && property.name.getText(source) === 'kind' && ts.isStringLiteral(property.initializer)
            && property.initializer.text === 'failure')) publishers.push(argument)
      }
      ts.forEachChild(node, visit)
    }
    visit(source)
    // see NGG-1964
    expect(publishers).toHaveLength(13)
    const missing = publishers.filter(publisher => !publisher.properties.some(property =>
      ts.isPropertyAssignment(property) && property.name.getText(source) === 'retry'))
    expect(missing).toEqual([])
  })

  it('retries a failed preference read and dismisses only that unit on success', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    mockCommands.getReviewDensity.mockRejectedValueOnce(new ReviewAnalysisApiError({
      code: 'transport', message: 'Preference read failed',
    }))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    const entry = messages.items[0]!
    expect(entry.action?.label).toBe(REVIEW_ANALYSIS_COPY.retry)
    expect(entry.action?.disabled?.()).toBe(false)
    const otherKey = 'other-review-unit'
    messages.add({ key: otherKey, identity: { kind: 'review-analysis', subject: otherKey },
      failure: { kind: 'review-analysis', repository: review.fullPath }, severity: 'error',
      source: REVIEW_ANALYSIS_COPY.title, text: 'Other review unit failed', action: {
        label: REVIEW_ANALYSIS_COPY.retry, run: async () => {},
      } })
    await messages.act(entry.id)
    expect(mockCommands.getReviewDensity).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.key).toBe(otherKey)
  })

  // see NGG-1964
  it.each(['head', 'base'] as const)('retains the old review scope when its %s OID moves', async moved => {
    const plan = analysis()
    plan.stacks = [reviewStack({ id: 'first', title: 'First', explanation: '', fileIds: [] })]
    mockCommands.fixtureAnalysis.mockImplementation(async () => ok(plan))
    mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Old scope page failed',
    } })
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const oldKey = reviewAnalysisScopeKey(plan.scope)
    const oldMessage = useMessagesStore().items[0]
    expect(oldMessage).toBeDefined()
    const oldFailure = useBackgroundTasksStore().failures.find(failure => failure.kind === 'review-analysis-page')
    expect(oldFailure).toBeDefined()
    const nextHead = moved === 'head' ? '3'.repeat(40) : headOid
    if (moved === 'head') {
      store.publishToastFailure({ kind: 'success', review, headOid: nextHead,
        source: JSON.stringify([REVIEW_FAILURE_SOURCE.page, '0']) })
      expect(useMessagesStore().items.some(item => item.id === oldMessage?.id)).toBe(true)
    }
    plan.scope = { ...plan.scope, baseOid: moved === 'base' ? '4'.repeat(40) : plan.scope.baseOid,
      headOid: nextHead }
    await store.load(review, nextHead, true)
    expect(store.records[oldKey]).toBeDefined()
    expect(useMessagesStore().items.some(item => item.id === oldMessage?.id)).toBe(true)
    expect(useBackgroundTasksStore().failures.some(failure => failure.id === oldFailure?.id)).toBe(true)
    expect(store.active.manifest?.scope).toEqual(plan.scope)
  })

  it('keeps a failed page in both surfaces when another review scope succeeds', async () => {
    const plan = analysis()
    plan.stacks = [reviewStack({ id: 'first', title: 'First', explanation: '', fileIds: [] })]
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Scope A page failed',
    } })
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const messages = useMessagesStore()
    const tasks = useBackgroundTasksStore()
    expect(messages.items).toHaveLength(1)
    expect(tasks.failures).toHaveLength(1)
    const messageId = messages.items[0]!.id
    const failureId = tasks.failures[0]!.id
    const scopeA = reviewAnalysisScopeKey(plan.scope)
    plan.scope = { ...plan.scope, baseOid: '4'.repeat(baseOid.length) }
    await store.load(review, headOid, true)
    expect(store.activeScopeKey).toBe(reviewAnalysisScopeKey(plan.scope))
    expect(store.activeScopeKey).not.toBe(scopeA)
    expect(store.active.pages[REVIEW_FIRST_PAGE_ORDINAL]).toBeDefined()
    expect(messages.items).toMatchObject([{ id: messageId }])
    expect(tasks.failures).toMatchObject([{ id: failureId }])
    expect(messages.items).toHaveLength(1)
    expect(tasks.failures).toHaveLength(1)
  })

  it('keeps an earlier head analysis failure in both surfaces after a new head succeeds', async () => {
    const nextHeadOid = '3'.repeat(headOid.length)
    mockCommands.analyzePullRequest.mockRejectedValueOnce(new ReviewAnalysisApiError({
      code: 'transport', message: 'Old head analysis failed',
    })).mockResolvedValueOnce(ok(paged(analysis(nextHeadOid))))
    const store = useReviewAnalysisStore()
    await store.retryTrackedAnalysis(review, headOid)
    const messages = useMessagesStore()
    const tasks = useBackgroundTasksStore()
    expect(messages.items).toHaveLength(1)
    expect(tasks.failures).toHaveLength(1)
    const messageId = messages.items[0]!.id
    const failureId = tasks.failures[0]!.id
    await store.retryTrackedAnalysis(review, nextHeadOid)
    expect(store.active.analysis?.scope.headOid).toBe(nextHeadOid)
    expect(messages.items).toMatchObject([{ id: messageId }])
    expect(tasks.failures).toMatchObject([{ id: failureId }])
    expect(messages.items).toHaveLength(1)
    expect(tasks.failures).toHaveLength(1)
  })

  it('retains a closed review failure and guards its Retry action', async () => {
    mockCommands.analyzePullRequest.mockRejectedValue(new ReviewAnalysisApiError({ code: 'transport', message: 'Connection lost' }))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    const toast = useToastStore().items[0]
    expect(toast).toBeDefined()
    expect(toast?.action).toBeDefined()
    expect(useToastStore().items).toHaveLength(1)

    store.closeReview(review)
    expect(useToastStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(store.activeReview).toBeNull()
    await toast?.action?.run()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
  })

  it('retains the previous review failure and guards its Retry action on a PR switch', async () => {
    mockCommands.analyzePullRequest.mockRejectedValue(new ReviewAnalysisApiError({ code: 'transport', message: 'Connection lost' }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    const toast = useToastStore().items[0]
    expect(toast).toBeDefined()
    expect(toast?.action).toBeDefined()
    expect(useToastStore().items).toHaveLength(1)

    const nextReview = { ...review, number: review.number + 1 }
    await store.load(nextReview, headOid)
    expect(useToastStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(1)
    await toast?.action?.run()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
    expect(store.activeReview).toEqual(nextReview)
  })

  it('retains an earlier head failure when the next head starts loading', async () => {
    const nextHeadOid = '3'.repeat(headOid.length)
    mockCommands.analyzePullRequest.mockRejectedValue(new ReviewAnalysisApiError({ code: 'transport', message: 'Connection lost' }))
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    const toast = useToastStore().items[0]
    expect(toast?.action).toBeDefined()
    const oldId = useMessagesStore().items[0]?.id

    let finishLoad!: (value: unknown) => void
    mockCommands.fixtureAnalysis.mockImplementation(() => new Promise(resolve => { finishLoad = resolve }))
    const loading = store.load(review, nextHeadOid)
    // see NGG-1964
    expect(useMessagesStore().items).toMatchObject([{ id: oldId }])
    expect(toast?.action?.disabled?.()).toBe(true)
    await toast?.action?.run()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)

    finishLoad(ok(analysis(nextHeadOid)))
    await loading
    expect(store.active.analysis?.scope.headOid).toBe(nextHeadOid)
    expect(store.active.error).toBeNull()
    expect(useMessagesStore().items).toMatchObject([{ id: oldId }])
  })

  it('retains a provider failure and invalidates Retry when a local review becomes active', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(null))
    mockCommands.analyzePullRequest.mockRejectedValue(new ReviewAnalysisApiError({ code: 'transport', message: 'Connection lost' }))
    const pinia = createPinia()
    setActivePinia(pinia)
    const workspace = useWorkspaceStore()
    const providerTab = { id: 'provider-tab', kind: 'review' as const, reviewSource: 'provider' as const,
      repoPath: null, review, localReview: null, label: 'Provider review', available: true }
    const localTab = { id: 'local-tab', kind: 'review' as const, reviewSource: 'local' as const,
      repoPath: '/repo', review: null, localReview: { repoPath: '/repo', localPullRequestId: 'local-pr' },
      label: 'Local review', available: true }
    workspace.tabs = [providerTab, localTab]
    workspace.activeTabId = providerTab.id
    useProvidersStore().accountsLoading = true
    const wrapper = shallowMount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    const toast = useToastStore().items[0]
    expect(toast?.action).toBeDefined()

    workspace.activeTabId = localTab.id
    await flushPromises()
    expect(useToastStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(store.activeReview).toBeNull()
    await toast?.action?.run()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
    wrapper.unmount()
    expect(useMessagesStore().items).toHaveLength(1)
  })

  it('retries analysis after an initial manifest failure without a known head', async () => {
    mockCommands.getReviewAnalysisManifest.mockRejectedValue(new ReviewAnalysisApiError({ code: 'store', message: 'Rule digest changed' }))
    mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(analysis())))
    const store = useReviewAnalysisStore()
    await store.load(review, null)
    const toast = useToastStore().items[0]
    expect(toast?.action?.label).toBe(REVIEW_ANALYSIS_COPY.retry)

    await toast?.action?.run()
    expect(mockCommands.getReviewAnalysisManifest).toHaveBeenCalledTimes(1)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
    expect(store.active.analysis?.scope.headOid).toBe(headOid)
  })

  it('reports an exhausted restart when a saved plan and successive captures have different heads', async () => {
    const savedHeadOid = '9'.repeat(headOid.length)
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis(savedHeadOid)))
    mockCommands.analyzePullRequest.mockResolvedValueOnce(ok(paged(analysis('8'.repeat(headOid.length)))))
      .mockResolvedValueOnce(ok(paged(analysis('7'.repeat(headOid.length)))))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(REVIEW_HEAD_RESTART_LIMIT)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.headRestartLimit)
    expect(store.active.recovery).toBeNull()
    expect(useToastStore().items).toMatchObject([{
      kind: 'error',
      message: REVIEW_ANALYSIS_COPY.headRestartLimit,
    }])
    expect(useToastStore().sequence).toBe(1)
  })

  it('shows no review plan yet without a message when the manifest is absent', async () => {
    mockCommands.getReviewAnalysisManifest.mockResolvedValue(ok(null))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(store.active.analysis).toBeNull()
    expect(store.active.error).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
  })

  it('publishes an analysis failure with retry while the canvas stays neutral', async () => {
    mockCommands.getReviewAnalysisManifest.mockResolvedValueOnce({
      status: 'error', error: { code: 'store', message: 'Read failed' },
    })
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.storageFailed)
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({
      failure: { kind: 'review-analysis', code: 'store' },
      action: { label: REVIEW_ANALYSIS_COPY.retry },
    })
    expect(messages[0]?.action?.run).toEqual(expect.any(Function))
    expect(useToastStore().items).toHaveLength(1)
    const canvas = mount(GcReviewConstellation, { props: {
      analysis: store.active.analysis, density: store.active.density, hasFailure: store.active.error !== null,
    } })
    expect(canvas.find('.review-constellation-error').exists()).toBe(false)
    expect(canvas.find('[role="alert"]').exists()).toBe(false)
    expect(canvas.findAll('.review-constellation-empty button')).toHaveLength(0)
    expect(canvas.text()).not.toContain(REVIEW_ANALYSIS_COPY.storageFailed)
    expect(canvas.text()).not.toContain(REVIEW_ANALYSIS_COPY.retry)
  })

  it('keeps one analysis failure through manifest success until its progress read succeeds', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis()))
    let finishProgress!: (value: unknown) => void
    mockCommands.getReviewPrecomputeProgress.mockResolvedValueOnce({ status: 'error', error: {
      code: 'store', message: 'First progress failure',
    } }).mockImplementationOnce(() => new Promise(resolve => { finishProgress = resolve }))
      .mockResolvedValue(ok(null))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    const id = messages.items[0]!.id
    const second = store.load(review, headOid, true)
    await vi.waitFor(() => expect(mockCommands.getReviewPrecomputeProgress).toHaveBeenCalledTimes(2))
    expect(messages.items).toMatchObject([{ id, count: 1, failure: { code: 'store' } }])
    finishProgress({ status: 'error', error: { code: 'transport', message: 'Second progress failure' } })
    await second
    expect(messages.items).toMatchObject([
      { id, count: 1, failure: { code: 'store' }, text: REVIEW_ANALYSIS_COPY.storageFailed,
        detail: 'First progress failure' },
      { count: 1, failure: { code: 'transport' }, text: REVIEW_ANALYSIS_COPY.connectionFailed,
        detail: 'Second progress failure' },
    ])
    await store.load(review, headOid, true)
    expect(messages.items).toHaveLength(0)
  })

  it('renews the retry action when an identical analysis failure repeats', async () => {
    mockCommands.analyzePullRequest.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'Read failed' } })
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(1)
    const id = messages.items[0]!.id
    expect(messages.items[0]?.action?.disabled?.()).toBe(false)

    await messages.act(id)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(1)
    store.requestGeneration += 1
    // see NGG-1964
    store.publishToastFailure({ kind: 'failure', review, headOid,
      retry: () => store.retryTrackedAnalysis(review, headOid) })
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.action?.disabled?.()).toBe(false)

    await messages.act(messages.items[0]!.id)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(3)
  })

  it('directs a missing clone during repository resolution to linking', async () => {
    mockCommands.analyzePullRequest.mockResolvedValueOnce({
      status: 'error', error: { code: 'not_found', message: 'linked repository is missing' },
    })
    const store = useReviewAnalysisStore()
    const linkLocalRepository = vi.fn(async () => {})
    store.setRecoveryHandlers({ linkLocalRepository, syncAndRetry: vi.fn(async () => {}) })
    await store.analyze(review, headOid)
    expect(store.active.error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
    expect(store.active.recovery).toBe('linkLocalRepository')
    expect(store.active.repositoryUnavailable).toBe(true)
    expect(useToastStore().items).toHaveLength(1)
    expect(useMessagesStore().items).toMatchObject([{
      failure: { kind: 'review-analysis', code: 'not_found' },
      text: REVIEW_REPOSITORY_UNAVAILABLE,
      action: { label: REVIEW_ANALYSIS_COPY.linkLocalRepository },
    }])
    expect(useMessagesStore().items[0]?.action?.disabled?.()).toBe(false)
    await useMessagesStore().items[0]?.action?.run()
    expect(linkLocalRepository).toHaveBeenCalledOnce()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledOnce()
  })

  it('offers repository linking when another page has a validation failure', async () => {
    const plan = analysis()
    plan.stacks = ['first', 'second'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    let linked = false
    let reanalyzed = false
    mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => {
      if (ordinal === REVIEW_FIRST_PAGE_ORDINAL && !linked) {
        return { status: 'error', error: { code: 'repository_not_in_session', message: 'Repository grant lost' } }
      }
      if (ordinal === REVIEW_SECOND_PAGE_ORDINAL && !reanalyzed) {
        return { status: 'error', error: { code: 'validation', message: 'Invalid page payload' } }
      }
      return ok(pages[ordinal])
    })

    const store = useReviewAnalysisStore()
    await store.load(review, headOid)

    expect(store.active.repositoryUnavailable).toBe(true)
    expect(store.active.pageErrors[REVIEW_FIRST_PAGE_ORDINAL]).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
    expect(store.active.pageErrors[REVIEW_SECOND_PAGE_ORDINAL]).toBe(REVIEW_ANALYSIS_COPY.invalidPayload)
    expect(useMessagesStore().items).toHaveLength(plan.stacks.length)
    expect(useMessagesStore().items.map(item => item.failure?.code).sort())
      .toEqual(['repository_not_in_session', 'validation'])
    expect(useToastStore().items).toHaveLength(plan.stacks.length)
    const steps: string[] = []
    store.setRecoveryHandlers({
      linkLocalRepository: async () => {
        steps.push('link')
        linked = true
        await store.load(review, headOid, true)
      },
      syncAndRetry: vi.fn(async () => {}),
    })
    mockCommands.analyzePullRequest.mockImplementation(async () => {
      steps.push('reanalyze')
      reanalyzed = true
      return ok(paged(plan))
    })
    await store.recoverFailure()
    expect(steps).toEqual(['link', 'reanalyze'])
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledOnce()
    expect(Object.keys(store.active.pageErrors)).toHaveLength(0)
    expect(Object.keys(store.active.pages)).toHaveLength(plan.stacks.length)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps the failed page beside a later reanalysis failure', async () => {
    const plan = analysis()
    plan.stacks = ['first', 'second'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    let linked = false
    mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => {
      if (ordinal === REVIEW_FIRST_PAGE_ORDINAL && !linked) {
        return { status: 'error', error: { code: 'repository_not_in_session', message: 'Repository grant lost' } }
      }
      if (ordinal === REVIEW_SECOND_PAGE_ORDINAL) {
        return { status: 'error', error: { code: 'validation', message: 'Invalid page payload' } }
      }
      return ok(pages[ordinal])
    })
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(Object.keys(store.active.pageErrors)).toHaveLength(plan.stacks.length)
    store.setRecoveryHandlers({
      linkLocalRepository: async () => {
        linked = true
        await store.load(review, headOid, true)
      },
      syncAndRetry: vi.fn(async () => {}),
    })
    mockCommands.analyzePullRequest.mockResolvedValue({
      status: 'error', error: { code: 'store', message: 'Reanalysis failed' },
    })
    await store.recoverFailure()
    expect(linked).toBe(true)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledOnce()
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.storageFailed)
    expect(store.active.manifest).toBeNull()
    expect(useMessagesStore().items).toHaveLength(2)
    expect(useMessagesStore().items.map(item => item.failure?.code).sort()).toEqual(['store', 'validation'])
  })

  const mixedPageFailures: ReadonlyArray<{
    name: string
    recoveries: readonly ReviewPageRecovery[]
    action: ReviewAnalysisRecovery
    visiblePages: readonly number[]
  }> = [
    { name: 'retry and sync', recoveries: ['retry', 'syncAndRetry'], action: 'syncAndRetry', visiblePages: [0, 1] },
    { name: 'retry and link', recoveries: ['retry', 'linkLocalRepository'], action: 'linkLocalRepository', visiblePages: [0, 1] },
    { name: 'retry, sync and link', recoveries: ['retry', 'syncAndRetry', 'linkLocalRepository'], action: 'linkLocalRepository', visiblePages: [0, 1, 2] },
    { name: 'distant retry, sync and link pages', recoveries: ['retry', 'syncAndRetry', 'linkLocalRepository', 'retry', 'retry'], action: 'linkLocalRepository', visiblePages: [1, 2, 3, 4] },
    { name: 'retry, sync, link and reanalyze', recoveries: ['retry', 'syncAndRetry', 'linkLocalRepository', 'reanalyze'], action: 'linkLocalRepository', visiblePages: [0, 1, 3] },
  ] as const

  it.each(mixedPageFailures)('resolves every failed page after $name recovery', async ({ recoveries, action, visiblePages }) => {
    const plan = analysis()
    plan.stacks = recoveries.map((_, ordinal) => reviewStack({
      id: `stack-${ordinal}`, title: `Stack ${ordinal}`, explanation: '', fileIds: [],
    }))
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
    const attempts = recoveries.map(() => 0)
    let linked = false
    let synced = false
    let reanalyzed = false
    mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => {
      attempts[ordinal] = (attempts[ordinal] ?? 0) + 1
      const recovery = recoveries[ordinal]
      if (recovery === 'syncAndRetry' && !synced) throw captureRefusal('changeRequestMismatch')
      if (recovery === 'linkLocalRepository' && !linked) {
        return { status: 'error', error: { code: 'repository_not_in_session', message: 'Repository grant lost' } }
      }
      if (recovery === 'retry' && attempts[ordinal] === 1) {
        return { status: 'error', error: { code: 'transport', message: 'Page transport failed' } }
      }
      if (recovery === 'reanalyze' && !reanalyzed) {
        return { status: 'error', error: { code: 'validation', message: 'Invalid page payload' } }
      }
      return ok(pages[ordinal])
    })
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    if (recoveries.length > 2) await store.focusStack(recoveries.length - 2)
    expect(Object.keys(store.active.pageErrors)).toHaveLength(recoveries.length)
    expect(recoveries.map((_, ordinal) => store.active.pageRecoveries[ordinal])).toEqual(recoveries)
    const steps: string[] = []
    const linkLocalRepository = vi.fn(async () => {
      steps.push('link')
      linked = true
      await store.load(review, headOid, true)
    })
    const syncAndRetry = vi.fn(async () => {
      steps.push('sync')
      synced = true
      await store.load(review, headOid, true)
    })
    mockCommands.analyzePullRequest.mockImplementation(async () => {
      steps.push('reanalyze')
      reanalyzed = true
      return ok(paged(plan))
    })
    store.setRecoveryHandlers({ linkLocalRepository, syncAndRetry })
    const recoverFailure = vi.spyOn(store, 'recoverFailure')
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(recoveries.length)
    const recoveryMessage = messages.items.find(message => message.action?.label === (action === 'linkLocalRepository'
      ? REVIEW_ANALYSIS_COPY.linkLocalRepository : REVIEW_RECOVERY_COPY.syncAndRetry))
    expect(recoveryMessage).toBeDefined()
    expect(recoveryMessage?.action?.disabled?.()).toBe(false)
    await messages.act(recoveryMessage!.id)
    expect(recoverFailure).toHaveBeenCalledOnce()
    expect(steps).toEqual([
      ...(recoveries.includes('linkLocalRepository') ? ['link'] : []),
      ...(recoveries.includes('syncAndRetry') ? ['sync'] : []),
      ...(recoveries.includes('reanalyze') ? ['reanalyze'] : []),
    ])
    expect(linkLocalRepository).toHaveBeenCalledTimes(recoveries.includes('linkLocalRepository') ? 1 : 0)
    expect(syncAndRetry).toHaveBeenCalledTimes(recoveries.includes('syncAndRetry') ? 1 : 0)
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(recoveries.includes('reanalyze') ? 1 : 0)
    expect(attempts.length).toBeGreaterThan(0)
    expect(attempts.every(count => count >= 2)).toBe(true)
    expect(Object.keys(store.active.pageErrors)).toHaveLength(0)
    // see NGG-1964
    expect(Object.keys(store.active.pages).map(Number)).toEqual(visiblePages)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each([false, true])('bounds failed page requests with retry=%s', async retry => {
    const store = useReviewAnalysisStore()
    const limit = REVIEW_PAGE_WINDOW_RADIUS * 2 + 1
    const ordinals = Array.from({ length: limit + 2 }, (_, ordinal) => ordinal)
    let inFlight = 0
    let peak = 0
    const requestPage = vi.spyOn(store, 'requestPage').mockImplementation(async () => {
      inFlight += 1
      peak = Math.max(peak, inFlight)
      await new Promise<void>(resolve => queueMicrotask(resolve))
      inFlight -= 1
    })

    await store.requestFailedPages(ordinals, retry)

    expect(ordinals.length).toBeGreaterThan(limit)
    expect(requestPage).toHaveBeenCalledTimes(ordinals.length)
    expect(peak).toBe(limit)
    expect(inFlight).toBe(0)
    expect(requestPage.mock.calls.map(([ordinal, requestedRetry]) => [ordinal, requestedRetry]))
      .toEqual(ordinals.map(ordinal => [ordinal, retry]))
  })

  it('keeps a failed sync page published until recovery reloads it successfully', async () => {
    mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysisWithFile()))
    mockCommands.getReviewAnalysisPage.mockRejectedValueOnce(captureRefusal('changeRequestMismatch'))
    const store = useReviewAnalysisStore()
    let loadSucceeds = false
    const syncAndRetry = vi.fn(async () => {
      if (!loadSucceeds) return false
      await store.load(review, headOid, true)
      return true
    })
    store.setRecoveryHandlers({ linkLocalRepository: vi.fn(async () => {}), syncAndRetry })

    await store.load(review, headOid)

    expect(store.active.pageRecoveries[REVIEW_FIRST_PAGE_ORDINAL]).toBe('syncAndRetry')
    const messages = useMessagesStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({
      text: REVIEW_CAPTURE_COPY.changeRequestMismatch,
      action: { label: REVIEW_RECOVERY_COPY.syncAndRetry },
    })
    expect(messages[0]?.action?.disabled?.()).toBe(false)
    await messages[0]?.action?.run()
    expect(syncAndRetry).toHaveBeenCalledOnce()
    expect(store.active.pageErrors[REVIEW_FIRST_PAGE_ORDINAL]).toBe(REVIEW_CAPTURE_COPY.changeRequestMismatch)
    expect(useMessagesStore().items).toHaveLength(1)
    expect(mockCommands.analyzePullRequest).not.toHaveBeenCalled()
    loadSucceeds = true
    await messages[0]?.action?.run()
    expect(syncAndRetry).toHaveBeenCalledTimes(2)
    expect(store.active.pageErrors[REVIEW_FIRST_PAGE_ORDINAL]).toBeUndefined()
    expect(store.active.pages[REVIEW_FIRST_PAGE_ORDINAL]).toBeDefined()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('keeps the provider summary in the toast and the diagnostic in message detail', async () => {
    const providerMessage = 'provider secret from an IPC failure'
    mockCommands.analyzePullRequest.mockResolvedValueOnce({
      status: 'error', error: { code: 'provider', message: providerMessage },
    })
    const store = useReviewAnalysisStore()
    await store.analyze(review, headOid)
    const toast = useToastStore().items[0]
    expect(toast?.message).toBe(REVIEW_ANALYSIS_COPY.providerFailed)
    expect(useMessagesStore().items[0]?.detail).toBe(providerMessage)
  })

  it('shows a non-repository backend diagnostic in the message detail', async () => {
    const pinia = createPinia()
    setActivePinia(pinia)
    const diagnostic = 'Storage volume is unavailable'
    mockCommands.analyzePullRequest.mockResolvedValueOnce({
      status: 'error', error: { code: 'store', message: diagnostic },
    })
    const store = useReviewAnalysisStore()
    store.publishToastFailure({ kind: 'mount' })
    await store.analyze(review, headOid)
    expect(store.active.errorDetails).toBe(diagnostic)
    expect(useMessagesStore().items).toMatchObject([{
      text: REVIEW_ANALYSIS_COPY.storageFailed, detail: diagnostic,
    }])
    expect(useToastStore().items).toMatchObject([{
      message: REVIEW_ANALYSIS_COPY.storageFailed, details: diagnostic,
    }])
    const footer = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
    await footer.get('[data-ui="messages.trigger"]').trigger('click')
    expect(document.body.querySelector('[data-ui="messages.panel"]')?.textContent).toContain(diagnostic)
    footer.unmount()
  })

  it('publishes one review-plan failure with the backend cause instead of task progress', async () => {
    const cause = 'Review target is not present in the local cache'
    mockCommands.getReviewAnalysisManifest.mockRejectedValue(new ReviewAnalysisApiError({ code: 'store', message: cause }))
    const store = useReviewAnalysisStore()
    store.publishToastFailure({ kind: 'mount' })
    await store.load(review, headOid)
    store.publishToastFailure({ kind: 'mount' })
    expect(useMessagesStore().items).toMatchObject([{ text: REVIEW_ANALYSIS_COPY.storageFailed, detail: cause }])
    expect(useMessagesStore().items[0]?.failure?.code).toBe('store')
    expect(useToastStore().items).toHaveLength(1)
    expect(useToastStore().items[0]?.details).toBe(cause)
  })
})

function captureRefusal(reason: string): ReviewAnalysisApiError {
  const error = {
    code: 'provider',
    message: REVIEW_ANALYSIS_COPY.loadFailed,
    refusal: { [REVIEW_CAPTURE_REFUSAL_FIELDS.kind]: REVIEW_CAPTURE_REFUSAL_KIND, [REVIEW_CAPTURE_REFUSAL_FIELDS.reason]: reason },
  } as unknown as IpcError
  return new ReviewAnalysisApiError(error)
}

const captureVariants = Object.keys(REVIEW_CAPTURE_COPY) as readonly ReviewCaptureRefusal[]

describe('reviewAnalysisMessage', () => {
  it('gives every declared capture refusal its own copy', () => {
    expect(captureVariants.length).toBeGreaterThan(REVIEW_CAPTURE_SYNC_REFUSALS.length)
    const messages = captureVariants.map((variant) => reviewAnalysisMessage(captureRefusal(variant)).message)
    expect(messages).toEqual(captureVariants.map((variant) => REVIEW_CAPTURE_COPY[variant]))
    expect(new Set(messages).size).toBe(captureVariants.length)
    expect(messages.every((message) => message.length > 0)).toBe(true)
  })

  it('offers the sync recovery for exactly the refusals a sync can clear', () => {
    expect(REVIEW_CAPTURE_SYNC_REFUSALS.length).toBeGreaterThan(0)
    const recoverable = captureVariants.filter((variant) => reviewAnalysisMessage(captureRefusal(variant)).recovery === 'syncAndRetry')
    expect([...recoverable].sort()).toEqual([...REVIEW_CAPTURE_SYNC_REFUSALS].sort())
  })

  it('directs an incomplete provider inventory to repository linking', () => {
    expect(reviewAnalysisMessage(captureRefusal('localRepositoryRequired')).recovery).toBe('linkLocalRepository')
    expect(reviewAnalysisMessage(captureRefusal('localComparisonUnavailable')).recovery).toBe('linkLocalRepository')
    expect(reviewAnalysisMessage(captureRefusal('inventoryProviderTruncated')).recovery).toBe('linkLocalRepository')
  })

  it('keeps an unrecognised failure on its own message with no recovery', async () => {
    for (const [code, message] of [
      ['validation', REVIEW_ANALYSIS_COPY.invalidPayload],
      ['store', REVIEW_ANALYSIS_COPY.storageFailed],
      ['transport', REVIEW_ANALYSIS_COPY.connectionFailed],
      ['provider', REVIEW_ANALYSIS_COPY.providerFailed],
    ] as const) {
      expect(reviewAnalysisMessage(new ReviewAnalysisApiError({ code, message: 'internal table name' })).message).toBe(message)
    }
    useMessagesStore().add({ key: 'busy-review-plan', failure: { kind: 'review-analysis', code: INDEX_BUSY_ERROR_CODE },
      severity: 'error', source: REVIEW_ANALYSIS_COPY.title, text: REVIEW_ANALYSIS_COPY.busyFailed,
      action: { label: REVIEW_ANALYSIS_COPY.retry, run: async () => {} } }, { exhaustedTransient: true })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.action).toBeDefined()
    expect(useToastStore().items).toHaveLength(1)
    useMessagesStore().dismissKey('busy-review-plan')
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
    expect(captureVariants).not.toContain('somethingElse')
    expect(reviewAnalysisMessage(captureRefusal('somethingElse')))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.providerFailed, recovery: null })
    expect(reviewAnalysisMessage(new Error('The provider is unreachable.')))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.loadFailed, recovery: null })
    expect(reviewAnalysisMessage('not an error'))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.loadFailed, recovery: null })
    mockCommands.getReviewAnalysisManifest.mockRejectedValue(new TypeError('commands.getReviewAnalysisManifest is not a function'))
    const store = useReviewAnalysisStore()
    await store.load(review, headOid)
    expect(store.active.error).toBe(REVIEW_ANALYSIS_COPY.loadFailed)
    expect(useToastStore().items[0]).toMatchObject({ kind: 'error', message: REVIEW_ANALYSIS_COPY.loadFailed,
      action: { label: REVIEW_ANALYSIS_COPY.retry } })
    mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(analysis())))
    await useToastStore().items[0]?.action?.run()
    expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)
  })

  it('never accepts an Object.prototype key as a declared capture refusal', () => {
    expect(captureVariants).not.toContain('constructor')
    expect(captureVariants).not.toContain('__proto__')
    expect(reviewAnalysisMessage(captureRefusal('constructor')))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.providerFailed, recovery: null })
    expect(reviewAnalysisMessage(captureRefusal('__proto__')))
      .toEqual({ message: REVIEW_ANALYSIS_COPY.providerFailed, recovery: null })
  })
})

it('over-budget preparation stays failed and has distinct recovery copy', async () => {
  const error: IpcError = {
    code: 'review_repository_rejected',
    message: 'budget refusal',
    refusal: { kind: 'reviewRepository', reason: { kind: 'overBudget', resource: 'diskBytes' } },
  }
  mockCommands.analyzePullRequest.mockRejectedValue(new ReviewAnalysisApiError(error))
  const store = useReviewAnalysisStore()
  await store.analyze(review, headOid)
  expect(store.active.analysis).toBeNull()
  expect(store.active.analyzing).toBe(false)
  expect(store.active.error).toContain(REVIEW_REPOSITORY_BUDGET_RECOVERY_COPY)
  expect(store.active.recovery).toBe('linkLocalRepository')
  expect(store.active.repositoryUnavailable).toBe(false)
  const offline = reviewAnalysisMessage(new ReviewAnalysisApiError({
    ...error, refusal: { kind: 'reviewRepository', reason: { kind: 'offline' } },
  }))
  expect(offline.message).not.toContain(REVIEW_REPOSITORY_BUDGET_RECOVERY_COPY)
})

it('keeps inventory refusal distinct from repository unavailability', async () => {
  mockCommands.analyzePullRequest.mockRejectedValue(captureRefusal('inventoryProviderTruncated'))
  const store = useReviewAnalysisStore()
  await store.analyze(review, headOid)
  expect(store.active.recovery).toBe('linkLocalRepository')
  expect(store.active.repositoryUnavailable).toBe(false)
})

it('treats a known clone without a restored grant as a linking precondition', async () => {
  mockCommands.fixtureAnalysis.mockRejectedValue(new ReviewAnalysisApiError({
    code: 'repository_not_in_session', message: 'grant unavailable',
  }))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  expect(mockCommands.fixtureAnalysis).toHaveBeenCalledTimes(1)
  expect(store.active.error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
  expect(store.active.recovery).toBe('linkLocalRepository')
  expect(store.active.repositoryUnavailable).toBe(true)
})

function visibleDiffAnalysis(): ReviewAnalysis {
  const plan = analysis()
  plan.files = ['a', 'b', 'c'].map(id => reviewFile({
    id, path: `src/${id}.ts`, previousPath: null, reviewPriority: 'primary',
    changeKind: 'runtime', explanation: id, lineCoverage: { kind: 'complete' }, sectionTree: null,
  }))
  return plan
}

function mountAnalysisSurfaces(pinia: ReturnType<typeof createPinia>) {
  vi.stubGlobal('ResizeObserver', class {
    observe(): void {}
    unobserve(): void {}
    disconnect(): void {}
  })
  const harness = defineComponent({
    setup() {
      const store = useReviewAnalysisStore()
      return () => h('div', [
        h(GcReviewAnalysisPanel, {
          analysis: store.active.analysis,
          density: store.active.density,
          error: store.active.error,
          repositoryUnavailable: store.active.repositoryUnavailable,
        }),
        h(GcReviewConstellation, {
          analysis: store.active.analysis,
          density: store.active.density,
          recovery: store.active.recovery,
          repositoryUnavailable: store.active.repositoryUnavailable,
        }),
      ])
    },
  })
  return mount(harness, { global: { plugins: [pinia] } })
}

// see NGG-1964
it.each(['load', 'analyze'] as const)('retains a failed file diff across %s until that diff succeeds', async action => {
  const pinia = createPinia()
  setActivePinia(pinia)
  const plan = visibleDiffAnalysis()
  const recoveredDiff = diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(plan)))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const wrapper = mountAnalysisSurfaces(pinia)
  mockCommands.getReviewFileDiff.mockRejectedValueOnce(new ReviewAnalysisApiError({
    code: 'repository_not_in_session', message: 'Repository grant lost',
  }))
  mockCommands.getReviewFileDiff.mockResolvedValue(ok(recoveredDiff))
  await store.ensureFileDiff('a')
  await flushPromises()
  expect(store.active.repositoryUnavailable).toBe(true)
  expect(wrapper.find('.review-analysis-empty').exists()).toBe(true)
  expect(wrapper.find('.review-rail').exists()).toBe(false)

  await store[action](review, headOid)
  await flushPromises()
  expect(store.active.repositoryUnavailable).toBe(true)
  expect(wrapper.find('.review-analysis-empty').exists()).toBe(true)
  expect(wrapper.find('.review-rail').exists()).toBe(false)
  expect(useMessagesStore().items.filter(item => item.failure?.code === 'repository_not_in_session')).toHaveLength(1)
  await store.ensureFileDiff('a', true)
  await flushPromises()
  expect(store.active.fileDiffs.a?.diff).toEqual(recoveredDiff)
  expect(store.active.repositoryUnavailable).toBe(false)
  expect(wrapper.find('.review-analysis-empty').exists()).toBe(false)
  expect(wrapper.find('.review-rail').exists()).toBe(true)
  expect(useMessagesStore().items.filter(item => item.failure?.code === 'repository_not_in_session')).toHaveLength(0)
  wrapper.unmount()
})

it('keeps both surfaces hidden while any file diff has a repository failure', async () => {
  const pinia = createPinia()
  setActivePinia(pinia)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
  const store = useReviewAnalysisStore()
  store.publishToastFailure({ kind: 'mount' })
  await store.load(review, headOid)
  const wrapper = mountAnalysisSurfaces(pinia)
  mockCommands.getReviewFileDiff
    .mockRejectedValueOnce(new ReviewAnalysisApiError({ code: 'repository_not_in_session', message: 'Repository grant lost' }))
    .mockRejectedValueOnce(new ReviewAnalysisApiError({ code: 'transport', message: 'Second diff failed' }))
    .mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  await store.ensureFileDiff('a')
  await store.ensureFileDiff('b')
  await flushPromises()
  expect(useMessagesStore().items).toHaveLength(2)
  expect(useMessagesStore().items.map(item => item.failure?.code).sort())
    .toEqual(['repository_not_in_session', 'transport'])
  expect(store.active.error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
  expect(store.active.errorDetails).toBe('Repository grant lost')
  expect(store.active.recovery).toBe('linkLocalRepository')
  expect(store.active.repositoryUnavailable).toBe(true)
  const panel = wrapper.getComponent(GcReviewAnalysisPanel)
  const constellation = wrapper.getComponent(GcReviewConstellation)
  const failureMessage = useMessagesStore().items.find(item => item.failure?.code === 'repository_not_in_session')
  expect(failureMessage?.action?.label).toBe(REVIEW_ANALYSIS_COPY.linkLocalRepository)
  expect(failureMessage?.action?.disabled?.()).toBe(true)
  expect(panel.find('.review-analysis-empty button').exists()).toBe(false)
  expect(constellation.find('.review-constellation-empty button').exists()).toBe(false)
  expect(panel.emitted('linkRepository')).toBeUndefined()
  expect(constellation.emitted('linkRepository')).toBeUndefined()
  expect(wrapper.text()).not.toContain('Repository grant lost')
  expect(wrapper.find('.review-rail').exists()).toBe(false)

  await store.ensureFileDiff('b', true)
  expect(store.active.repositoryUnavailable).toBe(true)
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'review-analysis')).toHaveLength(1)
  await store.ensureFileDiff('a', true)
  await flushPromises()
  expect(store.active.repositoryUnavailable).toBe(false)
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'review-analysis')).toHaveLength(0)
  expect(wrapper.find('.review-analysis-empty').exists()).toBe(false)
  expect(wrapper.find('.review-rail').exists()).toBe(true)
  wrapper.unmount()
})

it('hides retained cards and offers repository linking when a page load loses the repository', async () => {
  const pinia = createPinia()
  setActivePinia(pinia)
  const plan = visibleDiffAnalysis()
  plan.stacks = [
    reviewStack({ id: 'first', title: 'First', explanation: '', fileIds: ['a', 'b'] }),
    reviewStack({ id: 'second', title: 'Second', explanation: '', fileIds: ['c'] }),
  ]
  plan.fileTree = plan.stacks.map(stack => ({ stackId: stack.id, tree: { branches: [] } }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => ordinal === 1
    ? { status: 'error', error: { code: 'repository_not_in_session', message: 'Page grant lost' } }
    : ok(pages[ordinal]))
  const store = useReviewAnalysisStore()
  store.publishToastFailure({ kind: 'mount' })
  await store.load(review, headOid)
  const wrapper = mountAnalysisSurfaces(pinia)
  await flushPromises()
  expect(store.active.analysis?.stacks).toHaveLength(1)
  expect(store.active.repositoryUnavailable).toBe(true)
  expect(store.active.error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
  expect(store.active.recovery).toBe('linkLocalRepository')
  expect(store.active.pageErrors[1]).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
  expect(store.active.pageRecoveries[1]).toBe('linkLocalRepository')
  const panel = wrapper.getComponent(GcReviewAnalysisPanel)
  const constellation = wrapper.getComponent(GcReviewConstellation)
  expect(useMessagesStore().items).toMatchObject([{
    failure: { kind: 'review-analysis', code: 'repository_not_in_session' },
    text: REVIEW_REPOSITORY_UNAVAILABLE,
    detail: 'Page grant lost',
    action: { label: REVIEW_ANALYSIS_COPY.linkLocalRepository },
  }])
  expect(useMessagesStore().items[0]?.action?.disabled?.()).toBe(true)
  expect(panel.find('.review-analysis-empty button').exists()).toBe(false)
  expect(constellation.find('.review-constellation-empty button').exists()).toBe(false)
  expect(wrapper.find('.review-rail').exists()).toBe(false)
  mockCommands.getReviewFileDiff.mockRejectedValueOnce(new ReviewAnalysisApiError({ code: 'transport', message: 'Later diff failed' }))
  await store.ensureFileDiff('a')
  expect(store.active.error).toBe(REVIEW_REPOSITORY_UNAVAILABLE)
  expect(store.active.errorDetails).toBe('Page grant lost')
  expect(store.active.recovery).toBe('linkLocalRepository')
  const repositoryFailure = useMessagesStore().items.find(item => item.failure?.code === 'repository_not_in_session')
  expect(repositoryFailure?.action?.label).toBe(REVIEW_ANALYSIS_COPY.linkLocalRepository)
  const linkLocalRepository = vi.fn(async () => {})
  store.setRecoveryHandlers({ linkLocalRepository, syncAndRetry: vi.fn(async () => {}) })
  expect(repositoryFailure?.action?.disabled?.()).toBe(false)
  await repositoryFailure?.action?.run()
  expect(linkLocalRepository).toHaveBeenCalledOnce()
  expect(mockCommands.analyzePullRequest).not.toHaveBeenCalled()
  expect(panel.emitted('linkRepository')).toBeUndefined()
  expect(constellation.emitted('linkRepository')).toBeUndefined()
  expect(wrapper.text()).not.toContain('Page grant lost')
  wrapper.unmount()
})

it('renders a persisted stack before its neighboring page finishes loading', async () => {
  const plan = visibleDiffAnalysis()
  plan.stacks = [
    reviewStack({ id: 'first', title: 'First', explanation: 'First stack', fileIds: ['a', 'b'] }),
    reviewStack({ id: 'second', title: 'Second', explanation: 'Second stack', fileIds: ['c'] }),
  ]
  plan.fileTree = plan.stacks.map(stack => ({ stackId: stack.id, tree: { branches: [] } }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  let finishSecond!: (value: unknown) => void
  mockCommands.getReviewAnalysisPage.mockImplementation((_review, ordinal: number) =>
    ordinal === 1 ? new Promise(resolve => { finishSecond = resolve }) : Promise.resolve(ok(pages[ordinal])))
  const store = useReviewAnalysisStore()
  const loading = store.load(review, headOid)
  await vi.waitFor(() => expect(store.active.analysis?.stacks.map(stack => stack.id)).toEqual(['first']))
  expect(store.active.pageLoading[1]).toBe(true)
  finishSecond(ok(pages[1]))
  await loading
  expect(store.active.analysis?.stacks.map(stack => stack.id)).toEqual(['first', 'second'])
})

it('bounds resident scopes and releases a closed review tab', async () => {
  const scopeCount = REVIEW_RECORD_LIMIT + 2
  const reviews = Array.from({ length: scopeCount }, (_, index) => ({ ...review, number: index + 1 }))
  mockCommands.fixtureAnalysis.mockImplementation(async (context: WorkspaceReview) => {
    const plan = visibleDiffAnalysis()
    plan.scope.pullRequestId = String(context.number)
    return ok(plan)
  })
  const store = useReviewAnalysisStore()
  for (const context of reviews.slice(0, REVIEW_RECORD_LIMIT)) await store.load(context, headOid)
  expect(Object.keys(store.records)).toHaveLength(REVIEW_RECORD_LIMIT)
  const firstKey = reviewAnalysisScopeKey({ ...analysis().scope, pullRequestId: String(reviews[0]!.number) })
  const secondKey = reviewAnalysisScopeKey({ ...analysis().scope, pullRequestId: String(reviews[1]!.number) })
  await store.load(reviews[0]!, headOid)
  await store.load(reviews[REVIEW_RECORD_LIMIT]!, headOid)
  expect(Object.keys(store.records)).toHaveLength(REVIEW_RECORD_LIMIT)
  expect(store.records[firstKey]).toBeDefined()
  expect(store.records[secondKey]).toBeUndefined()
  await store.load(reviews[scopeCount - 1]!, headOid)
  expect(Object.keys(store.records)).toHaveLength(REVIEW_RECORD_LIMIT)
  const activeKey = store.activeScopeKey
  expect(activeKey).not.toBeNull()
  if (activeKey === null) throw new Error('Active review scope is missing')
  const resident = store.records[activeKey]
  expect(resident?.pages[0]).toBeDefined()
  await store.ensureFileDiff('a')
  expect(resident?.fileDiffs.a).toBeDefined()
  const tabs = useReviewTabsStore()
  const tabId = 'bounded-review-tab'
  tabs.register(tabId, reviews[scopeCount - 1]!)
  tabs.close(tabId)
  expect(store.records[activeKey]).toBeUndefined()
  expect(resident?.manifest).toBeNull()
  expect(resident?.pages).toEqual({})
  expect(resident?.fileDiffs).toEqual({})
  expect(Object.keys(store.records).length).toBeLessThanOrEqual(REVIEW_RECORD_LIMIT)
})

it('releases a failed closed scope while retaining only its unresolved unit', async () => {
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
  mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  await store.ensureFileDiff('a')
  const scopeKey = store.activeScopeKey
  expect(scopeKey).not.toBeNull()
  if (scopeKey === null) throw new Error('Active review scope is missing')
  const resident = store.records[scopeKey]
  expect(resident?.manifest).not.toBeNull()
  expect(resident?.fileDiffs.a).toBeDefined()
  resident!.pages = {}
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: {
    code: 'transport', message: 'Page unavailable',
  } })
  await store.requestPage(0, true, true)
  const failures = useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')
  const messages = useMessagesStore().items.filter(item => item.identity.kind === 'review-analysis')
  expect(failures).toHaveLength(1)
  expect(messages).toHaveLength(1)
  const tabs = useReviewTabsStore()
  tabs.register('failed-review-tab', review)
  tabs.close('failed-review-tab')
  expect(store.records[scopeKey]).toBeUndefined()
  expect(resident?.manifest).toBeNull()
  expect(resident?.analysis).toBeNull()
  expect(resident?.pages).toEqual({})
  expect(resident?.fileDiffs).toEqual({})
  expect(resident?.pageErrors).toEqual({})
  expect(resident?.failures).toEqual({})
  expect(Object.keys(store.failureScopes)).toEqual([messages[0]!.key])
  expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(1)
  expect(useMessagesStore().items.filter(item => item.identity.kind === 'review-analysis')).toHaveLength(1)
  expect(messages[0]?.action?.disabled?.()).toBe(true)
  await store.load(review, headOid)
  expect(store.active.pages[0]).toBeDefined()
  expect(useBackgroundTasksStore().failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(0)
  expect(useMessagesStore().items.filter(item => item.identity.kind === 'review-analysis')).toHaveLength(0)
  expect(Object.keys(store.failureScopes)).toHaveLength(0)
})

it('ignores a late page response after its scope is evicted', async () => {
  const scopeCount = REVIEW_RECORD_LIMIT + 1
  const reviews = Array.from({ length: scopeCount }, (_, index) => ({ ...review, number: index + 1 }))
  mockCommands.fixtureAnalysis.mockImplementation(async (context: WorkspaceReview) => {
    const plan = visibleDiffAnalysis()
    plan.scope.pullRequestId = String(context.number)
    return ok(plan)
  })
  let finishPage!: (value: unknown) => void
  mockCommands.getReviewAnalysisPage.mockImplementationOnce(() => new Promise(resolve => { finishPage = resolve }))
  const store = useReviewAnalysisStore()
  const firstLoad = store.load(reviews[0]!, headOid)
  await vi.waitFor(() => expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1))
  const stalePage = pages[0]
  expect(stalePage).toBeDefined()
  if (stalePage === undefined) throw new Error('Page fixture is missing')
  const firstKey = reviewAnalysisScopeKey({ ...analysis().scope, pullRequestId: String(reviews[0]!.number) })
  const firstRecord = store.records[firstKey]
  expect(firstRecord).toBeDefined()
  for (const context of reviews.slice(1)) await store.load(context, headOid)
  expect(Object.keys(store.records)).toHaveLength(REVIEW_RECORD_LIMIT)
  expect(store.records[firstKey]).toBeUndefined()
  await store.load(reviews[0]!, headOid)
  const replacement = store.records[firstKey]
  const replacementPage = replacement?.pages[0]
  expect(replacement).toBeDefined()
  expect(replacementPage).toBeDefined()
  finishPage(ok(stalePage))
  await firstLoad
  expect(firstRecord?.pages).toEqual({})
  expect(store.records[firstKey]).toBe(replacement)
  expect(store.records[firstKey]?.pages[0]).toBe(replacementPage)
})

// see NGG-1964
it.each(['message', 'background'] as const)('retries a retained distant page through its %s entry after the cache fills', async retrySurface => {
  const contexts = Array.from({ length: REVIEW_RECORD_LIMIT + 1 }, (_, index) => ({ ...review, number: index + 1 }))
  mockCommands.fixtureAnalysis.mockImplementation(async (context: WorkspaceReview) => {
    const plan = analysis()
    plan.scope.pullRequestId = String(context.number)
    plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
    return ok(plan)
  })
  const store = useReviewAnalysisStore()
  const first = contexts[0]!
  await store.load(first, headOid)
  const failedOrdinal = REVIEW_PAGE_WINDOW_RADIUS + 1
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: {
    code: 'transport', message: 'Evicted page unavailable',
  } })
  await store.requestPage(failedOrdinal)
  const messages = useMessagesStore()
  const tasks = useBackgroundTasksStore()
  expect(messages.items).toHaveLength(1)
  expect(tasks.failures.filter(failure => failure.kind === 'review-analysis-page')).toHaveLength(1)
  const messageId = messages.items[0]!.id
  const failureId = tasks.failures.find(failure => failure.kind === 'review-analysis-page')!.id
  const messageKey = messages.items[0]!.key
  const scopeKey = reviewAnalysisScopeKey({ ...analysis().scope, pullRequestId: String(first.number) })

  for (const context of contexts.slice(1)) await store.load(context, headOid)
  expect(Object.keys(store.records)).toHaveLength(REVIEW_RECORD_LIMIT)
  // see NGG-1964
  expect(store.records[scopeKey]?.pageErrors[failedOrdinal]).toBeDefined()
  expect(messages.items).toMatchObject([{ id: messageId, key: messageKey }])
  expect(tasks.failures.find(failure => failure.id === failureId)).toBeDefined()

  await store.load(first, headOid)
  expect(store.active.pages[failedOrdinal]).toBeUndefined()
  expect(messages.items[0]?.action?.disabled?.()).toBe(false)
  expect(tasks.failures.find(failure => failure.id === failureId)?.retry?.available()).toBe(true)
  const previousRequests = mockCommands.getReviewAnalysisPage.mock.calls.length
  if (retrySurface === 'message') await messages.act(messageId)
  else {
    tasks.retry(failureId)
    await vi.waitFor(() => expect(store.active.pages[failedOrdinal]).toBeDefined())
  }
  expect(mockCommands.getReviewAnalysisPage.mock.calls.slice(previousRequests)).toEqual([[first, failedOrdinal, expect.anything()]])
  expect(store.active.pages[failedOrdinal]).toBeDefined()
  expect(messages.items.filter(item => item.key === messageKey)).toHaveLength(0)
  expect(tasks.failures.filter(failure => failure.id === failureId)).toHaveLength(0)
})

it('keeps a bounded page window across a 3,145-file, 300-stack review and retries one failed page', async () => {
  const fileCount = 3_145
  const stackCount = 300
  const plan = analysis()
  plan.files = Array.from({ length: fileCount }, (_, index) => reviewFile({
    id: `file-${index}`, path: `src/file-${index}.ts`, previousPath: null,
    reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
    lineCoverage: { kind: 'complete' }, sectionTree: null,
  }))
  plan.stacks = Array.from({ length: stackCount }, (_, index) => reviewStack({
    id: `stack-${index}`, title: `Stack ${index}`, explanation: '',
    fileIds: plan.files.filter((_, fileIndex) => fileIndex % stackCount === index).map(file => file.id),
  }))
  expect(plan.files.length).toBeGreaterThan(3_000)
  expect(plan.stacks.length).toBeGreaterThan(256)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  expect(store.active.manifest?.fileIds).toHaveLength(fileCount)
  expect(Object.keys(store.active.pages).length).toBeGreaterThan(0)
  expect(Object.keys(store.active.pages).length).toBeLessThanOrEqual(3)
  await store.focusStack(150)
  expect(Object.keys(store.active.pages).map(Number).sort((left, right) => left - right)).toEqual([149, 150, 151])
  expect(store.active.analysis?.files.length).toBeLessThan(plan.files.length)
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({
    status: 'error', error: { code: 'transport', message: 'Page unavailable' },
  })
  await store.focusStack(200)
  expect(Object.values(store.active.pageErrors).length).toBeGreaterThan(0)
  const failed = Number(Object.keys(store.active.pageErrors)[0])
  expect(store.active.pageRecoveries[failed]).toBe('retry')
  await store.requestPage(failed, true)
  expect(store.active.pageErrors[failed]).toBeUndefined()
  expect(store.active.pageRecoveries[failed]).toBeUndefined()
  expect(Object.keys(store.active.pages).length).toBeLessThanOrEqual(3)
})

it('reports an uncached stack page in the footer until it succeeds or fails', async () => {
  const plan = analysis()
  plan.stacks = [reviewStack({ id: 'test-stack', title: 'Test stack', explanation: '', fileIds: [] })]
  plan.fileTree = [{ stackId: 'test-stack', tree: { branches: [] } }]
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const store = useReviewAnalysisStore()
  const tasks = useBackgroundTasksStore()
  await store.load(review, headOid)
  const page = store.active.pages[0]
  expect(page).toBeDefined()
  if (page === undefined) throw new Error('Stack page fixture is missing')
  store.active.pages = {}
  store.active.analysis = null
  let finish!: (value: unknown) => void
  mockCommands.getReviewAnalysisPage.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  const loading = store.requestPage(0, true)
  const task = tasks.tasks.find(candidate => candidate.kind === 'review-analysis-page')
  expect(task).toBeDefined()
  expect(task?.progress).toEqual({ completed: 0, total: 1 })
  expect(task?.detail).toContain('Stack 1 of 1')
  expect(store.active.pageLoading[0]).toBe(true)
  const channel = mockCommands.getReviewAnalysisPage.mock.calls.at(-1)?.[2] as { onmessage: (value: { phase: 'preparingRepository' }) => void } | undefined
  if (channel === undefined) throw new Error('Stack page channel is missing')
  channel.onmessage({ phase: 'preparingRepository' })
  expect(tasks.tasks.find(candidate => candidate.id === task?.id)?.detail).toContain('Preparing repository')
  finish(ok(page))
  await loading
  expect(store.active.pageLoading[0]).toBe(false)
  expect(tasks.tasks.some(candidate => candidate.kind === 'review-analysis-page')).toBe(false)
  expect(tasks.failures.some(candidate => candidate.kind === 'review-analysis-page')).toBe(false)

  store.active.pages = {}
  store.active.analysis = null
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: { code: 'transport', message: 'Page unavailable' } })
  await store.requestPage(0, true)
  const failure = tasks.failures.find(candidate => candidate.kind === 'review-analysis-page')
  expect(failure?.message).toBe(REVIEW_ANALYSIS_COPY.connectionFailed)
  expect(failure?.detail).toContain('Stack 1 of 1')
  expect(failure?.retry?.available()).toBe(true)
})

it('ends a pending stack page task on PR switch and drops its late progress', async () => {
  const plan = analysis()
  plan.stacks = [reviewStack({ id: 'test-stack', title: 'Test stack', explanation: '', fileIds: [] })]
  plan.fileTree = [{ stackId: 'test-stack', tree: { branches: [] } }]
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const store = useReviewAnalysisStore()
  const tasks = useBackgroundTasksStore()
  await store.load(review, headOid)
  store.active.pages = {}
  store.active.analysis = null
  mockCommands.getReviewAnalysisPage.mockImplementationOnce(() => new Promise(() => {}))
  void store.requestPage(0, true)
  const task = tasks.tasks.find(candidate => candidate.kind === 'review-analysis-page')
  expect(task).toBeDefined()
  const channel = mockCommands.getReviewAnalysisPage.mock.calls.at(-1)?.[2] as { onmessage: (value: { phase: 'preparingRepository' }) => void } | undefined
  if (channel === undefined) throw new Error('Stack page channel is missing')
  const describe = vi.spyOn(tasks, 'describe')
  mockCommands.getReviewAnalysisManifest.mockImplementationOnce(() => new Promise(() => {}))
  void store.load({ ...review, number: review.number + 1 }, headOid)
  expect(tasks.tasks.some(candidate => candidate.id === task?.id && candidate.outcome === null)).toBe(false)
  expect(tasks.completed.some(candidate => candidate.id === task?.id && candidate.outcome === 'cancelled')).toBe(true)
  expect(store.records[reviewAnalysisScopeKey(plan.scope)]?.pageLoading[0]).toBeUndefined()
  channel.onmessage({ phase: 'preparingRepository' })
  expect(describe).not.toHaveBeenCalled()
})

it('cancels pending page tasks after their provider account is removed', async () => {
  const plan = analysis()
  plan.stacks = [0, 1].map(index => reviewStack({ id: `test-stack-${index}`, title: `Test stack ${index}`, explanation: '', fileIds: [] }))
  plan.fileTree = plan.stacks.map(stack => ({ stackId: stack.id, tree: { branches: [] } }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const providers = useProvidersStore()
  const account: ProviderAccountView = { connectionId: review.connectionId, kind: 'gitHub', deployment: 'cloud', accountId: 'account-1', login: 'reviewer',
    apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' }
  providers.accounts = [account]
  const store = useReviewAnalysisStore()
  const tasks = useBackgroundTasksStore()
  await store.load(review, headOid)
  store.active.pages = {}
  store.active.analysis = null
  mockCommands.getReviewAnalysisPage.mockImplementation(() => new Promise(() => {}))
  void store.requestPage(0, true)
  const firstTask = tasks.tasks.find(candidate => candidate.kind === 'review-analysis-page')
  expect(firstTask?.identityKey).not.toBeNull()
  providers.accounts = []
  void store.requestPage(1, true)
  const pageTasks = tasks.tasks.filter(candidate => candidate.kind === 'review-analysis-page')
  expect(pageTasks).toHaveLength(2)
  expect(pageTasks.map(candidate => candidate.identityKey)).toContain(firstTask?.identityKey)
  mockCommands.getReviewAnalysisManifest.mockImplementationOnce(() => new Promise(() => {}))
  void store.load({ ...review, number: review.number + 1 }, headOid)

  expect(tasks.tasks.filter(candidate => candidate.kind === 'review-analysis-page' && candidate.outcome === null)).toHaveLength(0)
  expect(tasks.completed.filter(candidate => candidate.kind === 'review-analysis-page' && candidate.outcome === 'cancelled')).toHaveLength(2)
})

it('evicts pages with drafts while retaining draft anchors for a revisited stack', async () => {
  const stackCount = REVIEW_PAGE_WINDOW_RADIUS * 2 + REVIEW_PAGE_PIN_LIMIT + 6
  const plan = analysis()
  plan.files = Array.from({ length: stackCount }, (_, index) => reviewFile({
    id: `draft-file-${index}`, path: `src/draft-${index}.ts`, previousPath: null,
    reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
    lineCoverage: { kind: 'complete' }, sectionTree: null,
  }))
  plan.stacks = plan.files.map((file, index) => reviewStack({
    id: `draft-stack-${index}`, title: `Draft stack ${index}`, explanation: '', fileIds: [file.id],
  }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const store = useReviewAnalysisStore()
  const drafts = useReviewDraftsStore()
  drafts.records['draft-tab'] = {
    context: review, localRepositoryId: null, repoPath: null, pullRequestId: null,
    draft: null, syncState: 'unavailable', error: null, submitting: false, submitError: null,
    receipt: null, persistedCommentIds: {}, saveGeneration: 0, draftGeneration: 0, sessionDraft: null,
  }
  await store.load(review, headOid)
  for (let ordinal = 0; ordinal < stackCount; ordinal += 1) {
    const file = plan.files[ordinal]!
    drafts.upsertSessionComment('draft-tab', baseOid, headOid, {
      path: file.path, side: 'new', lineStart: 1, lineEnd: 1, anchorHeadOid: headOid,
      body: `draft ${ordinal}`,
    })
    await store.focusStack(ordinal)
    expect(Object.keys(store.active.pages).length).toBeLessThanOrEqual(REVIEW_PAGE_WINDOW_RADIUS * 2 + 1 + REVIEW_PAGE_PIN_LIMIT)
  }
  expect(store.active.pages[0]).toBeUndefined()
  expect(drafts.records['draft-tab']?.sessionDraft?.comments).toHaveLength(stackCount)
  await store.focusStack(0)
  expect(mockCommands.getReviewAnalysisPage.mock.calls.filter(([, ordinal]) => ordinal === 0)).toHaveLength(2)
  expect(store.active.pages[0]?.files[0]?.path).toBe(plan.files[0]?.path)
  expect(drafts.records['draft-tab']?.sessionDraft?.comments[0]).toMatchObject({
    path: plan.files[0]?.path, lineStart: 1, body: 'draft 0',
  })
})

it('validates a 20,000-stack manifest with bounded indexed reads', () => {
  const stackCount = 20_000
  const manifest = paged(analysis())
  let indexedReads = 0
  manifest.stackIds = new Proxy(Array.from({ length: stackCount }, (_, index) => `stack-${index}`), {
    get(target, property, receiver) {
      if (typeof property === 'string' && /^\d+$/.test(property)) indexedReads += 1
      return Reflect.get(target, property, receiver)
    },
  })
  manifest.fileTreeStackIds = Array.from(manifest.stackIds)
  expect(manifest.stackIds).toHaveLength(stackCount)
  expect(validManifest(manifest)).toBe(true)
  expect(indexedReads).toBeLessThanOrEqual(stackCount * 4)
})

it('validates a large page without nested membership scans', () => {
  const fileCount = 1_000
  const plan = analysis()
  plan.files = Array.from({ length: fileCount }, (_, index) => reviewFile({
    id: `file-${index}`, path: `src/file-${index}.ts`, previousPath: null,
    reviewPriority: 'primary', changeKind: 'runtime', explanation: '',
    lineCoverage: { kind: 'complete' }, sectionTree: null,
  }))
  const stack = reviewStack({ id: 'large-stack', title: 'Large stack', explanation: '', fileIds: plan.files.map(file => file.id) })
  const manifest = paged(analysis())
  manifest.stackIds = [stack.id]
  manifest.fileTreeStackIds = [stack.id]
  manifest.fileIds = plan.files.map(file => file.id)
  const page: ReviewAnalysisPage = {
    generation: manifest.generation, ordinal: 0, nextOrdinal: null, stack, files: plan.files,
    fileTree: { stackId: stack.id, tree: { branches: [] } }, relations: [],
  }
  const stackIncludes = vi.spyOn(stack.fileIds, 'includes')
  const manifestIncludes = vi.spyOn(manifest.fileIds, 'includes')
  expect(validPage(manifest, 0, page)).toBe(true)
  expect(stackIncludes).not.toHaveBeenCalled()
  expect(manifestIncludes).not.toHaveBeenCalled()
})

it('rejects overlapping page files and incomplete manifest coverage', async () => {
  const firstPlan = analysis()
  firstPlan.files = ['a', 'b'].map(id => reviewFile({
    id, path: `src/${id}.ts`, previousPath: null, reviewPriority: 'primary',
    changeKind: 'runtime', explanation: '', lineCoverage: { kind: 'complete' }, sectionTree: null,
  }))
  firstPlan.stacks = ['first', 'second'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: ['a'] }))
  const firstManifest = paged(firstPlan)
  expect(pages).toHaveLength(2)
  expect(validManifest(firstManifest)).toBe(true)
  expect(pages.every((page, ordinal) => validPage(firstManifest, ordinal, page))).toBe(true)
  mockCommands.getReviewAnalysisManifest.mockResolvedValue(ok(firstManifest))
  const firstStore = useReviewAnalysisStore()
  await firstStore.load(review, headOid)
  expect(firstStore.active.pages[0]?.files.map(file => file.id)).toEqual(['a'])
  expect(firstStore.active.pages[1]).toBeUndefined()
  expect(firstStore.active.pageErrors[1]).toBe(REVIEW_ANALYSIS_COPY.invalidPayload)
  expect(firstStore.active.pageRecoveries[1]).toBe('reanalyze')

  const secondPlan = analysis()
  secondPlan.files = ['a', 'b', 'c'].map(id => reviewFile({
    id, path: `src/${id}.ts`, previousPath: null, reviewPriority: 'primary',
    changeKind: 'runtime', explanation: '', lineCoverage: { kind: 'complete' }, sectionTree: null,
  }))
  secondPlan.stacks = ['a', 'b'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [id] }))
  const secondManifest = paged(secondPlan)
  secondManifest.stackSummaries = []
  expect(validManifest({ ...secondManifest, stackIds: [], fileTreeStackIds: [] })).toBe(false)
  expect(pages).toHaveLength(2)
  expect(validManifest(secondManifest)).toBe(true)
  expect(pages.every((page, ordinal) => validPage(secondManifest, ordinal, page))).toBe(true)
  mockCommands.getReviewAnalysisManifest.mockResolvedValue(ok(secondManifest))
  setActivePinia(createPinia())
  const secondStore = useReviewAnalysisStore()
  await secondStore.load(review, headOid)
  expect(secondStore.active.pages[0]?.files.map(file => file.id)).toEqual(['a'])
  expect(secondStore.active.pages[1]).toBeUndefined()
  expect(secondStore.active.pageErrors[1]).toBe(REVIEW_ANALYSIS_COPY.invalidPayload)
  expect(secondStore.active.pageRecoveries[1]).toBe('reanalyze')
})

it('requires re-analysis when a stored stack page fails validation', async () => {
  const pinia = createPinia()
  setActivePinia(pinia)
  const plan = visibleDiffAnalysis()
  expect(plan.files).toHaveLength(3)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({
    status: 'error', error: { code: 'validation', message: 'review analysis stack page is missing' },
  })
  const store = useReviewAnalysisStore()
  store.publishToastFailure({ kind: 'mount' })
  await store.load(review, headOid)
  expect(store.active.pageRecoveries[0]).toBe('reanalyze')
  expect(store.active.pageErrors[0]).toBe(REVIEW_ANALYSIS_COPY.invalidPayload)
  expect(store.active.pageErrorDetails[0]).toBe('review analysis stack page is missing')
  expect(useMessagesStore().items.some(item => item.detail === 'review analysis stack page is missing')).toBe(true)
  const footer = mount(GcMessages, { global: { plugins: [pinia] }, attachTo: document.body })
  await footer.get('[data-ui="messages.trigger"]').trigger('click')
  expect(document.body.querySelector('[data-ui="messages.panel"]')?.textContent).toContain('review analysis stack page is missing')
  footer.unmount()
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1)
  await store.requestPage(0, true)
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1)
  const failure = useBackgroundTasksStore().failures.find(candidate => candidate.kind === 'review-analysis-page')
  expect(failure?.retry).toBeNull()
  const pageMessage = useMessagesStore().items.find(item => item.identity.kind === 'review-analysis')
  expect(pageMessage?.action).toBeDefined()
  expect(pageMessage?.action?.disabled?.()).toBe(false)
  const reanalyze = vi.spyOn(store, 'retryTrackedAnalysis').mockResolvedValue()
  if (pageMessage === undefined) throw new Error('Page failure message missing')
  await useMessagesStore().act(pageMessage.id)
  expect(reanalyze).toHaveBeenCalledWith(review, headOid, 0, true)
})

it('requires re-analysis when the manifest disappears during a page read', async () => {
  const plan = visibleDiffAnalysis()
  expect(plan.files).toHaveLength(3)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({
    status: 'error', error: { code: 'not_found', message: 'review analysis manifest is missing' },
  })
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  expect(store.active.pageRecoveries[0]).toBe('reanalyze')
  expect(store.active.pageErrors[0]).toBe(REVIEW_ANALYSIS_COPY.loadFailed)
  expect(useMessagesStore().items.some(item => item.detail === 'review analysis manifest is missing')).toBe(true)
  await store.requestPage(0, true)
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1)
})

it('keeps Retry from starting a second analysis while another page is pending', async () => {
  const plan = analysis()
  plan.stacks = [
    reviewStack({ id: 'first', title: 'First', explanation: '', fileIds: [] }),
    reviewStack({ id: 'second', title: 'Second', explanation: '', fileIds: [] }),
  ]
  mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(plan)))
  let finishPage!: (value: unknown) => void
  mockCommands.getReviewAnalysisPage.mockImplementation((_review, ordinal: number) => ordinal === 0
    ? Promise.resolve({ status: 'error', error: { code: 'transport', message: 'Page unavailable' } })
    : new Promise(resolve => { finishPage = resolve }))

  const store = useReviewAnalysisStore()
  const running = store.analyze(review, headOid)
  await vi.waitFor(() => expect(useToastStore().items).toHaveLength(1))
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(2)
  expect(store.active.analyzing).toBe(true)
  expect(useToastStore().items[0]?.action).toBeDefined()
  await useToastStore().items[0]?.action?.run()
  expect(mockCommands.analyzePullRequest).toHaveBeenCalledTimes(1)

  const secondPage = pages[1]
  if (secondPage === undefined) throw new Error('Second page fixture is missing')
  finishPage(ok(secondPage))
  await running
  expect(store.active.analyzing).toBe(false)
  expect(store.active.pageErrors[0]).toBe(REVIEW_ANALYSIS_COPY.connectionFailed)
})

it('keeps Retry from starting analysis while a saved plan page is pending', async () => {
  const plan = analysis()
  plan.stacks = [
    reviewStack({ id: 'first', title: 'First', explanation: '', fileIds: [] }),
    reviewStack({ id: 'second', title: 'Second', explanation: '', fileIds: [] }),
  ]
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  let finishPage!: (value: unknown) => void
  mockCommands.getReviewAnalysisPage.mockImplementation((_review, ordinal: number) => ordinal === 0
    ? Promise.resolve({ status: 'error', error: { code: 'transport', message: 'Page unavailable' } })
    : new Promise(resolve => { finishPage = resolve }))

  const store = useReviewAnalysisStore()
  const loading = store.load(review, headOid)
  await vi.waitFor(() => expect(useToastStore().items).toHaveLength(1))
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(2)
  expect(store.active.loading).toBe(true)
  await useToastStore().items[0]?.action?.run()
  expect(mockCommands.analyzePullRequest).not.toHaveBeenCalled()

  const secondPage = pages[1]
  if (secondPage === undefined) throw new Error('Second page fixture is missing')
  finishPage(ok(secondPage))
  await loading
  expect(store.active.loading).toBe(false)
  expect(store.active.pageErrors[0]).toBe(REVIEW_ANALYSIS_COPY.connectionFailed)
})

it('enables a page failure Retry only after the other saved plan page settles', async () => {
  const plan = analysis()
  plan.stacks = [
    reviewStack({ id: 'first', title: 'First', explanation: '', fileIds: [] }),
    reviewStack({ id: 'second', title: 'Second', explanation: '', fileIds: [] }),
  ]
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  let finishPage!: (value: unknown) => void
  mockCommands.getReviewAnalysisPage.mockImplementation((_review, ordinal: number) => ordinal === 0
    ? Promise.resolve({ status: 'error', error: { code: 'transport', message: 'Page unavailable' } })
    : new Promise(resolve => { finishPage = resolve }))

  const store = useReviewAnalysisStore()
  const loading = store.load(review, headOid)
  await vi.waitFor(() => expect(useToastStore().items).toHaveLength(1))
  const toast = useToastStore().items[0]
  expect(toast?.action?.disabled?.()).toBe(true)
  if (toast === undefined) throw new Error('Failure toast is missing')
  await useToastStore().act(toast.id)
  expect(mockCommands.analyzePullRequest).not.toHaveBeenCalled()

  const secondPage = pages[1]
  if (secondPage === undefined) throw new Error('Second page fixture is missing')
  finishPage(ok(secondPage))
  await loading
  expect(useToastStore().items).toHaveLength(1)
  expect(toast.action?.disabled?.()).toBe(false)

  mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => ok(pages[ordinal]))
  await useToastStore().act(toast.id)
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(3)
  expect(mockCommands.analyzePullRequest).not.toHaveBeenCalled()
  expect(store.active.pageErrors[REVIEW_FIRST_PAGE_ORDINAL]).toBeUndefined()
  expect(useToastStore().items).toHaveLength(0)
})

it('keeps a failed first page toast when the second page succeeds', async () => {
  const plan = analysis()
  plan.stacks = ['first', 'second'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) =>
    ordinal === REVIEW_FIRST_PAGE_ORDINAL
      ? { status: 'error', error: { code: 'transport', message: 'First page unavailable' } }
      : ok(pages[ordinal]))

  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  expect(store.active.pageErrors[REVIEW_FIRST_PAGE_ORDINAL]).toBe(REVIEW_ANALYSIS_COPY.connectionFailed)
  expect(store.active.pages[REVIEW_SECOND_PAGE_ORDINAL]).toBeDefined()
  expect(useToastStore().items).toHaveLength(1)
  expect(useToastStore().items[0]?.action?.disabled?.()).toBe(false)
})

it('keeps the toast when the first of two failed pages is retried successfully', async () => {
  const plan = analysis()
  plan.stacks = ['first', 'second'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockResolvedValue({ status: 'error', error: { code: 'transport', message: 'Page unavailable' } })

  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  expect(Object.keys(store.active.pageErrors)).toHaveLength(plan.stacks.length)
  mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => ok(pages[ordinal]))
  await store.requestPage(REVIEW_FIRST_PAGE_ORDINAL, true)

  expect(store.active.pageErrors[REVIEW_FIRST_PAGE_ORDINAL]).toBeUndefined()
  expect(store.active.pageErrors[REVIEW_SECOND_PAGE_ORDINAL]).toBeDefined()
  expect(useToastStore().items).toHaveLength(1)
  expect(useToastStore().items[0]?.action?.disabled?.()).toBe(false)
})

it('keeps each failed page in Messages and Background jobs until that page recovers', async () => {
  const plan = analysis()
  plan.stacks = ['first', 'second'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockResolvedValue({ status: 'error', error: { code: 'transport', message: 'Page unavailable' } })

  const store = useReviewAnalysisStore()
  const tasks = useBackgroundTasksStore()
  await store.load(review, headOid)
  const failed = tasks.failures.filter(task => task.kind === 'review-analysis-page')
  expect(failed).toHaveLength(2)
  expect(new Set(failed.map(task => task.identityKey)).size).toBe(plan.stacks.length)
  const pageMessages = useMessagesStore().items.filter(item => item.failure?.kind === 'review-analysis')
  expect(pageMessages).toHaveLength(plan.stacks.length)
  expect(new Set(pageMessages.map(item => item.identity.subject)).size).toBe(plan.stacks.length)
  expect(pageMessages.map(item => item.action?.label)).toEqual([
    REVIEW_ANALYSIS_COPY.retry, REVIEW_ANALYSIS_COPY.retry,
  ])

  mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => ok(pages[ordinal]))
  await useMessagesStore().act(pageMessages[0]!.id)
  expect(tasks.failures.filter(task => task.kind === 'review-analysis-page')).toMatchObject([
    { identityKey: failed.find(task => task.detail?.includes('Stack 2 of 2'))?.identityKey },
  ])
  expect(tasks.failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(1)
  const remainingMessages = useMessagesStore().items.filter(item => item.failure?.kind === 'review-analysis')
  expect(remainingMessages).toHaveLength(1)
  expect(remainingMessages[0]?.key).toBe(pageMessages[1]?.key)
  await store.requestPage(REVIEW_SECOND_PAGE_ORDINAL, true)
  expect(tasks.failures.filter(task => task.kind === 'review-analysis-page')).toHaveLength(0)
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'review-analysis')).toHaveLength(0)
})

it('records a tracked page failure once in Background jobs', async () => {
  const plan = analysis()
  plan.stacks = [reviewStack({ id: 'first', title: 'First', explanation: '', fileIds: [] })]
  mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(plan)))
  mockCommands.getReviewAnalysisPage.mockResolvedValue({ status: 'error', error: {
    code: 'transport', message: 'Page unavailable',
  } })
  const store = useReviewAnalysisStore()
  await store.retryTrackedAnalysis(review, headOid)
  const tasks = useBackgroundTasksStore()
  const failures = tasks.failures.filter(failure => failure.kind === 'review-analysis-page'
    || failure.kind === 'review-analysis')
  expect(failures).toHaveLength(1)
  expect(failures[0]?.kind).toBe('review-analysis-page')
  expect(useMessagesStore().items.filter(item => item.failure?.kind === 'review-analysis')).toHaveLength(1)
  expect(store.active.pageErrors[REVIEW_FIRST_PAGE_ORDINAL]).toBe(REVIEW_ANALYSIS_COPY.connectionFailed)
})

it('keeps changed page failure text separate while retaining its Background jobs ID', async () => {
  const plan = analysis()
  plan.stacks = [reviewStack({ id: 'first', title: 'First', explanation: '', fileIds: [] })]
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: {
    code: 'transport', message: 'Page transport failed',
  } }).mockResolvedValueOnce({ status: 'error', error: {
    code: 'provider', message: 'Page provider failed',
  } }).mockImplementationOnce(async (_review, ordinal: number) => ok(pages[ordinal]))
  const store = useReviewAnalysisStore()
  store.publishToastFailure({ kind: 'mount' })
  await store.load(review, headOid)
  const messages = useMessagesStore()
  const tasks = useBackgroundTasksStore()
  expect(messages.items).toHaveLength(1)
  expect(tasks.failures).toHaveLength(1)
  const messageId = messages.items[0]!.id
  const messageKey = messages.items[0]!.key
  const failureId = tasks.failures[0]!.id
  const toastId = useToastStore().items[0]?.id
  expect(toastId).toBeDefined()
  await store.requestPage(REVIEW_FIRST_PAGE_ORDINAL, true)
  expect(messages.items).toMatchObject([
    { id: messageId, count: 1, failure: { code: 'transport' }, text: REVIEW_ANALYSIS_COPY.connectionFailed,
      detail: 'Page transport failed' },
    { count: 1, failure: { code: 'provider' }, text: REVIEW_ANALYSIS_COPY.providerFailed,
      detail: 'Page provider failed' },
  ])
  expect(messages.items[0]?.key).toBe(messageKey)
  expect(messages.items[1]?.key).not.toBe(messageKey)
  expect(tasks.failures.map(failure => failure.id)).toEqual([failureId])
  expect(useToastStore().items).toHaveLength(2)
  expect(useToastStore().items[0]?.id).toBe(toastId)
  await store.requestPage(REVIEW_FIRST_PAGE_ORDINAL, true)
  expect(messages.items).toHaveLength(0)
  expect(tasks.failures).toHaveLength(0)
  expect(useToastStore().items).toHaveLength(0)
})

it('publishes an ordinary page failure and dismisses it when that page succeeds', async () => {
  const plan = analysis()
  plan.stacks = [reviewStack({ id: 'first', title: 'First', explanation: '', fileIds: [] })]
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: {
    code: 'transport', message: 'Page unavailable',
  } }).mockImplementationOnce(async (_review, ordinal: number) => ok(pages[ordinal]))
  const store = useReviewAnalysisStore()
  store.publishToastFailure({ kind: 'mount' })

  await store.load(review, headOid)
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(1)
  expect(useMessagesStore().items).toMatchObject([{ failure: { kind: 'review-analysis', code: 'transport' } }])
  expect(useBackgroundTasksStore().failures.filter(failure => failure.kind === 'review-analysis-page')).toHaveLength(1)

  await store.requestPage(0, true)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useBackgroundTasksStore().failures.filter(failure => failure.kind === 'review-analysis-page')).toHaveLength(0)
})

it.each(['manifest reload', 'reanalysis'] as const)('keeps a failed page retry usable across %s until that page succeeds', async operation => {
  const plan = analysis()
  plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const failedOrdinal = REVIEW_PAGE_WINDOW_RADIUS + 1
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: {
    code: 'transport', message: 'Distant page unavailable',
  } })
  await store.requestPage(failedOrdinal)
  const messages = useMessagesStore()
  const tasks = useBackgroundTasksStore()
  expect(messages.items).toHaveLength(1)
  expect(tasks.failures.filter(failure => failure.kind === 'review-analysis-page')).toHaveLength(1)
  const messageId = messages.items[0]!.id
  const failureId = tasks.failures.find(failure => failure.kind === 'review-analysis-page')!.id

  if (operation === 'manifest reload') await store.load(review, headOid, true)
  else {
    mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(plan)))
    await store.analyze(review, headOid)
  }

  expect(store.active.pageErrors[failedOrdinal]).toBeDefined()
  expect(store.active.pageRecoveries[failedOrdinal]).toBe('retry')
  // see NGG-1964
  expect(messages.items).toMatchObject([{ id: messageId, text: REVIEW_ANALYSIS_COPY.connectionFailed,
    detail: 'Distant page unavailable' }])
  expect(messages.items[0]?.action?.disabled?.()).toBe(false)
  expect(tasks.failures.filter(failure => failure.kind === 'review-analysis-page')).toMatchObject([{ id: failureId }])
  expect(tasks.failures.find(failure => failure.id === failureId)?.retry?.available()).toBe(true)
  await messages.act(messageId)
  expect(store.active.pages[failedOrdinal]).toBeDefined()
  expect(store.active.pageErrors[failedOrdinal]).toBeUndefined()
  expect(messages.items).toHaveLength(0)
  expect(tasks.failures.filter(failure => failure.kind === 'review-analysis-page')).toHaveLength(0)
})

it('keeps a failed page retry usable after reanalysis fails', async () => {
  const plan = analysis()
  plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const failedOrdinal = REVIEW_PAGE_WINDOW_RADIUS + 1
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: {
    code: 'transport', message: 'Distant page unavailable',
  } })
  await store.requestPage(failedOrdinal)
  const messages = useMessagesStore()
  const tasks = useBackgroundTasksStore()
  expect(messages.items).toHaveLength(1)
  expect(tasks.failures.filter(failure => failure.kind === 'review-analysis-page')).toHaveLength(1)
  const pageId = messages.items[0]!.id
  const failureId = tasks.failures.find(failure => failure.kind === 'review-analysis-page')!.id
  mockCommands.analyzePullRequest.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'Reanalysis failed' } })

  await store.analyze(review, headOid)

  expect(store.active.manifest).toBeNull()
  expect(messages.items.find(item => item.id === pageId)?.action?.disabled?.()).toBe(false)
  expect(tasks.failures.find(failure => failure.id === failureId)?.retry?.available()).toBe(true)
  await messages.act(pageId)
  expect(store.active.pages[failedOrdinal]).toBeDefined()
  expect(messages.items.find(item => item.id === pageId)).toBeUndefined()
  expect(tasks.failures.find(failure => failure.id === failureId)).toBeUndefined()
})

it('retries a distant validation page directly after successful reanalysis', async () => {
  const plan = analysis()
  plan.stacks = ['first', 'second', 'third'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const failedOrdinal = REVIEW_PAGE_WINDOW_RADIUS + 1
  mockCommands.getReviewAnalysisPage.mockResolvedValueOnce({ status: 'error', error: {
    code: 'validation', message: 'Distant page invalid',
  } })
  await store.requestPage(failedOrdinal)
  const messages = useMessagesStore()
  const tasks = useBackgroundTasksStore()
  expect(store.active.pageRecoveries[failedOrdinal]).toBe('reanalyze')
  expect(messages.items).toHaveLength(1)
  expect(tasks.failures.filter(failure => failure.kind === 'review-analysis-page')).toHaveLength(1)
  const messageId = messages.items[0]!.id
  const failureId = tasks.failures.find(failure => failure.kind === 'review-analysis-page')!.id
  mockCommands.analyzePullRequest.mockResolvedValue(ok(paged(plan)))

  await store.analyze(review, headOid)

  expect(store.active.pageErrors[failedOrdinal]).toBeDefined()
  expect(store.active.pageRecoveries[failedOrdinal]).toBe('retry')
  expect(messages.items).toMatchObject([{ id: messageId }])
  expect(messages.items[0]?.action?.disabled?.()).toBe(false)
  expect(tasks.failures.find(failure => failure.id === failureId)).toBeDefined()
  await messages.act(messageId)
  expect(store.active.pages[failedOrdinal]).toBeDefined()
  expect(store.active.pageErrors[failedOrdinal]).toBeUndefined()
  expect(messages.items).toHaveLength(0)
  expect(tasks.failures.find(failure => failure.id === failureId)).toBeUndefined()
})

it('dismisses the toast after the last failed page is retried successfully', async () => {
  const plan = analysis()
  plan.stacks = ['first', 'second'].map(id => reviewStack({ id, title: id, explanation: '', fileIds: [] }))
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  mockCommands.getReviewAnalysisPage.mockResolvedValue({ status: 'error', error: { code: 'transport', message: 'Page unavailable' } })

  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  expect(Object.keys(store.active.pageErrors)).toHaveLength(plan.stacks.length)
  mockCommands.getReviewAnalysisPage.mockImplementation(async (_review, ordinal: number) => ok(pages[ordinal]))
  await store.requestPage(REVIEW_FIRST_PAGE_ORDINAL, true)
  expect(useToastStore().items).toHaveLength(1)
  const toast = useToastStore().items[0]
  if (toast === undefined) throw new Error('Failure toast is missing')
  await useToastStore().act(toast.id)

  expect(store.active.pageErrors[REVIEW_SECOND_PAGE_ORDINAL]).toBeUndefined()
  expect(mockCommands.getReviewAnalysisPage).toHaveBeenCalledTimes(plan.stacks.length + plan.stacks.length)
  expect(mockCommands.analyzePullRequest).not.toHaveBeenCalled()
  expect(useToastStore().items).toHaveLength(0)
})

it('serializes visible diffs, drops superseded pending files and shares selection requests', async () => {
  const plan = visibleDiffAnalysis()
  expect(plan.files).toHaveLength(3)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  const finish: Array<(value: unknown) => void> = []
  mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finish.push(resolve) }))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const loadingStates: Array<boolean | undefined> = []
  const stop = watch(() => store.active.fileDiffs.a?.loading, value => { loadingStates.push(value) })
  const first = store.requestVisibleFileDiffs(['a', 'b'])
  await flushPromises()
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  expect(store.active.fileDiffs.a?.loading).toBe(true)
  const selected = store.selectAnchor(anchor({ filePath: 'src/a.ts' }), 'a')
  const latest = store.requestVisibleFileDiffs(['c'])
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  finish[0]!(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  await flushPromises()
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(2)
  expect(mockCommands.getReviewFileDiff.mock.calls.map(call => call[1])).toEqual(['a', 'c'])
  expect(store.active.fileDiffs.b).toBeUndefined()
  finish[1]!(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  await Promise.all([first, selected, latest])
  expect(store.active.fileDiffs.a?.diff).not.toBeNull()
  expect(store.active.fileDiffs.c?.loading).toBe(false)
  expect(store.selectedAnchor?.filePath).toBe('src/a.ts')
  expect(loadingStates).toEqual([true, false])
  stop()
})

it('uses prefetched file diffs after clearing the selected detail', async () => {
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
  mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  await store.requestVisibleFileDiffs(['a'])
  store.clearSelectedDiff()
  await store.selectAnchor(anchor({ filePath: 'src/a.ts' }), 'a')
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  expect(store.selectedDiff).toEqual(store.active.fileDiffs.a?.diff)
})

it('records per-file failures without retrying on each visibility update', async () => {
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
  mockCommands.getReviewFileDiff.mockRejectedValue(new Error('Diff unavailable'))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  await store.requestVisibleFileDiffs(['a'])
  await store.requestVisibleFileDiffs(['a'])
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  expect(store.active.fileDiffs.a).toEqual({ diff: null, loading: false, error: REVIEW_ANALYSIS_COPY.loadFailed })
  expect(useToastStore().items[0]).toMatchObject({ kind: 'error', message: REVIEW_ANALYSIS_COPY.loadFailed })
})

it('drops stale prefetch results and queued files after a scope change', async () => {
  const plan = visibleDiffAnalysis()
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(plan))
  let finish!: (value: unknown) => void
  mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finish = resolve }))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const pending = store.requestVisibleFileDiffs(['a', 'b'])
  await flushPromises()
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis('3'.repeat(40))))
  await store.load(review, '3'.repeat(40))
  finish(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  await pending
  expect(store.active.fileDiffs).toEqual({})
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
})

it('does not issue queued selected-file IPC after its scope expires', async () => {
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
  let finish!: (value: unknown) => void
  mockCommands.getReviewFileDiff.mockImplementation(() => new Promise(resolve => { finish = resolve }))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const prefetch = store.requestVisibleFileDiffs(['a'])
  await flushPromises()
  const selected = store.selectAnchor(anchor({ filePath: 'src/b.ts' }), 'b')
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(analysis('3'.repeat(40))))
  await store.load(review, '3'.repeat(40))
  finish(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  await Promise.all([prefetch, selected])
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  expect(store.active.fileDiffs).toEqual({})
  expect(store.selectedDiff).toBeNull()
})

it('restarts prefetch when visible files arrive during worker shutdown', async () => {
  mockCommands.fixtureAnalysis.mockResolvedValue(ok(visibleDiffAnalysis()))
  mockCommands.getReviewFileDiff.mockResolvedValue(ok(diffFile({ kind: 'treeToTree', oldSha: baseOid, newSha: headOid })))
  const store = useReviewAnalysisStore()
  await store.load(review, headOid)
  const empty = store.requestVisibleFileDiffs([])
  await Promise.resolve()
  const visible = store.requestVisibleFileDiffs(['a'])
  await Promise.all([empty, visible])
  expect(mockCommands.getReviewFileDiff).toHaveBeenCalledTimes(1)
  expect(store.active.fileDiffs.a?.diff).not.toBeNull()
  expect(store.active.fileDiffs.a?.loading).toBe(false)
})
