import { SHORT_OID_LENGTH } from '@/constants/oid'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, h, nextTick } from 'vue'

import { childCommit, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcIndexedCommitGraph from '@/components/organisms/GcIndexedCommitGraph.vue'
import GcRebasePanel from '@/components/organisms/GcRebasePanel.vue'
import GcRebaseModeBar from '@/components/organisms/GcRebaseModeBar.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import { REBASE_MODE_SURFACE, REPOSITORY_HEADER_COMPACT_BELOW_PX, REPOSITORY_HEADER_COPY, REPOSITORY_VIEW_TABS } from '@/constants/repositoryHeader'
import { CONFLICT_COPY } from '@/constants/conflict'
import { INDEX_COPY } from '@/constants/indexedHistory'
import { HISTORY_SEARCH_COPY } from '@/constants/historySearch'
import { COMMIT_ACTION_IDS } from '@/constants/commitActions'
import { REF_ICONS, REPOSITORY_SURFACES } from '@/constants/repositoryView'
import { WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import { useCherryPickStore } from '@/stores/cherryPick'
import { useRebaseStore } from '@/stores/rebase'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useShellStore } from '@/stores/shell'
import type { StatusEntry } from '@/types/generated/bindings'
import { commitRange, type CommitRangeResult } from '@/utils/commitSelection'

const commands = vi.hoisted(() => ({
  cherryPickInProgress: vi.fn(),
  listWorktrees: vi.fn(), getMergeConflicts: vi.fn(), listBranchIntegrationSessions: vi.fn(),
  listSubmodules: vi.fn(), cancelJob: vi.fn(), listAgentWorktreeLeases: vi.fn(), listDiffFiles: vi.fn(), buildRebasePlan: vi.fn(),
  issueJobSequence: vi.fn(),
}))
vi.mock('@/types/generated/bindings', async (importOriginal) => ({ ...await importOriginal<typeof import('@/types/generated/bindings')>(), commands }))

const HEAD_SHA = childCommit.sha
const E2E_WINDOW_WORKSPACE_PX = 1464
const E2E_COMPACT_MARGIN_PX = 64
const unmerged: StatusEntry = { path: 'story.txt', origPath: null, indexStatus: 'conflicted', worktreeStatus: 'conflicted' }
const observed: { callback: ResizeObserverCallback; target: Element | null }[] = []
let indexedRangeResult: CommitRangeResult | Promise<CommitRangeResult> | null = null
const IndexedGraphStub = defineComponent({
  name: 'GcIndexedCommitGraph',
  props: ['selectionShas', 'compareSha'],
  emits: ['select', 'commitAction'],
  setup(_, { expose }) {
    expose({ resolveCommitRange: async (anchor: string, target: string) => indexedRangeResult ?? commitRange([childCommit.sha, rootCommit.sha], anchor, target) })
    return () => h('div')
  },
})

class RecordingResizeObserver {
  private readonly entry: { callback: ResizeObserverCallback; target: Element | null }
  constructor(callback: ResizeObserverCallback) { this.entry = { callback, target: null }; observed.push(this.entry) }
  observe(target: Element): void { this.entry.target = target }
  unobserve(): void { this.entry.target = null }
  disconnect(): void { this.entry.target = null }
}

function resizeWorkspace(width: number): void {
  const workspace = document.querySelector('[data-ui="repo.workspace"]')
  const matches = observed.filter(entry => entry.target === workspace)
  expect(matches.length).toBeGreaterThan(0)
  for (const entry of matches) {
    entry.callback([{ target: workspace, contentRect: { width, height: 600 } } as unknown as ResizeObserverEntry], {} as ResizeObserver)
  }
}

enableAutoUnmount(afterEach)

let jobSequence = 0
beforeEach(() => {
  vi.resetAllMocks()
  commands.cherryPickInProgress.mockResolvedValue({ status: 'ok', data: false })
  jobSequence = 0
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  observed.length = 0
  indexedRangeResult = null
  vi.stubGlobal('ResizeObserver', RecordingResizeObserver)
  commands.listBranchIntegrationSessions.mockResolvedValue({ status: 'ok', data: [] })
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [] })
  commands.getMergeConflicts.mockResolvedValue({ status: 'ok', data: [] })
  commands.listSubmodules.mockResolvedValue({ status: 'ok', data: { entries: [], truncation: null, issues: [] } })
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: { state: 'cancelled' } })
  commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [] })
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
})
afterEach(() => { vi.unstubAllGlobals() })

