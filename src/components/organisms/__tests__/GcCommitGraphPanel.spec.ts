import { graphData } from '@/tests/support/graphData'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import { childCommit, FIXTURE_NOW_MS, makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcDestructiveConfirmation from '@/components/organisms/GcDestructiveConfirmation.vue'
import { clearGraphPins, seedGraphPin } from '@/composables/graphPin'
import { COMMIT_ACTION_COPY, COMMIT_ACTION_IDS } from '@/constants/commitActions'
import { DESTRUCTIVE_CONFIRMATION_COPY } from '@/constants/destructiveConfirmation'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_COLUMN_MINIMUMS } from '@/constants/graphWorkspace'
import { COMMIT_GRAPH_MAX_RAIL_WIDTH_PX } from '@/constants/graph'
import { GRAPH_INSIGHTS_COPY } from '@/constants/graphInsights'
import type { EmittedCommitAction } from '@/constants/commitActions'
import { FIRST_MAINLINE_PARENT_INDEX, HISTORY_ACTION_COPY, MOVE_COMMIT_DOWN_DIRECTION } from '@/constants/historyActions'
import { useCherryPickStore } from '@/stores/cherryPick'
import { useRebaseStore } from '@/stores/rebase'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useWorkspaceStore } from '@/stores/workspace'
import type { ConsequenceBlocker, OperationConsequence, RebasePlan, RepositoryStatus, StatusEntry } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(), getCommitGraphPage: vi.fn(), getCommitGraphRefsPage: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), listDiffFiles: vi.fn(),
  listWorktrees: vi.fn(), previewDestructiveOperation: vi.fn(), resetBranch: vi.fn(), revertCommit: vi.fn(),
  applyHistoryEdit: vi.fn(), createBranch: vi.fn(), createTag: vi.fn(), getCommitIdentity: vi.fn(),
  buildRebasePlan: vi.fn(), parseRebasePlan: vi.fn(), executeRebasePlan: vi.fn(), listRebaseRecoveries: vi.fn(),
  checkoutBranch: vi.fn(), checkoutCommit: vi.fn(), addDetachedWorktree: vi.fn(), applyPatch: vi.fn(), createPatchFromCommit: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))
const navigation = vi.hoisted(() => ({ openPath: vi.fn(), openWorktree: vi.fn() }))
vi.mock('@/composables/useRepositoryNavigation', () => ({ useRepositoryNavigation: () => navigation }))

const { useRepositoryStore } = await import('@/stores/repository')

enableAutoUnmount(afterEach)
afterEach(() => { vi.unstubAllGlobals(); clearGraphPins() })

const INDEXED_NAME = 'GcIndexedCommitGraph'
const LIST_NAME = 'GcCommitGraphList'
const REPO_PATH = '/tmp/next-git-gui'
const entry: StatusEntry = {
  path: 'src/main.ts', origPath: null, indexStatus: 'modified', worktreeStatus: 'unmodified',
}
const status: RepositoryStatus = {
  head: 'main', headSha: childCommit.sha, detached: false, entries: [entry, { ...entry, path: 'src/app.vue' }],
}
const branch = makeBranch('main', childCommit.sha)

beforeEach(() => {
  vi.resetAllMocks()
  commands.getCommitGraphRefsPage.mockImplementation(async (_path, request) => ({ status: 'ok', data: {
    snapshotId: request.snapshotId, refs: [], totalRefs: 0, nextOffset: null,
  } }))
  navigation.openPath.mockResolvedValue(undefined)
  navigation.openWorktree.mockResolvedValue(null)
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
  commands.listRebaseRecoveries.mockResolvedValue({ status: 'ok', data: { entries: [] } })
  localStorage.clear()
})

function mountPanel() {
  const pinia = createPinia()
  setActivePinia(pinia)
  const store = useRepositoryStore(pinia)
  const wrapper = mount(GcCommitGraphPanel, {
    props: { now: FIXTURE_NOW_MS },
    global: { plugins: [pinia], stubs: { GcIndexedCommitGraph: true, GcCommitGraphList: true } },
  })
  return { store, wrapper }
}

async function mountReorderPanel() {
  const oldest = { ...childCommit, sha: 'c'.repeat(40), parents: [rootCommit.sha], summary: 'Oldest' }
  const middle = { ...childCommit, sha: 'd'.repeat(40), parents: [oldest.sha], summary: 'Middle' }
  const head = { ...childCommit, sha: 'e'.repeat(40), parents: [middle.sha], summary: 'Head' }
  const plan = { upstreamOid: rootCommit.sha, headOid: head.sha, steps: [oldest, middle, head].map(commit => ({ action: 'pick' as const, commitOid: commit.sha, message: null })) }
  commands.buildRebasePlan.mockResolvedValue({ status: 'ok', data: plan })
  commands.parseRebasePlan.mockImplementation(async (_repo: string, candidate: RebasePlan) => ({ status: 'ok', data: candidate }))
  const { store, wrapper } = mountPanel()
  const upstream = { ...makeBranch('origin/main', rootCommit.sha, 'remoteBranch'), fullName: 'refs/remotes/origin/main' }
  const current = { ...makeBranch('feature', head.sha), isHead: true, upstream: upstream.name, ahead: plan.steps.length }
  store.$patch({ repoPath: REPO_PATH, commitGraph: [head, middle, oldest, rootCommit], branches: [current, upstream], loadState: 'ready' })
  await flushPromises()
  const graph = wrapper.getComponent({ name: INDEXED_NAME })
  expect(plan.steps.length).toBeGreaterThan(0)
  expect(graph.props('reorderableShas').size).toBe(plan.steps.length)
  return { graph, head, middle, oldest, plan }
}

