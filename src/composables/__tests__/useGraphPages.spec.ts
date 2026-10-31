import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { clearGraphSeedFilters, seedGraphFilter } from '@/composables/graphSeedFilter'
import { clearGraphPins, seedGraphPin } from '@/composables/graphPin'
import { isGraphPage, isGraphRefsPage, useGraphPages } from '@/composables/useGraphPages'
import { graphDisplayRows, graphFilterDisplayRows } from '@/composables/useGraphDisplayRows'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { GRAPH_PAGES } from '@/constants/graphPages'
import { CREDENTIAL_STORE_PENDING_CODE } from '@/constants/credentialStore'
import { IPC_GRAPH_CURSOR_ERROR_CODE, IPC_JOB_CANCELLED_ERROR_CODE, IPC_JOB_SUPERSEDED_ERROR_CODE } from '@/constants/ipcContract'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { TRANSIENT_ERROR_CODE } from '@/utils/transientErrors'
import { DEFAULT_PERFORMANCE_SETTINGS } from '@/constants/performance'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useMessagesStore } from '@/stores/messages'
import { useToastStore } from '@/stores/toasts'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useWorkspaceStore } from '@/stores/workspace'
import type { CommitNode, GraphPage } from '@/types/generated/bindings'

const { getCommitGraphPage, getCommitGraphRefsPage, cancelJob, issueJobSequence, getJobProgress } = vi.hoisted(() => ({ getCommitGraphPage: vi.fn(), getCommitGraphRefsPage: vi.fn(), cancelJob: vi.fn(), issueJobSequence: vi.fn(), getJobProgress: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getCommitGraphPage, getCommitGraphRefsPage, cancelJob, issueJobSequence, getJobProgress } }))
const REMOTE_REPO_PATH = 'remote://16-1234567890abcdef-fedcba0987654321/abcdef1234567890'
const scopes: ReturnType<typeof effectScope>[] = []
function node(index: number): CommitNode {
  const signature = { name: 'Reviewer', email: 'reviewer@example.test', timestamp: 100, offsetMinutes: 0 }
  return { sha: index.toString(16).padStart(40, '0'), parents: [], author: signature, committer: signature, summary: `Commit ${index}`, body: null }
}
function page(nodes: CommitNode[], position: string | null, snapshotId = 'snapshot-a'): GraphPage {
  return { snapshotId, refs: [], nodes, layout: nodes.map((node, row) => ({ sha: node.sha, row, lane: 0, edges: [] })), openingRails: [], nextCursor: position === null ? null : { snapshotId, position }, hasMore: position !== null, truncation: null }
}
function respond(value: GraphPage) { return { status: 'ok', data: value } }
function setup(nodes: CommitNode[] = [], repoPath = '/repo') {
  const repository = useRepositoryStore()
  repository.$patch({ repoPath, loadState: 'ready', commitGraph: nodes })
  const scope = effectScope(); scopes.push(scope)
  const pages = scope.run(useGraphPages)!
  return { repository, pages }
}
beforeEach(() => { setActivePinia(createPinia()); clearGraphSeedFilters(); clearGraphPins(); vi.resetAllMocks(); getCommitGraphRefsPage.mockImplementation(async (_path, request) => ({ status: 'ok', data: { snapshotId: request.snapshotId, refs: [], totalRefs: 0, nextOffset: null } })); cancelJob.mockResolvedValue({ status: 'ok', data: {} }); getJobProgress.mockImplementation(async job => ({ status: 'ok', data: { job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null } })); let sequence = 0; issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence })) })
afterEach(() => { for (const scope of scopes.splice(0)) scope.stop(); vi.useRealTimers() })

