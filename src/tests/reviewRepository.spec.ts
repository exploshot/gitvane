import { createPinia, setActivePinia } from 'pinia'
import { mount } from '@vue/test-utils'
import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { Channel } from '@tauri-apps/api/core'
import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useStackReviewStore } from '@/stores/stackReview'
import { commands } from '@/types/generated/bindings'
import type { IpcError, Result, ReviewAnalysisManifest, ReviewRepositoryProgress, WorkspaceReview } from '@/types/generated/bindings'

const mockTabs = vi.hoisted(() => ({ records: {}, available: vi.fn(() => true) }))

vi.mock('@/stores/reviewTabs', () => ({ useReviewTabsStore: () => mockTabs }))
vi.mock('@tauri-apps/api/core', () => ({ Channel: class { onmessage = vi.fn() } }))
vi.mock('@/types/generated/bindings', () => ({
  PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 },
  commands: {
    analyzePullRequest: vi.fn(),
    getReviewAnalysisManifest: vi.fn(),
    getReviewDensity: vi.fn(),
    getReviewNodeExpansions: vi.fn(),
    resolveReviewTabRepository: vi.fn(),
    resolveReviewPullRequestId: vi.fn(),
    listStacksForRepository: vi.fn(),
  },
}))

const REVIEW: WorkspaceReview = { connectionId: 'account', remoteId: '42', fullPath: 'owner/repo', number: 7 }
const HEAD = 'b'.repeat(40)
const MINIMUM_RESOLUTION_COUNT = 2
const MINIMUM_CHANNEL_COUNT = 2

function deferred<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve: (value: T) => void = () => { throw new Error('Deferred promise was not initialized') }
  const promise = new Promise<T>((complete) => { resolve = complete })
  return { promise, resolve }
}

function repositoryFailure(): Result<ReviewAnalysisManifest, IpcError> {
  return { status: 'error', error: {
    code: 'review_repository_rejected', message: 'Repository preparation failed',
    refusal: { kind: 'reviewRepository', reason: { kind: 'offline' } },
  } }
}

function progressChannel(index: number): Channel<ReviewRepositoryProgress> {
  const call = vi.mocked(commands.getReviewAnalysisManifest).mock.calls[index]
  expect(call).toBeDefined()
  return call[1]
}

beforeEach(() => {
  vi.clearAllMocks()
  vi.mocked(commands.resolveReviewPullRequestId).mockResolvedValue({ status: 'ok', data: 'request-id' })
  setActivePinia(createPinia())
  mockTabs.records = {}
})

