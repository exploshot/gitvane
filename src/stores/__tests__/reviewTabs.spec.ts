import { createPinia, setActivePinia, getActivePinia } from 'pinia'
import { mount, flushPromises, enableAutoUnmount } from '@vue/test-utils'
import { computed, isReactive, toRaw } from 'vue'
import GcReviewWorkspaceView from '@/components/views/GcReviewWorkspaceView.vue'
import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import GcCouplingWarnings from '@/components/organisms/GcCouplingWarnings.vue'
import { sessionSnapshot } from '@/composables/useSessionPersistence'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { useProvidersStore } from '@/stores/providers'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useWorkspaceStore } from '@/stores/workspace'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useShellStore } from '@/stores/shell'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import { GITHUB_CHANGED_FILES_PAGE_LIMIT, REVIEW_TAB_COPY } from '@/constants/reviewTabs'
import { REVIEW_REPOSITORY_LINK_COPY } from '@/constants/reviewRepository'
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'
import { COUPLING_COPY } from '@/constants/repositoryCoupling'
import { PROVIDER_COPY, PROVIDER_PAGE_LIMIT } from '@/constants/providers'
import { CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { reviewFilesCountLabel } from '@/constants/reviewDiff'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { transientRetryDelayMs } from '@/utils/ipcError'
import type { ProviderAccountView, ProviderChangeRequest, ProviderCheckDiagnostic, ProviderRepository, ProviderReviewDetail, ProviderReviewSection } from '@/types/generated/bindings'
const commands = vi.hoisted(() => ({ getProviderReview: vi.fn(), getProviderJobLog: vi.fn(), loadProviderReviewPage: vi.fn(), submitProviderReview: vi.fn(), resolveReviewTabRepository: vi.fn(), resolveReviewPullRequestId: vi.fn(), resolveMergeBase: vi.fn(), syncPullRequests: vi.fn(), listProviderAccounts: vi.fn(), listDiffFiles: vi.fn(), openRepository: vi.fn(), linkReviewTabRepository: vi.fn(), getDiffFile: vi.fn(), getRepositoryCoupling: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))
const HEAD = 'a'.repeat(40)
const account: ProviderAccountView = { connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: '1', login: 'reviewer',
  apiOrigin: 'https://api.github.com:443', webOrigin: 'https://github.com:443', serverVersion: null, providerAccountId: 'provider_account:1' }
const repository: ProviderRepository = { connectionId: account.connectionId, remoteId: '42', fullPath: 'group/project', webUrl: 'https://github.com/group/project', canWrite: true }
function request(number = 7, head = HEAD): ProviderChangeRequest {
  return { id: String(number), number, title: `Review ${number}`, body: 'Description', state: 'open', draft: false, author: 'author',
    sourceBranch: 'topic', targetBranch: 'main', headOid: head, baseOid: null, fromFork: false,
    webUrl: `https://github.com/group/project/pull/${number}`, updatedAt: '2026-09-06T12:00:00Z', changedFiles: null }
}
function review(number = 7, head = HEAD): ProviderReviewDetail {
  return { request: request(number, head), files: { items: [{ path: 'first.ts', previousPath: null, kind: 'modified', additions: 2, deletions: 1, binary: false, patch: '+code' }], nextCursor: 'files-next' }, comments: { items: [{ id: 'c1', author: 'reviewer', body: 'Please clarify', createdAt: 'today', path: 'first.ts', line: 1, headOid: head, threadId: 'thread', resolved: false }], nextCursor: 'comments-next' },
    checks: { items: [], nextCursor: null, diagnostics: [] }, statuses: { items: [], nextCursor: null, diagnostics: [] }, actions: ['comment', 'approve', 'requestChanges'], diagnostics: [] }
}

function reviewWithCheck(conclusion: 'failure' | 'success'): ProviderReviewDetail {
  const detail = review()
  detail.checks.items = [{ id: 'check-1', name: 'build', workflow: null, jobId: null,
    status: 'completed', conclusion, headOid: HEAD, webUrl: null, startedAt: null, completedAt: null }]
  return detail
}

function checkDiagnostic(runId: string, message: string): ProviderCheckDiagnostic {
  return { runId, message }
}

function open(number = 7, connectionId = account.connectionId): string {
  return useWorkspaceStore().openReviewTab({ connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, number }, `#${number}`)
}
function deferred<T>() { let resolve!: (value: T) => void; const promise = new Promise<T>(done => { resolve = done }); return { promise, resolve } }
enableAutoUnmount(afterEach)
beforeEach(() => {
  setActivePinia(createPinia()); vi.resetAllMocks()
  useProvidersStore().accounts = [account, { ...account, connectionId: 'second' }]
  commands.getProviderReview.mockImplementation((_repository, number) => Promise.resolve({ status: 'ok', data: review(number) }))
  commands.resolveReviewPullRequestId.mockResolvedValue({ status: 'ok', data: 'pr-1' })
  commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [account, { ...account, connectionId: 'second' }], unavailable: [] } })
  commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'local', repoPath: '/repo' } })
  commands.resolveMergeBase.mockImplementation((_path, baseOid) => Promise.resolve({ status: 'ok', data: baseOid }))
  commands.getRepositoryCoupling.mockResolvedValue({ status: 'ok', data: { status: 'ready', windowCommits: 0, eligibleCommits: 0, observedPaths: ['first.ts'], unobservedPaths: [], relations: [], missing: [] } })
})
describe('independent provider review tabs', () => {
  it('retains a provider review load failure in Background jobs and messages after tab close', () => {
    const reviews = useReviewTabsStore()
    const context = { connectionId: account.connectionId, remoteId: repository.remoteId,
      fullPath: repository.fullPath, number: 7 }
    reviews.register('failed-tab', context)
    const identityKey = reviews.records['failed-tab']?.identityKey
    if (identityKey === undefined || identityKey === null) throw new Error('Review identity missing')
    const tasks = useBackgroundTasksStore()
    const task = tasks.begin({ kind: 'pr-load', identityKey, subject: `${repository.fullPath}#7` })
    tasks.fail(task, 'Review load failed', null)
    const failure = tasks.failures[0]
    const message = useMessagesStore().items[0]
    expect(failure).toBeDefined()
    expect(message).toBeDefined()

    reviews.close('failed-tab')
    expect(tasks.failures.map(item => item.id)).toEqual([failure!.id])
    expect(useMessagesStore().items.map(item => item.id)).toEqual([message!.id])
    useMessagesStore().dismiss(message!.id)
    expect(tasks.failures).toHaveLength(0)
  })

  it('does not retain revisions for clean reviews after closing distinct tabs', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    const ids = [7, 8, 9].map(number => open(number))
    expect(new Set(ids).size).toBe(ids.length)
    for (const id of ids) {
      expect(await reviews.load(id)).toBe(true)
      expect(reviews.records[id]?.detail).not.toBeNull()
      workspace.closeTab(id)
    }
    expect(commands.getProviderReview).toHaveBeenCalledTimes(ids.length)
    expect(Object.keys(reviews.closedRevisions)).toHaveLength(0)
  })

  it('reports a coupling repository request rejection once from its action', async () => {
    commands.resolveReviewTabRepository.mockRejectedValueOnce(new Error('Private repository detail'))
    const path = await useReviewTabsStore().resolveCouplingRepositoryPath(account.connectionId, repository.remoteId, () => true)
    const entries = useMessagesStore().items.filter(item => item.text === REVIEW_REPOSITORY_LINK_COPY.resolveFailed)
    expect(commands.resolveReviewTabRepository.mock.calls.length).toBeGreaterThan(0)
    expect(path).toBeNull()
    expect(entries).toHaveLength(1)
    expect(entries[0]?.count).toBe(1)
  })
  it('publishes a returned coupling lookup failure without exposing its detail', async () => {
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error',
      error: { code: 'internal', message: 'Private repository detail' } })
    const path = await useReviewTabsStore().resolveCouplingRepositoryPath(account.connectionId, repository.remoteId, () => true)
    const entries = useMessagesStore().items.filter(item => item.text === REVIEW_REPOSITORY_LINK_COPY.resolveFailed)
    expect(commands.resolveReviewTabRepository.mock.calls.length).toBeGreaterThan(0)
    expect(path).toBeNull()
    expect(entries).toHaveLength(1)
    expect(useMessagesStore().items.some(item => item.text === 'Private repository detail')).toBe(false)
  })
  it('dismisses a coupling lookup failure after that lookup succeeds', async () => {
    const reviews = useReviewTabsStore()
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: 'internal', message: 'Repository lookup failed',
    } })

    expect(await reviews.resolveCouplingRepositoryPath(account.connectionId, repository.remoteId, () => true)).toBeNull()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(await reviews.resolveCouplingRepositoryPath(account.connectionId, repository.remoteId, () => true)).toBe('/repo')
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })
  it('does not publish a coupling lookup failure after switching reviews', async () => {
    const first = open()
    const workspace = useWorkspaceStore()
    const pending = deferred<{ status: 'error'; error: { code: 'internal'; message: string } }>()
    const priorCalls = commands.resolveReviewTabRepository.mock.calls.length
    commands.resolveReviewTabRepository.mockReturnValueOnce(pending.promise)
    const lookup = useReviewTabsStore().resolveCouplingRepositoryPath(account.connectionId, repository.remoteId,
      () => workspace.activeTabId === first)
    expect(commands.resolveReviewTabRepository).toHaveBeenCalledTimes(priorCalls + 1)

    const second = open(8)
    workspace.activateTab(second)
    pending.resolve({ status: 'error', error: { code: 'internal', message: 'Old review failure' } })

    expect(workspace.tabs.length).toBeGreaterThan(1)
    expect(commands.resolveReviewTabRepository).toHaveBeenCalledTimes(priorCalls + 2)
    expect(await lookup).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('reports a rate limit in one message without an inline review error', async () => {
    const retrySeconds = 120
    const rateLimitMessage = `provider 'GitHub' rate limit exceeded: the provider rate limit is in cool-off; retry in ${retrySeconds} seconds`
    commands.getProviderReview.mockResolvedValue({ status: 'error', error: { code: 'provider',
      message: rateLimitMessage } })
    const id = open()
    await useReviewTabsStore().load(id)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.find('[data-ui="review-unavailable-rate-limit"]').exists()).toBe(false)
    const unavailable = useReviewTabsStore().records[id]?.unavailable
    expect(unavailable?.kind).toBe('rateLimited')
    if (unavailable?.kind !== 'rateLimited' || unavailable.retryAt === null) throw new Error('Rate limit retry time missing')
    expect(useMessagesStore().items.length).toBeGreaterThan(0)
    expect(useMessagesStore().items.filter(item => item.text === rateLimitMessage)).toHaveLength(1)
    wrapper.unmount()
  })
  it.each(['returned', 'rejected'] as const)('retries a %s busy review load before publishing a failure', async outcome => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const reviews = useReviewTabsStore()
      const id = open()
      const busy = { code: 'scheduler_saturated', message: 'Workers busy' }
      if (outcome === 'returned') commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: busy })
      else commands.getProviderReview.mockRejectedValueOnce(busy)
      commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: review() })

      const loading = reviews.load(id)
      await Promise.resolve()
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
      expect(await loading).toBe(true)
      expect(commands.getProviderReview).toHaveBeenCalledTimes(2)
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('keeps a busy review load queued beyond the retry bound', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const reviews = useReviewTabsStore()
      const id = open()
      const busyResponses = TRANSIENT_READ_RETRY.attempts + 1
      for (let attempt = 0; attempt < busyResponses; attempt += 1) {
        commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: {
          code: 'scheduler_saturated', message: 'Workers busy',
        } })
      }
      const loading = reviews.load(id)
      for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
        await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
        expect(commands.getProviderReview).toHaveBeenCalledTimes(attempt + 1)
        expect(useMessagesStore().items).toHaveLength(0)
        expect(useBackgroundTasksStore().failures).toHaveLength(0)
      }
      expect(await loading).toBe(true)
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('keeps a direct pending review load in Background jobs without an inline error', async () => {
    commands.getProviderReview.mockResolvedValue({ status: 'error', error: {
      code: CREDENTIAL_STORE_PENDING_CODE, message: 'Waiting for keychain approval',
    } })
    const id = open()
    await useReviewTabsStore().load(id)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(useReviewTabsStore().records[id]?.unavailable).toEqual({ kind: 'credentialPending' })
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval' }])
    expect(useMessagesStore().items).toHaveLength(0)
    expect(wrapper.find('[data-ui="review.credential-store-unavailable"]').exists()).toBe(false)
    wrapper.unmount()
  })
  it('checks coupling for the complete PR file set', async () => {
    const detail = review()
    detail.request.changedFiles = 1
    detail.files.nextCursor = null
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: detail })
    const id = open()
    await useReviewTabsStore().load(id)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.getComponent(GcCouplingWarnings).props('paths')).toEqual(['first.ts'])
    expect(commands.getRepositoryCoupling).toHaveBeenCalledWith('/repo', ['first.ts'])
    wrapper.unmount()
  })
  it('counts the previous path of a renamed PR companion as reviewed', async () => {
    const detail = review()
    detail.files.items.push({ path: 'renamed.ts', previousPath: 'companion.ts', kind: 'renamed',
      additions: 1, deletions: 1, binary: false, patch: '+renamed' })
    detail.request.changedFiles = detail.files.items.length
    detail.files.nextCursor = null
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: detail })
    commands.getRepositoryCoupling.mockImplementation((_repoPath: string, paths: string[]) => {
      const relation = { path: 'first.ts', companion: 'companion.ts', support: 3, pathCommits: 4 }
      return Promise.resolve({ status: 'ok', data: { status: 'ready', windowCommits: 4,
        eligibleCommits: 4, observedPaths: paths, unobservedPaths: [], relations: [relation],
        missing: paths.includes('companion.ts') ? [] : [relation] } })
    })
    const id = open()
    await useReviewTabsStore().load(id)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    const paths = wrapper.getComponent(GcCouplingWarnings).props('paths') as string[]
    expect(detail.files.items.length).toBeGreaterThan(1)
    expect(paths.length).toBe(detail.files.items.length + 1)
    expect(paths).toEqual(['first.ts', 'renamed.ts', 'companion.ts'])
    expect(commands.getRepositoryCoupling).toHaveBeenCalledWith('/repo', paths)
    expect(wrapper.find('[data-ui="coupling"]').exists()).toBe(false)
    wrapper.unmount()
  })
  it('counts both paths of a local PR rename as reviewed', async () => {
    const workspace = useWorkspaceStore()
    const id = workspace.openLocalReviewTab({ repoPath: '/repo', localPullRequestId: 'local-review-1' }, 'Local review')
    const local = useLocalPullRequestsStore()
    const review = local.reviews[id]
    if (review === undefined) throw new Error('local review fixture missing')
    review.record = { repository_identity: 'repository-1', id: 'local-review-1', title: 'Local review',
      state: 'open', base_oid: 'a'.repeat(40), head_oid: 'b'.repeat(40), revision: 0, revision_oid: 'c'.repeat(40) }
    review.files = [
      { oldPath: 'first.ts', newPath: 'first.ts', status: 'modified', binary: false,
        context: null, contextUnavailableReason: null, hunks: [] },
      { oldPath: 'companion.ts', newPath: 'renamed.ts', status: 'renamed', binary: false,
        context: null, contextUnavailableReason: null, hunks: [] },
    ]
    vi.spyOn(local, 'loadReview').mockResolvedValue(true)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    const paths = wrapper.getComponent(GcCouplingWarnings).props('paths') as string[]
    expect(review.files.length).toBeGreaterThan(0)
    expect(paths).toEqual(['first.ts', 'renamed.ts', 'companion.ts'])
    wrapper.unmount()
  })
  it.each(['copied', 'added'] as const)('warns when a PR file is %s and names an unchanged previous path', async kind => {
    const detail = review()
    const newPath = kind === 'copied' ? 'copied.ts' : 'added.ts'
    detail.files.items.push({ path: newPath, previousPath: 'companion.ts', kind,
      additions: 1, deletions: 0, binary: false, patch: '+new' })
    detail.request.changedFiles = detail.files.items.length
    detail.files.nextCursor = null
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: detail })
    const relation = { path: 'first.ts', companion: 'companion.ts', support: 3, pathCommits: 4 }
    commands.getRepositoryCoupling.mockImplementation((_repoPath: string) =>
      Promise.resolve({ status: 'ok', data: { status: 'ready', windowCommits: 4,
        eligibleCommits: 4, observedPaths: ['first.ts'], unobservedPaths: [newPath], relations: [relation], missing: [relation] } }))
    const id = open()
    await useReviewTabsStore().load(id)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    const paths = wrapper.getComponent(GcCouplingWarnings).props('paths') as string[]
    expect(detail.files.items.length).toBeGreaterThan(1)
    expect(paths.length).toBe(detail.files.items.length)
    expect(paths).toEqual(['first.ts', newPath])
    expect(commands.getRepositoryCoupling).toHaveBeenCalledWith('/repo', paths)
    expect(useMessagesStore().items.map(item => item.text)).toContain(COUPLING_COPY.reviewWarning('first.ts', 'companion.ts'))
    expect(useMessagesStore().items.map(item => item.text)).toContain(COUPLING_COPY.unobservedPaths(1))
    expect(wrapper.find('[data-ui="coupling"]').exists()).toBe(false)
    wrapper.unmount()
  })
  it('routes review workspace operations through store actions', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    commands.openRepository.mockResolvedValue({ status: 'ok', data: null })
    commands.linkReviewTabRepository.mockResolvedValue({ status: 'ok', data: {} })
    commands.getDiffFile.mockResolvedValue({ status: 'ok', data: {} })

    await reviews.pickRepositoryForReview(id)
    await reviews.linkReviewRepository(id, '/repo', account.connectionId, repository.remoteId)
    await reviews.getLinkedRepositoryDiff('/repo', 'base', 'head', 'file.ts')

    expect(commands.openRepository).toHaveBeenCalledOnce()
    expect(commands.linkReviewTabRepository).toHaveBeenCalledWith('/repo', account.connectionId, repository.remoteId)
    expect(commands.getDiffFile).toHaveBeenCalledWith('/repo', { kind: 'treeToTree', oldSha: 'base', newSha: 'head' }, 'file.ts', null)
  })

  it('retries one picker failure after closing and reopening the review', async () => {
    const reviews = useReviewTabsStore()
    const workspace = useWorkspaceStore()
    const messages = useMessagesStore()
    const firstId = open()
    const failure = { status: 'error', error: { code: 'provider', message: 'Picker failed' } }
    commands.openRepository.mockResolvedValueOnce(failure).mockResolvedValueOnce(failure)
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'local', path: '/selected' } })
    commands.linkReviewTabRepository.mockResolvedValue({ status: 'ok', data: {} })
    await reviews.pickRepositoryForReview(firstId)
    const failed = messages.items[0]
    expect(failed?.action?.label).toBe(REVIEW_TAB_COPY.retry)
    workspace.closeTab(firstId)
    expect(failed?.action?.disabled?.()).toBe(true)
    const reopened = open()
    expect(reopened).not.toBe(firstId)
    await reviews.pickRepositoryForReview(reopened)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(failed?.id)
    expect(failed?.action?.disabled?.()).toBe(false)
    await messages.act(failed!.id)
    expect(commands.openRepository).toHaveBeenCalledTimes(3)
    expect(commands.linkReviewTabRepository).toHaveBeenCalledWith('/selected', account.connectionId, repository.remoteId)
    expect(messages.items).toHaveLength(0)
  })

  it('retries one repository-link failure after closing and reopening the review', async () => {
    const reviews = useReviewTabsStore()
    const workspace = useWorkspaceStore()
    const messages = useMessagesStore()
    const firstId = open()
    const failure = { status: 'error', error: { code: 'provider', message: 'Link failed' } }
    commands.linkReviewTabRepository.mockResolvedValueOnce(failure).mockResolvedValueOnce(failure)
      .mockResolvedValueOnce({ status: 'ok', data: {} })
    await reviews.linkReviewRepository(firstId, '/selected', account.connectionId, repository.remoteId)
    const failed = messages.items[0]
    expect(failed?.action?.label).toBe(REVIEW_TAB_COPY.retry)
    workspace.closeTab(firstId)
    expect(failed?.action?.disabled?.()).toBe(true)
    const reopened = open()
    expect(reopened).not.toBe(firstId)
    await reviews.linkReviewRepository(reopened, '/selected', account.connectionId, repository.remoteId)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(failed?.id)
    expect(failed?.action?.disabled?.()).toBe(false)
    await messages.act(failed!.id)
    expect(commands.linkReviewTabRepository).toHaveBeenCalledTimes(3)
    expect(messages.items).toHaveLength(0)
  })

  it('keeps one link failure when the message-centre retry also throws', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    commands.linkReviewTabRepository.mockRejectedValue(new Error('Link refused'))
    await expect(reviews.linkReviewRepository(id, '/selected', account.connectionId, repository.remoteId))
      .rejects.toThrow('Link refused')
    const failed = messages.items[0]
    expect(failed).toBeDefined()
    await messages.act(failed!.id)
    expect(commands.linkReviewTabRepository).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(failed?.id)
    expect(messages.items[0]?.count).toBe(2)
  })

  it('retries the durable PR ID when provider review detail finishes loading', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'ok', data: { localRepositoryId: 'repo-id', repoPath: '/path', grantRecoveryCount: 0 } })
    commands.resolveReviewPullRequestId
      .mockResolvedValueOnce({ status: 'error', error: { message: 'sync won the first lookup' } })
      .mockResolvedValue({ status: 'ok', data: 'synced-pr-id' })
    const id = open()
    await flushPromises()
    const drafts = useReviewDraftsStore()
    expect(drafts.records[id]?.pullRequestId).toBeNull()

    await useReviewTabsStore().load(id)

    expect(drafts.records[id]?.pullRequestId).toBe('synced-pr-id')
    expect(drafts.isDurable(id)).toBe(true)
    expect(commands.resolveReviewPullRequestId).toHaveBeenCalledTimes(2)
  })

  it('delegates repository selection and linking from the review header to store actions', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { code: 'not_found', message: 'No local repository' } })
    const id = open()
    await useReviewTabsStore().load(id)
    const reviews = useReviewTabsStore()
    const pickRepository = vi.spyOn(reviews, 'pickRepositoryForReview').mockResolvedValue({
      status: 'ok', data: { kind: 'local', path: '/selected' },
    } as Awaited<ReturnType<typeof reviews.pickRepositoryForReview>>)
    commands.linkReviewTabRepository.mockResolvedValue({
      status: 'error', error: { code: 'not_found', message: 'No matching repository' },
    } as Awaited<ReturnType<typeof reviews.linkReviewRepository>>)
    const linkRepository = vi.spyOn(reviews, 'linkReviewRepository')
    await reviews.linkReviewRepository(id, '/selected', account.connectionId, repository.remoteId)
    const failureKey = JSON.stringify([REVIEW_REPOSITORY_LINK_COPY.toastKey,
      JSON.stringify([account.connectionId, repository.remoteId, repository.fullPath, 7]), 'link', '/selected'])
    expect(useMessagesStore().items.filter(item => item.key === failureKey)).toHaveLength(1)
    useMessagesStore().dismissKey(failureKey)
    useToastStore().remove(failureKey)
    linkRepository.mockClear()
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })

    const linkButton = wrapper.findAll('button').find(button => button.text() === REVIEW_ANALYSIS_COPY.linkLocalRepository)
    if (!linkButton) throw new Error('Review repository link button missing')
    await linkButton.trigger('click')
    await flushPromises()

    expect(pickRepository).toHaveBeenCalledWith(id)
    expect(linkRepository).toHaveBeenCalledWith(id, '/selected', account.connectionId, repository.remoteId)
    const failures = useMessagesStore().items.filter(item => item.key === failureKey)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.text).toBe(REVIEW_REPOSITORY_LINK_COPY.noMatch)
    wrapper.unmount()
  })

  it('deduplicates by account/repository/number and closes into the correct repository or review surface', () => {
    const workspace = useWorkspaceStore(), navigation = useRepositoryNavigation(), shell = useShellStore()
    const repo = workspace.openRepositoryTab('/repo')
    const first = open(), secondAccount = open(7, 'second')
    expect(open()).toBe(first)
    expect(workspace.tabs).toHaveLength(3)
    expect(secondAccount).not.toBe(first)
    navigation.activateTab(first)
    expect(shell.activeView).toBe('review')
    shell.navigate({ view: 'settings', surface: 'graph' })
    shell.goBack(); expect(shell.activeView).toBe('review')
    shell.goForward(); expect(shell.activeView).toBe('settings')
    navigation.activateTab(first)
    navigation.closeTab(first)
    expect(workspace.activeTabId).toBe(secondAccount)
    expect(shell.activeView).toBe('review')
    navigation.closeTab(secondAccount)
    expect(workspace.activeTabId).toBe(repo)
    expect(shell.activeView).toBe('repository')
    navigation.closeTab(repo)
    expect(shell.activeView).toBe('pullRequests')
  })
  it('retains provider errors owned by a review tab when that tab closes', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore(), toasts = useToastStore()
    const first = open(7), second = open(8)
    const firstDetail = review(7)
    firstDetail.request.changedFiles = 0
    firstDetail.files = { items: [], nextCursor: null }
    firstDetail.diagnostics = [{ kind: 'files', message: 'File list unavailable' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: firstDetail })
    await reviews.load(first)
    await reviews.load(second)
    commands.syncPullRequests.mockResolvedValue({ status: 'error', error: { message: 'Provider unavailable' } })
    await reviews.sync(first)
    commands.submitProviderReview.mockResolvedValue({ status: 'error', error: { message: 'Provider operation unavailable' } })
    await reviews.submit(second)

    const providerFailures = toasts.items.filter(toast => toast.key.startsWith('provider-review-'))
    expect(providerFailures.length).toBeGreaterThanOrEqual(3)
    const firstFailureKeys = providerFailures.filter(toast => toast.key.startsWith('provider-review-files:')
      || toast.key.startsWith('provider-review-refresh:')).map(toast => toast.key)
    const secondFailureKeys = providerFailures.filter(toast => toast.key.startsWith('provider-review-operation:'))
      .map(toast => toast.key)
    expect(firstFailureKeys.length).toBeGreaterThanOrEqual(2)
    expect(secondFailureKeys.length).toBeGreaterThanOrEqual(1)

    workspace.closeTab(first)

    const remainingFailures = toasts.items.filter(toast => toast.key.startsWith('provider-review-'))
    expect(remainingFailures.length).toBe(providerFailures.length)
    expect(remainingFailures.filter(toast => firstFailureKeys.includes(toast.key))).toHaveLength(firstFailureKeys.length)
    expect(remainingFailures.some(toast => secondFailureKeys.includes(toast.key))).toBe(true)
  })
  it('preserves nonempty files/comments, pagination, selection, section and draft/action across tabs', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    const first = open(), second = open(8)
    await reviews.load(first); await reviews.load(second)
    reviews.setDraft(first, { body: 'First draft', action: 'requestChanges' })
    reviews.setDraft(second, { body: 'Second draft', action: 'approve' })
    reviews.records[first].section = 'comments'; reviews.records[first].selectedPath = 'first.ts'
    commands.loadProviderReviewPage.mockResolvedValue({ status: 'ok', data: { kind: 'comments', page: { items: [{ ...review().comments.items[0], id: 'c2' }], nextCursor: null } } })
    await reviews.more(first, 'comments')
    workspace.activateTab(second); workspace.activateTab(first)
    expect(reviews.records[first].detail?.files.items).toHaveLength(1)
    expect(reviews.records[first].detail?.comments.items).toHaveLength(2)
    expect(reviews.records[first].detail?.comments.nextCursor).toBeNull()
    expect(reviews.records[first]).toMatchObject({ section: 'comments', selectedPath: 'first.ts', pageCounts: { comments: 2 } })
    expect(reviews.draft(first)).toMatchObject({ body: 'First draft', action: 'requestChanges' })
    expect(reviews.draft(second)).toMatchObject({ body: 'Second draft', action: 'approve' })
  })
  it('prunes drafts for old PR heads while preserving the newly active head draft', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    await reviews.load(id)
    reviews.setDraft(id, { body: 'Old head draft' })
    const nextHead = 'b'.repeat(40)
    const previousHeadDraft = reviews.records[id].drafts[HEAD]
    const nextHeadDraft = { ...previousHeadDraft, body: 'New head draft', action: 'approve' as const }
    reviews.records[id].drafts[nextHead] = nextHeadDraft
    expect(Object.keys(reviews.records[id].drafts).length).toBeGreaterThanOrEqual(2)
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: review(7, nextHead) })

    await reviews.load(id)

    expect(Object.keys(reviews.records[id].drafts)).toEqual([nextHead])
    expect(reviews.records[id].drafts[nextHead]).toStrictEqual(nextHeadDraft)
    expect(reviews.records[id].drafts[HEAD]).toBeUndefined()
    expect(previousHeadDraft?.body).toBe('Old head draft')
  })
  it('rejects late loads after refresh and after close/reopen without altering another tab', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    const first = open(), second = open(8)
    const pending = deferred<unknown>()
    commands.getProviderReview.mockReturnValueOnce(pending.promise)
    const old = reviews.load(first)
    await reviews.load(first); await reviews.load(second)
    pending.resolve({ status: 'ok', data: review(99) }); await old
    expect(reviews.records[first].detail?.request.number).toBe(7)
    const closed = deferred<unknown>()
    commands.getProviderReview.mockReturnValueOnce(closed.promise)
    const closing = reviews.load(first)
    const tasks = useBackgroundTasksStore()
    workspace.closeTab(first)
    expect(tasks.tasks.some(task => task.kind === 'pr-load')).toBe(false)
    const reopened = open()
    await reviews.load(reopened)
    closed.resolve({ status: 'ok', data: review(100) }); await closing
    expect(reviews.records[first]).toBeUndefined()
    expect(reviews.records[reopened].detail?.request.number).toBe(7)
    expect(reviews.records[second].detail?.request.number).toBe(8)
  })
  it('retains edited draft on submission completion and never applies closed-tab receipt to reopened tab', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    const first = open(); await reviews.load(first)
    const detail = reviews.records[first]?.detail
    if (detail === null || detail === undefined) throw new Error('Review fixture missing')
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcProviderReview, { global: { plugins: [pinia] }, props: {
      id: first, detail, draft: 'Submitted', action: 'comment', kind: 'gitHub', busy: false, submitting: false, receipt: null,
    } })
    reviews.setDraft(first, { body: 'Submitted' })
    const pending = deferred<unknown>()
    commands.submitProviderReview.mockReturnValueOnce(pending.promise)
    const submit = reviews.submit(first)
    reviews.setDraft(first, { body: 'Edited while pending' })
    pending.resolve({ status: 'ok', data: { confirmed: true, receiptId: 'r1', detail: 'Posted' } }); await submit
    await flushPromises()
    expect(useMessagesStore().items.filter(item => item.text === `${PROVIDER_COPY.confirmed} Posted`)).toHaveLength(1)
    expect(reviews.draft(first).body).toBe('Edited while pending')
    const late = deferred<unknown>()
    commands.submitProviderReview.mockReturnValueOnce(late.promise)
    const sending = reviews.submit(first)
    workspace.closeTab(first)
    const reopened = open(); await reviews.load(reopened); reviews.setDraft(reopened, { body: 'New tab' })
    late.resolve({ status: 'ok', data: { confirmed: true, receiptId: 'r2', detail: 'Posted' } }); await sending
    expect(reviews.records[reopened].receipt).toBeNull()
    expect(reviews.draft(reopened).body).toBe('New tab')
    wrapper.unmount()
  })
  it('retains missing-account tabs and retries only after account availability without auto-auth', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    const first = open(7, 'missing')
    await reviews.load(first)
    expect(commands.getProviderReview).not.toHaveBeenCalled()
    expect(workspace.activateTab(first)).toBe(true)
    expect(workspace.tabFor(first)?.available).toBe(true)
    expect(reviews.records[first].error).toContain('unavailable')
    useProvidersStore().accounts.push({ ...account, connectionId: 'missing' })
    await reviews.load(first)
    expect(reviews.records[first].detail?.files.items).toHaveLength(1)
  })
  it('reloads accounts on retry and recovers a tab whose account is available on the backend', async () => {
    const reviews = useReviewTabsStore(), providers = useProvidersStore()
    const first = open(7, 'missing')
    await reviews.load(first)
    expect(reviews.records[first].error).toBe(REVIEW_TAB_COPY.unavailable)
    expect(commands.getProviderReview).not.toHaveBeenCalled()
    commands.listProviderAccounts.mockClear()
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [account, { ...account, connectionId: 'missing' }], unavailable: [] } })
    await reviews.load(first)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(1)
    expect(providers.accounts.some(entry => entry.connectionId === 'missing')).toBe(true)
    expect(reviews.records[first].detail?.files.items).toHaveLength(1)
    expect(reviews.records[first].error).toBeNull()
  })
  it('keeps the unavailable message when a reloaded account list still lacks the connection', async () => {
    const reviews = useReviewTabsStore()
    const first = open(7, 'missing')
    await reviews.load(first)
    const messages = useMessagesStore()
    const failure = messages.items.find(item => item.text === REVIEW_TAB_COPY.unavailable)
    if (failure === undefined) throw new Error('Missing account failure message')
    expect(failure.source).toBe(PROVIDER_COPY.unavailableAccount)
    expect(failure.action?.label).toBe(REVIEW_TAB_COPY.retry)
    expect(failure.action?.disabled?.()).toBe(false)
    expect(useToastStore().items.some(item => item.key === failure.key)).toBe(false)
    commands.listProviderAccounts.mockClear()
    await reviews.load(first)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(1)
    expect(commands.getProviderReview).not.toHaveBeenCalled()
    expect(reviews.records[first].error).toBe(REVIEW_TAB_COPY.unavailable)
    expect(messages.items.filter(item => item.text === REVIEW_TAB_COPY.unavailable)).toHaveLength(1)
    expect(messages.items.find(item => item.text === REVIEW_TAB_COPY.unavailable)?.id).toBe(failure.id)

    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [account,
      { ...account, connectionId: 'missing' }], unavailable: [] } })
    await messages.act(failure.id)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(2)
    expect(reviews.records[first].detail?.files.items).toHaveLength(1)
    expect(messages.items.some(item => item.id === failure.id)).toBe(false)
  })
  it('does not reread a pending credential when a PR head changes', async () => {
    const providers = useProvidersStore()
    providers.accountsLoaded = true
    providers.unavailable = [{ connectionId: 'missing', detail: 'waiting for approval',
      errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true }]
    const id = open(7, 'missing')
    const reviews = useReviewTabsStore()
    await reviews.load(id)
    await reviews.load(id)
    expect(commands.listProviderAccounts).not.toHaveBeenCalled()
    expect(commands.getProviderReview).not.toHaveBeenCalled()
    expect(reviews.records[id]?.unavailable?.kind).toBe('credentialPending')
    expect(reviews.records[id]?.error).toBeNull()
    expect(useBackgroundTasksStore().queued).toMatchObject([{ kind: 'credential-approval' }])
  })
  it.each(['locked', 'denied'] as const)('keeps %s credentials out of the pending state', async (reason) => {
    const providers = useProvidersStore()
    providers.accountsLoaded = true
    providers.unavailable = [{ connectionId: 'missing', detail: `credential store ${reason}`,
      errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: reason, canDisconnect: true }]
    const id = open(7, 'missing')
    const reviews = useReviewTabsStore()

    await reviews.load(id)

    expect(reviews.records[id]?.unavailable?.kind).toBe('error')
    expect(commands.getProviderReview).not.toHaveBeenCalled()
  })
  it('waits for an in-flight account load before classifying a pending credential', async () => {
    const providers = useProvidersStore()
    providers.accounts = providers.accounts.filter(candidate => candidate.connectionId !== account.connectionId)
    const pending = deferred<unknown>()
    commands.listProviderAccounts.mockReturnValueOnce(pending.promise)
    const accountLoad = providers.loadAccounts()
    const id = open()
    const reviews = useReviewTabsStore()
    const loading = reviews.load(id)
    await flushPromises()
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(1)
    expect(commands.getProviderReview).not.toHaveBeenCalled()
    expect(reviews.records[id]?.error).toBeNull()
    expect(reviews.records[id]?.unavailable).toBeNull()
    pending.resolve({ status: 'ok', data: { accounts: [], unavailable: [{ connectionId: account.connectionId,
      detail: 'waiting for approval', errorCode: CREDENTIAL_STORE_UNAVAILABLE_CODE, credentialStoreReason: 'promptPending', canDisconnect: true }] } })
    await accountLoad
    expect(await loading).toBe(false)
    expect(reviews.records[id]?.unavailable?.kind).toBe('credentialPending')
    expect(reviews.records[id]?.error).toBeNull()
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(1)
    expect(commands.getProviderReview).not.toHaveBeenCalled()
  })
  it('surfaces an account reload failure instead of the generic unavailable message', async () => {
    const reviews = useReviewTabsStore()
    const first = open(7, 'missing')
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'The provider could not list accounts.' } })
    await reviews.load(first)
    expect(reviews.records[first].error).toBe(PROVIDER_COPY.operationFailed)
    expect(commands.getProviderReview).not.toHaveBeenCalled()
  })
  it('keeps failures isolated for accounts opening the same repository path and number', async () => {
    const reviews = useReviewTabsStore()
    const first = open(7, account.connectionId)
    const second = open(7, 'second')
    commands.getProviderReview
      .mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'First account failed.' } })
      .mockResolvedValueOnce({ status: 'ok', data: review() })

    await reviews.load(first)
    const tasks = useBackgroundTasksStore()
    expect(tasks.failures).toHaveLength(1)
    await reviews.load(second)

    expect(tasks.failures).toHaveLength(1)
    expect(tasks.failures[0]?.message).toBe('First account failed.')
    expect(tasks.failures[0]?.identityKey).not.toBeNull()
  })
  it('renders each tab with its retained section and selected file after remount and excludes draft text from durable state', async () => {
    commands.resolveReviewTabRepository.mockResolvedValue({ status: 'error', error: { code: 'not_found', message: 'No local repository' } })
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    const first = open(), second = open(8)
    await reviews.load(first); await reviews.load(second)
    reviews.setDraft(first, { body: 'Do not persist this draft' })
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    workspace.activateTab(first)
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    const panel = wrapper.getComponent(GcProviderReview)
    panel.vm.showSection('comments')
    await flushPromises()
    expect(wrapper.text()).toContain('Please clarify')
    expect(reviews.records[first].section).toBe('comments')
    workspace.activateTab(second)
    await flushPromises()
    expect(wrapper.getComponent(GcProviderReview).props('detail').request.number).toBe(8)
    workspace.activateTab(first)
    await flushPromises()
    expect(wrapper.getComponent(GcProviderReview).props('section')).toBe('comments')
    wrapper.unmount()
    const remounted = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    expect(remounted.getComponent(GcProviderReview).props('draft')).toBe('Do not persist this draft')
    expect(remounted.text()).not.toContain(REVIEW_DRAFT_COPY.unavailable)
    expect(JSON.stringify(sessionSnapshot())).not.toContain('Do not persist this draft')
    remounted.unmount()
  })

  it('keeps the cached PR view visible during refresh without inline loading text', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    const id = open()
    const detail = review()
    detail.files.nextCursor = null
    detail.request.changedFiles = 3145
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    await reviews.load(id)
    workspace.activateTab(id)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    const pending = deferred<unknown>()
    commands.getProviderReview.mockReturnValueOnce(pending.promise)

    const refresh = reviews.load(id)
    await Promise.resolve()

    expect(wrapper.findComponent(GcProviderReview).exists()).toBe(true)
    expect(wrapper.text()).toContain(`Files changed${reviewFilesCountLabel(3145, 1, false)}`)
    expect(wrapper.text()).not.toContain('Loading…')
    expect(wrapper.text()).not.toContain('Loading...')
    pending.resolve({ status: 'ok', data: detail })
    await refresh
    wrapper.unmount()
  })

  it('keeps an analysis page task while refreshing the PR header', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    await reviews.load(id)
    const record = reviews.records[id]
    if (record === undefined || record.identityKey === null) throw new Error('Review fixture is missing')
    const tasks = useBackgroundTasksStore()
    const pageTaskId = tasks.begin({ kind: 'review-analysis-page', subject: `${record.context.fullPath}#${record.context.number}`, identityKey: record.identityKey })
    const pending = deferred<unknown>()
    commands.getProviderReview.mockReturnValueOnce(pending.promise)

    const refresh = reviews.load(id)
    await Promise.resolve()

    expect(tasks.tasks.some(task => task.id === pageTaskId)).toBe(true)
    pending.resolve({ status: 'ok', data: review() })
    await refresh
  })

  it('switches back to the retained PR tab without requesting a blocking view state', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    const first = open(), second = open(8)
    await reviews.load(first)
    await reviews.load(second)
    reviews.records[first]!.section = 'files'
    reviews.records[first]!.selectedPath = 'first.ts'
    workspace.activateTab(second)
    workspace.activateTab(first)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })

    expect(commands.getProviderReview).toHaveBeenCalledTimes(2)
    expect(wrapper.findComponent(GcProviderReview).props('detail').files.items[0]?.path).toBe('first.ts')
    expect(wrapper.findComponent(GcProviderReview).props('selectedPath')).toBe('first.ts')
    expect(wrapper.findComponent(GcReviewHeader).exists()).toBe(true)
    expect(wrapper.get('[role="treeitem"][aria-selected="true"]').text()).toContain('first.ts')
    expect(wrapper.text()).not.toContain('Loading…')
    expect(wrapper.text()).not.toContain('Loading...')
    wrapper.unmount()
  })

  it('disables cached PR actions after disconnect when switching back to its tab', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore(), providers = useProvidersStore()
    const first = open(), second = open(8)
    await reviews.load(first)
    await reviews.load(second)
    providers.accounts = providers.accounts.filter(candidate => candidate.connectionId !== account.connectionId)
    workspace.activateTab(second)
    workspace.activateTab(first)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })

    expect(wrapper.findComponent(GcProviderReview).props('busy')).toBe(true)
    expect(wrapper.getComponent(GcReviewHeader).props('canAnalyze')).toBe(false)

    wrapper.unmount()
  })

  it('shows the persisted-drafts notice once the tab resolves a durable draft record', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore(), drafts = useReviewDraftsStore()
    const first = open()
    await reviews.load(first)
    drafts.records[first] = {
      context: { connectionId: account.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, number: 7 },
      localRepositoryId: 'local-repo-1',
      repoPath: '/repo',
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
    }
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    workspace.activateTab(first)
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await flushPromises()
    expect(wrapper.text()).toContain(REVIEW_DRAFT_COPY.saved)
    expect(wrapper.text()).not.toContain(REVIEW_DRAFT_COPY.unavailable)
    wrapper.unmount()
  })

  it('syncs the tab repository and reports a refused sync without clearing the tab', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    await reviews.load(id)
    commands.syncPullRequests.mockResolvedValue({ status: 'ok', data: null })
    await expect(reviews.sync(id)).resolves.toBe(true)
    expect(commands.syncPullRequests).toHaveBeenCalledWith({
      connectionId: account.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath, webUrl: '', canWrite: false,
    })
    expect(reviews.records[id].busy).toBe(false)
    expect(reviews.records[id].error).toBeNull()
    commands.syncPullRequests.mockResolvedValue({ status: 'error', error: { code: 'provider', message: 'The provider refused the sync.' } })
    await expect(reviews.sync(id)).resolves.toBe(false)
    expect(reviews.records[id].error).toBeNull()
    expect(useToastStore().items.some(toast => toast.details === 'The provider refused the sync.')).toBe(true)
    expect(reviews.records[id].detail?.request.number).toBe(7)
    expect(reviews.records[id].busy).toBe(false)
  })

  it('refuses to sync a tab whose account is no longer connected', async () => {
    const reviews = useReviewTabsStore()
    const id = open(7, 'missing')
    await expect(reviews.sync(id)).resolves.toBe(false)
    expect(commands.syncPullRequests).not.toHaveBeenCalled()
    expect(reviews.records[id].error).toBe(REVIEW_TAB_COPY.unavailable)
  })

})