describe('history snapshot paging', () => {
  it('drops a superseded history page without a message', async () => {
    const { pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: {
      code: IPC_JOB_SUPERSEDED_ERROR_CODE, message: 'superseded history request',
    } })
    expect(await pages.loadMore()).toBe(false)
    expect(getCommitGraphPage).toHaveBeenCalledOnce()
    expect(pages.error.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it.each([
    ['cancelled', IPC_JOB_CANCELLED_ERROR_CODE],
    ['credential pending', CREDENTIAL_STORE_PENDING_CODE],
  ] as const)('drops a %s history page without a message', async (_state, code) => {
    const { pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: {
      code, message: 'History read interrupted',
    } })
    expect(await pages.loadMore()).toBe(false)
    expect(getCommitGraphPage).toHaveBeenCalledOnce()
    expect(pages.error.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })

  it.each([
    ['graph', 'rejection', IPC_JOB_CANCELLED_ERROR_CODE],
    ['graph', 'rejection', CREDENTIAL_STORE_PENDING_CODE],
    ['refs', 'result', IPC_JOB_CANCELLED_ERROR_CODE],
    ['refs', 'result', CREDENTIAL_STORE_PENDING_CODE],
    ['refs', 'rejection', IPC_JOB_CANCELLED_ERROR_CODE],
    ['refs', 'rejection', CREDENTIAL_STORE_PENDING_CODE],
  ] as const)('drops an interrupted %s %s with code %s', async (source, delivery, code) => {
    const { pages } = setup()
    const failure = { code, message: 'History read interrupted' }
    if (source === 'graph') getCommitGraphPage.mockRejectedValueOnce(failure)
    else {
      getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], null)))
      if (delivery === 'result') getCommitGraphRefsPage.mockResolvedValueOnce({ status: 'error', error: failure })
      else getCommitGraphRefsPage.mockRejectedValueOnce(failure)
    }
    expect(await pages.loadMore()).toBe(false)
    expect(pages.error.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })

  it.each([
    ['result', IPC_JOB_CANCELLED_ERROR_CODE],
    ['result', CREDENTIAL_STORE_PENDING_CODE],
    ['rejection', IPC_JOB_CANCELLED_ERROR_CODE],
    ['rejection', CREDENTIAL_STORE_PENDING_CODE],
  ] as const)('drops an interrupted cancellation %s with code %s', async (delivery, code) => {
    const { pages } = setup()
    let finish!: (value: unknown) => void
    getCommitGraphPage.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    const failure = { code, message: 'Cancellation interrupted' }
    if (delivery === 'result') cancelJob.mockResolvedValueOnce({ status: 'error', error: failure })
    else cancelJob.mockRejectedValueOnce(failure)
    const loading = pages.loadMore()
    await flushPromises()
    await pages.cancel()
    expect(pages.error.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    finish(respond(page([node(1)], null)))
    expect(await loading).toBe(false)
  })

  it('records a graph-page IPC failure in Messages before showing Retry', async () => {
    const { repository, pages } = setup()
    const failure = { code: 'validation', message: 'Graph response exceeds its byte budget' }
    getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: failure })

    expect(await pages.loadMore()).toBe(false)
    expect(pages.error.value).toBe(failure.message)
    expect(repository.commitGraph).toHaveLength(0)
    expect(getCommitGraphRefsPage).not.toHaveBeenCalled()
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      severity: 'error', source: GRAPH_PAGES.errorSource, text: failure.message,
      failure: { kind: 'history-pages', code: failure.code, repository: '/repo' },
    })])
  })
  it.each([
    ['graph', 'result'], ['graph', 'rejection'], ['refs', 'result'], ['refs', 'rejection'],
  ] as const)('recaptures a %s metadata race delivered as %s until history loads', async (source, delivery) => {
    const { repository, pages } = setup()
    const failure = { code: TRANSIENT_ERROR_CODE.repositoryMetadataChanged, message: 'References changed' }
    const raceResponses = GRAPH_PAGES.snapshotRestartLimit
    if (source === 'graph') {
      for (let index = 0; index < raceResponses; index += 1) {
        if (delivery === 'result') getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: failure })
        else getCommitGraphPage.mockRejectedValueOnce(failure)
      }
      getCommitGraphPage.mockResolvedValue(respond(page([node(1)], null)))
    } else {
      getCommitGraphPage.mockResolvedValue(respond(page([node(1)], null)))
      for (let index = 0; index < raceResponses; index += 1) {
        if (delivery === 'result') getCommitGraphRefsPage.mockResolvedValueOnce({ status: 'error', error: failure })
        else getCommitGraphRefsPage.mockRejectedValueOnce(failure)
      }
    }
    const loading = pages.loadMore()
    expect(useMessagesStore().items).toHaveLength(0)
    expect(await loading).toBe(true)
    expect(source === 'graph' ? getCommitGraphPage : getCommitGraphRefsPage).toHaveBeenCalledTimes(raceResponses + 1)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(1).sha])
    expect(pages.error.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it.each([
    [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'result'],
    [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'rejection'],
    [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'result'],
    [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'rejection'],
  ] as const)('bounds first-page %s races delivered as %s and recovers without a message', async (code, delivery) => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const { repository, pages } = setup()
    const failure = { code, message: 'References changed' }
    if (delivery === 'result') getCommitGraphPage.mockResolvedValue({ status: 'error', error: failure })
    else getCommitGraphPage.mockRejectedValue(failure)
    expect(await pages.loadMore()).toBe(false)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(GRAPH_PAGES.snapshotRestartLimit + 1)
    expect(repository.commitGraph).toHaveLength(0)
    expect(pages.busy.value).toBe(false)
    expect(pages.error.value).toBeNull()
    const messages = useMessagesStore()
    expect(messages.items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    getCommitGraphPage.mockResolvedValue(respond(page([node(1)], null)))
    await vi.advanceTimersByTimeAsync(GRAPH_PAGES.snapshotRetryMs)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(GRAPH_PAGES.snapshotRestartLimit + 2)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(1).sha])
    expect(messages.items).toHaveLength(0)
  })
  it.each(['graph', 'refs'] as const)('keeps a busy %s page queued beyond the old retry bound', async source => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    const { repository, pages } = setup()
    const failure = { code: 'scheduler_saturated', message: `${source} scheduler full` }
    const busyResponses = TRANSIENT_READ_RETRY.attempts + 1
    if (source === 'graph') {
      for (let index = 0; index < busyResponses; index += 1) {
        getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: failure })
      }
      getCommitGraphPage.mockResolvedValue(respond(page([node(1)], null)))
    } else {
      getCommitGraphPage.mockResolvedValue(respond(page([node(1)], null)))
      for (let index = 0; index < busyResponses; index += 1) getCommitGraphRefsPage.mockRejectedValueOnce(failure)
    }
    const loading = pages.loadMore()
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(0)
    for (let attempt = 1; attempt <= busyResponses; attempt += 1) {
      await vi.advanceTimersByTimeAsync(attempt >= TRANSIENT_READ_RETRY.attempts
        ? TRANSIENT_READ_RETRY.waitDelayMs
        : TRANSIENT_READ_RETRY.initialDelayMs * TRANSIENT_READ_RETRY.multiplier ** (attempt - 1))
      expect(useMessagesStore().items).toHaveLength(0)
    }
    expect(await loading).toBe(true)
    const read = source === 'graph' ? getCommitGraphPage : getCommitGraphRefsPage
    expect(read).toHaveBeenCalledTimes(busyResponses + 1)
    expect(repository.commitGraph).toHaveLength(1)
    expect(pages.error.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })

  it('recovers a busy graph page without publishing', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout'] })
    const { pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: { code: 'scheduler_saturated', message: 'Busy' } })
      .mockResolvedValueOnce(respond(page([node(1)], null)))
    const loading = pages.loadMore()
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(0)
    await vi.advanceTimersByTimeAsync(TRANSIENT_READ_RETRY.initialDelayMs)
    expect(await loading).toBe(true)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(2)
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('retains a graph-page error toast when its repository tab closes', async () => {
    const path = '/repo'
    const tab = useWorkspaceStore().openRepositoryTab(path)
    const { pages } = setup([], path)
    const failure = { code: 'validation', message: 'Graph response exceeds its byte budget' }
    getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: failure })

    expect(await pages.loadMore()).toBe(false)
    const keys = useToastStore().items.map(toast => toast.key)
    expect(keys).toHaveLength(1)
    expect(keys[0]).toMatch(/^history-pages:/)

    useRepositoryNavigation().closeTab(tab)

    expect(useToastStore().items.map(toast => toast.key)).toEqual(keys)
  })
  it.each(['tab', 'tab epoch', 'load generation', 'filter', 'pin'] as const)('retains a failed page when another %s scope in the same repository succeeds', async selection => {
    const { repository, pages } = setup()
    repository.activeTabId = 'first-tab'
    getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'First scope failed' } })
      .mockResolvedValueOnce(respond(page([node(2)], null)))
      .mockResolvedValueOnce(respond(page([node(3)], null)))
    expect(await pages.loadMore()).toBe(false)
    const message = useMessagesStore().items.find(item => item.text === 'First scope failed')
    const failure = useBackgroundTasksStore().failures.find(item => item.message === 'First scope failed')
    expect(message).toBeDefined()
    expect(message?.key).toMatch(/^history-pages:\[/)
    expect(failure).toBeDefined()
    if (selection === 'tab') repository.activeTabId = 'second-tab'
    else if (selection === 'tab epoch') repository.activeTabEpoch += 1
    else if (selection === 'load generation') repository.loadGeneration += 1
    else if (selection === 'filter') seedGraphFilter('/repo', { hiddenRefs: ['refs/heads/main'], soloRef: null })
    else seedGraphPin('/repo', 'refs/heads/main')
    if (selection !== 'filter' && selection !== 'pin') expect(await pages.loadMore()).toBe(true)
    else await flushPromises()
    expect(repository.commitGraph).toHaveLength(1)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(2)
    expect(useMessagesStore().items.some(item => item.id === message?.id)).toBe(true)
    expect(useBackgroundTasksStore().failures.some(item => item.id === failure?.id)).toBe(true)
    expect(message?.action?.disabled?.()).toBe(false)
    await useMessagesStore().act(message!.id)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(3)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(3).sha])
    expect(useMessagesStore().items.some(item => item.id === message?.id)).toBe(false)
    expect(useBackgroundTasksStore().failures.some(item => item.id === failure?.id)).toBe(false)
  })
  it('keeps a retained page-two failure until Retry reads page two in the new scope', async () => {
    const { repository, pages } = setup()
    const messages = useMessagesStore()
    const backgroundTasks = useBackgroundTasksStore()
    let completeSecond!: (value: unknown) => void
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
      .mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Page two failed' } })
      .mockResolvedValueOnce(respond(page([node(2)], 'page-2', 'snapshot-b')))
      .mockImplementationOnce(() => new Promise(resolve => { completeSecond = resolve }))
    expect(await pages.loadMore()).toBe(true)
    expect(await pages.loadMore()).toBe(false)
    expect(messages.items).toHaveLength(1)
    expect(backgroundTasks.failures).toHaveLength(1)
    const retained = messages.items[0]!
    const failureId = backgroundTasks.failures[0]!.id

    repository.activeTabId = 'new-tab'
    const retry = messages.act(retained.id)
    await vi.waitFor(() => expect(getCommitGraphPage).toHaveBeenCalledTimes(4))
    expect(getCommitGraphPage.mock.calls[3]?.[1].cursor).toEqual({ snapshotId: 'snapshot-b', position: 'page-2' })
    expect(messages.items.map(item => item.id)).toContain(retained.id)
    expect(backgroundTasks.failures.map(item => item.id)).toContain(failureId)

    completeSecond(respond(page([node(3)], null, 'snapshot-b')))
    await retry
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(2).sha, node(3).sha])
    expect(messages.items).toHaveLength(0)
    expect(backgroundTasks.failures).toHaveLength(0)
  })
  it.each([false, true])('retains a page-two failure when a one-page new scope is preloaded: %s', async preload => {
    const { repository, pages } = setup()
    const messages = useMessagesStore()
    const backgroundTasks = useBackgroundTasksStore()
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
      .mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Page two failed' } })
      .mockResolvedValueOnce(respond(page([node(2)], null, 'snapshot-b')))
      .mockResolvedValueOnce(respond(page([node(3)], null, 'snapshot-c')))
    expect(await pages.loadMore()).toBe(true)
    expect(await pages.loadMore()).toBe(false)
    expect(messages.items).toHaveLength(1)
    expect(backgroundTasks.failures).toHaveLength(1)
    const retained = messages.items[0]!
    const failureId = backgroundTasks.failures[0]!.id

    repository.activeTabId = 'new-tab'
    if (preload) expect(await pages.loadMore()).toBe(true)
    await messages.act(retained.id)

    expect(getCommitGraphPage).toHaveBeenCalledTimes(preload ? 4 : 3)
    expect(getCommitGraphPage.mock.lastCall?.[1].cursor).toBeNull()
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(preload ? 3 : 2).sha])
    expect(messages.items.map(item => item.id)).toEqual([retained.id])
    expect(backgroundTasks.failures.map(item => item.id)).toEqual([failureId])
  })
  it('retires a graph Retry on unmount and recovers a fresh failure after reopening', async () => {
    const { repository, pages } = setup()
    const messages = useMessagesStore()
    const backgroundTasks = useBackgroundTasksStore()
    getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'First read failed' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Second read failed' } })
      .mockResolvedValueOnce(respond(page([node(1)], null)))
    expect(await pages.loadMore()).toBe(false)
    expect(messages.items).toHaveLength(1)
    expect(backgroundTasks.failures).toHaveLength(1)
    const failed = messages.items[0]!
    const firstFailureId = backgroundTasks.failures[0]!.id
    expect(failed.action?.disabled?.()).toBe(false)
    const toast = useToastStore().items.find(item => item.key === failed.key)
    expect(toast?.action).toBeDefined()
    scopes.at(-1)?.stop()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ id: failed.id, text: 'First read failed' })
    expect(messages.items[0]?.action).toBeUndefined()
    expect(useToastStore().items.find(item => item.key === failed.key)?.action).toBeUndefined()
    await messages.act(failed.id)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(1)

    repository.repoPath = '/other-repo'
    repository.activeTabId = 'other-tab'
    setup([], '/other-repo')
    scopes.at(-1)?.stop()
    repository.activeTabId = 'reopened-tab'
    const reopened = setup([], '/repo').pages
    expect(messages.items.find(item => item.id === failed.id)?.action).toBeUndefined()
    expect(await reopened.loadMore()).toBe(false)
    expect(messages.items).toHaveLength(2)
    expect(backgroundTasks.failures).toHaveLength(2)
    const reopenedFailure = messages.items.find(item => item.text === 'Second read failed')
    const reopenedBackground = backgroundTasks.failures.find(item => item.message === 'Second read failed')
    expect(reopenedFailure).toBeDefined()
    expect(reopenedBackground).toBeDefined()
    expect(reopenedFailure?.id).not.toBe(failed.id)
    expect(reopenedFailure?.key).not.toBe(failed.key)
    expect(reopenedFailure?.action?.disabled?.()).toBe(false)
    await messages.act(reopenedFailure!.id)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(3)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(1).sha])
    expect(messages.items.map(item => item.id)).toEqual([failed.id])
    expect(backgroundTasks.failures.map(item => item.id)).toEqual([firstFailureId])
    expect(backgroundTasks.failures.some(item => item.id === reopenedBackground?.id)).toBe(false)
  })
  it('keeps a retained graph Retry while another owner for the repository is live', async () => {
    const { pages } = setup()
    const messages = useMessagesStore()
    getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'First read failed' } })
    expect(await pages.loadMore()).toBe(false)
    const failed = messages.items[0]
    expect(failed).toBeDefined()
    setup()
    scopes.at(-2)?.stop()
    expect(messages.items.find(item => item.id === failed?.id)?.action?.disabled?.()).toBe(false)
    scopes.at(-1)?.stop()
    expect(messages.items.find(item => item.id === failed?.id)?.action).toBeUndefined()
  })
  it('retries cancellation against the job that failed', async () => {
    const { pages } = setup()
    let finish!: (value: unknown) => void
    getCommitGraphPage.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    cancelJob.mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'Cancellation failed' } })
      .mockRejectedValueOnce({ code: IPC_JOB_CANCELLED_ERROR_CODE, message: 'Cancellation completed' })
    const loading = pages.loadMore()
    await flushPromises()
    const job = getCommitGraphPage.mock.calls[0]?.[2]
    await pages.cancel()
    const message = useMessagesStore().items.find(item => item.text === 'Cancellation failed')
    expect(message?.action).toBeDefined()
    expect(useBackgroundTasksStore().failures.some(item => item.message === 'Cancellation failed')).toBe(true)
    await useMessagesStore().act(message!.id)
    expect(cancelJob).toHaveBeenCalledTimes(2)
    expect(cancelJob).toHaveBeenLastCalledWith({ job, reason: 'requestedByUser' })
    expect(useMessagesStore().items.some(item => item.id === message?.id)).toBe(false)
    expect(useBackgroundTasksStore().failures.some(item => item.message === 'Cancellation failed')).toBe(false)
    finish(respond(page([node(1)], null)))
    expect(await loading).toBe(false)
  })
  it('retries a failed cancellation after a new graph request starts', async () => {
    const { pages } = setup()
    let finish!: (value: unknown) => void
    getCommitGraphPage.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
      .mockResolvedValueOnce(respond(page([node(2)], null)))
    cancelJob.mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'Cancellation failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: {} })
    const loading = pages.loadMore()
    await flushPromises()
    const job = getCommitGraphPage.mock.calls[0]?.[2]
    await pages.cancel()
    const messages = useMessagesStore()
    const message = messages.items.find(item => item.text === 'Cancellation failed')
    expect(message).toBeDefined()
    expect(await pages.loadMore()).toBe(true)
    expect(message?.action?.disabled?.()).toBe(false)
    expect(useBackgroundTasksStore().failures.find(item => item.message === 'Cancellation failed')?.retry?.available()).toBe(true)
    await messages.act(message!.id)
    expect(cancelJob).toHaveBeenLastCalledWith({ job, reason: 'requestedByUser' })
    expect(messages.items.some(item => item.id === message?.id)).toBe(false)
    expect(useBackgroundTasksStore().failures.some(item => item.message === 'Cancellation failed')).toBe(false)
    finish(respond(page([node(1)], null)))
    expect(await loading).toBe(false)
  })
  it('retries a failed cancellation after its graph owner unmounts', async () => {
    const { repository, pages } = setup()
    let finish!: (value: unknown) => void
    getCommitGraphPage.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    cancelJob.mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'Cancellation failed' } })
      .mockResolvedValueOnce({ status: 'error', error: { code: 'ipc', message: 'Cancellation still failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: {} })
    const loading = pages.loadMore()
    await flushPromises()
    const job = getCommitGraphPage.mock.calls[0]?.[2]
    await pages.cancel()
    const messages = useMessagesStore()
    const message = messages.items.find(item => item.text === 'Cancellation failed')
    const failure = useBackgroundTasksStore().failures.find(item => item.message === 'Cancellation failed')
    expect(message).toBeDefined()
    expect(failure).toBeDefined()
    scopes.at(-1)?.stop()
    repository.repoPath = '/other-repo'
    expect(message?.action?.disabled?.()).toBe(false)
    expect(failure?.retry?.available()).toBe(true)
    await messages.act(message!.id)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ id: message?.id, text: 'Cancellation still failed' })
    await messages.act(message!.id)
    expect(cancelJob).toHaveBeenCalledTimes(3)
    expect(cancelJob).toHaveBeenLastCalledWith({ job, reason: 'requestedByUser' })
    expect(messages.items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures.some(item => item.id === failure?.id)).toBe(false)
    finish(respond(page([node(1)], null)))
    expect(await loading).toBe(false)
  })
  it('pages portable remote history with embedded refs without requesting desktop refs', async () => {
    const first = node(1)
    const second = node(2)
    const reference = { fullName: 'refs/heads/remote-search-target', targetSha: second.sha, isHead: true }
    const { repository, pages } = setup([], REMOTE_REPO_PATH)
    getCommitGraphPage.mockResolvedValueOnce(respond({ ...page([first], 'page-2'), refs: [reference] }))
      .mockResolvedValueOnce(respond({ ...page([second], null), refs: [reference] }))

    expect(await pages.loadMore()).toBe(true)
    expect(await pages.loadMore()).toBe(true)
    expect(getCommitGraphRefsPage).not.toHaveBeenCalled()
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([first.sha, second.sha])
    const refs = pages.refsBySha.value
    expect(refs?.get(second.sha)?.[0]?.fullName).toBe(reference.fullName)
    const rows = graphDisplayRows(repository.commitGraph, refs!, [], repository.commitGraphLayout)
    expect(graphFilterDisplayRows(rows, refs!, 'remote-search-target').map(row => row.key)).toEqual([second.sha])
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('accepts portable remote history with no named refs', async () => {
    const { repository, pages } = setup([], REMOTE_REPO_PATH)
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], null)))

    expect(await pages.loadMore()).toBe(true)
    expect(repository.commitGraph).toHaveLength(1)
    expect(pages.refsBySha.value?.size).toBe(0)
    expect(getCommitGraphRefsPage).not.toHaveBeenCalled()
    expect(useMessagesStore().items).toHaveLength(0)
  })
  it('publishes page rows with their captured refs before repository refs catch up', async () => {
    const oldHead = node(1)
    const oldTopic = node(2)
    const newHead = node(3)
    const newTopic = node(4)
    const { repository, pages } = setup([oldHead, oldTopic])
    repository.branches = [
      { name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: oldHead.sha, isHead: true, upstream: null, ahead: 0, behind: 0 },
      { name: 'topic', fullName: 'refs/heads/topic', kind: 'localBranch', remoteName: null, targetSha: oldTopic.sha, isHead: false, upstream: null, ahead: 0, behind: 0 },
    ]
    getCommitGraphPage.mockResolvedValueOnce(respond(page([newHead, newTopic, oldHead, oldTopic], null)))
    getCommitGraphRefsPage.mockResolvedValueOnce({ status: 'ok', data: { snapshotId: 'snapshot-a', totalRefs: 2, refs: [
      { fullName: 'refs/heads/main', targetSha: newHead.sha, isHead: true },
      { fullName: 'refs/heads/topic', targetSha: newTopic.sha, isHead: false },
    ], nextOffset: null } })
    expect(await pages.loadMore()).toBe(true)
    expect(repository.branches[0]?.targetSha).toBe(oldHead.sha)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([newHead.sha, newTopic.sha, oldHead.sha, oldTopic.sha])
    expect(pages.refsBySha.value?.get(oldHead.sha)).toBeUndefined()
    expect(pages.refsBySha.value?.get(oldTopic.sha)).toBeUndefined()
    expect(pages.refsBySha.value?.get(newHead.sha)?.[0]?.isHead).toBe(true)
    expect(pages.refsBySha.value?.get(newTopic.sha)?.[0]?.name).toBe('topic')
  })
  it('searches branch and tag names delivered after the first ref page', async () => {
    const target = node(1)
    const { repository, pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce(respond(page([target], null)))
    getCommitGraphRefsPage
      .mockResolvedValueOnce({ status: 'ok', data: { snapshotId: 'snapshot-a', totalRefs: 3, refs: [
        { fullName: 'refs/heads/main', targetSha: target.sha, isHead: true },
      ], nextOffset: 1 } })
      .mockResolvedValueOnce({ status: 'ok', data: { snapshotId: 'snapshot-a', totalRefs: 3, refs: [
        { fullName: 'refs/heads/late-search-branch', targetSha: target.sha, isHead: false },
      ], nextOffset: 2 } })
      .mockResolvedValueOnce({ status: 'ok', data: { snapshotId: 'snapshot-a', totalRefs: 3, refs: [
        { fullName: 'refs/tags/late-search-tag', targetSha: target.sha, isHead: false },
      ], nextOffset: null } })
    expect(await pages.loadMore()).toBe(true)
    expect(getCommitGraphRefsPage.mock.calls.map(call => call[1].offset)).toEqual([0, 1, 2])
    const refs = pages.refsBySha.value
    expect(refs?.get(target.sha)).toHaveLength(3)
    const base = graphDisplayRows(repository.commitGraph, refs!, [], repository.commitGraphLayout)
    expect(graphFilterDisplayRows(base, refs!, 'late-search-branch').map(row => row.key)).toEqual([target.sha])
    expect(graphFilterDisplayRows(base, refs!, 'late-search-tag').map(row => row.key)).toEqual([target.sha])
  })
  it('records a refs-page validation failure in Messages before publishing commit rows', async () => {
    const { repository, pages } = setup()
    const failure = { code: 'validation', message: 'Graph reference offset is invalid' }
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], null)))
    getCommitGraphRefsPage.mockResolvedValueOnce({ status: 'error', error: failure })

    expect(await pages.loadMore()).toBe(false)
    expect(pages.error.value).toBe(failure.message)
    expect(repository.commitGraph).toHaveLength(0)
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      severity: 'error', source: GRAPH_PAGES.errorSource, text: failure.message,
    })])
  })
  it('records a rejected refs-page call in Messages before publishing commit rows', async () => {
    const { repository, pages } = setup()
    const failure = 'Could not load history references'
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], null)))
    getCommitGraphRefsPage.mockRejectedValueOnce(new Error(failure))

    expect(await pages.loadMore()).toBe(false)
    expect(pages.error.value).toBe(failure)
    expect(repository.commitGraph).toHaveLength(0)
    expect(useMessagesStore().items).toEqual([expect.objectContaining({
      severity: 'error', source: GRAPH_PAGES.errorSource, text: failure,
    })])
  })
  it('fetches refs again when a rejected first page is retried with a new snapshot', async () => {
    const rejected = node(1)
    const accepted = node(2)
    const { repository, pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce(respond(page([rejected, rejected], null)))
      .mockResolvedValueOnce(respond(page([accepted], null, 'snapshot-b')))
    getCommitGraphRefsPage.mockResolvedValueOnce({ status: 'ok', data: { snapshotId: 'snapshot-a', totalRefs: 1, refs: [
      { fullName: 'refs/heads/old', targetSha: rejected.sha, isHead: true },
    ], nextOffset: null } })
      .mockResolvedValueOnce({ status: 'ok', data: { snapshotId: 'snapshot-b', totalRefs: 1, refs: [
        { fullName: 'refs/heads/new', targetSha: accepted.sha, isHead: true },
      ], nextOffset: null } })
    expect(await pages.loadMore()).toBe(false)
    expect(pages.error.value).toBe(GRAPH_PAGES.invalid)
    expect(await pages.loadMore()).toBe(true)
    expect(getCommitGraphRefsPage.mock.calls.map(call => call[1].snapshotId)).toEqual(['snapshot-a', 'snapshot-b'])
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([accepted.sha])
    expect(pages.refsBySha.value?.get(accepted.sha)?.[0]?.name).toBe('new')
  })
  it('uses the saved page size at the request source', async () => {
    useSettingsStore().settings.performance.graphPageSize = 100
    const { pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], null)))
    expect(await pages.loadMore()).toBe(true)
    expect(getCommitGraphPage.mock.calls[0]?.[1].limit).toBe(100)
  })
  it('replaces the legacy window once and appends matching cursor pages without duplication', async () => {
    const { repository, pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1), node(2)], 'page-2')))
      .mockResolvedValueOnce(respond(page([node(3)], null)))
    expect(await pages.loadMore()).toBe(true)
    expect(repository.commitGraph).toHaveLength(2)
    expect(await pages.loadMore()).toBe(true)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(1).sha, node(2).sha, node(3).sha])
    expect(getCommitGraphPage.mock.calls[1]?.[1]).toEqual({ cursor: { snapshotId: 'snapshot-a', position: 'page-2' }, limit: DEFAULT_PERFORMANCE_SETTINGS.graphPageSize, seedFilter: null, pinnedSha: null })
    expect(pages.more.value).toBe(false)
    expect(pages.message.value).toBe(GRAPH_PAGES.complete)
  })
  it('connects a child to its parent when the parent arrives on a later page', async () => {
    const { repository, pages } = setup()
    const child = { ...node(1), parents: [node(3).sha] }
    getCommitGraphPage.mockResolvedValueOnce(respond(page([child], 'page-2')))
      .mockResolvedValueOnce(respond(page([node(2)], 'page-3')))
      .mockResolvedValueOnce(respond(page([node(3)], null)))
    expect(await pages.loadMore()).toBe(true)
    expect(repository.commitGraphLayout[0]?.edges).toEqual([])
    expect(await pages.loadMore()).toBe(true)
    expect(await pages.loadMore()).toBe(true)
    expect(repository.commitGraphLayout[0]?.edges).toEqual([{
      parentSha: node(3).sha,
      parentLane: 0,
      parentRow: 2,
    }])
  })
  it('locates a commit beyond the initial page and stops once it is present', async () => {
    const { repository, pages } = setup([node(1)])
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
      .mockResolvedValueOnce(respond(page([node(2)], 'page-3')))
    expect(await pages.loadMore(node(2).sha)).toBe(true)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(2)
    expect(repository.commitGraph).toHaveLength(2)
    expect(pages.more.value).toBe(true)
    expect(pages.busy.value).toBe(false)
  })
  it('finishes a no-match search after short pages exceed the requested-size page count', async () => {
    const { repository, pages } = setup()
    const expectedPages = Math.ceil(DEFAULT_PERFORMANCE_SETTINGS.graphNodeLimit / DEFAULT_PERFORMANCE_SETTINGS.graphPageSize) + 1
    let requested = 0
    getCommitGraphPage.mockImplementation(async () => {
      requested += 1
      return respond(page([node(requested)], requested < expectedPages ? `page-${requested + 1}` : null))
    })

    expect(await pages.loadMore(node(DEFAULT_PERFORMANCE_SETTINGS.graphNodeLimit).sha)).toBe(false)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(expectedPages)
    expect(repository.commitGraph).toHaveLength(expectedPages)
    expect(pages.more.value).toBe(false)
    expect(pages.error.value).toBe(GRAPH_PAGES.missing)
  })
  it('restarts a moved snapshot silently without clearing rendered rows', async () => {
    const { repository, pages } = setup()
    const messages = useMessagesStore()
    const addMessage = vi.spyOn(messages, 'add')
    let finish!: (value: unknown) => void
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
      .mockResolvedValueOnce(respond(page([node(2)], null, 'snapshot-b')))
      .mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
    expect(await pages.loadMore()).toBe(true)
    const loading = pages.loadMore()
    await vi.waitFor(() => expect(getCommitGraphPage).toHaveBeenCalledTimes(3))
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(1).sha])
    expect(messages.items).toHaveLength(0)
    finish(respond(page([node(3)], null, 'snapshot-b')))
    expect(await loading).toBe(true)
    expect(getCommitGraphPage.mock.calls.length).toBeGreaterThanOrEqual(3)
    expect(getCommitGraphPage.mock.calls.map(call => call[1].cursor)).toEqual([
      null, { snapshotId: 'snapshot-a', position: 'page-2' }, null,
    ])
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(3).sha])
    expect(pages.error.value).toBeNull()
    expect(addMessage).not.toHaveBeenCalled()
  })
  it('restarts a rejected cursor silently when refs move', async () => {
    const { repository, pages } = setup()
    const messages = useMessagesStore()
    const addMessage = vi.spyOn(messages, 'add')
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
      .mockResolvedValueOnce({ status: 'error', error: {
        code: IPC_GRAPH_CURSOR_ERROR_CODE, message: 'Repository history changed',
      } })
      .mockResolvedValueOnce(respond(page([node(2)], null, 'snapshot-b')))
    expect(await pages.loadMore()).toBe(true)
    expect(await pages.loadMore()).toBe(true)
    expect(getCommitGraphPage.mock.calls.length).toBeGreaterThanOrEqual(3)
    expect(getCommitGraphPage.mock.calls.map(call => call[1].cursor)).toEqual([
      null, { snapshotId: 'snapshot-a', position: 'page-2' }, null,
    ])
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(2).sha])
    expect(pages.error.value).toBeNull()
    expect(addMessage).not.toHaveBeenCalled()
  })
  it.each([
    [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'result'], [TRANSIENT_ERROR_CODE.repositoryMetadataChanged, 'rejection'],
    [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'result'], [TRANSIENT_ERROR_CODE.repositoryIdentityChanged, 'rejection'],
  ] as const)('refreshes the snapshot when a %s ref race delivered as %s interrupts a later page', async (code, delivery) => {
    const { repository, pages } = setup()
    const messages = useMessagesStore()
    const addMessage = vi.spyOn(messages, 'add')
    const race = { code, message: 'References changed during paging' }
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
    if (delivery === 'result') getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: race })
    else getCommitGraphPage.mockRejectedValueOnce(race)
    getCommitGraphPage.mockResolvedValue(respond(page([node(2)], null, 'snapshot-b')))
    expect(await pages.loadMore()).toBe(true)
    expect(await pages.loadMore()).toBe(true)
    expect(getCommitGraphPage.mock.calls.map(call => call[1].cursor)).toEqual([
      null, { snapshotId: 'snapshot-a', position: 'page-2' }, null,
    ])
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(2).sha])
    expect(pages.error.value).toBeNull()
    expect(addMessage).not.toHaveBeenCalled()
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
  })
  it('resumes from the first page after bounded snapshot recaptures without a message', async () => {
    const { repository, pages } = setup()
    const messages = useMessagesStore()
    let snapshotNumber = 0
    getCommitGraphPage.mockImplementation(async (_path, request) => {
      if (request.cursor === null) {
        snapshotNumber += 1
        return respond(page([node(snapshotNumber)], 'page-2', `snapshot-${snapshotNumber}`))
      }
      return respond(page([node(snapshotNumber + 100)], null, `snapshot-${snapshotNumber + 1}`))
    })
    expect(await pages.loadMore()).toBe(true)
    expect(await pages.loadMore()).toBe(false)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(2 * GRAPH_PAGES.snapshotRestartLimit + 2)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(GRAPH_PAGES.snapshotRestartLimit + 1).sha])
    expect(pages.error.value).toBeNull()
    expect(messages.items).toHaveLength(0)
    expect(useBackgroundTasksStore().failures).toHaveLength(0)
    getCommitGraphPage.mockResolvedValue(respond(page([node(100)], null, 'snapshot-stable')))
    await vi.waitFor(() => expect(getCommitGraphPage).toHaveBeenCalledTimes(2 * GRAPH_PAGES.snapshotRestartLimit + 3),
      { timeout: GRAPH_PAGES.snapshotRetryMs * 2 })
    await flushPromises()
    expect(getCommitGraphPage).toHaveBeenCalledTimes(2 * GRAPH_PAGES.snapshotRestartLimit + 3)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(100).sha])
    expect(pages.error.value).toBeNull()
    expect(messages.items).toHaveLength(0)
  })
  it('restarts when a refs page belongs to a moved snapshot', async () => {
    const { repository, pages } = setup()
    const messages = useMessagesStore()
    const addMessage = vi.spyOn(messages, 'add')
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], null)))
      .mockResolvedValueOnce(respond(page([node(2)], null, 'snapshot-b')))
    getCommitGraphRefsPage.mockResolvedValueOnce({ status: 'ok', data: {
      snapshotId: 'snapshot-b', refs: [], totalRefs: 0, nextOffset: null,
    } })
    expect(await pages.loadMore()).toBe(true)
    expect(getCommitGraphPage.mock.calls.length).toBeGreaterThanOrEqual(2)
    expect(getCommitGraphPage.mock.calls.map(call => call[1].cursor)).toEqual([null, null])
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(2).sha])
    expect(pages.error.value).toBeNull()
    expect(addMessage).not.toHaveBeenCalled()
  })
  it('restarts when a refs page rejects an expired snapshot', async () => {
    const { repository, pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], null)))
      .mockResolvedValueOnce(respond(page([node(2)], null, 'snapshot-b')))
    getCommitGraphRefsPage.mockResolvedValueOnce({ status: 'error', error: {
      code: IPC_GRAPH_CURSOR_ERROR_CODE, message: 'Snapshot expired',
    } })
    expect(await pages.loadMore()).toBe(true)
    expect(getCommitGraphPage).toHaveBeenCalledTimes(2)
    expect(getCommitGraphRefsPage).toHaveBeenCalledTimes(2)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(2).sha])
    expect(pages.error.value).toBeNull()
    expect(useMessagesStore().items).toHaveLength(0)
  })
  const malformedPages: { kind: string; response: GraphPage; limited: boolean }[] = [
    { kind: 'cursor mismatch', response: { ...page([node(1)], 'page-2'), nextCursor: { snapshotId: 'other', position: 'page-2' } }, limited: false },
    { kind: 'duplicate refs', response: { ...page([node(1)], null), refs: [
      { fullName: 'refs/heads/main', targetSha: node(1).sha, isHead: true },
      { fullName: 'refs/heads/main', targetSha: node(1).sha, isHead: false },
    ] }, limited: false },
    { kind: 'node limit', response: page([node(1), node(2)], null), limited: true },
  ]
  it.each(malformedPages)('reports one failure for a malformed $kind page', async ({ response, limited }) => {
    if (limited) useSettingsStore().settings.performance.graphNodeLimit = 1
    const { repository, pages } = setup()
    const messages = useMessagesStore()
    const addMessage = vi.spyOn(messages, 'add')
    getCommitGraphPage.mockResolvedValueOnce(respond(response))
    expect(await pages.loadMore()).toBe(false)
    expect(getCommitGraphPage.mock.calls.length).toBeGreaterThanOrEqual(1)
    expect(repository.commitGraph).toHaveLength(0)
    expect(pages.error.value).toBe(GRAPH_PAGES.invalid)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]).toMatchObject({ text: GRAPH_PAGES.invalid, count: 1 })
    expect(addMessage).toHaveBeenCalledOnce()
  })
  it('rejects repeated commits and non-advancing cursors', async () => {
    const { repository, pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
      .mockResolvedValueOnce(respond(page([node(1)], 'page-3')))
      .mockResolvedValueOnce(respond(page([node(2)], 'page-2')))
    await pages.loadMore()
    expect(await pages.loadMore()).toBe(false)
    expect(await pages.loadMore()).toBe(false)
    expect(repository.commitGraph).toHaveLength(1)
    expect(pages.error.value).toBe(GRAPH_PAGES.invalid)
  })
  it('resets on a tab change even when both tabs expose the identical graph array', async () => {
    const { repository, pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
      .mockResolvedValueOnce(respond(page([node(2)], null, 'snapshot-b')))
    await pages.loadMore()
    const previous = repository.commitGraph
    repository.activeTabId = 'another-tab'
    expect(repository.commitGraph).toBe(previous)
    expect(pages.initialized.value).toBe(false)
    await pages.loadMore()
    expect(getCommitGraphPage.mock.calls[1]?.[1].cursor).toBeNull()
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(2).sha])
  })
  it('ignores stale pages and delayed cancellation failures after changing repositories', async () => {
    const { repository, pages } = setup([node(1)])
    let resolvePage!: (value: unknown) => void
    let resolveCancel!: (value: unknown) => void
    getCommitGraphPage.mockImplementationOnce(() => new Promise(resolve => { resolvePage = resolve }))
    cancelJob.mockImplementationOnce(() => new Promise(resolve => { resolveCancel = resolve }))
    const loading = pages.loadMore()
    await flushPromises()
    repository.repoPath = '/other'
    const newGraph = [node(9)]
    repository.commitGraph = newGraph
    resolvePage(respond(page([node(2)], null)))
    resolveCancel({ status: 'error', error: { code: 'ipc', message: 'Old cancellation error' } })
    expect(await loading).toBe(false)
    await Promise.resolve()
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(9).sha])
    expect(pages.error.value).toBeNull()
    expect(pages.busy.value).toBe(false)
  })
  it('user cancellation preserves the current graph and sends the active job identity', async () => {
    const { repository, pages } = setup([node(1)])
    let resolve!: (value: unknown) => void
    getCommitGraphPage.mockImplementationOnce(() => new Promise(done => { resolve = done }))
    const loading = pages.loadMore()
    await flushPromises()
    const job = getCommitGraphPage.mock.calls[0]?.[2]
    const tasks = useBackgroundTasksStore()
    expect(tasks.tasks).toHaveLength(1)
    expect(tasks.tasks[0]?.job).toEqual(job)
    await pages.cancel()
    expect(cancelJob).toHaveBeenCalledWith({ job, reason: 'requestedByUser' })
    resolve(respond(page([node(2)], null)))
    expect(await loading).toBe(false)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(1).sha])
    expect(pages.busy.value).toBe(false)
    expect(tasks.tasks).toHaveLength(0)
  })
  it('distinguishes an absent commit from a truncated snapshot', async () => {
    const { pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce(respond({ ...page([node(1)], null), truncation: 'nodeBudgetExhausted' }))
    expect(await pages.loadMore(node(9).sha)).toBe(false)
    expect(pages.error.value).toBe(GRAPH_PAGES.unavailable)
    expect(pages.message.value).toBe(GRAPH_PAGES.limited)
    expect(pages.more.value).toBe(false)
  })
  it('starts a fresh snapshot when retrying an expired cursor', async () => {
    const { pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
      .mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Snapshot expired' } })
      .mockResolvedValueOnce(respond(page([node(2)], null, 'snapshot-b')))
    await pages.loadMore(); await pages.loadMore()
    expect(pages.error.value).toBe('Snapshot expired')
    expect(await pages.restart()).toBe(true)
    expect(getCommitGraphPage.mock.calls[2]?.[1].cursor).toBeNull()
    expect(pages.error.value).toBeNull()
  })
  it('validates progress, truncation and node content before adoption', () => {
    const valid = page([node(1)], 'page-2')
    expect(isGraphPage(valid)).toBe(true)
    expect(isGraphPage({ ...valid, hasMore: 'yes' })).toBe(false)
    expect(isGraphPage({ ...valid, nextCursor: undefined })).toBe(false)
    expect(isGraphPage({ ...valid, nodes: [] })).toBe(false)
    expect(isGraphPage({ ...valid, refs: undefined })).toBe(false)
    expect(isGraphRefsPage({ snapshotId: 'snapshot-a', refs: [], totalRefs: 0, nextOffset: null })).toBe(true)
    expect(isGraphRefsPage({ snapshotId: 'snapshot-a', refs: [], nextOffset: -1 })).toBe(false)
    expect(isGraphPage({ ...valid, refs: [{ fullName: 'refs/heads/main', targetSha: node(1).sha, isHead: true }, { fullName: 'refs/heads/topic', targetSha: node(1).sha, isHead: true }] })).toBe(false)
    expect(isGraphPage({ ...valid, truncation: 'invented' })).toBe(false)
    expect(isGraphPage({ ...valid, openingRails: ["invalid"] })).toBe(false)
    expect(isGraphPage({ ...valid, nodes: [{ ...node(1), author: null }] })).toBe(false)
    expect(isGraphPage({ ...valid, nextCursor: { snapshotId: 'other', position: 'page-2' } })).toBe(false)
  })
})