describe('GcCommitGraphPanel', () => {
  it('keeps graph load failures out of the history surface', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, loadState: 'error',
      graphLoadError: { code: 'git', message: 'History failed' }, commitGraph: [childCommit] })
    await nextTick()

    expect(wrapper.find('[data-ui="graph.unavailable"]').exists()).toBe(false)
    expect(wrapper.findComponent({ name: INDEXED_NAME }).exists()).toBe(false)
    expect(wrapper.findComponent({ name: LIST_NAME }).exists()).toBe(false)
    expect(wrapper.text()).not.toContain('History failed')
  })

  it('controls indexed history insights from the column header', async () => {
    const { store, wrapper } = mountPanel()
    expect(wrapper.find('[data-ui="graph-insights.toggle"]').exists()).toBe(false)
    store.$patch({ repoPath: REPO_PATH, loadState: 'ready' })
    await nextTick()
    const toggle = wrapper.get('[data-ui="graph-insights.toggle"]')
    expect(toggle.element.closest('[data-graph-header]')).not.toBeNull()
    expect(toggle.attributes('aria-pressed')).toBe('false')
    await toggle.trigger('click')
    expect(toggle.attributes('aria-pressed')).toBe('true')
    expect(toggle.attributes('aria-label')).toBe(GRAPH_INSIGHTS_COPY.hide)
    const graph = wrapper.getComponent({ name: INDEXED_NAME })
    expect(graph.props('enabled')).toBe(true)
    graph.vm.$emit('insightsStatus', 'unavailable')
    await nextTick()
    expect(wrapper.get('[data-ui="graph-insights.unavailable"]').element.closest('[data-graph-header]')).not.toBeNull()
    await toggle.trigger('click')
    expect(graph.props('enabled')).toBe(false)
    expect(wrapper.find('[data-ui="graph-insights.unavailable"]').exists()).toBe(false)
  })

  it('retries a failed history page and clears the error after recovery', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit, rootCommit], commitGraphLayout: graphData([childCommit, rootCommit]).layout, loadState: 'ready' })
    await wrapper.setProps({ query: 'feature' })
    commands.getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: { code: 'internal', message: 'History page failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: {
        snapshotId: 'history-snapshot', refs: [], nodes: [], layout: [], openingRails: [],
        nextCursor: null, hasMore: false, truncation: null,
      } })
    wrapper.getComponent({ name: LIST_NAME }).vm.$emit('loadMore')
    await flushPromises()

    const messages = useMessagesStore().items
    const toasts = useToastStore().items
    expect(messages).toHaveLength(1)
    expect(messages[0]).toMatchObject({ severity: 'error', text: 'History page failed', count: 1 })
    expect(toasts).toHaveLength(1)
    expect(toasts[0]).toMatchObject({ key: messages[0]?.key, kind: 'error', message: 'History page failed', journaled: true })
    expect(wrapper.find('[data-ui="history-pages.retry"]').exists()).toBe(false)
    expect(messages[0]?.action).toBeDefined()
    await useMessagesStore().act(messages[0]!.id)
    await flushPromises()

    expect(commands.getCommitGraphPage).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-ui="history-pages.retry"]').exists()).toBe(false)
  })

  it('keeps page recovery in the message centre when the graph has no rows', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [], branches: [branch], loadState: 'ready' })
    await wrapper.setProps({ query: 'feature' })
    commands.getCommitGraphPage.mockResolvedValueOnce({ status: 'error', error: { code: 'internal', message: 'History page failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: {
        snapshotId: 'history-snapshot', refs: [], nodes: [], layout: [], openingRails: [],
        nextCursor: null, hasMore: false, truncation: null,
      } })
    seedGraphPin(REPO_PATH, branch.fullName)
    await flushPromises()

    expect(wrapper.findComponent({ name: LIST_NAME }).exists()).toBe(false)
    expect(wrapper.find('[data-ui="history-pages.retry"]').exists()).toBe(false)
    const message = useMessagesStore().items[0]
    expect(message?.action).toBeDefined()
    await useMessagesStore().act(message!.id)
    await flushPromises()

    expect(commands.getCommitGraphPage).toHaveBeenCalledTimes(2)
    expect(wrapper.find('[data-ui="history-pages.retry"]').exists()).toBe(false)
  })

  it('submits a Ctrl drag as a validated rebase plan and keeps a pause recoverable', async () => {
    const { graph, oldest, middle, head } = await mountReorderPanel()
    commands.executeRebasePlan.mockResolvedValue({ status: 'ok', data: {
      sequencerHeadOid: middle.sha, appliedStepCount: 1,
      pause: { sequencerPath: '/retained/reorder', editCommitOid: head.sha, nextStepIndex: 2 },
    } })
    graph.vm.$emit('reorder', { sourceSha: oldest.sha, targetSha: head.sha, before: true })
    await flushPromises()
    expect(commands.parseRebasePlan).toHaveBeenCalledTimes(1)
    const submitted = commands.parseRebasePlan.mock.calls[0]![1] as RebasePlan
    expect(submitted.steps.map(step => step.commitOid)).toEqual([middle.sha, head.sha, oldest.sha])
    expect(commands.executeRebasePlan).toHaveBeenCalledWith(REPO_PATH, submitted)
    expect(useRebaseStore().sessionFor(REPO_PATH).execution?.pause?.sequencerPath).toBe('/retained/reorder')
  })

  it('publishes one recovery load failure for a reordered commit', async () => {
    const message = 'Could not load rebase recoveries'
    const code = 'recovery_failed'
    commands.listRebaseRecoveries.mockResolvedValue({ status: 'error', error: { code, message } })
    const { graph, oldest, head } = await mountReorderPanel()

    graph.vm.$emit('reorder', { sourceSha: oldest.sha, targetSha: head.sha, before: true })
    await flushPromises()

    expect(commands.listRebaseRecoveries).toHaveBeenCalledTimes(1)
    expect(commands.executeRebasePlan).not.toHaveBeenCalled()
    const entries = useMessagesStore().items
    expect(entries.length).toBeGreaterThan(0)
    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({
      identity: { kind: 'message', subject: JSON.stringify([REPO_PATH, 'discover', null]) },
      severity: 'error', text: message, count: 1,
    })
  })

  it('publishes one plan execution failure for a reordered commit', async () => {
    const message = 'Could not execute the reordered plan'
    const code = 'execution_failed'
    commands.executeRebasePlan.mockResolvedValue({ status: 'error', error: { code, message } })
    const { graph, oldest, head } = await mountReorderPanel()

    graph.vm.$emit('reorder', { sourceSha: oldest.sha, targetSha: head.sha, before: true })
    await flushPromises()

    expect(commands.parseRebasePlan).toHaveBeenCalledTimes(1)
    expect(commands.executeRebasePlan).toHaveBeenCalledTimes(1)
    const entries = useMessagesStore().items
    expect(entries.length).toBeGreaterThan(0)
    expect(entries).toHaveLength(1)
    expect(entries[0]).toMatchObject({
      identity: { kind: 'message', subject: JSON.stringify([REPO_PATH, 'execute', null]) },
      severity: 'error', text: message, count: 1,
    })
  })

  it('passes real WIP snapshots into the virtualized list only when ready', async () => {
    const { store, wrapper } = mountPanel()
    expect(wrapper.findComponent(GcCommitGraphHeader).exists()).toBe(true)
    expect(wrapper.findComponent({ name: INDEXED_NAME }).exists()).toBe(false)
    store.$patch({ repoPath: REPO_PATH, loadState: 'loading', status })
    await nextTick()
    expect(wrapper.findComponent({ name: LIST_NAME }).exists()).toBe(false)
    expect(wrapper.getComponent({ name: INDEXED_NAME }).props('worktrees')).toEqual([])
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit, rootCommit], commitGraphLayout: graphData([childCommit, rootCommit]).layout, loadState: 'ready', status })
    await nextTick()
    expect(status.entries.length).toBeGreaterThan(0)
    const rows = wrapper.getComponent({ name: INDEXED_NAME }).props('worktrees')
    expect(rows).toHaveLength(1)
    expect(rows[0]).toMatchObject({ path: REPO_PATH, headOid: childCommit.sha, changeCount: status.entries.length, isCurrent: true })
  })

  it('feeds the virtualized list the graph, its refs and the selection', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit, rootCommit], commitGraphLayout: graphData([childCommit, rootCommit]).layout, branches: [branch], selectedSha: childCommit.sha, loadState: 'ready' })
    await nextTick()

    const list = wrapper.getComponent({ name: INDEXED_NAME })
    expect(list.props('commits')).toEqual([childCommit, rootCommit])
    expect(list.props('selectedSha')).toBe(childCommit.sha)
    expect(list.props('now')).toBe(FIXTURE_NOW_MS)
    const refsBySha = list.props('refsBySha')
    expect(refsBySha).toBeInstanceOf(Map)
    expect(store.refsBySha.get(childCommit.sha)).toEqual([branch])
  })

  it('asks the store to select the commit the list reports', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit, rootCommit], commitGraphLayout: graphData([childCommit, rootCommit]).layout, loadState: 'ready', status })
    await nextTick()
    expect(store.selectedSha).toBeNull()

    wrapper.getComponent({ name: INDEXED_NAME }).vm.$emit('select', childCommit.sha)
    await flushPromises()

    expect(store.selectedSha).toBe(childCommit.sha)
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    expect(commands.listDiffFiles).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'treeToTree', oldSha: rootCommit.sha, newSha: childCommit.sha,
    }, expect.objectContaining({ queryKey: expect.any(String) }))
    expect(wrapper.getComponent({ name: INDEXED_NAME }).props('selectedSha')).toBe(childCommit.sha)
  })

  it('inspects worktree WIP without loading a different repository or clearing commit context', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, loadState: 'ready', status, selectedSha: childCommit.sha, selectedPath: 'src/main.ts' })
    const load = vi.spyOn(store, 'loadRepository')
    await nextTick()
    wrapper.getComponent({ name: INDEXED_NAME }).vm.$emit('inspectWorktree', '/work/another')
    expect(wrapper.emitted('inspectWorktree')).toEqual([['/work/another']])
    expect(store.repoPath).toBe(REPO_PATH)
    expect(store.selectedSha).toBe(childCommit.sha)
    expect(store.selectedPath).toBe('src/main.ts')
    expect(load).not.toHaveBeenCalled()
    expect(commands.listDiffFiles).not.toHaveBeenCalled()
  })

  it('routes search to the graph list and restores indexed history with worktree selection', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, loadState: 'ready' })
    await nextTick()
    expect(wrapper.findComponent({ name: INDEXED_NAME }).exists()).toBe(true)
    expect(wrapper.findComponent({ name: LIST_NAME }).exists()).toBe(false)
    await wrapper.setProps({ query: 'feature', selectedWorktree: '/work/feature' })
    expect(wrapper.findComponent({ name: INDEXED_NAME }).exists()).toBe(false)
    const list = wrapper.getComponent({ name: LIST_NAME })
    expect(list.props('query')).toBe('feature')
    expect(list.props('selectedWorktree')).toBe('/work/feature')
    expect(list.props('repositoryKey')).toBe(REPO_PATH)
    list.vm.$emit('inspectWorktree', '/work/feature')
    expect(wrapper.emitted('inspectWorktree')).toEqual([['/work/feature']])
    await wrapper.setProps({ query: '  ' })
    expect(wrapper.findComponent({ name: LIST_NAME }).exists()).toBe(false)
    const indexed = wrapper.getComponent({ name: INDEXED_NAME })
    expect(indexed.props('selectedWorktree')).toBe('/work/feature')
    expect(indexed.props('commits')).toEqual([childCommit])
  })

  it('has no manual history-loading toolbar', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, loadState: 'ready' })
    await nextTick()
    expect(wrapper.findComponent(GcCommitGraphHeader).exists()).toBe(true)
    expect(wrapper.text()).not.toMatch(/Load more history|Locate commit|Restart history|Cancel loading/)
    expect(wrapper.find('[data-graph-overflow-summary]').exists()).toBe(false)
  })

  it('coalesces viewport width updates while preserving header alignment and cancelling unmounted work', async () => {
    const observers: ResizeObserverCallback[] = []
    const frames = new Map<number, FrameRequestCallback>()
    let sequence = 0
    const disconnect = vi.fn()
    vi.stubGlobal('ResizeObserver', class {
      constructor(callback: ResizeObserverCallback) { observers.push(callback) }
      observe = vi.fn()
      disconnect = disconnect
    })
    vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => {
      const id = ++sequence
      frames.set(id, callback)
      return id
    })
    const cancel = vi.fn((id: number) => { frames.delete(id) })
    vi.stubGlobal('cancelAnimationFrame', cancel)
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, loadState: 'ready' })
    await nextTick()
    expect(observers).toHaveLength(1)
    const header = wrapper.getComponent(GcCommitGraphHeader)
    const initial = { ...header.props('widths') }
    let width = 900
    const readWidth = vi.fn(() => width)
    const panelElement = wrapper.element
    Object.defineProperty(panelElement, 'clientWidth', { configurable: true, get: readWidth })
    const deliver = () => observers[0]!([{ target: panelElement } as ResizeObserverEntry], {} as ResizeObserver)
    deliver()
    width = 1600
    deliver()
    expect(frames.size).toBe(1)
    expect(readWidth).not.toHaveBeenCalled()
    expect(header.props('widths')).toEqual(initial)
    const pending = [...frames.values()]
    frames.clear()
    for (const callback of pending) callback(performance.now())
    await nextTick()
    expect(readWidth).toHaveBeenCalledTimes(1)
    expect(header.props('widths')).not.toEqual(initial)
    expect(wrapper.getComponent({ name: INDEXED_NAME }).props('widths')).toEqual(header.props('widths'))
    deliver()
    expect(frames.size).toBe(1)
    wrapper.unmount()
    expect(frames.size).toBe(0)
    expect(cancel).toHaveBeenCalledTimes(1)
    expect(disconnect).toHaveBeenCalledTimes(1)
    deliver()
    expect(frames.size).toBe(0)
    expect(readWidth).toHaveBeenCalledTimes(1)
  })

  it('keeps header and virtualized rows aligned after resizing a column', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, loadState: 'ready' })
    await nextTick()
    const header = wrapper.getComponent(GcCommitGraphHeader)
    header.vm.$emit('resize', 'refs', 240)
    await nextTick()
    const widths = header.props('widths')
    expect(widths).toBeDefined()
    if (widths === undefined) throw new Error('The graph header must receive shared widths')
    expect(widths.refs).toBe(240)
    expect(wrapper.getComponent({ name: INDEXED_NAME }).props('widths')).toEqual(widths)
  })

  it('wires railWidth from indexed graph to requiredRail and updates on mode switch without stale min', async () => {
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, loadState: 'ready' })
    await nextTick()
    const indexed = wrapper.getComponent({ name: INDEXED_NAME })
    const header = wrapper.getComponent(GcCommitGraphHeader)
    expect(header.props('requiredRail')).toBe(GRAPH_COLUMN_MINIMUMS.graph)
    expect(header.props('widths')?.graph).toBe(GRAPH_COLUMN_DEFAULTS.graph)

    indexed.vm.$emit('railWidth', 144)
    await nextTick()
    expect(header.props('requiredRail')).toBe(144)
    expect(header.props('widths')?.graph).toBe(COMMIT_GRAPH_MAX_RAIL_WIDTH_PX)
    expect(indexed.props('widths').graph).toBe(COMMIT_GRAPH_MAX_RAIL_WIDTH_PX)

    await wrapper.setProps({ query: 'feature' })
    expect(wrapper.findComponent({ name: INDEXED_NAME }).exists()).toBe(false)
    const list = wrapper.getComponent({ name: LIST_NAME })
    list.vm.$emit('railWidth', 80)
    await nextTick()
    expect(header.props('requiredRail')).toBe(80)
    expect(header.props('widths')?.graph).toBe(80)

    await wrapper.setProps({ query: '' })
    expect(wrapper.findComponent({ name: LIST_NAME }).exists()).toBe(false)
    const restored = wrapper.getComponent({ name: INDEXED_NAME })
    restored.vm.$emit('railWidth', 80)
    await nextTick()
    expect(header.props('requiredRail')).toBe(80)
    expect(header.props('widths')?.graph).toBe(80)
  })
})