describe('review repository preparation', () => {
  it('preparing_repository_updates_phase_without_inline_progress', async () => {
    const response = deferred<Result<ReviewAnalysisManifest, IpcError>>()
    vi.mocked(commands.getReviewAnalysisManifest).mockReturnValue(response.promise)
    const store = useReviewAnalysisStore()
    const loading = store.load(REVIEW, HEAD)
    expect(store.active.phase).toBe('resolving')
    progressChannel(0).onmessage({ phase: 'preparingRepository' })
    expect(store.active.phase).toBe('preparingRepository')
    const props = { analysis: store.active.analysis, density: store.active.density, loading: true, phase: store.active.phase }
    const panel = mount(GcReviewAnalysisPanel, { props })
    const constellation = mount(GcReviewConstellation, { props })
    expect(panel.find('.review-analysis-panel').exists()).toBe(true)
    expect(constellation.find('.canvas-host').exists()).toBe(true)
    const statuses = [...panel.findAll('[role="status"]'), ...constellation.findAll('[role="status"]')]
    expect(statuses).toHaveLength(0)
    expect(store.active.analysis).toBeNull()
    response.resolve(repositoryFailure())
    await loading
    panel.unmount()
    constellation.unmount()
  })

  it('superseded_preparation_cannot_replace_current_phase', async () => {
    const previous = deferred<Result<ReviewAnalysisManifest, IpcError>>()
    const current = deferred<Result<ReviewAnalysisManifest, IpcError>>()
    vi.mocked(commands.getReviewAnalysisManifest).mockReturnValueOnce(previous.promise).mockReturnValueOnce(current.promise)
    const store = useReviewAnalysisStore()
    const oldLoading = store.load(REVIEW, HEAD)
    const newLoading = store.load({ ...REVIEW, number: REVIEW.number + 1 }, HEAD)
    expect(vi.mocked(commands.getReviewAnalysisManifest).mock.calls.length).toBeGreaterThanOrEqual(MINIMUM_CHANNEL_COUNT)
    progressChannel(1).onmessage({ phase: 'preparingRepository' })
    progressChannel(0).onmessage({ phase: 'analyzing' })
    previous.resolve(repositoryFailure())
    await oldLoading
    expect(store.active.phase).toBe('preparingRepository')
    expect(store.active.error).toBeNull()
    current.resolve(repositoryFailure())
    await newLoading
    progressChannel(1).onmessage({ phase: 'preparingRepository' })
    expect(store.active.phase).toBeNull()
  })

  it('failed_preparation_never_renders_green', async () => {
    useReviewAnalysisStore().publishToastFailure({ kind: 'mount' })
    vi.mocked(commands.analyzePullRequest).mockImplementation(async (_review, channel) => {
      channel.onmessage({ phase: 'preparingRepository' })
      channel.onmessage({ phase: 'complete' })
      return repositoryFailure()
    })
    const store = useReviewAnalysisStore()
    await store.analyze(REVIEW, HEAD)
    expect(store.active.analysis).toBeNull()
    expect(store.active.phase).toBeNull()
    expect(store.active.analyzing).toBe(false)
    expect(store.active.repositoryRefusal).toEqual({ kind: 'offline' })
    expect(store.active.recovery).toBe('linkLocalRepository')
    const props = { analysis: store.active.analysis, density: store.active.density, error: store.active.error, phase: store.active.phase }
    const panel = mount(GcReviewAnalysisPanel, { props })
    const constellation = mount(GcReviewConstellation, { props })
    expect(panel.find('.gc-empty-state').exists()).toBe(true)
    expect(constellation.find('.canvas-host').exists()).toBe(true)
    expect(panel.find('[role="alert"]').exists()).toBe(false)
    expect(constellation.find('[role="alert"]').exists()).toBe(false)
    expect(useToastStore().items).toHaveLength(1)
    expect(useToastStore().items[0]?.details).toContain('Repository preparation failed')
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect(useMessagesStore().items[0]?.detail).toContain('Repository preparation failed')
    expect(panel.find('.review-analysis-confidence').exists()).toBe(false)
    expect(constellation.find('.review-canvas-stage').exists()).toBe(false)
    panel.unmount()
    constellation.unmount()
  })

  it('drafts_and_stack_unavailability_never_start_sandbox_fetch', async () => {
    vi.mocked(commands.resolveReviewTabRepository).mockResolvedValue({ status: 'error', error: { code: 'not_found', message: 'No local clone' } })
    mockTabs.records = { tab: { context: REVIEW, detail: {} } }
    const drafts = useReviewDraftsStore()
    const stacks = useStackReviewStore()
    await drafts.register('tab', REVIEW)
    await stacks.discover('tab')
    expect(vi.mocked(commands.resolveReviewTabRepository).mock.calls.length).toBeGreaterThanOrEqual(MINIMUM_RESOLUTION_COUNT)
    expect(drafts.records.tab.syncState).toBe('unavailable')
    expect(stacks.records.tab.repositoryUnavailable).toBe(true)
    expect(commands.analyzePullRequest).not.toHaveBeenCalled()
    expect(commands.getReviewAnalysisManifest).not.toHaveBeenCalled()
    expect(commands.listStacksForRepository).not.toHaveBeenCalled()
  })
})