it('invalidates paging cursors silently after a completed refresh even if its initial graph is unchanged', async () => {
  const { repository, pages } = setup()
  getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
    .mockResolvedValueOnce(respond(page([node(2)], null, 'snapshot-b')))
  await pages.loadMore()
  repository.graphRefreshRevision += 1
  expect(pages.initialized.value).toBe(false)
  expect(pages.message.value).toBeNull()
  expect(await pages.loadMore()).toBe(true)
  expect(getCommitGraphPage.mock.calls[1]?.[1].cursor).toBeNull()
})

it('silently resets expanded history after refresh', async () => {
  const { repository, pages } = setup()
  getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1), node(2)], 'page-3')))
  await pages.loadMore()
  expect(repository.commitGraph).toHaveLength(2)
  repository.commitGraph = [node(1)]
  repository.graphRefreshRevision += 1
  expect(pages.initialized.value).toBe(false)
  expect(pages.message.value).toBeNull()
  expect(repository.commitGraph).toHaveLength(1)
})

it.each(['refresh', 'dispose'])('sends an accepted cancellation when %s interrupts an active capture', async (action) => {
  const { repository, pages } = setup([node(1)])
  let complete!: (value: unknown) => void
  getCommitGraphPage.mockImplementationOnce(() => new Promise(resolve => { complete = resolve }))
  cancelJob.mockImplementationOnce((request) => {
    if (request.reason !== 'requestedByUser') return Promise.resolve({ status: 'error', error: { code: 'validation', message: 'Unsupported cancellation reason' } })
    complete({ status: 'error', error: { code: IPC_JOB_CANCELLED_ERROR_CODE, message: 'Capture cancelled at a read checkpoint' } })
    return Promise.resolve({ status: 'ok', data: {} })
  })
  const loading = pages.loadMore()
  await flushPromises()
  const job = getCommitGraphPage.mock.calls[0]?.[2]
  if (action === 'refresh') repository.graphRefreshRevision += 1
  else scopes[scopes.length - 1]!.stop()
  expect(cancelJob).toHaveBeenCalledWith({ job, reason: 'requestedByUser' })
  expect(await loading).toBe(false)
  expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(1).sha])
})