describe('graph ref actions', () => {
  async function ready() {
    const { store, wrapper } = mountPanel()
    const candidate = makeBranch('candidate', childCommit.sha)
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, branches: [candidate], loadState: 'ready', worktreeLoadState: 'ready', status })
    await nextTick()
    const list = wrapper.getComponent({ name: INDEXED_NAME })
    const request = { repositoryKey: REPO_PATH, contextKey: list.props('contextKey'), sha: childCommit.sha, fullName: candidate.fullName, worktreePath: null }
    return { store, wrapper, list, request, candidate }
  }

  it('does not show a pending worktree refusal after its tab closes', async () => {
    const { store, wrapper } = await ready()
    const workspace = useWorkspaceStore()
    const tabId = workspace.openRepositoryTab(REPO_PATH)
    store.$patch({ repoPath: REPO_PATH, commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, loadState: 'ready', worktreeLoadState: 'ready', status,
      worktreeRows: [{ worktree: { path: '/linked', branchName: 'candidate', headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }, state: null, error: null }] })
    await nextTick()
    const list = wrapper.getComponent({ name: INDEXED_NAME })
    let finish!: (failure: { code: string; message: string }) => void
    navigation.openWorktree.mockImplementation(() => new Promise(resolve => { finish = resolve }))

    list.vm.$emit('openWorktree', { path: '/linked', repositoryKey: REPO_PATH, contextKey: list.props('contextKey') })
    expect(navigation.openWorktree).toHaveBeenCalledTimes(1)
    wrapper.unmount()
    workspace.closeTab(tabId)
    finish({ code: 'repository_not_in_session', message: 'Repository is not open in this session.' })
    await flushPromises()

    expect(useToastStore().items).toHaveLength(0)
  })

  it('switches an explicitly requested live ref using the existing guarded action', async () => {
    const { store, wrapper, list, request, candidate } = await ready()
    const checkout = vi.spyOn(store, 'checkoutBranch').mockImplementation(async () => {
      store.branches = [{ ...candidate, isHead: true }]
      return true
    })
    expect(checkout).not.toHaveBeenCalled()
    list.vm.$emit('switchRef', request)
    await flushPromises()
    expect(checkout).toHaveBeenCalledTimes(1)
    expect(checkout).toHaveBeenCalledWith(candidate.fullName)
    expect(wrapper.emitted('select')).toEqual([[childCommit.sha]])
  })

  it('routes inline WIP opening through admission and rejects stale or current-workspace requests', async () => {
    const { store, wrapper, list, request, candidate } = await ready()
    store.worktreeRows = [{ worktree: { path: '/linked', branchName: candidate.name, headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }, state: null, error: null }]
    await nextTick()
    const opening = { path: '/linked', repositoryKey: REPO_PATH, contextKey: request.contextKey }
    list.vm.$emit('openWorktree', { ...opening, contextKey: 'old-owner' })
    list.vm.$emit('openWorktree', { ...opening, path: REPO_PATH })
    await flushPromises()
    expect(navigation.openWorktree).not.toHaveBeenCalled()
    list.vm.$emit('openWorktree', opening)
    await flushPromises()
    expect(navigation.openWorktree).toHaveBeenCalledTimes(1)
    expect(navigation.openWorktree).toHaveBeenCalledWith(REPO_PATH, '/linked')
    expect(wrapper.emitted('inspectWorktree')).toBeUndefined()
  })

  it('routes an occupied ref to its exact worktree and refuses checkout', async () => {
    const { store, list, request, candidate } = await ready()
    store.worktreeRows = [{ worktree: { path: '/linked', branchName: candidate.name, headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }, state: null, error: null }]
    await nextTick()
    const checkout = vi.spyOn(store, 'checkoutBranch')
    const occupied = { ...request, worktreePath: '/linked' }
    list.vm.$emit('switchRef', occupied)
    await flushPromises()
    expect(checkout).not.toHaveBeenCalled()
    list.vm.$emit('openRefWorktree', occupied)
    await flushPromises()
    expect(navigation.openWorktree).toHaveBeenCalledTimes(1)
    expect(navigation.openWorktree).toHaveBeenCalledWith(REPO_PATH, '/linked')
    expect(checkout).not.toHaveBeenCalled()
  })

  it('surfaces the admission refusal for an occupied worktree without navigating', async () => {
    const { store, list, request, candidate } = await ready()
    store.worktreeRows = [{ worktree: { path: '/linked', branchName: candidate.name, headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }, state: null, error: null }]
    await nextTick()
    navigation.openWorktree.mockResolvedValue({ code: 'repository_not_in_session', message: 'Repository is not open in this session.' })
    const occupied = { ...request, worktreePath: '/linked' }
    list.vm.$emit('openRefWorktree', occupied)
    await flushPromises()
    expect(navigation.openWorktree).toHaveBeenCalledWith(REPO_PATH, '/linked')
    expect(list.props('refActionError')).toBe('Repository is not open in this session.')
    const published = useMessagesStore().items.filter(item => item.text === 'Repository is not open in this session.')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('rejects old generation, moved ref, mismatched worktree and busy requests', async () => {
    const { store, list, request, candidate } = await ready()
    const checkout = vi.spyOn(store, 'checkoutBranch')
    store.loadGeneration += 1
    await nextTick()
    list.vm.$emit('switchRef', request)
    const current = { ...request, contextKey: list.props('contextKey') }
    store.branches = [{ ...candidate, targetSha: rootCommit.sha }]
    list.vm.$emit('switchRef', current)
    store.branches = [candidate]
    list.vm.$emit('openRefWorktree', { ...current, worktreePath: '/invented' })
    store.stagingPending = { fixture: true }
    list.vm.$emit('switchRef', current)
    await flushPromises()
    expect(checkout).not.toHaveBeenCalled()
    expect(navigation.openWorktree).not.toHaveBeenCalled()
  })

  it('keeps dirty refusal visible and prevents a second pending action', async () => {
    const { store, list, request } = await ready()
    let finish!: (result: boolean) => void
    const checkout = vi.spyOn(store, 'checkoutBranch').mockImplementation(() => new Promise(resolve => { finish = resolve }))
    list.vm.$emit('switchRef', request)
    await nextTick()
    expect(list.props('refActionPending')).toBe(true)
    list.vm.$emit('switchRef', request)
    expect(checkout).toHaveBeenCalledTimes(1)
    store.branchCheckoutError = { code: 'checkout', message: 'Local changes would be overwritten' }
    finish(false)
    await flushPromises()
    expect(list.props('refActionPending')).toBe(false)
    expect(list.props('refActionError')).toBe('Local changes would be overwritten')
    const published = useMessagesStore().items.filter(item => item.text === 'Local changes would be overwritten')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('does not select an old ref after a repository switch', async () => {
    const { store, wrapper, list, request } = await ready()
    let finish!: (result: boolean) => void
    vi.spyOn(store, 'checkoutBranch').mockImplementation(() => new Promise(resolve => { finish = resolve }))
    list.vm.$emit('switchRef', request)
    store.repoPath = '/other'
    await nextTick()
    finish(true)
    await flushPromises()
    expect(wrapper.emitted('select')).toBeUndefined()
  })
})

describe('graph commit actions', () => {
  beforeEach(() => { clearGraphPins() })
  const headBranch = { ...branch, isHead: true }
  const mergeCommit = { ...childCommit, sha: 'c'.repeat(40), parents: [childCommit.sha, rootCommit.sha] }

  function consequence(blockers: ConsequenceBlocker[] = []): OperationConsequence {
    return {
      operation: { kind: 'dropCommit', commitOid: childCommit.sha },
      discardedCommits: [], deletedRefs: [], discardedPaths: [], changedPaths: [], removedWorktreePaths: [],
      truncated: false, blockers,
    }
  }

  async function ready(commitGraph = [childCommit, rootCommit]) {
    commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData(commitGraph) })
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [headBranch] })
    commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: status })
    commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [] })
    const { store, wrapper } = mountPanel()
    store.$patch({ repoPath: REPO_PATH, commitGraph, commitGraphLayout: graphData(commitGraph).layout, branches: [headBranch], loadState: 'ready', worktreeLoadState: 'ready', status })
    await nextTick()
    const list = wrapper.getComponent({ name: INDEXED_NAME })
    function act(action: EmittedCommitAction, sha = childCommit.sha, fullName: string | null = headBranch.fullName): void {
      list.vm.$emit('commitAction', { repositoryKey: REPO_PATH, contextKey: list.props('contextKey'), sha, fullName, action })
    }
    return { store, wrapper, list, act }
  }

  function confirmationOf(wrapper: ReturnType<typeof mountPanel>['wrapper']) {
    const modal = wrapper.findComponent(GcDestructiveConfirmation)
    expect(modal.exists()).toBe(true)
    return modal
  }

  it('previews a hard reset before it resets, and resets only after the preview is confirmed', async () => {
    commands.previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: consequence() })
    commands.resetBranch.mockResolvedValue({ status: 'ok', data: { commitOid: childCommit.sha } })
    const { wrapper, act } = await ready()

    act(COMMIT_ACTION_IDS.resetHard)
    await flushPromises()
    expect(commands.previewDestructiveOperation).toHaveBeenCalledTimes(1)
    expect(commands.previewDestructiveOperation).toHaveBeenCalledWith(REPO_PATH, { kind: 'resetHard', branchName: headBranch.name, targetOid: childCommit.sha })
    expect(commands.resetBranch).not.toHaveBeenCalled()

    confirmationOf(wrapper).vm.$emit('confirm')
    await flushPromises()
    expect(commands.resetBranch).toHaveBeenCalledTimes(1)
    expect(commands.resetBranch).toHaveBeenCalledWith(REPO_PATH, { branchName: headBranch.name, targetOid: childCommit.sha, targetExpression: null, mode: 'hard' })
  })

  it('publishes one failure when a confirmed hard reset is refused', async () => {
    const message = 'The branch moved before the reset'
    commands.previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: consequence() })
    commands.resetBranch.mockResolvedValue({ status: 'error', error: { code: 'reset_refused', message } })
    const { wrapper, act } = await ready()

    act(COMMIT_ACTION_IDS.resetHard)
    await flushPromises()
    confirmationOf(wrapper).vm.$emit('confirm')
    await flushPromises()

    expect(commands.resetBranch).toHaveBeenCalledTimes(1)
    expect(confirmationOf(wrapper).props('error')).toMatchObject({ message })
    const failures = useMessagesStore().items.filter(item => item.severity === 'error')
    expect(failures.length).toBeGreaterThan(0)
    expect(failures).toHaveLength(1)
    expect(failures[0]).toMatchObject({ key: JSON.stringify(['commit-action', REPO_PATH, 'reset-branch', headBranch.name]), text: message, count: 1 })
  })

  it('refuses to drop a commit the engine reports blockers for, even when confirm is pressed', async () => {
    const blockers: ConsequenceBlocker[] = [{ kind: 'dirtyWorktree' }]
    commands.previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: consequence(blockers) })
    const { wrapper, act } = await ready()

    act(COMMIT_ACTION_IDS.drop)
    await flushPromises()
    expect(blockers.length).toBeGreaterThan(0)
    expect(commands.previewDestructiveOperation).toHaveBeenCalledWith(REPO_PATH, { kind: 'dropCommit', commitOid: childCommit.sha })
    const modal = confirmationOf(wrapper)
    expect(modal.props('consequence')?.blockers).toEqual(blockers)
    modal.vm.$emit('confirm')
    await flushPromises()
    expect(commands.applyHistoryEdit).not.toHaveBeenCalled()
  })

  it('drops through HistoryEdit once a blocker-free preview is confirmed', async () => {
    commands.previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: consequence() })
    commands.applyHistoryEdit.mockResolvedValue({ status: 'ok', data: { steps: [], conflicts: [] } })
    const { wrapper, act } = await ready()
    act(COMMIT_ACTION_IDS.drop)
    await flushPromises()
    expect(commands.applyHistoryEdit).not.toHaveBeenCalled()
    confirmationOf(wrapper).vm.$emit('confirm')
    await flushPromises()
    expect(commands.applyHistoryEdit).toHaveBeenCalledWith(REPO_PATH, { kind: 'drop', commitOid: childCommit.sha })
  })

  it('dispatches the selected root commit through the shared cherry-pick store', async () => {
    const { act } = await ready()
    const run = vi.spyOn(useCherryPickStore(), 'run').mockResolvedValue(true)
    act(COMMIT_ACTION_IDS.cherryPick, rootCommit.sha, null)
    await flushPromises()
    expect(run).toHaveBeenCalledTimes(1)
    expect(run).toHaveBeenCalledWith(REPO_PATH, 'pick', [rootCommit.sha])
  })

  it('rejects cherry-pick of a merge even when an action bypasses the menu', async () => {
    const { act } = await ready([mergeCommit, childCommit, rootCommit])
    const run = vi.spyOn(useCherryPickStore(), 'run').mockResolvedValue(true)
    act(COMMIT_ACTION_IDS.cherryPick, mergeCommit.sha, null)
    await flushPromises()
    expect(run).not.toHaveBeenCalled()
    const failures = useMessagesStore().items
    expect(failures.length).toBeGreaterThan(0)
    expect(failures.some(message => message.severity === 'error')).toBe(true)
  })

  it('builds revert mainline candidates from the loaded graph parents without extra IPC', async () => {
    commands.previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: consequence() })
    commands.revertCommit.mockResolvedValue({ status: 'ok', data: { commitOid: mergeCommit.sha } })
    const { wrapper, act } = await ready([mergeCommit, childCommit, rootCommit])

    act(COMMIT_ACTION_IDS.revert, mergeCommit.sha)
    await flushPromises()
    const candidates = confirmationOf(wrapper).props('mainlineCandidates')
    expect(mergeCommit.parents.length).toBeGreaterThan(1)
    expect(candidates).toHaveLength(mergeCommit.parents.length)
    expect(candidates.map((candidate) => [candidate.index, candidate.oid, candidate.summary])).toEqual([
      [FIRST_MAINLINE_PARENT_INDEX, childCommit.sha, childCommit.summary],
      [FIRST_MAINLINE_PARENT_INDEX + 1, rootCommit.sha, rootCommit.summary],
    ])
    expect(commands.revertCommit).not.toHaveBeenCalled()

    confirmationOf(wrapper).vm.$emit('confirm')
    await flushPromises()
    expect(commands.revertCommit).toHaveBeenCalledWith(REPO_PATH, { commitOid: mergeCommit.sha, mainlineParentIndex: FIRST_MAINLINE_PARENT_INDEX })
  })

  it('keeps one warning while selecting another merge revert mainline', async () => {
    commands.previewDestructiveOperation.mockResolvedValue({ status: 'ok', data: consequence() })
    const { wrapper, act } = await ready([mergeCommit, childCommit, rootCommit])

    act(COMMIT_ACTION_IDS.revert, mergeCommit.sha)
    await flushPromises()
    expect(mergeCommit.parents.length).toBeGreaterThan(1)

    const nextMainline = FIRST_MAINLINE_PARENT_INDEX + 1
    confirmationOf(wrapper).vm.$emit('update:selectedMainlineIndex', nextMainline)
    await flushPromises()

    expect(commands.previewDestructiveOperation).toHaveBeenCalledTimes(2)
    expect(commands.previewDestructiveOperation).toHaveBeenNthCalledWith(2, REPO_PATH,
      { kind: 'revertCommit', commitOid: mergeCommit.sha, mainlineParentIndex: nextMainline })
    const warnings = useMessagesStore().items.filter(item => item.severity === 'warning'
      && item.text === DESTRUCTIVE_CONFIRMATION_COPY.warning)
    expect(warnings).toHaveLength(1)
    expect(warnings[0]).toMatchObject({ count: 1 })
  })

  it('resets soft and mixed directly and moves a commit toward the older end of the rebase plan', async () => {
    commands.resetBranch.mockResolvedValue({ status: 'ok', data: { commitOid: childCommit.sha } })
    commands.applyHistoryEdit.mockResolvedValue({ status: 'ok', data: { steps: [], conflicts: [] } })
    const { act } = await ready()

    act(COMMIT_ACTION_IDS.resetSoft)
    await flushPromises()
    act(COMMIT_ACTION_IDS.resetMixed)
    await flushPromises()
    act(COMMIT_ACTION_IDS.moveDown)
    await flushPromises()

    expect(commands.previewDestructiveOperation).not.toHaveBeenCalled()
    expect(commands.resetBranch).toHaveBeenCalledTimes(2)
    expect(commands.resetBranch).toHaveBeenNthCalledWith(1, REPO_PATH, { branchName: headBranch.name, targetOid: childCommit.sha, targetExpression: null, mode: 'soft' })
    expect(commands.resetBranch).toHaveBeenNthCalledWith(2, REPO_PATH, { branchName: headBranch.name, targetOid: childCommit.sha, targetExpression: null, mode: 'mixed' })
    expect(commands.applyHistoryEdit).toHaveBeenCalledWith(REPO_PATH, { kind: 'move', commitOid: childCommit.sha, direction: MOVE_COMMIT_DOWN_DIRECTION })
    expect(MOVE_COMMIT_DOWN_DIRECTION).toBe('older')
  })

  it('compares the commit tree against the working directory through the diff target', async () => {
    const { store, act } = await ready()
    act(COMMIT_ACTION_IDS.compare)
    await flushPromises()
    expect(store.selectedSha).toBeNull()
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    expect(commands.listDiffFiles).toHaveBeenCalledWith(REPO_PATH, { kind: 'treeToWorkdir', sha: childCommit.sha }, expect.objectContaining({ queryKey: expect.any(String) }))
  })

  it('pins and unpins the ref on the row without mutating it, and feeds the pin to the list', async () => {
    const { list, act } = await ready()
    expect(list.props('pinnedRef')).toBeNull()
    act(COMMIT_ACTION_IDS.pin)
    await nextTick()
    expect(list.props('pinnedRef')).toBe(headBranch.fullName)
    expect(list.props('pinnedSha')).toBe(childCommit.sha)
    act(COMMIT_ACTION_IDS.pin)
    await nextTick()
    expect(list.props('pinnedRef')).toBeNull()
    expect(list.props('pinnedSha')).toBeNull()
    expect(commands.resetBranch).not.toHaveBeenCalled()
    expect(commands.applyHistoryEdit).not.toHaveBeenCalled()
    expect(commands.createBranch).not.toHaveBeenCalled()
  })

  it('refuses to pin a row that carries no ref', async () => {
    const { act } = await ready()
    act(COMMIT_ACTION_IDS.pin, childCommit.sha, null)
    await nextTick()
    const published = useMessagesStore().items.filter(item => item.text === COMMIT_ACTION_COPY.refusals.pinWithoutRef)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
  })

  it('creates a branch from the prompt the create-branch entry opens', async () => {
    commands.createBranch.mockResolvedValue({ status: 'ok', data: null })
    const { act } = await ready()
    act(COMMIT_ACTION_IDS.createBranch)
    await nextTick()
    await typePrompt('feature/pin')
    await clickPrompt()
    expect(commands.createBranch).toHaveBeenCalledTimes(1)
    expect(commands.createBranch).toHaveBeenCalledWith(REPO_PATH, { branchName: 'feature/pin', startPoint: childCommit.sha })
    expect(document.body.querySelector('[data-ui="commit-prompt.text"]')).toBeNull()
  })

  it('checks out a bare commit through the detached IPC command', async () => {
    commands.checkoutCommit.mockResolvedValue({ status: 'ok', data: {
      headOid: childCommit.sha, branchName: null, refusalReason: null,
    } })
    const { act } = await ready()
    act(COMMIT_ACTION_IDS.checkoutCommit, childCommit.sha, null)
    await flushPromises()
    expect(commands.checkoutCommit).toHaveBeenCalledTimes(1)
    expect(commands.checkoutCommit).toHaveBeenCalledWith(REPO_PATH, childCommit.sha)
    expect(commands.checkoutBranch).not.toHaveBeenCalled()
  })

  it('creates a detached worktree from a bare commit after receiving a name and relative path', async () => {
    commands.addDetachedWorktree.mockResolvedValue({ status: 'ok', data: {} })
    const { act } = await ready()
    act(COMMIT_ACTION_IDS.createWorktree, childCommit.sha, null)
    await nextTick()
    await typePrompt('review-commit', 'review-commit')
    await clickPrompt()
    expect(commands.addDetachedWorktree).toHaveBeenCalledTimes(1)
    expect(commands.addDetachedWorktree).toHaveBeenCalledWith(REPO_PATH, 'review-commit', 'review-commit', childCommit.sha)
  })

  it('applies patch text from the commit row through the existing IPC command', async () => {
    commands.applyPatch.mockResolvedValue({ status: 'ok', data: { appliedPaths: ['history.txt'], conflictedPaths: [], skippedPaths: [] } })
    const { act } = await ready()
    act(COMMIT_ACTION_IDS.applyPatch, childCommit.sha, null)
    await nextTick()
    await typePrompt('diff --git a/history.txt b/history.txt')
    await clickPrompt()
    expect(commands.applyPatch).toHaveBeenCalledTimes(1)
    expect(commands.applyPatch).toHaveBeenCalledWith(REPO_PATH, { patchText: 'diff --git a/history.txt b/history.txt' })
  })

  it('copies the generated patch for the selected bare commit', async () => {
    const patch = 'From commit\ndiff --git a/history.txt b/history.txt\n'
    const writeText = vi.fn().mockResolvedValue(undefined)
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } })
    commands.createPatchFromCommit.mockResolvedValue({ status: 'ok', data: patch })
    const { act } = await ready()
    act(COMMIT_ACTION_IDS.createPatch, childCommit.sha, null)
    await flushPromises()
    expect(commands.createPatchFromCommit).toHaveBeenCalledTimes(1)
    expect(commands.createPatchFromCommit).toHaveBeenCalledWith(REPO_PATH, childCommit.sha)
    expect(writeText).toHaveBeenCalledWith(patch)
  })


  it('sends only the annotation message and surfaces engine identity failures', async () => {
    const message = 'configure repository user.name and user.email before creating an annotated tag'
    commands.createTag.mockResolvedValue({ status: 'error', error: { code: 'validation', message } })
    const { act } = await ready()
    act(COMMIT_ACTION_IDS.annotatedTag)
    await nextTick()
    await typePrompt('v1.0.0', 'Release one')
    await clickPrompt()
    expect(commands.getCommitIdentity).not.toHaveBeenCalled()
    expect(commands.createTag).toHaveBeenCalledWith(REPO_PATH, {
      tagName: 'v1.0.0', targetOid: childCommit.sha, annotation: { message: 'Release one' },
    })
    expect(useMessagesStore().items.at(-1)?.text).toBe(message)
  })

  it('ignores a commit action addressed to a stale repository scope', async () => {
    const { list, store } = await ready()
    const staleKey = list.props('contextKey')
    store.loadGeneration += 1
    await nextTick()
    expect(list.props('contextKey')).not.toBe(staleKey)
    list.vm.$emit('commitAction', { repositoryKey: REPO_PATH, contextKey: staleKey, sha: childCommit.sha, fullName: null, action: COMMIT_ACTION_IDS.drop })
    list.vm.$emit('commitAction', { repositoryKey: '/other', contextKey: list.props('contextKey'), sha: childCommit.sha, fullName: null, action: COMMIT_ACTION_IDS.drop })
    await flushPromises()
    expect(commands.previewDestructiveOperation).not.toHaveBeenCalled()
    expect(commands.applyHistoryEdit).not.toHaveBeenCalled()
  })
})

async function typePrompt(text: string, annotation: string | null = null): Promise<void> {
  const field = document.body.querySelector('[data-ui="commit-prompt.text"]')
  if (!(field instanceof HTMLInputElement) && !(field instanceof HTMLTextAreaElement)) throw new Error(HISTORY_ACTION_COPY.refusals.incompleteInput)
  field.value = text
  field.dispatchEvent(new Event('input'))
  if (annotation !== null) {
    const note = document.body.querySelector('[data-ui="commit-prompt.annotation"]')
    if (!(note instanceof HTMLTextAreaElement)) throw new Error(HISTORY_ACTION_COPY.refusals.incompleteInput)
    note.value = annotation
    note.dispatchEvent(new Event('input'))
  }
  await nextTick()
}

async function clickPrompt(): Promise<void> {
  const submit = document.body.querySelector('[data-ui="commit-prompt.submit"]')
  if (!(submit instanceof HTMLElement)) throw new Error(HISTORY_ACTION_COPY.refusals.incompleteInput)
  submit.click()
  await flushPromises()
}