function mountView(entries: StatusEntry[] = []) {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.$patch({
    repoPath: '/repo', loadState: 'ready', commitGraph: [childCommit, rootCommit],
    status: { head: 'main', headSha: HEAD_SHA, detached: false, entries },
    branches: [{ name: 'main', fullName: 'refs/heads/main', kind: 'localBranch', remoteName: null, targetSha: HEAD_SHA, isHead: true, upstream: null, ahead: 0, behind: 0 }],
  })
  const wrapper = mount(GcRepositoryView, {
    attachTo: document.body,
    global: { plugins: [pinia], stubs: { GcCommitGraphList: true, GcIndexedCommitGraph: IndexedGraphStub } },
  })
  return { wrapper, repository, pinia, shell: useShellStore(pinia), rebase: useRebaseStore(pinia) }
}

async function openBranchMenu(wrapper: ReturnType<typeof mountView>['wrapper']): Promise<void> {
  await wrapper.get('[data-ui="repo.command.branch-menu"] button').trigger('click')
  await flushPromises()
}

function clickMenuItem(dataUi: string): void {
  const item = document.querySelector<HTMLButtonElement>(`[data-ui="menu-button.panel"] [data-ui="${dataUi}"]`)
  if (item === null) throw new Error(`menu item ${dataUi} missing`)
  item.click()
}

