import { flushPromises } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { effectScope } from 'vue'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { clearGraphSeedFilters, seedGraphFilter } from '@/composables/graphSeedFilter'
import { isGraphPage, useGraphPages } from '@/composables/useGraphPages'
import { GRAPH_PAGES } from '@/constants/graphPages'
import { DEFAULT_PERFORMANCE_SETTINGS } from '@/constants/performance'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import type { CommitNode, GraphPage } from '@/types/generated/bindings'

const { getCommitGraphPage, cancelJob, issueJobSequence } = vi.hoisted(() => ({ getCommitGraphPage: vi.fn(), cancelJob: vi.fn(), issueJobSequence: vi.fn() }))
vi.mock('@/types/generated/bindings', () => ({ commands: { getCommitGraphPage, cancelJob, issueJobSequence } }))
const scopes: ReturnType<typeof effectScope>[] = []
function node(index: number): CommitNode {
  const signature = { name: 'Reviewer', email: 'reviewer@example.test', timestamp: 100, offsetMinutes: 0 }
  return { sha: index.toString(16).padStart(40, '0'), parents: [], author: signature, committer: signature, summary: `Commit ${index}`, body: null }
}
function page(nodes: CommitNode[], position: string | null, snapshotId = 'snapshot-a'): GraphPage {
  return { snapshotId, refs: [], nodes, layout: nodes.map((node, row) => ({ sha: node.sha, row, lane: 0, edges: [] })), openingRails: [], nextCursor: position === null ? null : { snapshotId, position }, hasMore: position !== null, truncation: null }
}
function respond(value: GraphPage) { return { status: 'ok', data: value } }
function setup(nodes: CommitNode[] = []) {
  const repository = useRepositoryStore()
  repository.$patch({ repoPath: '/repo', loadState: 'ready', commitGraph: nodes })
  const scope = effectScope(); scopes.push(scope)
  const pages = scope.run(useGraphPages)!
  return { repository, pages }
}
beforeEach(() => { setActivePinia(createPinia()); clearGraphSeedFilters(); vi.resetAllMocks(); cancelJob.mockResolvedValue({ status: 'ok', data: {} }); let sequence = 0; issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++sequence })) })
afterEach(() => { for (const scope of scopes.splice(0)) scope.stop() })

describe('history snapshot paging', () => {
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
    getCommitGraphPage.mockResolvedValueOnce(respond({ ...page([newHead, newTopic, oldHead, oldTopic], null), refs: [
      { fullName: 'refs/heads/main', targetSha: newHead.sha, isHead: true },
      { fullName: 'refs/heads/topic', targetSha: newTopic.sha, isHead: false },
    ] }))
    expect(await pages.loadMore()).toBe(true)
    expect(repository.branches[0]?.targetSha).toBe(oldHead.sha)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([newHead.sha, newTopic.sha, oldHead.sha, oldTopic.sha])
    expect(pages.refsBySha.value?.get(oldHead.sha)).toBeUndefined()
    expect(pages.refsBySha.value?.get(oldTopic.sha)).toBeUndefined()
    expect(pages.refsBySha.value?.get(newHead.sha)?.[0]?.isHead).toBe(true)
    expect(pages.refsBySha.value?.get(newTopic.sha)?.[0]?.name).toBe('topic')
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
  it('rejects an inconsistent snapshot without appending its nodes', async () => {
    const { repository, pages } = setup()
    getCommitGraphPage.mockResolvedValueOnce(respond(page([node(1)], 'page-2')))
      .mockResolvedValueOnce(respond(page([node(2)], null, 'snapshot-b')))
    await pages.loadMore()
    expect(await pages.loadMore()).toBe(false)
    expect(pages.error.value).toBe(GRAPH_PAGES.invalid)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(1).sha])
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
    await pages.cancel()
    expect(cancelJob).toHaveBeenCalledWith({ job, reason: 'requestedByUser' })
    resolve(respond(page([node(2)], null)))
    expect(await loading).toBe(false)
    expect(repository.commitGraph.map(commit => commit.sha)).toEqual([node(1).sha])
    expect(pages.busy.value).toBe(false)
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
    complete({ status: 'error', error: { code: 'job_cancelled', message: 'Capture cancelled at a read checkpoint' } })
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