it('assigns a different job query identity to each composable instance', async () => {
  const { pages: first } = setup()
  getCommitGraphPage.mockResolvedValue(respond(page([node(1)], null)))
  await first.loadMore()
  const previous = getCommitGraphPage.mock.calls[0]?.[2].queryKey
  const { pages: second } = setup()
  await second.loadMore()
  const next = getCommitGraphPage.mock.calls[1]?.[2].queryKey
  expect(previous).toMatch(/^history-pages-[0-9a-f-]{36}$/)
  expect(next).toMatch(/^history-pages-[0-9a-f-]{36}$/)
  expect(next).not.toBe(previous)
})

it('replaces unfiltered history on solo, rejects a late response, and clears back to all branches', async () => {
  const { repository, pages } = setup([node(1), node(2)])
  let finish!: (result: unknown) => void
  getCommitGraphPage.mockImplementationOnce(() => new Promise(resolve => { finish = resolve }))
  const old = pages.loadMore()
  await flushPromises()
  getCommitGraphPage.mockResolvedValueOnce(respond(page([node(2)], null, 'solo')))
  const filter = { hiddenRefs: [], soloRef: 'refs/heads/topic' }
  seedGraphFilter('/repo', filter)
  await vi.waitFor(() => expect(repository.commitGraph.map(value => value.sha)).toEqual([node(2).sha]))
  expect(getCommitGraphPage.mock.calls[1]?.[1]).toEqual({ cursor: null, limit: DEFAULT_PERFORMANCE_SETTINGS.graphPageSize, seedFilter: filter, pinnedSha: null })
  finish(respond(page([node(1)], null)))
  expect(await old).toBe(false)
  expect(repository.commitGraph).toHaveLength(1)
  getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1), node(2)], null, 'all')))
  seedGraphFilter('/repo', null)
  await vi.waitFor(() => expect(repository.commitGraph).toHaveLength(2))
  expect(getCommitGraphPage.mock.calls[2]?.[1].seedFilter).toBeNull()
})