describe('merged repository header', () => {
  it('keeps code search hidden until opened from the History toolbar', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    expect(wrapper.find('[data-ui="history-search"]').exists()).toBe(false)
    await wrapper.get('[data-ui="repo.history.code-search"]').trigger('click')
    expect(wrapper.get('[data-ui="history-search"] [role="toolbar"]').attributes('aria-label')).toBe(HISTORY_SEARCH_COPY.heading)
    expect(wrapper.get('[data-ui="repo.history.code-search"]').attributes('aria-pressed')).toBe('true')
    await wrapper.get('[data-ui="history-search.pattern"]').trigger('keydown', { key: 'Escape' })
    expect(wrapper.find('[data-ui="history-search"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="repo.history.code-search"]').attributes('aria-label')).toBe(HISTORY_SEARCH_COPY.open)
  })

  it('shows a remote count with full names in a menu', async () => {
    const { wrapper, repository } = mountView()
    repository.remoteEntries = [{ name: 'gitlab', sanitizedUrl: 'https://example.test/a' }, { name: 'origin', sanitizedUrl: 'https://example.test/b' }]
    repository.remoteEntriesLoaded = true
    await flushPromises()
    expect(wrapper.get('[data-ui="repo.remotes"]').text()).toContain(REPOSITORY_HEADER_COPY.remotes(repository.remoteEntries.length))
    await wrapper.get('[data-ui="repo.remotes"] button').trigger('click')
    const items = document.querySelectorAll('[data-ui="menu-button.panel"] [role="menuitem"]')
    expect(items).toHaveLength(repository.remoteEntries.length)
    expect([...items].map(item => item.getAttribute('title'))).toEqual(['gitlab', 'origin'])
  })

  it('replaces the tool tab row with a view switcher inside the header', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    const toolbar = wrapper.get('[data-ui="workspace.toolbar"]')
    const switcher = toolbar.get('[data-ui="repo.view-switcher"]')
    expect(switcher.findAll('[role="tab"]')).toHaveLength(REPOSITORY_VIEW_TABS.length)
    expect(wrapper.find('nav.repo-surfaces').exists()).toBe(false)
    for (const surface of ['rebase', 'conflicts', 'compare']) expect(wrapper.find(`[data-repository-surface="${surface}"]`).exists()).toBe(false)
    await switcher.get('[data-repository-surface="stacks"]').trigger('click')
    expect(useShellStore().repositorySurface).toBe('stacks')
  })

  it('shows the conflict banner and the Conflicts segment only while paths are unmerged', async () => {
    const { wrapper, repository, shell } = mountView()
    await flushPromises()
    expect(wrapper.find('[data-ui="repo.operation"]').exists()).toBe(false)
    repository.status = { head: 'main', headSha: HEAD_SHA, detached: false, entries: [unmerged] }
    await nextTick()
    const banner = wrapper.get('[data-ui="repo.operation"]')
    expect(banner.get('[data-ui="repo.operation.label"]').text()).toBe(REPOSITORY_HEADER_COPY.workingTree)
    expect(banner.get('[data-ui="repo.operation.count"]').text()).toBe(REPOSITORY_HEADER_COPY.conflictCount(1))
    expect(banner.find('[data-ui="repo.operation.continue"]').exists()).toBe(false)
    expect(wrapper.get('[data-repository-surface="conflicts"] [data-ui="repo.view-switcher.count"]').text()).toBe('1')
    await banner.get('[data-ui="repo.operation.resolve"]').trigger('click')
    await flushPromises()
    expect(shell.repositorySurface).toBe('conflicts')
    expect(wrapper.get('[data-repository-surface="conflicts"]').attributes('aria-selected')).toBe('true')
    repository.status = { head: 'main', headSha: HEAD_SHA, detached: false, entries: [] }
    await nextTick()
    expect(wrapper.find('[data-ui="repo.operation"]').exists()).toBe(false)
  })

  it('passes an external merge source from status to the conflict panel', async () => {
    const { wrapper, repository, shell } = mountView()
    repository.status = {
      head: 'main', headSha: HEAD_SHA, detached: false,
      mergeState: { sourceRef: 'refs/heads/feature/external' }, entries: [unmerged],
    }
    await nextTick()
    shell.navigate({ view: 'repository', surface: 'conflicts' })
    await flushPromises()
    expect(wrapper.get('[data-merging]').text()).toBe(CONFLICT_COPY.merging('feature/external', 'main'))
    repository.status = {
      head: 'main', headSha: HEAD_SHA, detached: false,
      mergeState: { sourceRef: null }, entries: [unmerged],
    }
    await nextTick()
    expect(wrapper.get('[data-merging]').text()).toBe(CONFLICT_COPY.mergingInto('main'))
  })

  it('replaces the switcher with the rebase mode bar and returns on Cancel', async () => {
    const { wrapper, shell, rebase } = mountView()
    await flushPromises()
    await openBranchMenu(wrapper)
    clickMenuItem('repo.branch-menu.rebase')
    await flushPromises()
    expect(shell.repositorySurface).toBe('rebase')
    expect(wrapper.find('[data-ui="repo.view-switcher"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="repo.mode"]').attributes('aria-label')).toBe(REPOSITORY_HEADER_COPY.rebaseMode)
    expect(wrapper.getComponent(GcRebasePanel).isVisible()).toBe(true)
    expect(rebase.sessionFor('/repo').headOid).toBe(HEAD_SHA)
    expect(wrapper.get('[data-ui="repo.mode.apply"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="repo.command.branch-menu"] button').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="repo.pickers"]').attributes('inert')).toBeDefined()
    rebase.sessionFor('/repo').plan = { upstreamOid: rootCommit.sha, headOid: HEAD_SHA, steps: [{ action: 'pick', commitOid: HEAD_SHA, message: null }] }
    await nextTick()
    expect(wrapper.get('[data-ui="repo.mode.summary"]').text()).toBe(REPOSITORY_HEADER_COPY.rebaseSummary(1, rootCommit.sha.slice(0, SHORT_OID_LENGTH)))
    await wrapper.get('[data-ui="repo.mode.cancel"]').trigger('click')
    expect(shell.repositorySurface).toBe('graph')
    expect(rebase.sessionFor('/repo').plan).toBeNull()
    expect(wrapper.find('[data-ui="repo.view-switcher"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="repo.mode"]').exists()).toBe(false)
  })

  it('renders the rebase surface icon in the mode bar instead of the branch icon', async () => {
    const { wrapper } = mountView()
    await flushPromises()
    await openBranchMenu(wrapper)
    clickMenuItem('repo.branch-menu.rebase')
    await flushPromises()
    const matchingSurfaces = REPOSITORY_SURFACES.filter(surface => surface.id === REBASE_MODE_SURFACE)
    expect(matchingSurfaces).toHaveLength(1)
    const icon = wrapper.getComponent(GcRebaseModeBar).getComponent(GcIcon).props('name')
    expect(icon).toBe(matchingSurfaces[0]!.icon)
    expect(icon).not.toBe(REF_ICONS.head)
  })

  it('enters rebase mode from the commit context menu with a prepared plan', async () => {
    const plan = { upstreamOid: rootCommit.sha, headOid: HEAD_SHA, steps: [{ action: 'pick', commitOid: HEAD_SHA, message: null }] }
    commands.buildRebasePlan.mockResolvedValue({ status: 'ok', data: plan })
    const { wrapper, repository, shell, rebase } = mountView()
    await flushPromises()
    wrapper.getComponent(GcIndexedCommitGraph).vm.$emit('commitAction', {
      repositoryKey: '/repo', contextKey: JSON.stringify([repository.activeTabId, '/repo', repository.loadGeneration]),
      sha: rootCommit.sha, fullName: null, action: COMMIT_ACTION_IDS.rebaseInteractive,
    })
    await flushPromises()
    expect(shell.repositorySurface).toBe('rebase')
    expect(commands.buildRebasePlan).toHaveBeenCalledWith('/repo', rootCommit.sha, HEAD_SHA)
    expect(rebase.sessionFor('/repo').plan).toEqual(plan)
    expect(wrapper.get('[data-ui="repo.mode.summary"]').text()).toBe(REPOSITORY_HEADER_COPY.rebaseSummary(1, rootCommit.sha.slice(0, SHORT_OID_LENGTH)))
  })

  it('recovers a cherry-pick and wires Continue, Abort and Skip through the existing conflict surface', async () => {
    commands.cherryPickInProgress.mockResolvedValue({ status: 'ok', data: true })
    const { wrapper } = mountView([unmerged])
    await flushPromises()
    expect(wrapper.get('[data-ui="repo.operation"]').attributes('data-operation-kind')).toBe('cherryPick')
    expect(wrapper.get('[data-ui="repo.operation.continue"]').attributes('disabled')).toBeDefined()
    expect(wrapper.get('[data-ui="repo.operation.abort"]').attributes('disabled')).toBeUndefined()
    expect(wrapper.get('[data-ui="repo.operation.skip"]').attributes('disabled')).toBeUndefined()
    await wrapper.get('[data-ui="repo.operation.resolve"]').trigger('click')
    await flushPromises()
    expect(commands.getMergeConflicts).toHaveBeenCalledWith('/repo')
    expect(wrapper.get('[data-ui="repo.operation.continue"]').attributes('disabled')).toBeUndefined()
    const run = vi.spyOn(useCherryPickStore(), 'run').mockResolvedValue(true)
    await wrapper.get('[data-ui="repo.operation.continue"]').trigger('click')
    await wrapper.get('[data-ui="repo.operation.skip"]').trigger('click')
    await wrapper.get('[data-ui="repo.operation.abort"]').trigger('click')
    expect(run.mock.calls.length).toBeGreaterThan(0)
    expect(run.mock.calls).toEqual([['/repo', 'continue'], ['/repo', 'skip'], ['/repo', 'abort']])
  })

  it('asks before a commit context menu request replaces a draft onto another base', async () => {
    const replacement = { upstreamOid: rootCommit.sha, headOid: HEAD_SHA, steps: [] }
    commands.buildRebasePlan.mockResolvedValue({ status: 'ok', data: replacement })
    const { wrapper, repository, rebase } = mountView()
    await flushPromises()
    const draft = { upstreamOid: 'f'.repeat(40), headOid: HEAD_SHA, steps: [{ action: 'pick' as const, commitOid: HEAD_SHA, message: null }] }
    rebase.sessionFor('/repo').plan = draft
    wrapper.getComponent(GcIndexedCommitGraph).vm.$emit('commitAction', {
      repositoryKey: '/repo', contextKey: JSON.stringify([repository.activeTabId, '/repo', repository.loadGeneration]),
      sha: rootCommit.sha, fullName: null, action: COMMIT_ACTION_IDS.rebaseInteractive,
    })
    await flushPromises()
    expect(commands.buildRebasePlan).not.toHaveBeenCalled()
    expect(rebase.sessionFor('/repo').replacement).toEqual({ upstreamOid: rootCommit.sha, headOid: HEAD_SHA })
    expect(wrapper.get('[data-ui="repo.mode.keep-draft"]').text()).toBe(REPOSITORY_HEADER_COPY.keepDraft)
    expect(wrapper.find('[data-ui="repo.mode.apply"]').exists()).toBe(false)
    wrapper.get<HTMLButtonElement>('[data-ui="repo.mode.replace-draft"]').element.focus()
    await wrapper.get('[data-ui="repo.mode.replace-draft"]').trigger('click')
    await flushPromises()
    expect(document.activeElement).toBe(wrapper.get('[data-ui="repo.mode"]').element)
    expect(commands.buildRebasePlan).toHaveBeenCalledWith('/repo', rootCommit.sha, HEAD_SHA)
    expect(rebase.sessionFor('/repo').plan).toEqual(replacement)
    expect(rebase.sessionFor('/repo').replacement).toBeNull()
  })

  it('keeps the draft and focus in the mode bar when the user keeps it', async () => {
    const { wrapper, repository, rebase } = mountView()
    await flushPromises()
    const draft = { upstreamOid: 'f'.repeat(40), headOid: HEAD_SHA, steps: [{ action: 'pick' as const, commitOid: HEAD_SHA, message: null }] }
    rebase.sessionFor('/repo').plan = draft
    wrapper.getComponent(GcIndexedCommitGraph).vm.$emit('commitAction', {
      repositoryKey: '/repo', contextKey: JSON.stringify([repository.activeTabId, '/repo', repository.loadGeneration]),
      sha: rootCommit.sha, fullName: null, action: COMMIT_ACTION_IDS.rebaseInteractive,
    })
    await flushPromises()
    const keep = wrapper.get<HTMLButtonElement>('[data-ui="repo.mode.keep-draft"]')
    keep.element.focus()
    await keep.trigger('click')
    await flushPromises()
    expect(wrapper.find('[data-ui="repo.mode.keep-draft"]').exists()).toBe(false)
    expect(document.activeElement).toBe(wrapper.get('[data-ui="repo.mode"]').element)
    expect(rebase.sessionFor('/repo').plan).toEqual(draft)
    expect(commands.buildRebasePlan).not.toHaveBeenCalled()
  })

  it('moves focus to the mode bar when the focused tab disappears into rebase mode', async () => {
    const { wrapper, shell } = mountView()
    await flushPromises()
    wrapper.get<HTMLButtonElement>('[data-repository-surface="graph"]').element.focus()
    shell.navigate({ view: 'repository', surface: 'rebase' })
    await flushPromises()
    expect(document.activeElement).toBe(wrapper.get('[data-ui="repo.mode"]').element)
  })

  it('opens Compare with current from the Branch menu against HEAD', async () => {
    const { wrapper, repository, shell } = mountView()
    await flushPromises()
    await openBranchMenu(wrapper)
    clickMenuItem('repo.branch-menu.compare')
    await flushPromises()
    expect(shell.repositorySurface).toBe('compare')
    expect(repository.diffTarget).toEqual({ kind: 'treeToTree', oldSha: HEAD_SHA, newSha: '' })
    expect(wrapper.get('[data-repository-surface="compare"]').attributes('aria-selected')).toBe('true')
  })

  it('keeps Shift ranges and toggles several independent commits with Ctrl or Cmd', async () => {
    const { wrapper, repository } = mountView()
    await flushPromises()
    repository.selectedSha = HEAD_SHA
    await nextTick()
    const graph = wrapper.getComponent(GcIndexedCommitGraph)
    let targetSha = rootCommit.sha
    graph.element.addEventListener('click', () => graph.vm.$emit('select', targetSha))

    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }))
    await flushPromises()
    const range = graph.props('selectionShas')
    expect(range?.size).toBeGreaterThanOrEqual(2)
    expect(range?.has(HEAD_SHA)).toBe(true)
    expect(range?.has(rootCommit.sha)).toBe(true)

    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, metaKey: true }))
    await nextTick()
    expect(graph.props('selectionShas')?.size).toBe(1)
    expect(graph.props('compareSha')).toBeNull()
    expect(wrapper.find('[data-ui="repo.history.compare"]').exists()).toBe(false)

    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, ctrlKey: true }))
    await nextTick()
    expect(graph.props('selectionShas')?.size).toBe(2)
    expect(graph.props('compareSha')).toBe(rootCommit.sha)
    expect(wrapper.find('[data-ui="repo.history.compare"]').exists()).toBe(true)

    const thirdSha = 'c'.repeat(40)
    targetSha = thirdSha
    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, ctrlKey: true }))
    await nextTick()
    expect(graph.props('selectionShas')?.has(thirdSha)).toBe(true)
    expect(graph.props('selectionShas')?.size).toBe(3)
    expect(graph.props('compareSha')).toBeNull()
    expect(wrapper.find('[data-ui="repo.history.compare"]').exists()).toBe(false)

    targetSha = rootCommit.sha
    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, metaKey: true }))
    await nextTick()
    expect(graph.props('selectionShas')?.has(rootCommit.sha)).toBe(false)
    expect(graph.props('selectionShas')?.has(thirdSha)).toBe(true)
    expect(graph.props('compareSha')).toBe(thirdSha)
  })

  it('shows a typed unavailable state when an indexed Shift range cannot be resolved', async () => {
    indexedRangeResult = { status: 'unresolved', reason: 'index-unavailable' }
    const { wrapper, repository, pinia } = mountView()
    await flushPromises()
    repository.selectedSha = HEAD_SHA
    await nextTick()
    const graph = wrapper.getComponent(GcIndexedCommitGraph)
    graph.element.addEventListener('click', () => graph.vm.$emit('select', rootCommit.sha))
    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }))
    await flushPromises()
    expect(useMessagesStore(pinia).items.some(item => item.text === INDEX_COPY.rangeUnavailable)).toBe(true)
    expect(graph.props('selectionShas')?.size).toBe(0)
    expect(wrapper.find('[data-ui="repo.history.compare"]').exists()).toBe(false)
  })

  it('clears an earlier comparison when a later indexed Shift range is unavailable', async () => {
    const { wrapper, repository, pinia } = mountView()
    await flushPromises()
    expect(repository.commitGraph.length).toBeGreaterThan(0)
    repository.selectedSha = HEAD_SHA
    await nextTick()
    const graph = wrapper.getComponent(GcIndexedCommitGraph)
    graph.element.addEventListener('click', () => graph.vm.$emit('select', rootCommit.sha))
    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }))
    await flushPromises()
    const selected = graph.props('selectionShas') as ReadonlySet<string>
    expect(selected.size).toBeGreaterThan(0)
    expect(wrapper.find('[data-ui="repo.history.compare"]').exists()).toBe(true)

    indexedRangeResult = { status: 'unresolved', reason: 'index-unavailable' }
    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }))
    await flushPromises()
    expect(useMessagesStore(pinia).items.some(item => item.text === INDEX_COPY.rangeUnavailable)).toBe(true)
    expect((graph.props('selectionShas') as ReadonlySet<string>).size).toBe(0)
    expect(graph.props('compareSha')).toBeNull()
    expect(wrapper.find('[data-ui="repo.history.compare"]').exists()).toBe(false)
  })

  it('discards an indexed range result after a newer commit selection', async () => {
    let resolveRange!: (result: CommitRangeResult) => void
    indexedRangeResult = new Promise<CommitRangeResult>(resolve => { resolveRange = resolve })
    const { wrapper, repository } = mountView()
    await flushPromises()
    repository.selectedSha = HEAD_SHA
    await nextTick()
    const graph = wrapper.getComponent(GcIndexedCommitGraph)
    let targetSha = rootCommit.sha
    graph.element.addEventListener('click', () => graph.vm.$emit('select', targetSha))
    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }))
    targetSha = 'c'.repeat(40)
    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, ctrlKey: true }))
    resolveRange({ status: 'resolved', shas: [HEAD_SHA, rootCommit.sha] })
    await flushPromises()
    const selection = graph.props('selectionShas') as ReadonlySet<string>
    expect(selection.size).toBeGreaterThan(0)
    expect(selection.has(targetSha)).toBe(true)
    expect(selection.has(rootCommit.sha)).toBe(false)
  })

  it('offers Compare once a second commit is added to the History selection', async () => {
    const { wrapper, repository, shell } = mountView()
    await flushPromises()
    repository.selectedSha = HEAD_SHA
    await nextTick()
    expect(wrapper.find('[data-ui="repo.history.compare"]').exists()).toBe(false)
    const graph = wrapper.getComponent(GcIndexedCommitGraph)
    graph.element.addEventListener('click', () => graph.vm.$emit('select', rootCommit.sha))
    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }))
    await flushPromises()
    expect(repository.selectedSha).toBe(HEAD_SHA)
    const compare = wrapper.get('[data-ui="repo.history.compare"]')
    expect(compare.text()).toBe(REPOSITORY_HEADER_COPY.compareSelected)
    await compare.trigger('click')
    await flushPromises()
    expect(shell.repositorySurface).toBe('compare')
    expect(repository.diffTarget).toEqual({ kind: 'treeToTree', oldSha: rootCommit.sha, newSha: HEAD_SHA })
    expect(commands.listDiffFiles).toHaveBeenCalledWith('/repo', { kind: 'treeToTree', oldSha: rootCommit.sha, newSha: HEAD_SHA }, expect.objectContaining({ queryKey: expect.any(String) }))
  })

  it('labels a multi-commit range comparison by its endpoints', async () => {
    const middleSha = 'c'.repeat(40)
    indexedRangeResult = { status: 'resolved', shas: [HEAD_SHA, middleSha, rootCommit.sha] }
    const { wrapper, repository } = mountView()
    await flushPromises()
    repository.selectedSha = HEAD_SHA
    await nextTick()
    const graph = wrapper.getComponent(GcIndexedCommitGraph)
    graph.element.addEventListener('click', () => graph.vm.$emit('select', rootCommit.sha))
    graph.element.dispatchEvent(new MouseEvent('click', { bubbles: true, shiftKey: true }))
    await flushPromises()
    const selection = graph.props('selectionShas') as ReadonlySet<string>
    expect(selection.size).toBeGreaterThan(0)
    expect(selection.has(middleSha)).toBe(true)
    expect(wrapper.get('[data-ui="repo.history.compare"]').attributes('title')).toBe(REPOSITORY_HEADER_COPY.compareRangeTitle)
  })

  it('collapses the actions into an overflow menu below the compact width', async () => {
    expect(E2E_WINDOW_WORKSPACE_PX - REPOSITORY_HEADER_COMPACT_BELOW_PX).toBeGreaterThanOrEqual(E2E_COMPACT_MARGIN_PX)
    const { wrapper } = mountView()
    await flushPromises()
    resizeWorkspace(E2E_WINDOW_WORKSPACE_PX)
    await nextTick()
    expect(wrapper.find('[data-ui="repo.command.overflow"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.command.fetch"]').exists()).toBe(true)
    expect(wrapper.get('[data-ui="repo.refresh"]').text()).toContain(WORKBENCH_COPY.refresh)
    resizeWorkspace(REPOSITORY_HEADER_COMPACT_BELOW_PX - 1)
    await nextTick()
    expect(wrapper.find('[data-ui="repo.command.overflow"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="repo.command.fetch"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="repo.command.commit"]').exists()).toBe(true)
    expect(wrapper.get('[data-ui="repo.refresh"]').text()).not.toContain(WORKBENCH_COPY.refresh)
    expect(wrapper.get('[data-ui="repo.refresh"]').attributes('aria-label')).toBe(WORKBENCH_COPY.refresh)
    expect(wrapper.find('[data-ui="repo.view-switcher"]').exists()).toBe(true)
  })
})