function changedFile(path: string) {
  return { path, previousPath: null, kind: 'modified' as const, additions: 1, deletions: 1, binary: false, patch: null }
}
describe('auto-paging the files section', () => {
  it.each(['returned', 'rejected'] as const)('retries a %s busy review page before publishing a failure', async outcome => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const reviews = useReviewTabsStore()
      const id = open()
      await reviews.load(id)
      const busy = { code: 'scheduler_saturated', message: 'Workers busy' }
      if (outcome === 'returned') commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'error', error: busy })
      else commands.loadProviderReviewPage.mockRejectedValueOnce(busy)
      commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'comments', page: {
        items: [], nextCursor: null,
      } } })

      const paging = reviews.more(id, 'comments')
      await Promise.resolve()
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
      expect(await paging).toBe(true)
      expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(2)
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('keeps a busy review page queued beyond the retry bound', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const reviews = useReviewTabsStore()
      const id = open()
      await reviews.load(id)
      const busyResponses = TRANSIENT_READ_RETRY.attempts + 1
      for (let attempt = 0; attempt < busyResponses; attempt += 1) {
        commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'error', error: {
          code: 'scheduler_saturated', message: 'Workers busy',
        } })
      }
      commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'comments', page: {
        items: [], nextCursor: null,
      } } })
      const paging = reviews.more(id, 'comments')
      for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
        await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
        expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(attempt + 1)
        expect(useMessagesStore().items).toHaveLength(0)
        expect(useBackgroundTasksStore().failures).toHaveLength(0)
      }
      expect(await paging).toBe(true)
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it.each(['repository', 'merge-base', 'diff'] as const)('retries a busy linked-file %s read before publishing', async stage => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const reviews = useReviewTabsStore()
      const id = open()
      const detail = review()
      detail.request.baseOid = 'b'.repeat(40)
      detail.request.changedFiles = 2
      detail.files.nextCursor = null
      commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
      await reviews.load(id)
      const initialRepositoryReads = commands.resolveReviewTabRepository.mock.calls.length
      expect(initialRepositoryReads).toBe(1)
      const record = reviews.records[id]
      if (record?.detail === null || record?.detail === undefined) throw new Error('Review detail fixture missing')
      const busy = { status: 'error', error: { code: 'scheduler_saturated', message: 'Workers busy' } }
      if (stage === 'repository') commands.resolveReviewTabRepository.mockResolvedValueOnce(busy)
      else if (stage === 'merge-base') commands.resolveMergeBase.mockResolvedValueOnce(busy)
      else commands.listDiffFiles.mockResolvedValueOnce(busy)
      commands.listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [
        { oldPath: 'first.ts', newPath: 'first.ts', status: 'modified' },
        { oldPath: null, newPath: 'second.ts', status: 'added' },
      ] })

      const recovery = reviews.loadFilesFromLinkedRepository(id, record, record.generation)
      await Promise.resolve()
      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
      expect(await recovery).toEqual({ recovered: true, published: false })
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      expect(stage === 'repository' ? commands.resolveReviewTabRepository.mock.calls.length - initialRepositoryReads
        : stage === 'merge-base' ? commands.resolveMergeBase.mock.calls.length
          : commands.listDiffFiles.mock.calls.length).toBe(2)
    } finally { vi.useRealTimers() }
  })

  it('keeps linked-file recovery waiting beyond the busy retry bound', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const reviews = useReviewTabsStore()
      const id = open()
      const detail = review()
      detail.request.baseOid = 'b'.repeat(40)
      detail.request.changedFiles = 2
      detail.files.nextCursor = null
      commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
      await reviews.load(id)
      const initialRepositoryReads = commands.resolveReviewTabRepository.mock.calls.length
      expect(initialRepositoryReads).toBe(1)
      const record = reviews.records[id]
      if (record?.detail === null || record?.detail === undefined) throw new Error('Review detail fixture missing')
      const busyResponses = TRANSIENT_READ_RETRY.attempts + 1
      for (let attempt = 0; attempt < busyResponses; attempt += 1) {
        commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: {
          code: 'scheduler_saturated', message: 'Workers busy',
        } })
      }
      commands.listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [
        { oldPath: 'first.ts', newPath: 'first.ts', status: 'modified' },
        { oldPath: null, newPath: 'second.ts', status: 'added' },
      ] })
      const recovery = reviews.loadFilesFromLinkedRepository(id, record, record.generation)
      for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
        await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
        expect(commands.resolveReviewTabRepository.mock.calls.length - initialRepositoryReads).toBe(attempt + 1)
        expect(useMessagesStore().items).toHaveLength(0)
      }
      expect(await recovery).toEqual({ recovered: true, published: false })
      expect(useMessagesStore().items).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('retries a busy page in a concurrent GitHub file window', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const reviews = useReviewTabsStore()
      const id = open()
      const detail = review()
      detail.request.changedFiles = 301
      detail.files.nextCursor = 'https://api.github.com/repositories/42/pulls/7/files?per_page=100&page=2'
      commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
      await reviews.load(id)
      let firstPageAttempt = true
      commands.loadProviderReviewPage.mockImplementation(async (_repo, _number, _head, _section, cursor: string) => {
        const page = Number(new URL(cursor).searchParams.get('page'))
        if (page === 2 && firstPageAttempt) {
          firstPageAttempt = false
          return { status: 'error', error: { code: 'scheduler_saturated', message: 'Workers busy' } }
        }
        return { status: 'ok', data: { kind: 'files', page: {
          items: Array.from({ length: 100 }, (_, index) => changedFile(`page-${page}-${index}.ts`)),
          nextCursor: page === 4 ? null : `https://api.github.com/repositories/42/pulls/7/files?per_page=100&page=${page + 1}`,
        } } }
      })

      const paging = reviews.autoPageFiles(id)
      await Promise.resolve()
      expect(useMessagesStore().items).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
      await paging
      expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(4)
      expect(reviews.records[id]?.detail?.files.items).toHaveLength(301)
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('keeps cancelled and pending review pages out of Messages and retries a real page failure', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    await reviews.load(id)

    for (const code of [IPC_JOB_CANCELLED_ERROR_CODE, CREDENTIAL_STORE_PENDING_CODE]) {
      commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'error', error: { code, message: 'Waiting' } })
      expect(await reviews.more(id, 'comments')).toBe(false)
      expect(messages.items).toHaveLength(0)
      commands.loadProviderReviewPage.mockRejectedValueOnce({ code, message: 'Waiting' })
      expect(await reviews.more(id, 'comments')).toBe(false)
      expect(messages.items).toHaveLength(0)
    }
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Comments unavailable',
    } })
    expect(await reviews.more(id, 'comments')).toBe(false)
    const failed = messages.items.find(item => item.detail === 'Comments unavailable')
    expect(failed?.action?.label).toBe(REVIEW_TAB_COPY.retry)
    expect(failed?.action?.disabled?.()).not.toBe(true)

    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'comments', page: {
      items: [], nextCursor: null,
    } } })
    await messages.act(failed!.id)
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(6)
    expect(messages.items.find(item => item.id === failed?.id)).toBeUndefined()
  })

  it('keeps a failed page and its Background failure when another page in the section succeeds', async () => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore(), tasks = useBackgroundTasksStore()
    const id = open()
    await reviews.load(id)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Page A unavailable',
    } })
    expect(await reviews.more(id, 'comments')).toBe(false)
    const failed = messages.items.find(item => item.detail === 'Page A unavailable')
    const failure = tasks.failures.find(item => item.kind === 'pr-comments')
    expect(failed).toBeDefined()
    expect(failure).toBeDefined()

    const detail = reviews.records[id]?.detail
    if (detail === null || detail === undefined) throw new Error('Review detail fixture missing')
    detail.comments.nextCursor = 'comments-next-2'
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'comments', page: {
      items: [], nextCursor: 'comments-next-3',
    } } })
    expect(await reviews.more(id, 'comments')).toBe(true)
    expect(messages.items.some(item => item.id === failed?.id)).toBe(true)
    expect(tasks.failures.some(item => item.id === failure?.id)).toBe(true)

    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: review() })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'comments', page: {
      items: [], nextCursor: null,
    } } })
    await messages.act(failed!.id)
    expect(commands.loadProviderReviewPage.mock.calls.map(call => call[4])).toEqual([
      'comments-next', 'comments-next-2', 'comments-next',
    ])
    expect(messages.items.some(item => item.id === failed?.id)).toBe(false)
    expect(tasks.failures.some(item => item.id === failure?.id)).toBe(false)
  })

  it('retains a section failure when a page response names a different section', async () => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore(), tasks = useBackgroundTasksStore()
    const id = open()
    await reviews.load(id)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Comments unavailable',
    } })
    expect(await reviews.more(id, 'comments')).toBe(false)
    const message = messages.items.find(item => item.detail === 'Comments unavailable')
    const failure = tasks.failures.find(item => item.kind === 'pr-comments')
    expect(message).toBeDefined()
    expect(failure).toBeDefined()
    const detail = reviews.records[id]?.detail
    if (detail === null || detail === undefined) throw new Error('Review detail fixture missing')
    const commentCount = detail.comments.items.length
    const fileCount = detail.files.items.length
    expect(commentCount).toBeGreaterThan(0)
    expect(fileCount).toBeGreaterThan(0)
    const cursor = detail.comments.nextCursor
    const pageCount = reviews.records[id]?.pageCounts.comments
    expect(pageCount).toBe(1)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'files', page: {
      items: [changedFile('wrong-section.ts')], nextCursor: null,
    } } })
    expect(await reviews.more(id, 'comments')).toBe(false)
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(2)
    expect(detail.comments.items).toHaveLength(commentCount)
    expect(detail.files.items).toHaveLength(fileCount)
    expect(detail.comments.nextCursor).toBe(cursor)
    expect(reviews.records[id]?.pageCounts.comments).toBe(pageCount)
    expect(messages.items.find(item => item.id === message?.id)?.detail).toBe(REVIEW_TAB_COPY.refreshFailed)
    expect(tasks.failures.find(item => item.id === failure?.id)?.message).toBe(REVIEW_TAB_COPY.refreshFailed)
  })

  it.each(['missing', 'replaced'] as const)('clears a failed page after refresh makes its cursor %s', async outcome => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore(), tasks = useBackgroundTasksStore()
    const id = open()
    await reviews.load(id)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Old page unavailable',
    } })
    expect(await reviews.more(id, 'comments')).toBe(false)
    const failed = messages.items.find(item => item.detail === 'Old page unavailable')
    const failure = tasks.failures.find(item => item.kind === 'pr-comments')
    expect(failed).toBeDefined()
    expect(failure).toBeDefined()

    const fresh = review()
    fresh.comments.nextCursor = outcome === 'missing' ? null : 'comments-replacement'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: fresh })
    if (outcome === 'replaced') commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok',
      data: { kind: 'comments', page: { items: [], nextCursor: null } } })
    await messages.act(failed!.id)

    expect(commands.getProviderReview).toHaveBeenCalledTimes(2)
    expect(commands.loadProviderReviewPage.mock.calls.map(call => call[4])).toEqual(outcome === 'missing'
      ? ['comments-next'] : ['comments-next', 'comments-replacement'])
    expect(messages.items.some(item => item.id === failed?.id)).toBe(false)
    expect(tasks.failures.some(item => item.id === failure?.id)).toBe(false)
  })

  it('recovers an account lost during a page read from the page error action', async () => {
    const reviews = useReviewTabsStore(), providers = useProvidersStore(), messages = useMessagesStore()
    const id = open()
    await reviews.load(id)
    commands.loadProviderReviewPage.mockImplementationOnce(async () => {
      providers.accounts = []
      return { status: 'ok', data: { kind: 'comments', page: { items: [], nextCursor: null } } }
    })
    expect(await reviews.more(id, 'comments')).toBe(false)
    const failed = messages.items.find(item => item.detail === REVIEW_TAB_COPY.unavailable)
    expect(failed?.action?.disabled?.()).toBe(false)
    expect(useBackgroundTasksStore().failures.filter(item => item.kind === 'pr-comments')).toHaveLength(1)

    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [account], unavailable: [] } })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'comments', page: {
      items: [], nextCursor: null,
    } } })
    await messages.act(failed!.id)
    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(1)
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(2)
    expect(messages.items.some(item => item.id === failed?.id)).toBe(false)
    expect(useBackgroundTasksStore().failures.filter(item => item.kind === 'pr-comments')).toHaveLength(0)
  })

  it('opens the provider for a page limit instead of retrying the blocked cursor', async () => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore()
    const id = open()
    await reviews.load(id)
    const record = reviews.records[id]
    if (record === undefined) throw new Error('Review record fixture missing')
    record.pageCounts.comments = PROVIDER_PAGE_LIMIT
    const opening = vi.spyOn(window, 'open').mockImplementation(() => null)
    try {
      expect(await reviews.more(id, 'comments')).toBe(false)
      const failure = messages.items.find(item => item.text === PROVIDER_COPY.pageLimit)
      expect(failure).toBeDefined()
      expect(failure?.action?.label).toBe(PROVIDER_COPY.openProvider)
      await messages.act(failure!.id)
      expect(opening).toHaveBeenCalledWith(review().request.webUrl, '_blank', 'noopener,noreferrer')
      expect(commands.getProviderReview).toHaveBeenCalledTimes(1)
      expect(commands.loadProviderReviewPage).not.toHaveBeenCalled()
    } finally { opening.mockRestore() }
  })

  it.each(['files', 'comments', 'checks', 'statuses'] as const)(
    'fetches only the blocked %s page when its provider link is untrusted', async section => {
      const reviews = useReviewTabsStore(), messages = useMessagesStore()
      const providerAccount: ProviderAccountView = section === 'files'
        ? { ...account, connectionId: 'gitlab|account-1', kind: 'gitLab' } : account
      useProvidersStore().accounts = [providerAccount]
      const id = open(7, providerAccount.connectionId)
      const detail = review()
      const cursor = `${section}-blocked`
      detail.request.webUrl = 'https://outside.example/review'
      detail[section].nextCursor = `${section}-page-2`
      commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
      commands.getProviderReview.mockRejectedValue(new Error('A refresh cannot recover the blocked page'))
      const pageLimit = PROVIDER_PAGE_LIMIT
      commands.loadProviderReviewPage.mockImplementation(async (_repository: ProviderRepository, _number: number,
        _head: string, _section: ProviderReviewSection, requestedCursor: string) => {
        const page = Number(requestedCursor.slice(`${section}-page-`.length))
        return { status: 'ok', data: { kind: section, page: { items: [], diagnostics: [],
          nextCursor: requestedCursor === cursor ? null : page === pageLimit ? cursor : `${section}-page-${page + 1}` } } }
      })
      await reviews.load(id)
      const record = reviews.records[id]
      if (record === undefined) throw new Error('Review record fixture missing')
      for (let page = 2; page <= pageLimit; page += 1) {
        expect(await reviews.more(id, section)).toBe(true)
        expect(commands.loadProviderReviewPage.mock.lastCall?.[4]).toBe(`${section}-page-${page}`)
      }
      expect(record.pageCounts[section]).toBe(pageLimit)
      expect(record.detail?.[section].nextCursor).toBe(cursor)
      expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(pageLimit - 1)
      const opening = vi.spyOn(window, 'open').mockImplementation(() => null)
      try {
        expect(await reviews.more(id, section)).toBe(false)
        const failure = messages.items.find(item => item.text === PROVIDER_COPY.pageLimit)
        expect(failure).toBeDefined()
        expect(failure?.action?.label).toBe(REVIEW_TAB_COPY.retry)
        await messages.act(failure!.id)
        expect(commands.getProviderReview).toHaveBeenCalledTimes(1)
        expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(pageLimit)
        expect(commands.loadProviderReviewPage.mock.lastCall?.[4]).toBe(cursor)
        expect(record.detail?.[section].nextCursor).toBeNull()
        expect(record.pageCounts[section]).toBe(pageLimit + 1)
        expect(messages.items.some(item => item.id === failure?.id)).toBe(false)
        expect(opening).not.toHaveBeenCalled()
      } finally { opening.mockRestore() }
    })

  it('recovers an untrusted file page after a missing GitHub account returns below its hard limit', async () => {
    const reviews = useReviewTabsStore(), providers = useProvidersStore(), messages = useMessagesStore()
    const id = open()
    const detail = review()
    detail.request.webUrl = 'https://outside.example/review'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    await reviews.load(id)
    const record = reviews.records[id]
    if (record === undefined) throw new Error('Review record fixture missing')
    record.pageCounts.files = PROVIDER_PAGE_LIMIT
    providers.accounts = []
    expect(await reviews.more(id, 'files')).toBe(false)
    const failure = messages.items.find(item => item.text === PROVIDER_COPY.pageLimit)
    expect(failure?.action?.label).toBe(REVIEW_TAB_COPY.retry)
    commands.listProviderAccounts.mockResolvedValueOnce({ status: 'ok', data: { accounts: [account], unavailable: [] } })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'files', page: {
      items: [], nextCursor: null,
    } } })

    await messages.act(failure!.id)

    expect(commands.listProviderAccounts).toHaveBeenCalledOnce()
    expect(commands.getProviderReview).toHaveBeenCalledOnce()
    expect(commands.loadProviderReviewPage).toHaveBeenCalledOnce()
    expect(commands.loadProviderReviewPage.mock.lastCall?.[4]).toBe('files-next')
    expect(record.pageCounts.files).toBe(PROVIDER_PAGE_LIMIT + 1)
    expect(messages.items.some(item => item.id === failure?.id)).toBe(false)
  })

  it('keeps a missing GitHub account from retrying file page 31 after restoration', async () => {
    const reviews = useReviewTabsStore(), providers = useProvidersStore(), messages = useMessagesStore()
    const id = open()
    const detail = review()
    detail.request.webUrl = 'https://outside.example/review'
    detail.files.nextCursor = 'files-page-2'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    commands.loadProviderReviewPage.mockImplementation(async (_repository: ProviderRepository, _number: number,
      _head: string, _section: ProviderReviewSection, cursor: string) => {
      const page = Number(cursor.slice('files-page-'.length))
      return { status: 'ok', data: { kind: 'files', page: { items: [], nextCursor: `files-page-${page + 1}` } } }
    })
    await reviews.load(id)
    const record = reviews.records[id]
    if (record === undefined) throw new Error('Review record fixture missing')
    for (let page = 2; page <= GITHUB_CHANGED_FILES_PAGE_LIMIT; page += 1) {
      expect(await reviews.more(id, 'files')).toBe(true)
      expect(commands.loadProviderReviewPage.mock.lastCall?.[4]).toBe(`files-page-${page}`)
    }
    expect(record.pageCounts.files).toBe(GITHUB_CHANGED_FILES_PAGE_LIMIT)
    const blockedCursor = `files-page-${GITHUB_CHANGED_FILES_PAGE_LIMIT + 1}`
    expect(record.detail?.files.nextCursor).toBe(blockedCursor)
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(GITHUB_CHANGED_FILES_PAGE_LIMIT - 1)

    providers.accounts = []
    expect(await reviews.more(id, 'files')).toBe(false)
    const failure = messages.items.find(item => item.text === PROVIDER_COPY.pageLimit)
    expect(failure).toBeDefined()
    expect(failure?.action).toBeUndefined()
    providers.accounts = [account]
    await messages.act(failure!.id)
    expect(await reviews.more(id, 'files', blockedCursor)).toBe(false)
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(GITHUB_CHANGED_FILES_PAGE_LIMIT - 1)
    expect(commands.loadProviderReviewPage.mock.calls.map(call => call[4])).not.toContain(blockedCursor)
  })

  it('retries file page 31 when a missing GitLab account returns', async () => {
    const reviews = useReviewTabsStore(), providers = useProvidersStore(), messages = useMessagesStore()
    const gitLabAccount: ProviderAccountView = { ...account, connectionId: 'gitlab|account-1', kind: 'gitLab' }
    providers.accounts = []
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [gitLabAccount], unavailable: [] } })
    const id = open(7, gitLabAccount.connectionId)
    const detail = review()
    detail.request.webUrl = 'https://outside.example/review'
    detail.files.nextCursor = `files-page-${GITHUB_CHANGED_FILES_PAGE_LIMIT + 1}`
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    expect(await reviews.load(id)).toBe(true)
    const record = reviews.records[id]
    if (record === undefined) throw new Error('Review record fixture missing')
    record.pageCounts.files = GITHUB_CHANGED_FILES_PAGE_LIMIT
    const blockedCursor = detail.files.nextCursor
    if (blockedCursor === null) throw new Error('Blocked file cursor missing')
    providers.accounts = []

    expect(await reviews.more(id, 'files')).toBe(false)
    const failure = messages.items.find(item => item.text === PROVIDER_COPY.pageLimit)
    expect(failure?.action?.label).toBe(REVIEW_TAB_COPY.retry)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'files', page: {
      items: [], nextCursor: null,
    } } })

    await messages.act(failure!.id)

    expect(commands.listProviderAccounts).toHaveBeenCalledTimes(2)
    expect(commands.getProviderReview).toHaveBeenCalledOnce()
    expect(commands.loadProviderReviewPage).toHaveBeenCalledOnce()
    expect(commands.loadProviderReviewPage.mock.lastCall?.[4]).toBe(blockedCursor)
    expect(record.pageCounts.files).toBe(GITHUB_CHANGED_FILES_PAGE_LIMIT + 1)
    expect(messages.items.some(item => item.id === failure?.id)).toBe(false)
  })

  it('offers no Retry for an untrusted GitHub files page past its hard limit', async () => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore()
    const id = open()
    const detail = review()
    detail.request.webUrl = 'https://outside.example/review'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    await reviews.load(id)
    const record = reviews.records[id]
    if (record === undefined) throw new Error('Review record fixture missing')
    record.pageCounts.files = GITHUB_CHANGED_FILES_PAGE_LIMIT

    expect(await reviews.more(id, 'files')).toBe(false)

    const failure = messages.items.find(item => item.text === PROVIDER_COPY.pageLimit)
    expect(failure).toBeDefined()
    expect(failure?.action).toBeUndefined()
    await messages.act(failure!.id)
    expect(commands.getProviderReview).toHaveBeenCalledOnce()
    expect(commands.loadProviderReviewPage).not.toHaveBeenCalled()
  })

  it('retires the page-limit Retry when its review tab closes', async () => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore()
    const id = open()
    const detail = review()
    detail.request.webUrl = 'https://outside.example/review'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    await reviews.load(id)
    const record = reviews.records[id]
    if (record === undefined) throw new Error('Review record fixture missing')
    record.pageCounts.comments = PROVIDER_PAGE_LIMIT
    expect(await reviews.more(id, 'comments')).toBe(false)
    const failure = messages.items.find(item => item.text === PROVIDER_COPY.pageLimit)
    expect(failure?.action?.label).toBe(REVIEW_TAB_COPY.retry)

    reviews.close(id)

    expect(messages.items.find(item => item.id === failure?.id)?.action).toBeUndefined()
    await messages.act(failure!.id)
    expect(commands.loadProviderReviewPage).not.toHaveBeenCalled()
  })

  it('dismisses a page-limit Retry after a review refresh resets pagination', async () => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore()
    const id = open()
    const detail = review()
    detail.request.webUrl = 'https://outside.example/review'
    commands.getProviderReview.mockResolvedValue({ status: 'ok', data: detail })
    await reviews.load(id)
    const record = reviews.records[id]
    if (record === undefined) throw new Error('Review record fixture missing')
    record.pageCounts.comments = PROVIDER_PAGE_LIMIT
    expect(await reviews.more(id, 'comments')).toBe(false)
    const failure = messages.items.find(item => item.text === PROVIDER_COPY.pageLimit)
    expect(failure?.action?.label).toBe(REVIEW_TAB_COPY.retry)

    await reviews.load(id)

    expect(record.pageCounts.comments).toBe(1)
    expect(messages.items.some(item => item.id === failure?.id)).toBe(false)
    expect(commands.loadProviderReviewPage).not.toHaveBeenCalled()
  })

  it('keeps a file page limit in Messages without an inline error', async () => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore()
    const id = open()
    await reviews.load(id)
    const record = reviews.records[id]
    if (record === undefined) throw new Error('Review record fixture missing')
    record.pageCounts.files = GITHUB_CHANGED_FILES_PAGE_LIMIT
    record.filesPageError = 'Previous file failure'
    expect(await reviews.more(id, 'files')).toBe(false)
    expect(record.filesPageError).toBeNull()
    expect(messages.items.filter(item => item.text === PROVIDER_COPY.pageLimit)).toHaveLength(1)
    expect(messages.items.find(item => item.text === PROVIDER_COPY.pageLimit)?.action?.label).toBe(PROVIDER_COPY.openProvider)
  })

  it('reaches a failed GitHub file cursor beyond the provider page limit on Retry', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    commands.getProviderReview.mockImplementation(async () => {
      const detail = review()
      detail.files.nextCursor = 'files-page-2'
      return { status: 'ok', data: detail }
    })
    commands.loadProviderReviewPage.mockImplementation(async (_repository: ProviderRepository, _number: number,
      _head: string, _section: ProviderReviewSection, cursor: string) => {
      const page = Number(cursor.slice('files-page-'.length))
      return { status: 'ok', data: { kind: 'files', page: {
        items: [changedFile(`provider-${page}.ts`)],
        nextCursor: page === GITHUB_CHANGED_FILES_PAGE_LIMIT ? null : `files-page-${page + 1}`,
      } } }
    })
    await reviews.load(id)
    const record = reviews.records[id]
    if (record === undefined || record.detail === null) throw new Error('Review record fixture missing')
    record.detail.files.nextCursor = `files-page-${GITHUB_CHANGED_FILES_PAGE_LIMIT}`
    record.pageCounts.files = GITHUB_CHANGED_FILES_PAGE_LIMIT - 1
    record.filesPageError = 'File page unavailable'
    await reviews.retryPage(record.context, HEAD, 'files', `files-page-${GITHUB_CHANGED_FILES_PAGE_LIMIT}`)
    expect(record.filesPageError).toBeNull()
    expect(record.detail.files.nextCursor).toBeNull()
    expect(record.pageCounts.files).toBe(GITHUB_CHANGED_FILES_PAGE_LIMIT)
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(GITHUB_CHANGED_FILES_PAGE_LIMIT - 1)
    expect(commands.loadProviderReviewPage.mock.calls.map(call => call[4])).toContain(`files-page-${GITHUB_CHANGED_FILES_PAGE_LIMIT}`)
  })

  it('publishes one failure when a provider file page fails', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore(), messages = useMessagesStore()
    const id = open()
    const detail = review()
    detail.request.changedFiles = 2
    detail.files.items = [changedFile('provider-a.ts')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'File page unavailable' } })

    await reviews.load(id)
    messages.clear()
    await reviews.autoPageFiles(id)

    expect(commands.loadProviderReviewPage.mock.calls.length).toBeGreaterThan(0)
    expect(tasks.failures.length).toBeGreaterThan(0)
    expect(messages.items.length).toBeGreaterThan(0)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ text: 'File page unavailable', count: 1 })
  })

  it('recovers or reports truncation when the first page has no cursor but metadata reports more files', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore()
    const id = open()
    const detail = review()
    detail.request.baseOid = 'b'.repeat(40)
    detail.request.changedFiles = 37
    detail.files.items = Array.from({ length: 20 }, (_, index) => changedFile(`provider-${index}.ts`))
    detail.files.nextCursor = null
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'error', error: { code: 'not_found', message: 'Local diff unavailable' } })

    await reviews.load(id)
    const priorResolutionCalls = commands.resolveReviewTabRepository.mock.calls.length
    await reviews.autoPageFiles(id)

    expect(commands.loadProviderReviewPage).not.toHaveBeenCalled()
    expect(commands.resolveReviewTabRepository).toHaveBeenCalledTimes(priorResolutionCalls + 1)
    expect(reviews.records[id]?.filesTruncated).toBe(17)
    expect(tasks.failures.some(task => task.kind === 'pr-files')).toBe(true)
  })

  it('offers no file-pagination Retry when truncated files have no base revision or cursor', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore(), messages = useMessagesStore()
    const id = open()
    const detail = review()
    detail.request.changedFiles = 2
    detail.files.nextCursor = null
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })

    await reviews.load(id)
    await reviews.autoPageFiles(id)

    const failure = tasks.failures.find(item => item.kind === 'pr-files')
    expect(tasks.failures.filter(item => item.kind === 'pr-files')).toHaveLength(1)
    expect(failure?.retry).toBeNull()
    expect(messages.items.find(item => item.text === failure?.message)?.action).toBeUndefined()
    expect(commands.loadProviderReviewPage).not.toHaveBeenCalled()
  })

  it('pages a 3,145-file GitHub PR to its 3,000-file ceiling and recovers the remainder locally', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore()
    const id = open()
    const detail = review()
    detail.request.baseOid = 'b'.repeat(40)
    detail.request.changedFiles = 3145
    detail.files.items = Array.from({ length: 100 }, (_, index) => changedFile(`provider-${index}.ts`))
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    const commentPageCount = 20
    let commentPages = 0
    let filePages = 0
    commands.loadProviderReviewPage.mockImplementation(async (_repository: ProviderRepository, _number: number, _head: string, section: ProviderReviewSection) => {
      if (section === 'comments') {
        commentPages++
        return { status: 'ok', data: { kind: 'comments', page: {
          items: [{ ...review().comments.items[0], id: `comment-${commentPages}` }],
          nextCursor: commentPages < commentPageCount - 1 ? `comments-next-${commentPages}` : null,
        } } }
      }
      const start = (filePages + 1) * 100
      filePages++
      return { status: 'ok', data: { kind: 'files', page: { items: Array.from({ length: 100 }, (_, index) => changedFile(`provider-${start + index}.ts`)), nextCursor: `files-next-${filePages + 1}` } } }
    })
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: Array.from({ length: 3145 }, (_, index) => ({
      oldPath: null, newPath: `provider-${index}.ts`, status: 'added',
    })) })

    await reviews.load(id)
    for (let index = 0; index < commentPageCount - 1; index++) await reviews.more(id, 'comments')
    await reviews.autoPageFiles(id)
    reviews.retryFilesAutoPage(id)
    await flushPromises()

    expect(detail.files.items).toHaveLength(3145)
    expect(detail.files.nextCursor).toBeNull()
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(commentPageCount - 1 + 29)
    expect(reviews.records[id]?.pageCounts).toMatchObject({ comments: commentPageCount, files: 30 })
    expect(reviews.records[id]?.filesTruncated).toBe(0)
    expect(tasks.failures.some(failure => failure.kind === 'pr-files')).toBe(false)
  })

  it('clears only diagnostics whose section succeeds on a later PR load', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore()
    const id = open()
    const failedChecks = review()
    failedChecks.diagnostics = [{ kind: 'checks', message: 'Provider checks unavailable.' }, { kind: 'approvals', message: 'Provider approvals unavailable.' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failedChecks })

    await reviews.load(id)
    expect(tasks.failures.length).toBeGreaterThan(0)
    expect(tasks.failures.some(failure => failure.kind === 'pr-checks'
      && failure.message === 'Provider checks unavailable.')).toBe(true)
    expect(tasks.failures.some(failure => failure.kind === 'pr-approvals'
      && failure.message === 'Provider approvals unavailable.')).toBe(true)

    const approvalsFailed = review()
    approvalsFailed.diagnostics = [{ kind: 'approvals', message: 'Provider approvals unavailable.' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: approvalsFailed })
    await reviews.load(id)

    expect(tasks.failures.length).toBeGreaterThan(0)
    expect(tasks.failures.some(failure => failure.kind === 'pr-checks')).toBe(false)
    expect(tasks.failures.some(failure => failure.kind === 'pr-approvals')).toBe(true)

    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: review() })
    await reviews.load(id)
    expect(tasks.failures).toHaveLength(0)
  })

  it('keeps a paged check and reports its workflow lookup error in Messages', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    const detail = review()
    detail.checks.nextCursor = 'checks-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    await reviews.load(id)
    const check = { id: 'check-1', name: 'build', workflow: 'GitHub Actions', jobId: '901',
      status: 'completed', conclusion: 'success', headOid: HEAD, webUrl: null, startedAt: null, completedAt: null }
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [check], nextCursor: null, diagnostics: [checkDiagnostic('901', 'GitHub HTTP 500: workflow run unavailable')],
    } } })

    expect(await reviews.more(id, 'checks')).toBe(true)

    expect(reviews.records[id]?.detail?.checks.items.length).toBe(1)
    expect(reviews.records[id]?.detail?.checks.items[0]?.workflow).toBe('GitHub Actions')
    expect(useMessagesStore().items.length).toBeGreaterThan(0)
    const messages = useMessagesStore().items.filter(item => item.text.includes('HTTP 500'))
    expect(messages.length).toBe(1)
    expect(messages[0]?.identity.kind).toBe('pr-checks')
  })

  it('keeps first-page checks when workflow enrichment reports an error', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    const detail = review()
    detail.checks.items = [{ id: 'check-1', name: 'build', workflow: 'GitHub Actions', jobId: '901',
      status: 'completed', conclusion: 'success', headOid: HEAD, webUrl: null, startedAt: null, completedAt: null }]
    detail.checks.diagnostics = [checkDiagnostic('901', 'GitHub HTTP 500: workflow run unavailable')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })

    expect(await reviews.load(id)).toBe(true)

    expect(reviews.records[id]?.detail?.checks.items.length).toBe(1)
    expect(useMessagesStore().items.length).toBeGreaterThan(0)
    const messages = useMessagesStore().items.filter(item => item.text.includes('HTTP 500'))
    expect(messages.length).toBe(1)
    expect(messages[0]?.identity.kind).toBe('pr-checks')
  })

  it('keeps one first-page enrichment message and ID when the same lookup fails again', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    const failed = review()
    failed.checks.diagnostics = [checkDiagnostic('901', 'Workflow lookup failed')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failed })
    expect(await reviews.load(id)).toBe(true)
    expect(messages.items).toHaveLength(1)
    const messageId = messages.items[0]!.id

    const failedAgain = review()
    failedAgain.checks.diagnostics = [checkDiagnostic('901', 'Workflow lookup failed')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failedAgain })
    await messages.act(messageId)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(messageId)
  })

  it('updates one enrichment message in place when the same lookup fails with new wording', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    const first = review()
    first.checks.diagnostics = [checkDiagnostic('901', 'Workflow lookup timed out')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
    expect(await reviews.load(id)).toBe(true)
    expect(messages.items).toHaveLength(1)
    const messageId = messages.items[0]!.id
    const identity = messages.items[0]!.identity

    const second = review()
    second.checks.diagnostics = [checkDiagnostic('901', 'Workflow lookup returned HTTP 500')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: second })
    await messages.act(messageId)

    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(messageId)
    expect(messages.items[0]?.identity).toEqual(identity)
    expect(messages.items[0]?.text).toBe('Workflow lookup returned HTTP 500')
  })

  it('keeps a workflow lookup message across check pages and retires it after recovery', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    const first = review()
    first.checks.nextCursor = 'checks-second'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
    expect(await reviews.load(id)).toBe(true)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: 'checks-third', diagnostics: [checkDiagnostic('901', 'Workflow lookup timed out')],
    } } })
    expect(await reviews.more(id, 'checks')).toBe(true)
    expect(messages.items).toHaveLength(1)
    const messageId = messages.items[0]!.id
    const identity = messages.items[0]!.identity

    const moved = review()
    moved.checks.nextCursor = 'checks-second'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: moved })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: 'checks-replaced', diagnostics: [],
    } } })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [checkDiagnostic('901', 'Workflow lookup returned HTTP 500')],
    } } })
    await messages.act(messageId)
    expect(commands.loadProviderReviewPage.mock.calls.map(call => call[4])).toEqual([
      'checks-second', 'checks-second', 'checks-replaced',
    ])
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(messageId)
    expect(messages.items[0]?.identity).toEqual(identity)
    expect(messages.items[0]?.text).toBe('Workflow lookup returned HTTP 500')

    const recovered = review()
    recovered.checks.nextCursor = 'checks-second'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: recovered })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: 'checks-replaced', diagnostics: [],
    } } })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [],
    } } })
    await messages.act(messageId)
    expect(commands.loadProviderReviewPage.mock.calls.map(call => call[4])).toEqual([
      'checks-second', 'checks-second', 'checks-replaced', 'checks-second', 'checks-replaced',
    ])
    expect(messages.items).toHaveLength(0)
  })

  it('dismisses only the recovered first-page enrichment lookup', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    const failed = review()
    failed.checks.diagnostics = [checkDiagnostic('901', 'Workflow lookup A failed'), checkDiagnostic('902', 'Workflow lookup B failed')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failed })
    expect(await reviews.load(id)).toBe(true)
    expect(messages.items).toHaveLength(2)
    const remainingId = messages.items.find(item => item.text === 'Workflow lookup B failed')?.id
    expect(remainingId).toBeDefined()

    const partial = review()
    partial.checks.diagnostics = [checkDiagnostic('902', 'Workflow lookup B failed')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: partial })
    await messages.act(remainingId!)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(remainingId)
    expect(messages.items[0]?.text).toBe('Workflow lookup B failed')
  })

  it('dismisses only the recovered paged enrichment lookup', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    const first = review()
    first.checks.nextCursor = 'checks-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
    expect(await reviews.load(id)).toBe(true)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [checkDiagnostic('901', 'Workflow lookup A failed'), checkDiagnostic('902', 'Workflow lookup B failed')],
    } } })
    expect(await reviews.more(id, 'checks')).toBe(true)
    expect(messages.items).toHaveLength(2)
    const remainingId = messages.items.find(item => item.text === 'Workflow lookup B failed')?.id
    expect(remainingId).toBeDefined()

    const refreshed = review()
    refreshed.checks.nextCursor = 'checks-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: refreshed })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [checkDiagnostic('902', 'Workflow lookup B failed')],
    } } })
    await messages.act(remainingId!)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(remainingId)
    expect(messages.items[0]?.text).toBe('Workflow lookup B failed')
  })

  it('keeps a later check-page failure when only the first page refreshes', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    const first = review()
    first.checks.nextCursor = 'checks-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
    await reviews.load(id)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [checkDiagnostic('901', 'Page enrichment failed')],
    } } })
    await reviews.more(id, 'checks')
    const failed = messages.items.find(item => item.text === 'Page enrichment failed')
    expect(failed).toBeDefined()

    const refreshed = review()
    refreshed.checks.nextCursor = 'checks-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: refreshed })
    await reviews.load(id)
    expect(messages.items.find(item => item.id === failed?.id)).toBeDefined()
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [],
    } } })
    await reviews.more(id, 'checks')
    expect(messages.items.find(item => item.id === failed?.id)).toBeUndefined()
  })

  it('retries the exact failed check-enrichment page from its message', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    const first = review()
    first.checks.nextCursor = 'checks-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
    await reviews.load(id)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [checkDiagnostic('901', 'Page enrichment failed')],
    } } })
    await reviews.more(id, 'checks')
    const failed = messages.items.find(item => item.text === 'Page enrichment failed')
    expect(failed?.action?.disabled?.()).toBe(false)

    const refreshed = review()
    refreshed.checks.nextCursor = 'checks-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: refreshed })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [],
    } } })
    await messages.act(failed!.id)
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(2)
    expect(messages.items.find(item => item.id === failed?.id)).toBeUndefined()
  })

  it('retires a failed check-enrichment page after its cursor is replaced', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    const first = review()
    first.checks.nextCursor = 'checks-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
    expect(await reviews.load(id)).toBe(true)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [checkDiagnostic('901', 'Page enrichment failed')],
    } } })
    expect(await reviews.more(id, 'checks')).toBe(true)
    const failed = messages.items.find(item => item.text === 'Page enrichment failed')
    expect(failed).toBeDefined()

    const refreshed = review()
    refreshed.checks.nextCursor = 'checks-replaced'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: refreshed })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [],
    } } })
    await messages.act(failed!.id)

    expect(commands.loadProviderReviewPage).toHaveBeenLastCalledWith(expect.objectContaining({
      connectionId: repository.connectionId, remoteId: repository.remoteId, fullPath: repository.fullPath,
    }), 7, HEAD, 'checks', 'checks-replaced')
    expect(messages.items.find(item => item.id === failed?.id)).toBeUndefined()
  })

  it('keeps the old check-enrichment failure when its replacement page fails', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    const first = review()
    first.checks.nextCursor = 'checks-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
    expect(await reviews.load(id)).toBe(true)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [checkDiagnostic('901', 'Old page enrichment failed')],
    } } })
    expect(await reviews.more(id, 'checks')).toBe(true)
    const failed = messages.items.find(item => item.text === 'Old page enrichment failed')
    expect(failed).toBeDefined()

    const refreshed = review()
    refreshed.checks.nextCursor = 'checks-replaced'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: refreshed })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'error', error: {
      code: 'provider', message: 'Replacement page failed',
    } })
    await messages.act(failed!.id)

    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(2)
    expect(messages.items.some(item => item.id === failed?.id)).toBe(true)
    expect(messages.items.filter(item => item.detail === 'Replacement page failed')).toHaveLength(1)
  })

  it('dismisses a paged enrichment failure when the refreshed first page has no next cursor', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const id = open()
    const first = review()
    first.checks.nextCursor = 'checks-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
    await reviews.load(id)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: null, diagnostics: [checkDiagnostic('901', 'Page enrichment failed')],
    } } })
    await reviews.more(id, 'checks')
    const failed = messages.items.find(item => item.text === 'Page enrichment failed')
    expect(failed).toBeDefined()

    const refreshed = review()
    refreshed.checks.nextCursor = null
    refreshed.checks.diagnostics = [checkDiagnostic('902', 'First page enrichment failed')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: refreshed })
    await messages.act(failed!.id)

    expect(commands.getProviderReview).toHaveBeenCalledTimes(2)
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(1)
    expect(messages.items.find(item => item.id === failed?.id)).toBeUndefined()
    expect(messages.items.map(item => item.text)).toEqual(['First page enrichment failed'])
  })

  it('keeps one check-enrichment retry after closing and reopening its review', async () => {
    const reviews = useReviewTabsStore()
    const workspace = useWorkspaceStore()
    const messages = useMessagesStore()
    const firstId = open()
    const failed = review()
    failed.checks.diagnostics = [checkDiagnostic('901', 'Workflow lookup failed')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failed })
    await reviews.load(firstId)
    const first = messages.items.find(item => item.text === 'Workflow lookup failed')
    expect(first).toBeDefined()

    workspace.closeTab(firstId)
    const reopenedId = open()
    expect(reopenedId).not.toBe(firstId)
    const failedAgain = review()
    failedAgain.checks.diagnostics = [checkDiagnostic('901', 'Workflow lookup failed again')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failedAgain })
    await reviews.load(reopenedId)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.id).toBe(first?.id)
    expect(messages.items[0]?.action?.disabled?.()).toBe(false)

    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: review() })
    await messages.act(first!.id)
    expect(commands.getProviderReview).toHaveBeenCalledTimes(3)
    expect(messages.items).toHaveLength(0)
  })

  it('dismisses a resolved check failure and successful enrichment for the same review', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    const failed = review()
    failed.checks.items = [{ id: 'check-1', name: 'build', workflow: null, jobId: null,
      status: 'completed', conclusion: 'failure', headOid: HEAD, webUrl: null, startedAt: null, completedAt: null }]
    failed.checks.diagnostics = [checkDiagnostic('901', 'Workflow lookup failed')]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failed })
    expect(await reviews.load(id)).toBe(true)
    expect(useMessagesStore().items).toHaveLength(2)

    const recovered = review()
    recovered.checks.items = [{ ...failed.checks.items[0]!, conclusion: 'success' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: recovered })
    expect(await reviews.load(id)).toBe(true)
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('dismisses a failed check absent from a complete fresh review', async () => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore()
    const id = open()
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: reviewWithCheck('failure') })
    expect(await reviews.load(id)).toBe(true)
    const failure = messages.items.find(item => item.identity.kind === 'provider-check')
    expect(failure).toBeDefined()

    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: review() })
    expect(await reviews.load(id)).toBe(true)
    expect(messages.items.find(item => item.id === failure?.id)).toBeUndefined()
    expect(messages.items.filter(item => item.identity.kind === 'provider-check')).toHaveLength(0)
  })

  it('keeps one check failure across tab reopen and clears it on success', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore(), messages = useMessagesStore()
    const firstId = open()
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: reviewWithCheck('failure') })
    await reviews.load(firstId)
    const firstMessage = messages.items.find(item => item.identity.kind === 'provider-check')
    expect(firstMessage).toBeDefined()

    workspace.closeTab(firstId)
    const nextId = open()
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: reviewWithCheck('failure') })
    await reviews.load(nextId)
    expect(messages.items.filter(item => item.identity.kind === 'provider-check')).toHaveLength(1)
    expect(messages.items.find(item => item.identity.kind === 'provider-check')?.id).toBe(firstMessage?.id)

    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: reviewWithCheck('success') })
    await reviews.load(nextId)
    expect(messages.items.filter(item => item.identity.kind === 'provider-check')).toHaveLength(0)
  })

  it('retries a failed check from Messages and clears it after a fresh review read', async () => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore()
    const id = open()
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: reviewWithCheck('failure') })
    await reviews.load(id)
    const failure = messages.items.find(item => item.identity.kind === 'provider-check')
    expect(failure).toBeDefined()
    expect(failure?.action?.label).toBe(REVIEW_TAB_COPY.retry)
    expect(failure?.action?.disabled?.()).toBe(false)

    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: reviewWithCheck('success') })
    await messages.act(failure!.id)
    expect(commands.getProviderReview).toHaveBeenCalledTimes(2)
    expect(messages.items.filter(item => item.identity.kind === 'provider-check')).toHaveLength(0)
  })

  it('rereads a failed check on a later page from its Message action', async () => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore()
    const id = open()
    const first = review()
    first.checks.nextCursor = 'checks-second'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
    expect(await reviews.load(id)).toBe(true)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: 'checks-third', diagnostics: [],
    } } })
    const failedCheck = reviewWithCheck('failure').checks.items[0]!
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [failedCheck], nextCursor: null, diagnostics: [],
    } } })
    expect(await reviews.more(id, 'checks')).toBe(true)
    expect(await reviews.more(id, 'checks')).toBe(true)
    const failure = messages.items.find(item => item.identity.kind === 'provider-check')
    expect(failure).toBeDefined()
    expect(failure?.action?.disabled?.()).toBe(false)

    const refreshed = review()
    refreshed.checks.nextCursor = 'checks-second'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: refreshed })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [], nextCursor: 'checks-third', diagnostics: [],
    } } })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'checks', page: {
      items: [{ ...failedCheck, conclusion: 'success' }], nextCursor: null, diagnostics: [],
    } } })
    await messages.act(failure!.id)

    expect(commands.getProviderReview).toHaveBeenCalledTimes(2)
    expect(commands.loadProviderReviewPage.mock.calls.map(call => call[4])).toEqual([
      'checks-second', 'checks-third', 'checks-second', 'checks-third',
    ])
    expect(messages.items.filter(item => item.identity.kind === 'provider-check')).toHaveLength(0)
  })

  it.each([['head', false], ['base', false], ['head', true], ['base', true]] as const)(
    'retires old %s revision failures across review surfaces after reopen %s', async (revision, reopened) => {
      const reviews = useReviewTabsStore(), messages = useMessagesStore(), tasks = useBackgroundTasksStore()
      let id = open()
      const first = reviewWithCheck('failure')
      first.checks.items[0]!.headOid = 'c'.repeat(40)
      first.checks.diagnostics = [checkDiagnostic('901', 'Workflow lookup failed')]
      commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
      await reviews.load(id)
      commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'error', error: {
        code: 'transport', message: 'Comment page failed',
      } })
      await reviews.more(id, 'comments')
      commands.getProviderJobLog.mockResolvedValueOnce({ status: 'error', error: {
        code: 'transport', message: 'Job log failed',
      } })
      await reviews.openJobLog(id, 'check-1', 'job-1')
      expect(messages.items.filter(item => item.identity.kind === 'provider-check')).toHaveLength(1)
      expect(messages.items.filter(item => item.key.startsWith('provider-check-enrichment:'))).toHaveLength(1)
      expect(messages.items.filter(item => item.key.startsWith('provider-review-page:'))).toHaveLength(1)
      expect(messages.items.filter(item => item.key.startsWith('provider-job-log:'))).toHaveLength(1)
      expect(tasks.failures.filter(item => item.kind === 'pr-comments')).toHaveLength(1)
      expect(tasks.failures.filter(item => item.identityKey?.startsWith('provider-job-log:'))).toHaveLength(1)

      if (reopened) {
        useWorkspaceStore().closeTab(id)
        id = open()
      }
      const next = review(7, revision === 'head' ? 'b'.repeat(40) : HEAD)
      next.request.baseOid = revision === 'base' ? 'b'.repeat(40) : null
      commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: next })
      await reviews.load(id)
      expect(messages.items.filter(item => item.key.startsWith('provider-check:'))).toHaveLength(0)
      expect(messages.items.filter(item => item.key.startsWith('provider-check-enrichment:'))).toHaveLength(0)
      expect(messages.items.filter(item => item.key.startsWith('provider-review-page:'))).toHaveLength(0)
      expect(messages.items.filter(item => item.key.startsWith('provider-job-log:'))).toHaveLength(0)
      expect(tasks.failures.filter(item => item.kind === 'pr-comments')).toHaveLength(0)
      expect(tasks.failures.filter(item => item.identityKey?.startsWith('provider-job-log:'))).toHaveLength(0)
    },
  )

  it('dismisses only the successful job log request for the same check and job', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    commands.getProviderJobLog.mockResolvedValueOnce({ status: 'error', error: { code: 'transport', message: 'First log failed' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'transport', message: 'Second log failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: { checkId: 'job-1', lines: [], truncated: false,
        byteLength: 0, ansiStripped: false, searchHits: [], searchHitsTruncated: false } })

    await reviews.openJobLog(id, 'check-1', 'job-1')
    await reviews.openJobLog(id, 'check-1', 'job-2')
    expect(useMessagesStore().items).toHaveLength(2)
    await reviews.openJobLog(id, 'check-1', 'job-1')
    expect(useMessagesStore().items).toMatchObject([{ text: 'Second log failed' }])
  })

  it('retains a job-log failure through close and retries it after registration again', async () => {
    const reviews = useReviewTabsStore()
    const messages = useMessagesStore()
    const tasks = useBackgroundTasksStore()
    const id = 'closed-job-log'
    const context = { connectionId: account.connectionId, remoteId: repository.remoteId,
      fullPath: repository.fullPath, number: 7 }
    reviews.register(id, context)
    await reviews.load(id)
    commands.getProviderJobLog.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Job log failed',
    } })
    await reviews.openJobLog(id, 'check-1', 'job-1')
    expect(messages.items).toHaveLength(1)
    expect(tasks.failures).toHaveLength(1)

    reviews.close(id)
    reviews.register(id, context)
    expect(messages.items).toHaveLength(1)
    expect(tasks.failures).toHaveLength(1)
    await reviews.load(id)
    expect(messages.items[0]?.action?.disabled?.()).toBe(false)
    commands.getProviderJobLog.mockResolvedValueOnce({ status: 'ok', data: { checkId: 'job-1', lines: [], truncated: false,
      byteLength: 0, ansiStripped: false, searchHits: [], searchHitsTruncated: false } })
    await messages.act(messages.items[0]!.id)
    expect(commands.getProviderJobLog).toHaveBeenCalledTimes(2)
    expect(messages.items).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
  })

  it('retries a busy job-log read without publishing before success', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const reviews = useReviewTabsStore()
      const id = open()
      commands.getProviderJobLog.mockResolvedValueOnce({ status: 'error', error: {
        code: 'scheduler_saturated', message: 'Workers busy',
      } }).mockResolvedValueOnce({ status: 'ok', data: { checkId: 'job-a', lines: [], truncated: false,
        byteLength: 0, ansiStripped: false, searchHits: [], searchHitsTruncated: false } })
      const reading = reviews.openJobLog(id, 'check-a', 'job-a')
      await Promise.resolve()
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
      await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
      await reading
      expect(commands.getProviderJobLog).toHaveBeenCalledTimes(2)
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it.each(['returned', 'rejected'] as const)('keeps a %s busy job-log read waiting beyond the old retry budget', async outcome => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    try {
      const reviews = useReviewTabsStore()
      const id = open()
      const error = { code: 'scheduler_saturated' as const, message: 'Workers busy' }
      const busyResponses = TRANSIENT_READ_RETRY.attempts * 2
      for (let index = 0; index < busyResponses; index += 1) {
        if (outcome === 'returned') commands.getProviderJobLog.mockResolvedValueOnce({ status: 'error', error })
        else commands.getProviderJobLog.mockRejectedValueOnce(error)
      }
      commands.getProviderJobLog.mockResolvedValueOnce({ status: 'ok', data: { checkId: 'job-a', lines: [], truncated: false,
        byteLength: 0, ansiStripped: false, searchHits: [], searchHitsTruncated: false } })
      const reading = reviews.openJobLog(id, 'check-a', 'job-a')
      for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
        await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
        expect(commands.getProviderJobLog).toHaveBeenCalledTimes(attempt + 1)
        expect(useMessagesStore().items).toHaveLength(0)
        expect(useBackgroundTasksStore().failures).toHaveLength(0)
      }
      await reading
      expect(commands.getProviderJobLog).toHaveBeenCalledTimes(busyResponses + 1)
      expect(useMessagesStore().items).toHaveLength(0)
      expect(useBackgroundTasksStore().failures).toHaveLength(0)
    } finally { vi.useRealTimers() }
  })

  it('keeps a failed job in Background jobs and messages when another job succeeds', async () => {
    const reviews = useReviewTabsStore()
    const tasks = useBackgroundTasksStore()
    const messages = useMessagesStore()
    const id = open()
    commands.getProviderJobLog.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Job A failed',
    } }).mockResolvedValueOnce({ status: 'ok', data: { checkId: 'job-b', lines: [], truncated: false,
      byteLength: 0, ansiStripped: false, searchHits: [], searchHitsTruncated: false,
    } }).mockResolvedValueOnce({ status: 'ok', data: { checkId: 'job-a', lines: [], truncated: false,
      byteLength: 0, ansiStripped: false, searchHits: [], searchHitsTruncated: false,
    } })

    await reviews.openJobLog(id, 'check-a', 'job-a')
    const failure = tasks.failures.find(item => item.message === 'Job A failed')
    const message = messages.items.find(item => item.text === 'Job A failed')
    expect(failure).toBeDefined()
    expect(message).toBeDefined()
    expect(failure?.messageKey).toBe(message?.key)
    expect(message?.identity.subject).toBe(JSON.stringify([failure?.repoPath, failure?.subject, failure?.identityKey]))
    expect(failure?.retry?.available()).toBe(true)
    expect(message?.action?.disabled?.()).toBe(false)

    await reviews.openJobLog(id, 'check-b', 'job-b')
    expect(tasks.failures.map(item => item.id)).toEqual([failure!.id])
    expect(messages.items.map(item => item.id)).toEqual([message!.id])
    await messages.act(message!.id)
    expect(commands.getProviderJobLog).toHaveBeenCalledTimes(3)
    expect(tasks.failures).toHaveLength(0)
    expect(messages.items).toHaveLength(0)
  })

  it('retires a job-log failure when the review head moves', async () => {
    const reviews = useReviewTabsStore()
    const tasks = useBackgroundTasksStore()
    const messages = useMessagesStore()
    const id = open()
    reviews.records[id]!.detail = review()
    commands.getProviderJobLog.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Old head log failed',
    } })
    await reviews.openJobLog(id, 'check-a', 'job-a')
    const failure = tasks.failures.find(item => item.message === 'Old head log failed')
    expect(failure).toBeDefined()
    expect(messages.items.filter(item => item.key === failure?.messageKey)).toHaveLength(1)

    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: review(7, 'b'.repeat(40)) })
    expect(await reviews.load(id)).toBe(true)
    expect(tasks.failures.find(item => item.id === failure?.id)).toBeUndefined()
    expect(messages.items.filter(item => item.key === failure?.messageKey)).toHaveLength(0)
  })

  it.each([IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE])(
    'settles a %s job-log request without a failure', async code => {
      const reviews = useReviewTabsStore()
      const id = open()
      commands.getProviderJobLog.mockResolvedValueOnce({ status: 'error', error: { code, message: 'Job stopped' } })
      await reviews.openJobLog(id, 'check-a', 'job-a')
      const tasks = useBackgroundTasksStore()
      if (code === IPC_JOB_CANCELLED_ERROR_CODE) {
        expect(tasks.completed).toMatchObject([{ outcome: 'cancelled' }])
      } else expect(tasks.tasks).toHaveLength(0)
      expect(tasks.failures).toHaveLength(0)
      expect(useMessagesStore().items).toHaveLength(0)
    },
  )

  it('preserves section failures while a refresh fails again', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore()
    const id = open()
    const failedSections = review()
    failedSections.diagnostics = [{ kind: 'checks', message: 'Provider checks unavailable.' }, { kind: 'approvals', message: 'Provider approvals unavailable.' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failedSections })
    await reviews.load(id)
    commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: { code: 'transport', message: 'Second refresh failed' } })
    await reviews.load(id)

    expect(tasks.failures.some(failure => failure.kind === 'pr-checks'
      && failure.message === 'Provider checks unavailable.')).toBe(true)
    expect(tasks.failures.some(failure => failure.kind === 'pr-approvals'
      && failure.message === 'Provider approvals unavailable.')).toBe(true)
    expect(tasks.failures.some(failure => failure.kind === 'pr-load'
      && failure.message === 'Second refresh failed')).toBe(true)
  })

  it('publishes one message-centre retry action for a failed review load', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: { code: 'transport', message: 'Review unavailable' } })

    await reviews.load(id)

    expect(useMessagesStore().items.filter(item => item.text === 'Review unavailable')).toMatchObject([
      { action: { label: BACKGROUND_TASK_COPY.retry } },
    ])
    expect(useMessagesStore().items.filter(item => item.text === 'Review unavailable')).toHaveLength(1)
    expect(useToastStore().items.filter(item => item.message === 'Review unavailable')).toHaveLength(0)
    expect(useBackgroundTasksStore().failures.filter(failure => failure.message === 'Review unavailable')).toHaveLength(1)
  })

  it('retries a retained review load failure against the reopened tab', async () => {
    const reviews = useReviewTabsStore()
    const workspace = useWorkspaceStore()
    const firstId = open()
    commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Review unavailable',
    } })
    await reviews.load(firstId)
    const failure = useMessagesStore().items.find(item => item.text === 'Review unavailable')
    expect(failure?.action).toBeDefined()
    workspace.closeTab(firstId)
    expect(failure?.action?.disabled?.()).toBe(true)
    const reopenedId = open()
    expect(reopenedId).not.toBe(firstId)
    expect(failure?.action?.disabled?.()).toBe(false)
    const priorReads = commands.getProviderReview.mock.calls.length

    await useMessagesStore().act(failure!.id)
    await flushPromises()

    expect(commands.getProviderReview.mock.calls.length).toBe(priorReads + 1)
    expect(reviews.records[reopenedId]?.detail?.request.number).toBe(7)
    expect(useMessagesStore().items.filter(item => item.text === 'Review unavailable')).toHaveLength(0)
  })

  it('routes typed status diagnostics to the checks task', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    const detail = review()
    detail.diagnostics = [{ kind: 'statuses', message: 'Status service unavailable' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })

    await reviews.load(id)

    expect(useBackgroundTasksStore().failures).toContainEqual(expect.objectContaining({
      kind: 'pr-checks', message: 'Status service unavailable',
    }))
  })

  it('shows the GitLab metadata total from first paint while page progress streams separately', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore(), workspace = useWorkspaceStore()
    useProvidersStore().accounts = useProvidersStore().accounts.map(candidate => candidate.connectionId === account.connectionId
      ? { ...candidate, kind: 'gitLab' as const } : candidate)
    const id = open()
    const detail = review()
    detail.request.changedFiles = 37
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    await reviews.load(id)
    workspace.activateTab(id)
    const pending = deferred<unknown>()
    commands.loadProviderReviewPage.mockReturnValueOnce(pending.promise)
    const paging = reviews.autoPageFiles(id)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await Promise.resolve()

    expect(wrapper.text()).toContain(`Files changed${reviewFilesCountLabel(37, 1, true)}`)
    expect(tasks.tasks.find(task => task.kind === 'pr-files')?.progress).toEqual({ completed: 1, total: 37 })
    pending.resolve({ status: 'ok', data: { kind: 'files', page: { items: [changedFile('second.ts')], nextCursor: null } } })
    await paging
    wrapper.unmount()
  })

  it('keeps review actions enabled while a file page is pending', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    const id = open()
    await reviews.load(id)
    const pending = deferred<unknown>()
    commands.loadProviderReviewPage.mockReturnValueOnce(pending.promise)
    const paging = reviews.autoPageFiles(id)
    workspace.activateTab(id)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    await Promise.resolve()

    const reviewAction = wrapper.findAll('button').find(button => button.text().trim() === PROVIDER_COPY.review)
    expect(reviews.records[id]).toMatchObject({ busy: false, filesPaging: true })
    expect(reviewAction?.attributes('disabled')).toBeUndefined()
    pending.resolve({ status: 'ok', data: { kind: 'files', page: { items: [changedFile('second.ts')], nextCursor: null } } })
    await paging
    wrapper.unmount()
  })

  it('loads every remaining files page automatically after the first page renders', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    await reviews.load(id)
    expect(reviews.records[id].detail?.files.items).toHaveLength(1)
    const visiblePaths = computed(() => reviews.records[id].detail?.files.items.map(file => file.path) ?? [])
    expect(visiblePaths.value).toEqual(['first.ts'])
    commands.loadProviderReviewPage
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'files', page: { items: [changedFile('second.ts')], nextCursor: 'files-next-2' } } })
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'files', page: { items: [changedFile('third.ts')], nextCursor: 'files-next-3' } } })
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'files', page: { items: [changedFile('fourth.ts')], nextCursor: null } } })
    await reviews.autoPageFiles(id)
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(3)
    const items = reviews.records[id].detail?.files.items ?? []
    expect(items.length).toBeGreaterThanOrEqual(4)
    expect(items.map(item => item.path)).toEqual(['first.ts', 'second.ts', 'third.ts', 'fourth.ts'])
    expect(visiblePaths.value).toEqual(['first.ts', 'second.ts', 'third.ts', 'fourth.ts'])
    expect(reviews.records[id].detail?.files.nextCursor).toBeNull()
    expect(reviews.records[id].filesAutoPaging).toBe(false)
    expect(reviews.records[id].filesPageError).toBeNull()
  })

  it('requests large GitHub file windows concurrently and applies pages in order', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    const total = 301
    const first = review()
    first.request.changedFiles = total
    first.files.nextCursor = 'https://api.github.com/repositories/42/pulls/7/files?per_page=100&page=2'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: first })
    await reviews.load(id)
    const pending = Array.from({ length: 3 }, () => deferred<unknown>())
    commands.loadProviderReviewPage.mockImplementation((_repo, _number, _head, _section, cursor: string) => {
      const page = Number(new URL(cursor).searchParams.get('page'))
      const request = pending[page - 2]
      if (request === undefined) throw new Error(`Unexpected provider page ${page}`)
      return request.promise
    })
    const paging = reviews.autoPageFiles(id)
    await Promise.resolve()
    expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(3)
    for (const page of [4, 2, 3]) {
      const start = (page - 2) * 100
      const request = pending[page - 2]
      if (request === undefined) throw new Error(`Missing provider page ${page}`)
      request.resolve({ status: 'ok', data: { kind: 'files', page: {
        items: Array.from({ length: 100 }, (_, index) => changedFile(`file-${start + index}.ts`)),
        nextCursor: page === 4 ? null : `https://api.github.com/repositories/42/pulls/7/files?per_page=100&page=${page + 1}`,
      } } })
    }
    await paging
    expect(reviews.records[id].detail?.files.items).toHaveLength(total)
    expect(reviews.records[id].detail?.files.items[1]?.path).toBe('file-0.ts')
    expect(reviews.records[id].detail?.files.items[201]?.path).toBe('file-200.ts')
    expect(reviews.records[id].detail?.files.nextCursor).toBeNull()
  })

  it('cancels in-flight auto-paging when the tab reloads with a new generation', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    await reviews.load(id)
    const pending = deferred<unknown>()
    commands.loadProviderReviewPage.mockReturnValueOnce(pending.promise)
    const autoPaging = reviews.autoPageFiles(id)
    await Promise.resolve()
    expect(reviews.records[id].filesAutoPaging).toBe(true)
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: review() })
    const reload = reviews.load(id)
    pending.resolve({ status: 'ok', data: { kind: 'files', page: { items: [changedFile('stale.ts')], nextCursor: null } } })
    await Promise.all([autoPaging, reload])
    const items = reviews.records[id].detail?.files.items ?? []
    expect(items.length).toBeGreaterThanOrEqual(1)
    expect(items.map(item => item.path)).toEqual(['first.ts'])
    expect(reviews.records[id].filesAutoPaging).toBe(false)
  })

  it('ends a superseded file paging task while its page request is still pending', async () => {
    const reviews = useReviewTabsStore()
    const tasks = useBackgroundTasksStore()
    const id = open()
    await reviews.load(id)
    const pending = deferred<unknown>()
    commands.loadProviderReviewPage.mockReturnValueOnce(pending.promise)
    void reviews.autoPageFiles(id)
    const oldTask = tasks.tasks.find(task => task.kind === 'pr-files')
    expect(oldTask).toBeDefined()
    expect(reviews.records[id].filesAutoPaging).toBe(true)
    await reviews.load(id)
    expect(tasks.tasks.some(task => task.id === oldTask?.id)).toBe(false)
    expect(reviews.records[id].filesAutoPaging).toBe(false)
    expect(reviews.records[id].filesTaskId).toBeNull()
  })

  it('reports file page progress against the provider total and settles on completion', async () => {
    const reviews = useReviewTabsStore()
    const tasks = useBackgroundTasksStore()
    const id = open()
    const detail = review()
    detail.request.baseOid = 'b'.repeat(40)
    detail.request.changedFiles = 3145
    detail.files.items = Array.from({ length: 3000 }, (_, index) => ({ ...changedFile(`provider-${index}.ts`), patch: `provider-patch-${index}` }))
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    await reviews.load(id)
    expect(reviews.records[id]?.detail?.files.items).toHaveLength(3000)
    expect(isReactive(reviews.records[id]?.detail?.files.items)).toBe(false)
    const visibleCount = computed(() => reviews.records[id]?.detail?.files.items.length ?? 0)
    expect(visibleCount.value).toBe(3000)
    const pending = deferred<unknown>()
    commands.loadProviderReviewPage.mockReturnValueOnce(pending.promise)
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: Array.from({ length: 3145 }, (_, index) => ({
      oldPath: null, newPath: index < 3000 ? `provider-${index}.ts` : `local-${index}.ts`, status: 'added',
    })) })

    const paging = reviews.autoPageFiles(id)
    await Promise.resolve()
    const task = tasks.tasks.find(candidate => candidate.kind === 'pr-files')
    expect(task?.progress).toEqual({ completed: 3000, total: 3145 })
    pending.resolve({ status: 'ok', data: { kind: 'files', page: { items: [], nextCursor: null } } })
    await paging

    expect(commands.listDiffFiles).toHaveBeenCalledWith('/repo', {
      kind: 'treeToTree', oldSha: detail.request.baseOid, newSha: detail.request.headOid,
    }, null)
    expect(commands.resolveMergeBase).toHaveBeenCalledWith('/repo', detail.request.baseOid, detail.request.headOid)
    expect(reviews.records[id]?.detail?.files.items).toHaveLength(3145)
    expect(visibleCount.value).toBe(3145)
    expect(isReactive(reviews.records[id]?.detail?.files.items)).toBe(false)
    expect(reviews.records[id]?.detail?.files.items.slice(0, 3000).every(file => file.patch?.startsWith('provider-patch-'))).toBe(true)
    expect(reviews.records[id]?.detail?.files.items.slice(3000).every(file => file.patch === null)).toBe(true)
    expect(reviews.records[id]?.linkedRepositoryPath).toBe('/repo')
    expect(reviews.records[id]?.linkedMergeBaseOid).toBe(detail.request.baseOid)
    expect(reviews.records[id]?.filesTruncated).toBe(0)
    expect(tasks.tasks.some(candidate => candidate.id === task?.id)).toBe(false)
    expect(tasks.failures).toHaveLength(0)
  })

  it('fails the footer file task when the first file page diagnostic accompanies a known nonzero total', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore()
    const id = open()
    const detail = review()
    detail.request.changedFiles = 3145
    detail.files.items = []
    detail.files.nextCursor = null
    detail.diagnostics = [{ kind: 'files', message: 'Provider file listing failed.' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })

    await reviews.load(id)

    expect(tasks.failures).toContainEqual(expect.objectContaining({ kind: 'pr-files', message: 'Provider file listing failed.' }))
    expect(tasks.failures.find(failure => failure.kind === 'pr-files')?.retry).not.toBeNull()
    expect(reviews.records[id]?.detail?.request.changedFiles).toBe(3145)
    expect(reviews.records[id]?.filesPageError).toBe('Provider file listing failed.')
    expect(commands.loadProviderReviewPage).not.toHaveBeenCalled()
    expect(useToastStore().items.some(toast => toast.details === 'Provider file listing failed.')).toBe(true)
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [getActivePinia()!] } })
    expect(wrapper.text()).not.toContain('No changed files.')
    expect(wrapper.text()).not.toContain('Provider file listing failed.')
    wrapper.unmount()
  })

  it('fails and retries the footer file task when the first page diagnostic has an unknown total', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore()
    const id = open()
    const detail = review()
    detail.request.changedFiles = null
    detail.files.items = []
    detail.files.nextCursor = null
    detail.diagnostics = [{ kind: 'files', message: 'GitLab could not list merge request changes.' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })

    await reviews.load(id)

    const failure = tasks.failures.find(candidate => candidate.kind === 'pr-files')
    expect(failure?.message).toBe('GitLab could not list merge request changes.')
    expect(failure?.retry).not.toBeNull()
    expect(reviews.records[id]?.detail?.diagnostics).toEqual([])
    expect(reviews.records[id]?.filesPageError).toBe('GitLab could not list merge request changes.')
  })

  it('keeps the file-list failure through another failed retry and clears it after recovery', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore()
    const messages = useMessagesStore(), toasts = useToastStore()
    const id = open()
    const failed = review()
    failed.files = { items: [], nextCursor: null }
    failed.diagnostics = [{ kind: 'files', message: 'File list unavailable' }]
    const repeated = review()
    repeated.files = { items: [], nextCursor: null }
    repeated.diagnostics = [{ kind: 'files', message: 'File list still unavailable' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failed })
      .mockResolvedValueOnce({ status: 'ok', data: repeated })
      .mockResolvedValueOnce({ status: 'ok', data: review() })

    await reviews.load(id)

    const fileMessages = () => messages.items.filter(item => item.key.startsWith('provider-review-files:'))
    expect(fileMessages()).toHaveLength(1)
    const firstMessage = fileMessages()[0]!
    const firstToast = toasts.items.find(item => item.key === firstMessage.key)
    if (firstToast === undefined) throw new Error('File-list retry missing')
    await toasts.act(firstToast.id)

    expect(fileMessages()).toMatchObject([{ id: firstMessage.id, detail: 'File list still unavailable' }])
    expect(tasks.failures.filter(failure => failure.kind === 'pr-files')).toHaveLength(1)
    expect(reviews.records[id]?.filesPageError).toBe('File list still unavailable')

    const retryToast = toasts.items.find(item => item.key === firstMessage.key)
    if (retryToast === undefined) throw new Error('File-list retry disappeared')
    await toasts.act(retryToast.id)

    expect(fileMessages()).toHaveLength(0)
    expect(tasks.failures.filter(failure => failure.kind === 'pr-files')).toHaveLength(0)
    expect(reviews.records[id]?.filesPageError).toBeNull()
  })

  it('retries a retained file-list failure through the reopened review', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore()
    const messages = useMessagesStore(), workspace = useWorkspaceStore()
    const firstId = open()
    const failed = review()
    failed.files = { items: [], nextCursor: null }
    failed.diagnostics = [{ kind: 'files', message: 'File list unavailable' }]
    const repeated = review()
    repeated.files = { items: [], nextCursor: null }
    repeated.diagnostics = [{ kind: 'files', message: 'File list still unavailable' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failed })
      .mockResolvedValueOnce({ status: 'ok', data: repeated })
      .mockResolvedValueOnce({ status: 'ok', data: review() })

    await reviews.load(firstId)

    const fileMessages = () => messages.items.filter(item => item.key.startsWith('provider-review-files:'))
    const firstMessage = fileMessages()[0]
    const firstFailure = tasks.failures.find(failure => failure.kind === 'pr-files')
    expect(fileMessages()).toHaveLength(1)
    expect(tasks.failures.filter(failure => failure.kind === 'pr-files')).toHaveLength(1)
    if (firstMessage === undefined || firstFailure === undefined || firstFailure.retry === null) {
      throw new Error('File-list retry missing')
    }
    workspace.closeTab(firstId)
    expect(firstMessage.action?.disabled?.()).toBe(true)
    expect(firstFailure.retry.available()).toBe(false)
    const reopenedId = open()
    expect(reopenedId).not.toBe(firstId)
    expect(firstMessage.action?.disabled?.()).toBe(false)
    expect(firstFailure.retry.available()).toBe(true)
    const priorReads = commands.getProviderReview.mock.calls.length

    tasks.retry(firstFailure.id)
    await flushPromises()

    expect(commands.getProviderReview.mock.calls.length).toBe(priorReads + 1)
    expect(fileMessages()).toMatchObject([{ id: firstMessage.id, detail: 'File list still unavailable' }])
    expect(tasks.failures.filter(failure => failure.kind === 'pr-files')).toHaveLength(1)
    expect(reviews.records[reopenedId]?.filesPageError).toBe('File list still unavailable')

    await messages.act(firstMessage.id)
    await flushPromises()

    expect(commands.getProviderReview.mock.calls.length).toBe(priorReads + 2)
    expect(fileMessages()).toHaveLength(0)
    expect(tasks.failures.filter(failure => failure.kind === 'pr-files')).toHaveLength(0)
    expect(reviews.records[reopenedId]?.filesPageError).toBeNull()
  })

  it.each([
    ['comments', 'pr-comments'], ['checks', 'pr-checks'], ['statuses', 'pr-checks'], ['approvals', 'pr-approvals'],
  ] as const)('retries retained %s diagnostics through the reopened review', async (diagnosticKind, taskKind) => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore()
    const messages = useMessagesStore(), workspace = useWorkspaceStore()
    const firstId = open()
    const failed = review()
    failed.diagnostics = [{ kind: diagnosticKind, message: 'Provider section unavailable' }]
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: failed })
      .mockResolvedValueOnce({ status: 'ok', data: review() })

    await reviews.load(firstId)

    const firstMessage = messages.items.find(item => item.text === 'Provider section unavailable')
    const firstFailure = tasks.failures.find(failure => failure.kind === taskKind)
    expect(messages.items.filter(item => item.text === 'Provider section unavailable')).toHaveLength(1)
    expect(tasks.failures.filter(failure => failure.kind === taskKind)).toHaveLength(1)
    if (firstMessage === undefined || firstFailure === undefined || firstFailure.retry === null) {
      throw new Error('Review diagnostic retry missing')
    }
    workspace.closeTab(firstId)
    expect(firstMessage.action?.disabled?.()).toBe(true)
    expect(firstFailure.retry.available()).toBe(false)
    const reopenedId = open()
    expect(reopenedId).not.toBe(firstId)
    expect(firstMessage.action?.disabled?.()).toBe(false)
    expect(firstFailure.retry.available()).toBe(true)
    const priorReads = commands.getProviderReview.mock.calls.length

    await messages.act(firstMessage.id)
    await flushPromises()

    expect(commands.getProviderReview.mock.calls.length).toBe(priorReads + 1)
    expect(reviews.records[reopenedId]?.detail?.request.number).toBe(7)
    expect(messages.items.filter(item => item.text === 'Provider section unavailable')).toHaveLength(0)
    expect(tasks.failures.filter(failure => failure.kind === taskKind)).toHaveLength(0)
  })

  it('clears a cached local merge base when a PR is retargeted without changing its head', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    const original = review()
    original.request.baseOid = 'b'.repeat(40)
    original.request.changedFiles = 1
    original.files.nextCursor = null
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: original })
    await reviews.load(id)
    reviews.records[id]!.linkedRepositoryPath = '/repo'
    reviews.records[id]!.linkedMergeBaseOid = 'c'.repeat(40)
    reviews.records[id]!.linkedMergeBaseKey = JSON.stringify(['main', original.request.baseOid, HEAD])

    const retargeted = review()
    retargeted.request.baseOid = 'd'.repeat(40)
    retargeted.request.targetBranch = 'release'
    retargeted.request.changedFiles = 1
    retargeted.files.nextCursor = null
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: retargeted })
    await reviews.load(id)

    expect(reviews.records[id]?.detail?.request.headOid).toBe(original.request.headOid)
    expect(reviews.records[id]).toMatchObject({ linkedRepositoryPath: null, linkedMergeBaseOid: null, linkedMergeBaseKey: null })
  })

  it('rejects same-count local recovery when the local path set differs from provider metadata', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore()
    const id = open()
    const detail = review()
    detail.request.baseOid = 'b'.repeat(40)
    detail.request.changedFiles = 2
    detail.files.items = [changedFile('provider-a.ts')]
    detail.files.nextCursor = 'files-next'
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    commands.resolveMergeBase.mockResolvedValueOnce({ status: 'ok', data: 'a'.repeat(40) })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'files', page: { items: [], nextCursor: null } } })
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [
      { oldPath: null, newPath: 'different-a.ts', status: 'added' },
      { oldPath: null, newPath: 'different-b.ts', status: 'added' },
    ] })

    await reviews.load(id)
    await reviews.autoPageFiles(id)

    expect(reviews.records[id]?.detail?.files.items.map(file => file.path)).toEqual(['provider-a.ts'])
    expect(commands.listDiffFiles).toHaveBeenCalledWith('/repo', {
      kind: 'treeToTree', oldSha: 'a'.repeat(40), newSha: detail.request.headOid,
    }, null)
    expect(reviews.records[id]?.filesTruncated).toBe(1)
    expect(tasks.failures.length).toBeGreaterThan(0)
    expect(tasks.failures.some(failure => failure.kind === 'pr-files')).toBe(true)
    const messages = useMessagesStore().items
    expect(commands.listDiffFiles.mock.calls.length).toBeGreaterThan(0)
    expect(messages.length).toBeGreaterThan(0)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.count).toBe(1)
  })

  it('publishes one failure when the linked repository cannot recover the provider limit', async () => {
    const reviews = useReviewTabsStore()
    const tasks = useBackgroundTasksStore()
    const id = open()
    const detail = review()
    detail.request.baseOid = 'b'.repeat(40)
    detail.request.changedFiles = 3145
    detail.files.items = Array.from({ length: 3000 }, (_, index) => changedFile(`provider-${index}.ts`))
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: {
      kind: 'files', page: { items: [], nextCursor: null },
    } })
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: { code: 'not_found', message: 'No local clone' } })

    await reviews.load(id)
    await reviews.autoPageFiles(id)

    expect(reviews.records[id]?.filesTruncated).toBe(145)
    expect(tasks.failures.length).toBeGreaterThan(0)
    expect(tasks.failures.some(task => task.kind === 'pr-files')).toBe(true)
    const messages = useMessagesStore().items
    expect(commands.resolveReviewTabRepository.mock.calls.length).toBeGreaterThan(0)
    expect(messages.length).toBeGreaterThan(0)
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ text: 'No local clone', count: 1 })
  })

  it('keeps linked-file cancellations pending and retries a real failure after reopening', async () => {
    const reviews = useReviewTabsStore()
    const workspace = useWorkspaceStore()
    const messages = useMessagesStore()
    const id = open()
    const detail = review()
    detail.request.baseOid = 'b'.repeat(40)
    detail.request.changedFiles = 2
    detail.files.nextCursor = null
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    await reviews.load(id)
    const initialRepositoryReads = commands.resolveReviewTabRepository.mock.calls.length
    expect(initialRepositoryReads).toBe(1)
    const record = reviews.records[id]
    if (record?.detail === null || record?.detail === undefined) throw new Error('Review detail fixture missing')

    for (const code of [IPC_JOB_CANCELLED_ERROR_CODE, CREDENTIAL_STORE_PENDING_CODE]) {
      commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: { code, message: 'Waiting' } })
      expect(await reviews.loadFilesFromLinkedRepository(id, record, record.generation))
        .toEqual({ recovered: false, published: false, interrupted: true })
      expect(messages.items).toHaveLength(0)
      commands.resolveReviewTabRepository.mockRejectedValueOnce({ code, message: 'Waiting' })
      expect(await reviews.loadFilesFromLinkedRepository(id, record, record.generation))
        .toEqual({ recovered: false, published: false, interrupted: true })
      expect(messages.items).toHaveLength(0)
    }
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: CREDENTIAL_STORE_PENDING_CODE, message: 'Waiting',
    } })
    await reviews.autoPageFiles(id)
    expect(messages.items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Local lookup failed',
    } })
    expect(await reviews.loadFilesFromLinkedRepository(id, record, record.generation))
      .toEqual({ recovered: false, published: true })
    const failed = messages.items.find(item => item.text === 'Local lookup failed')
    expect(failed?.action?.label).toBe(BACKGROUND_TASK_COPY.retry)

    workspace.closeTab(id)
    const beforeReopenRepositoryReads = commands.resolveReviewTabRepository.mock.calls.length
    const reopenedId = open()
    const reopened = review()
    reopened.request.baseOid = detail.request.baseOid
    reopened.request.changedFiles = 2
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: reopened })
    await reviews.load(reopenedId)
    const reopenedRepositoryReads = commands.resolveReviewTabRepository.mock.calls.length - beforeReopenRepositoryReads
    expect(reopenedRepositoryReads).toBe(1)
    expect(messages.items.find(item => item.id === failed?.id)?.action?.disabled?.()).toBe(false)
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [
      { oldPath: 'first.ts', newPath: 'first.ts', status: 'modified' },
      { oldPath: null, newPath: 'second.ts', status: 'added' },
    ] })
    await messages.act(failed!.id)
    expect(commands.resolveReviewTabRepository.mock.calls.length - initialRepositoryReads - reopenedRepositoryReads).toBe(7)
    expect(messages.items.find(item => item.id === failed?.id)).toBeUndefined()
    expect(reviews.records[reopenedId]?.detail?.files.items).toHaveLength(2)
  })

  it.each(['base', 'head'] as const)('retires linked-file failures when the %s revision changes', async revision => {
    const reviews = useReviewTabsStore(), messages = useMessagesStore(), tasks = useBackgroundTasksStore()
    const id = open()
    const original = review()
    original.request.baseOid = 'b'.repeat(40)
    original.request.changedFiles = 2
    original.files.nextCursor = null
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: original })
    await reviews.load(id)
    const record = reviews.records[id]
    if (record?.detail === null || record?.detail === undefined) throw new Error('Review detail fixture missing')
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Old revision failed',
    } })
    await reviews.autoPageFiles(id)
    const oldFailure = messages.items.find(item => item.text === 'Old revision failed')
    const oldJob = tasks.failures.find(item => item.kind === 'pr-files')
    expect(oldFailure).toBeDefined()
    expect(oldJob).toBeDefined()

    const revised = review(7, revision === 'head' ? 'c'.repeat(40) : HEAD)
    revised.request.baseOid = revision === 'base' ? 'd'.repeat(40) : original.request.baseOid
    revised.request.changedFiles = 2
    revised.files.nextCursor = null
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: revised })
    await reviews.load(id)
    expect(messages.items.some(item => item.id === oldFailure?.id)).toBe(false)
    expect(tasks.failures.some(item => item.id === oldJob?.id)).toBe(false)
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'New revision failed',
    } })
    await reviews.autoPageFiles(id)
    expect(messages.items.filter(item => item.text.includes('revision failed'))).toHaveLength(1)
    expect(tasks.failures.filter(item => item.kind === 'pr-files')).toHaveLength(1)
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [
      { oldPath: 'first.ts', newPath: 'first.ts', status: 'modified' },
      { oldPath: null, newPath: 'second.ts', status: 'added' },
    ] })
    await reviews.loadFilesFromLinkedRepository(id, record, record.generation)
    expect(messages.items.some(item => item.id === oldFailure?.id)).toBe(false)
    expect(messages.items.some(item => item.text === 'New revision failed')).toBe(false)
    expect(tasks.failures.some(item => item.id === oldJob?.id)).toBe(false)
    expect(tasks.failures.filter(item => item.kind === 'pr-files')).toHaveLength(0)
  })

  it('clears the linked-file Background job failure after its message retry succeeds', async () => {
    const reviews = useReviewTabsStore(), tasks = useBackgroundTasksStore(), messages = useMessagesStore()
    const id = open()
    const detail = review()
    detail.request.baseOid = 'b'.repeat(40)
    detail.request.changedFiles = 2
    detail.files.nextCursor = null
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: detail })
    await reviews.load(id)
    commands.resolveReviewTabRepository.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Local lookup failed',
    } })
    await reviews.autoPageFiles(id)
    const failure = tasks.failures.find(item => item.kind === 'pr-files')
    const message = messages.items.find(item => item.text === 'Local lookup failed')
    expect(failure).toBeDefined()
    expect(message).toBeDefined()
    commands.listDiffFiles.mockResolvedValueOnce({ status: 'ok', data: [
      { oldPath: 'first.ts', newPath: 'first.ts', status: 'modified' },
      { oldPath: null, newPath: 'second.ts', status: 'added' },
    ] })

    await messages.act(message!.id)

    expect(reviews.records[id]?.detail?.files.items).toHaveLength(2)
    expect(messages.items.some(item => item.id === message?.id)).toBe(false)
    expect(tasks.failures.some(item => item.id === failure?.id)).toBe(false)
  })

  it('does not publish a rejected superseded linked-file job', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    await reviews.load(id)
    const record = reviews.records[id]
    if (record?.detail === null || record?.detail === undefined) throw new Error('Review detail fixture missing')
    record.detail.request.baseOid = 'b'.repeat(40)
    record.detail.request.changedFiles = 2
    commands.listDiffFiles.mockRejectedValueOnce({ code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'Older local diff was superseded' })

    const recovery = await reviews.loadFilesFromLinkedRepository(id, record, record.generation)

    expect(commands.listDiffFiles).toHaveBeenCalledOnce()
    expect(recovery).toEqual({ recovered: false, published: false, interrupted: true })
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })

  it('preserves cached detail and provides a retry toast when a refresh fails', async () => {
    const reviews = useReviewTabsStore()
    const tasks = useBackgroundTasksStore()
    const id = open()
    const cached = review()
    cached.files.nextCursor = null
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: cached })
    await reviews.load(id)
    commands.getProviderReview.mockResolvedValueOnce({
      status: 'error', error: { code: 'provider', message: 'Provider unavailable' },
    })

    await reviews.load(id)

    expect(toRaw(reviews.records[id]?.detail)).toBe(cached)
    expect(reviews.records[id]?.error).toBeNull()
    const toast = useToastStore().items.find(item => item.message === 'Could not refresh this pull request.')
    expect(toast?.action?.label).toBe(REVIEW_TAB_COPY.retry)
    expect(tasks.failures.some(task => task.kind === 'pr-load')).toBe(true)
  })
  it.each(['returned', 'thrown'] as const)(
    'keeps a suppressed cached refresh %s failure after unrelated message changes', async outcome => {
      const reviews = useReviewTabsStore()
      const tasks = useBackgroundTasksStore()
      const messages = useMessagesStore()
      const id = open()
      await reviews.load(id)
      const failureText = 'Suppressed refresh failed'
      if (outcome === 'returned') {
        commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: {
          code: 'transport', message: failureText,
        } })
      } else commands.getProviderReview.mockRejectedValueOnce(new Error(failureText))

      expect(await reviews.load(id, undefined, { suppressFailureMessage: true })).toBe(false)

      const failures = tasks.failures.filter(task => task.kind === 'pr-load' && task.message === failureText)
      expect(failures).toHaveLength(1)
      expect(failures[0]?.messageKey).toBeNull()
      expect(messages.items.filter(item => item.key.startsWith('provider-review-refresh:'))).toHaveLength(0)
      messages.add({ key: 'unrelated-review-notice', severity: 'info',
        source: PROVIDER_COPY.operationFailedTitle, text: 'Unrelated notice' })
      expect(tasks.failures.some(task => task.id === failures[0]?.id)).toBe(true)
    }
  )
  it('retains a cached review failure when its retry fails again', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    await reviews.load(id)
    commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'First refresh failed',
    } }).mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Second refresh failed',
    } })
    await reviews.load(id)
    const toasts = useToastStore()
    const messages = useMessagesStore()
    const toast = toasts.items.find(item => item.key.startsWith('provider-review-refresh:'))
    const failure = messages.items.find(item => item.key.startsWith('provider-review-refresh:'))
    expect(toast).toBeDefined()
    expect(failure).toBeDefined()
    expect(useBackgroundTasksStore().failures.some(task => task.kind === 'pr-load'
      && task.messageKey === failure?.key)).toBe(true)

    await toasts.act(toast!.id)

    expect(commands.getProviderReview).toHaveBeenCalledTimes(3)
    expect(messages.items.filter(item => item.id === failure!.id)).toMatchObject([
      { text: REVIEW_TAB_COPY.refreshFailed, detail: 'Second refresh failed', count: 2 },
    ])
    expect(toasts.items.filter(item => item.key === toast!.key)).toHaveLength(1)
    expect(useBackgroundTasksStore().failures.some(task => task.kind === 'pr-load'
      && task.messageKey === failure?.key)).toBe(true)

    commands.syncPullRequests.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Second refresh failed',
    } }).mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Sync retry failed',
    } })
    expect(await reviews.sync(id)).toBe(false)
    const refreshFailures = messages.items.filter(item => item.ownerKey === failure?.ownerKey)
    expect(refreshFailures).toHaveLength(2)
    expect(refreshFailures.map(item => item.count)).toEqual([2, 1])
    expect(refreshFailures[0]?.action?.identity).not.toBe(refreshFailures[1]?.action?.identity)
    const loadRecovery = refreshFailures[0]?.action?.run
    const syncRecovery = refreshFailures[1]?.action?.run
    expect(loadRecovery).toBeDefined()
    expect(syncRecovery).toBeDefined()
    await syncRecovery?.()
    expect(commands.syncPullRequests).toHaveBeenCalledTimes(2)
    expect(commands.getProviderReview).toHaveBeenCalledTimes(3)
    await loadRecovery?.()
    expect(commands.getProviderReview).toHaveBeenCalledTimes(4)
  })
  it('retries a cached review failure against the reopened tab', async () => {
    const reviews = useReviewTabsStore()
    const workspace = useWorkspaceStore()
    const firstId = open()
    await reviews.load(firstId)
    commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: {
      code: 'transport', message: 'Refresh failed',
    } })
    await reviews.load(firstId)
    const toast = useToastStore().items.find(item => item.key.startsWith('provider-review-refresh:'))
    expect(toast?.action).toBeDefined()
    expect(useBackgroundTasksStore().failures.some(task => task.kind === 'pr-load'
      && task.messageKey === toast?.key)).toBe(true)
    workspace.closeTab(firstId)
    expect(toast?.action?.disabled?.()).toBe(true)
    const reopenedId = open()
    expect(reopenedId).not.toBe(firstId)
    expect(toast?.action?.disabled?.()).toBe(false)
    const priorReads = commands.getProviderReview.mock.calls.length

    await useToastStore().act(toast!.id)

    expect(commands.getProviderReview.mock.calls.length).toBe(priorReads + 1)
    expect(reviews.records[reopenedId]?.detail?.request.number).toBe(7)
    expect(useMessagesStore().items.filter(item => item.key === toast?.key)).toHaveLength(0)
    expect(useBackgroundTasksStore().failures.some(task => task.kind === 'pr-load'
      && task.messageKey === toast?.key)).toBe(false)
  })
  it('holds cached refresh retries and scheduled loads through provider cool-off', async () => {
    vi.useFakeTimers()
    try {
      const reviews = useReviewTabsStore()
      const id = open()
      await reviews.load(id)
      const retrySeconds = 15
      commands.getProviderReview.mockResolvedValueOnce({ status: 'error', error: { code: 'provider',
        message: `provider rate limit is in cool-off; retry in ${retrySeconds} seconds` } })
      await reviews.load(id)
      const retryAt = reviews.records[id]?.unavailable?.kind === 'rateLimited' ? reviews.records[id]?.unavailable.retryAt : null
      expect(retryAt).not.toBeNull()
      const toast = useToastStore().items.find(item => item.key.startsWith('provider-review-refresh:'))
      expect(toast?.action?.disabled?.()).toBe(true)
      const task = useBackgroundTasksStore().failures.find(item => item.kind === 'pr-load')
      expect(task?.retry?.available()).toBe(false)
      await reviews.load(id)
      expect(commands.getProviderReview).toHaveBeenCalledTimes(2)
      await vi.advanceTimersByTimeAsync(retrySeconds * 1000)
      expect(toast?.action?.disabled?.()).toBe(false)
      await reviews.load(id)
      expect(commands.getProviderReview).toHaveBeenCalledTimes(3)
    } finally { vi.useRealTimers() }
  })

  it('starts a fresh paging run when refresh finishes before the old file page', async () => {
    const reviews = useReviewTabsStore(), workspace = useWorkspaceStore()
    const id = open()
    await reviews.load(id)
    const oldPage = deferred<unknown>()
    const newPage = deferred<unknown>()
    commands.loadProviderReviewPage.mockReturnValueOnce(oldPage.promise).mockReturnValueOnce(newPage.promise)
    const stalePaging = reviews.autoPageFiles(id)
    expect(reviews.records[id].filesAutoPaging).toBe(true)
    const pinia = getActivePinia()
    if (!pinia) throw new Error('Pinia fixture missing')
    workspace.activateTab(id)
    const wrapper = mount(GcReviewWorkspaceView, { global: { plugins: [pinia] } })
    commands.getProviderReview.mockResolvedValueOnce({ status: 'ok', data: review() })
    await reviews.load(id)
    await vi.waitFor(() => expect(commands.loadProviderReviewPage).toHaveBeenCalledTimes(2))
    expect(reviews.records[id].filesAutoPaging).toBe(true)
    oldPage.resolve({ status: 'ok', data: { kind: 'files', page: { items: [changedFile('stale.ts')], nextCursor: null } } })
    await stalePaging
    expect(reviews.records[id].filesAutoPaging).toBe(true)
    newPage.resolve({ status: 'ok', data: { kind: 'files', page: { items: [changedFile('fresh.ts')], nextCursor: null } } })
    await vi.waitFor(() => expect(reviews.records[id].filesAutoPaging).toBe(false))
    expect(reviews.records[id].detail?.files.items.map(file => file.path)).toEqual(['first.ts', 'fresh.ts'])
    expect(reviews.records[id].detail?.files.nextCursor).toBeNull()
    wrapper.unmount()
  })

  it('stops on the first page error, keeps already-loaded files usable, and recovers via retry', async () => {
    const reviews = useReviewTabsStore()
    const id = open()
    await reviews.load(id)
    commands.loadProviderReviewPage
      .mockResolvedValueOnce({ status: 'ok', data: { kind: 'files', page: { items: [changedFile('second.ts')], nextCursor: 'files-next-2' } } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'provider', message: 'The provider timed out.' } })
    await reviews.autoPageFiles(id)
    const loaded = reviews.records[id].detail?.files.items ?? []
    expect(loaded.length).toBeGreaterThanOrEqual(2)
    expect(loaded.map(item => item.path)).toEqual(['first.ts', 'second.ts'])
    expect(reviews.records[id].filesPageError).toBe('The provider timed out.')
    expect(reviews.records[id].filesAutoPaging).toBe(false)
    expect(reviews.records[id].error).toBeNull()
    expect(useBackgroundTasksStore().failures.some(failure => failure.kind === 'pr-files')).toBe(true)
    commands.loadProviderReviewPage.mockResolvedValueOnce({ status: 'ok', data: { kind: 'files', page: { items: [changedFile('third.ts')], nextCursor: null } } })
    reviews.retryFilesAutoPage(id)
    await flushPromises()
    expect(reviews.records[id].filesPageError).toBeNull()
    const retried = reviews.records[id].detail?.files.items ?? []
    expect(retried.length).toBeGreaterThanOrEqual(3)
    expect(retried.map(item => item.path)).toEqual(['first.ts', 'second.ts', 'third.ts'])
  })
})
