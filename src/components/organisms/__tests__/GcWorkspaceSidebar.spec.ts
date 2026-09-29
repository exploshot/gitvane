import { enableAutoUnmount, flushPromises, mount, type DOMWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import { makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { subtreeEntry } from '@/composables/__tests__/submoduleFixtures'
import { useWorkspaceStore } from '@/stores/workspace'
import GcSubtreeSidebarGroup from '@/components/molecules/GcSubtreeSidebarGroup.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { EXPLORER_COPY, EXPLORER_LIST_OVERSCAN_ROWS, EXPLORER_REF_ROW_HEIGHT_PX, HOST_SPECS_BYTES_PER_GIBIBYTE } from '@/constants/explorer'
import { REPOSITORY_COPY } from '@/constants/copy'
import { STASH_COPY } from '@/constants/stash'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { BUTTON_SIZES } from '@/constants/shell'
import { SUBMODULE_COPY, SUBMODULE_ISSUE_LABELS, SUBMODULE_PRESENCE_LABELS, SUBMODULE_TRUNCATION_LABELS } from '@/constants/submodules'
import type { BranchRef, DestructiveOperation, OperationConsequence, RemoteHostSpecs, RepositoryStatus, SubmoduleEntry, SubmoduleIssue, Worktree, WorktreeState } from '@/types/generated/bindings'

const commands = vi.hoisted(() => ({
  listWorktrees: vi.fn(), getWorktreeState: vi.fn(), getWorktreeStates: vi.fn(), removeWorktree: vi.fn(),
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(),
  setWorktreeLock: vi.fn(), removeWorktreeWithBranch: vi.fn(), previewDestructiveOperation: vi.fn(),
  remoteHostSpecs: vi.fn(),
  getWorktreeWipDiff: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands }))

const navigation = vi.hoisted(() => ({ openPath: vi.fn(), openWorktree: vi.fn(), activateTab: vi.fn(), closeTab: vi.fn() }))
vi.mock('@/composables/useRepositoryNavigation', () => ({ useRepositoryNavigation: () => navigation }))

const { useRepositoryStore } = await import('@/stores/repository')
const { useRemoteConnectionsStore } = await import('@/stores/remoteConnections')

enableAutoUnmount(afterEach)

const NOW = Date.now()
const REPO_PATH = '/tmp/next-git-gui'
const LINKED_PATH = '/tmp/next-git-gui-linked'
const HEAD_SHA = 'a'.repeat(40)
const FEATURE_SHA = 'b'.repeat(40)
const ROOT_BRANCH = 'main'
const LINKED_BRANCH = 'agentq/credential-boundary'
const status: RepositoryStatus = {
  head: ROOT_BRANCH, headSha: HEAD_SHA, detached: false,
  entries: [
    { path: 'src/main.ts', origPath: null, indexStatus: 'modified', worktreeStatus: 'modified' },
    { path: 'ignored.log', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'ignored' },
  ],
}
const linkedStatus: RepositoryStatus = {
  ...status, head: LINKED_BRANCH,
  entries: [
    { path: 'src/credentials.rs', origPath: null, indexStatus: 'modified', worktreeStatus: 'unmodified' },
    { path: 'tests/credentials.rs', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'untracked' },
  ],
}
const worktrees: Worktree[] = [
  { path: REPO_PATH, branchName: ROOT_BRANCH, headOid: HEAD_SHA, locked: false, lockReason: null, prunable: false },
  { path: LINKED_PATH, branchName: LINKED_BRANCH, headOid: FEATURE_SHA, locked: false, lockReason: null, prunable: false },
]
const submodules: SubmoduleEntry[] = [
  {
    path: 'vendor/present', metadata: { kind: 'configured', name: 'present', url: { display: 'https://example.test/present.git', scheme: 'https', redacted: false } },
    headPin: { kind: 'pinned', oid: HEAD_SHA }, indexPin: { kind: 'staged', oid: HEAD_SHA }, presence: { kind: 'present' },
  },
  {
    path: 'vendor/absent', metadata: { kind: 'undeclared' },
    headPin: { kind: 'pinned', oid: FEATURE_SHA }, indexPin: { kind: 'absent' }, presence: { kind: 'missing' },
  },
]
const head: BranchRef = { ...makeBranch(ROOT_BRANCH, HEAD_SHA), isHead: true, upstream: 'origin/main', ahead: 2, behind: 1 }
const feature = makeBranch(LINKED_BRANCH, FEATURE_SHA)
const remote = makeBranch('origin/main', HEAD_SHA, 'remoteBranch')
const tag = makeBranch('v0.1.0', FEATURE_SHA, 'tag')

const LOCKED_PATH = '/tmp/next-git-gui-locked'
const LOCKED_BRANCH = 'agentq/locked'
const lockedWorktree: Worktree = { path: LOCKED_PATH, branchName: LOCKED_BRANCH, headOid: FEATURE_SHA, locked: true, lockReason: null, prunable: false }
const lockRefusal = { code: 'worktree_lock_refused', message: 'The worktree is already locked' }
const branchSurvivesRefusal = { code: 'worktree_removal_partially_succeeded', message: `worktree '${LINKED_PATH}' was removed but branch '${LINKED_BRANCH}' survives` }
const menuLabels = CONTEXT_MENU_COPY.labels

function consequenceFor(operation: DestructiveOperation): OperationConsequence {
  return {
    operation, discardedCommits: [], deletedRefs: [], discardedPaths: [],
    changedPaths: [], removedWorktreePaths: [], truncated: false, blockers: [],
  }
}

function seedWorktrees(records: readonly Worktree[]): void {
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: records })
  commands.getWorktreeState.mockImplementation(async (_repoPath: string, path: string) => {
    const worktree = records.find((candidate) => candidate.path === path)
    if (worktree === undefined) throw new Error('Missing worktree fixture')
    const state: WorktreeState = {
      worktree, isCurrent: path === REPO_PATH, status: path === REPO_PATH ? status : linkedStatus,
    }
    return { status: 'ok', data: state }
  })
  commands.getWorktreeStates.mockImplementation(async (repo: string, paths: string[]) => ({
    status: 'ok', data: await Promise.all(paths.map(async path => {
      const result = await commands.getWorktreeState(repo, path)
      return result.status === 'error'
        ? { path, state: null, error: result.error.message }
        : { path, state: result.data, error: null }
    })),
  }))
}

beforeEach(() => {
  vi.resetAllMocks()
  navigation.openWorktree.mockResolvedValue(null)
  seedWorktrees(worktrees)
  commands.removeWorktree.mockResolvedValue({ status: 'ok', data: { worktree: worktrees[1], isCurrent: false, status: { ...linkedStatus, entries: [] } } })
  commands.setWorktreeLock.mockResolvedValue({ status: 'ok', data: { worktree: worktrees[1], isCurrent: false, status: linkedStatus } })
  commands.removeWorktreeWithBranch.mockResolvedValue({ status: 'ok', data: { worktree: worktrees[1], isCurrent: false, status: linkedStatus } })
  commands.previewDestructiveOperation.mockImplementation((_repoPath: string, operation: DestructiveOperation) =>
    Promise.resolve({ status: 'ok', data: consequenceFor(operation) }))
  commands.getWorktreeWipDiff.mockResolvedValue({ status: 'ok', data: [] })
  localStorage.clear()
})

type SidebarProps = InstanceType<typeof GcWorkspaceSidebar>['$props']

function mountSidebar(open = false, options: { collapsed?: boolean; managingWorktrees?: boolean; slot?: string; submodule?: Partial<SidebarProps>; repoPath?: string } = {}) {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  if (open) store.$patch({ repoPath: options.repoPath ?? REPO_PATH, branches: [feature, head, remote, tag], branchesLoaded: true, remoteEntriesLoaded: true, status, loadState: 'ready' })
  const wrapper = mount(GcWorkspaceSidebar, {
    props: { collapsed: options.collapsed, managingWorktrees: options.managingWorktrees, now: NOW, ...options.submodule },
    slots: options.slot === undefined ? {} : { worktrees: options.slot },
    global: { plugins: [pinia], stubs: { teleport: true } },
  })
  return { pinia, store, wrapper }
}

const ui = (name: string): string => `[data-ui="${name}"]`

function mountScrollingSidebar() {
  const pinia = createPinia()
  const workspace = useWorkspaceStore(pinia)
  const parent = workspace.openRepositoryTab(REPO_PATH)
  workspace.rememberExplorerScroll(parent, 671)
  const store = useRepositoryStore(pinia)
  store.$patch({ repoPath: REPO_PATH, worktreeLoadState: 'ready' })
  const wrapper = mount(GcWorkspaceSidebar, {
    props: { submoduleState: 'loading', now: NOW }, global: { plugins: [pinia] },
  })
  const scroller = wrapper.get(ui('explorer-content'))
  let maximum = 60
  let offset = maximum
  Object.defineProperty(scroller.element, 'scrollTop', {
    configurable: true,
    get: () => offset,
    set: value => { offset = Math.min(value, maximum) },
  })
  return { workspace, store, parent, wrapper, scroller, renderedRows: () => { maximum = 1000 } }
}

describe('GcWorkspaceSidebar Explorer', () => {
  it('keeps the stash and subtree header actions at the compact sidebar row size', () => {
    const { wrapper } = mountSidebar(true)
    const actions = wrapper.findAll('.stash-group-header [data-ui$=".save"], .subtree-group-header [data-ui$=".add"]')
    expect(actions.map(action => action.attributes('data-ui'))).toEqual(['explorer-subtrees.add', 'explorer-stashes.save'])
    const rowClasses = BUTTON_SIZES.row.split(' ')
    const defaultOnly = BUTTON_SIZES.default.split(' ').filter(name => !rowClasses.includes(name))
    expect(defaultOnly.length).toBeGreaterThan(0)
    for (const action of actions) {
      expect(action.classes()).toEqual(expect.arrayContaining(rowClasses))
      for (const name of defaultOnly) expect(action.classes()).not.toContain(name)
    }
  })

  it('renders the overflow cue from the explorer scroll position and clears it at the last entry', async () => {
    const { wrapper } = mountSidebar(true)
    const scroller = wrapper.get(ui('explorer-content'))
    const metrics = { scrollTop: 0, clientHeight: 200, scrollHeight: 900 }
    for (const key of Object.keys(metrics) as (keyof typeof metrics)[]) {
      Object.defineProperty(scroller.element, key, { configurable: true, get: () => metrics[key], set: (value: number) => { metrics[key] = value } })
    }
    await scroller.trigger('scroll')
    const shown = wrapper.findAll(ui('explorer-overflow-cue'))
    expect(shown).toHaveLength(1)
    expect(shown[0]!.attributes('aria-hidden')).toBe('true')
    metrics.scrollTop = metrics.scrollHeight - metrics.clientHeight
    await scroller.trigger('scroll')
    expect(wrapper.findAll(ui('explorer-overflow-cue'))).toHaveLength(0)
    await wrapper.setProps({ collapsed: true })
    metrics.scrollTop = 0
    await scroller.trigger('scroll')
    expect(wrapper.findAll(ui('explorer-overflow-cue'))).toHaveLength(0)
  })

  it('defaults absent stash and subtree pending callbacks to false', () => {
    const { wrapper } = mountSidebar(true)
    expect(wrapper.props('isStashActionPending')?.(0)).toBe(false)
    expect(wrapper.props('isSubtreePullPending')?.('vendor/library')).toBe(false)
  })

  it('does not let an old list completion start a new repository status drain', async () => {
    let resolveOld!: (value: { status: 'ok'; data: Worktree[] }) => void
    let resolveNew!: (value: { status: 'ok'; data: Worktree[] }) => void
    commands.listWorktrees.mockImplementationOnce(() => new Promise(resolve => { resolveOld = resolve }))
      .mockImplementationOnce(() => new Promise(resolve => { resolveNew = resolve }))
    const { store } = mountSidebar(true)
    const drain = vi.spyOn(store, 'loadLazyWorktreeStatuses')
    store.repoPath = '/replacement'
    await nextTick()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
    resolveOld({ status: 'ok', data: worktrees })
    await flushPromises()
    expect(drain).not.toHaveBeenCalled()
    const replacement = { ...worktrees[0]!, path: '/replacement' }
    resolveNew({ status: 'ok', data: [replacement] })
    await flushPromises()
    expect(drain).toHaveBeenCalledTimes(1)
    expect(store.worktreeRows).toHaveLength(1)
    expect(store.worktreeRows[0]?.worktree.path).toBe('/replacement')
  })

  it('restores the exact parent offset after asynchronous submodule rows create enough scroll height', async () => {
    const { workspace, parent, wrapper, scroller, renderedRows } = mountScrollingSidebar()
    await flushPromises()
    await scroller.trigger('scroll')
    expect(scroller.element.scrollTop).toBe(60)
    expect(workspace.explorerScrollFor(parent)).toBe(671)
    renderedRows()
    await wrapper.setProps({ submodules, submoduleState: 'ready' })
    await flushPromises()
    expect(scroller.element.scrollTop).toBe(671)
  })

  it('does not jump after the user scrolls while restored rows are still loading', async () => {
    const { workspace, parent, wrapper, scroller, renderedRows } = mountScrollingSidebar()
    await flushPromises()
    await scroller.trigger('wheel')
    scroller.element.scrollTop = 25
    await scroller.trigger('scroll')
    renderedRows()
    await wrapper.setProps({ submodules, submoduleState: 'ready' })
    await flushPromises()
    expect(scroller.element.scrollTop).toBe(25)
    expect(workspace.explorerScrollFor(parent)).toBe(25)
  })

  it('discards a pending parent restore when another tab becomes active', async () => {
    const { workspace, store, parent, wrapper, scroller, renderedRows } = mountScrollingSidebar()
    await flushPromises()
    const other = workspace.openRepositoryTab(LINKED_PATH)
    workspace.rememberExplorerScroll(other, 125)
    workspace.activateTab(parent)
    workspace.activateTab(other)
    store.$patch({ repoPath: LINKED_PATH })
    await flushPromises()
    renderedRows()
    await wrapper.setProps({ submodules, submoduleState: 'ready' })
    await flushPromises()
    expect(scroller.element.scrollTop).toBe(125)
    expect(workspace.explorerScrollFor(parent)).toBe(671)
  })

  it('keeps branch and remote counts unknown until their reads complete', async () => {
    const { wrapper, store } = mountSidebar(true)
    store.$patch({ branches: [], branchesLoaded: false, remoteEntriesLoaded: false, loadState: 'loading' })
    await nextTick()
    expect(wrapper.text()).toContain(EXPLORER_COPY.branchesLoading)
    expect(wrapper.text()).toContain(EXPLORER_COPY.remotesLoading)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.noBranches)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.noRemotes)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.noTags)
    store.$patch({ branchesLoaded: true, remoteEntriesLoaded: true, loadState: 'ready' })
    await nextTick()
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noBranches)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noRemotes)
  })

  it('keeps empty and unavailable data explicit without invoking IPC before a repository opens', async () => {
    const { wrapper } = mountSidebar()
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noRepositoryOpen)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noBranches)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noRemotes)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noWorktrees)
    expect(wrapper.get(ui('explorer-stashes.toggle')).attributes('aria-expanded')).toBe('false')
    await wrapper.get(ui('explorer-stashes.toggle')).trigger('click')
    expect(wrapper.find(ui('explorer-stashes.empty')).exists()).toBe(false)
    expect(wrapper.find(ui('explorer-stashes.list')).exists()).toBe(true)
    expect(wrapper.get(ui('explorer-changes')).attributes('disabled')).toBeDefined()
    expect(wrapper.findAll(ui('explorer-ref'))).toHaveLength(0)
    expect(commands.listWorktrees).not.toHaveBeenCalled()
  })

  it('shows the STASHES group collapsed by default', () => {
    const { wrapper } = mountSidebar()
    const toggle = wrapper.get(ui('explorer-stashes.toggle'))
    expect(toggle.text()).toContain(STASH_COPY.heading)
    expect(toggle.attributes('aria-expanded')).toBe('false')
  })

  it('pins HEAD above filtered branches and emits its target without changing checkout', async () => {
    const { store, wrapper } = mountSidebar(true)
    await flushPromises()
    const references = wrapper.findAll(ui('explorer-ref'))
    expect(references.length).toBeGreaterThan(0)
    expect(references).toHaveLength(store.branches.length)
    expect(references[0]!.attributes('data-ref')).toBe(head.fullName)
    expect(wrapper.get(ui('explorer-pinned-ref')).text()).toContain('2 ahead')
    expect(wrapper.get(ui('explorer-pinned-ref')).text()).toContain('1 behind')
    await wrapper.get(ui('explorer-filter')).setValue('credential')
    expect(wrapper.findAll(ui('explorer-ref'))).toHaveLength(2)
    await wrapper.get(`${ui('explorer-pinned-ref')} ${ui('explorer-select-ref')}`).trigger('click')
    expect(wrapper.emitted('selectRef')).toEqual([[HEAD_SHA]])
    expect(store.repoPath).toBe(REPO_PATH)
  })

  it('toggles worktrees inline while retaining the filter, references and width ownership', async () => {
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    await wrapper.get(ui('explorer-filter')).setValue('main')
    const reference = wrapper.get(ui('explorer-pinned-ref')).element
    const sidebarClasses = wrapper.classes()
    const list = wrapper.get<HTMLElement>(ui('explorer-worktrees-list'))
    expect(list.element.style.display).not.toBe('none')
    expect(wrapper.get(ui('explorer-worktrees-toggle')).attributes('aria-expanded')).toBe('true')
    await wrapper.get(ui('explorer-worktrees-toggle')).trigger('click')
    expect(list.element.style.display).toBe('none')
    expect(wrapper.get(ui('explorer-worktrees-toggle')).attributes('aria-expanded')).toBe('false')
    expect(wrapper.get(ui('explorer-pinned-ref')).element).toBe(reference)
    expect(wrapper.get<HTMLInputElement>(ui('explorer-filter')).element.value).toBe('main')
    expect(wrapper.classes()).toEqual(sidebarClasses)
    expect(wrapper.classes()).toContain('w-full')
    expect(wrapper.attributes('style')).toBeUndefined()
    expect(wrapper.emitted('manageWorktrees')).toBeUndefined()
    await wrapper.get(ui('explorer-worktrees-toggle')).trigger('click')
    expect(list.element.style.display).not.toBe('none')
    expect(wrapper.get(ui('explorer-worktrees-toggle')).attributes('aria-expanded')).toBe('true')
  })

  it('retains rail actions while collapsed and asks the parent to expand locally', async () => {
    const { wrapper } = mountSidebar(true, { collapsed: true })
    await flushPromises()
    expect(wrapper.get<HTMLElement>(ui('explorer-content')).element.style.display).toBe('none')
    expect(wrapper.get(ui('explorer-toggle-collapse')).attributes('aria-label')).toBe(EXPLORER_COPY.expand)
    const actions = ['explorer-toggle-collapse', 'explorer-changes', 'explorer-issues', 'explorer-worktrees-toggle', 'explorer-settings']
      .map((name) => wrapper.get(ui(name)))
    expect(actions.length).toBeGreaterThan(0)
    expect(actions.filter((action) => action.isVisible())).toHaveLength(actions.length)
    await wrapper.get(ui('explorer-worktrees-toggle')).trigger('click')
    expect(wrapper.emitted('toggleCollapsed')).toEqual([[]])
    await wrapper.setProps({ collapsed: false })
    expect(wrapper.get<HTMLElement>(ui('explorer-content')).element.style.display).not.toBe('none')
    expect(wrapper.get(ui('explorer-toggle-collapse')).attributes('aria-expanded')).toBe('true')
    expect(wrapper.get<HTMLElement>(ui('explorer-worktrees-list')).element.style.display).not.toBe('none')
    await wrapper.get(ui('explorer-toggle-collapse')).trigger('click')
    expect(wrapper.emitted('toggleCollapsed')).toHaveLength(2)
  })

  it('emits working-tree and settings actions and exposes an inline issue connection state', async () => {
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    await wrapper.get(ui('explorer-changes')).trigger('click')
    expect(wrapper.emitted('changes')).toEqual([[]])
    expect(wrapper.get(ui('explorer-changes')).text()).toContain('1')
    await wrapper.get(ui('explorer-issues')).trigger('click')
    expect(wrapper.get(ui('explorer-issues-panel')).text()).toContain(EXPLORER_COPY.issuesUnavailable)
    expect(wrapper.get(ui('explorer-pinned-ref')).isVisible()).toBe(true)
    await wrapper.get(ui('explorer-issues-configure')).trigger('click')
    await wrapper.get(ui('explorer-settings')).trigger('click')
    expect(wrapper.emitted('settings')).toEqual([[], []])
  })

  it('maps real branch worktrees and inspects dirty paths without switching or inventing agents', async () => {
    const { store, wrapper } = mountSidebar(true)
    await flushPromises()
    expect(commands.listWorktrees).toHaveBeenCalledWith(REPO_PATH)
    expect(commands.getWorktreeState).toHaveBeenCalledWith(REPO_PATH, LINKED_PATH)
    const badges = wrapper.findAll(ui('explorer-worktree-badge'))
    expect(badges.length).toBeGreaterThan(0)
    expect(badges).toHaveLength(worktrees.length * 2)
    const badge = wrapper.get(`${ui('explorer-ref')} [data-worktree-path="${LINKED_PATH}"]`)
    expect(badge.get('.compact-marker').text()).toBe('2')
    expect(badge.get('.compact-status').text()).toBe('2 changes')
    expect(badge.attributes('aria-label')).toContain('2 changes')
    expect(wrapper.get(`${ui('explorer-pinned-ref')} ${ui('explorer-worktree-badge')}`).text()).toContain('1 change')
    await badge.trigger('click')
    expect(wrapper.emitted('inspectWorktree')).toEqual([[LINKED_PATH]])
    expect(wrapper.emitted('selectRef')).toBeUndefined()
    expect(store.repoPath).toBe(REPO_PATH)
    expect(store.status).toEqual(status)
    expect(wrapper.find('[data-ui="explorer-agent-chip"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Claude')
  })

  it('escapes bidi controls in worktree path text and titles while inspecting the original path', async () => {
    const path = '/tmp/\u202Elinked'
    seedWorktrees([{ ...worktrees[0]!, path }])
    const { wrapper } = mountSidebar(true)
    await flushPromises()

    const row = wrapper.get(ui('explorer-worktree'))
    const pathText = row.get('p[title]')
    expect(pathText.text()).toBe('/tmp/\\u202Elinked')
    expect(pathText.attributes('title')).toBe('/tmp/\\u202Elinked')
    const action = row.get(ui('explorer-inspect-worktree'))
    expect(action.attributes('title')).toBe('/tmp/\\u202Elinked')
    const badge = row.get(ui('explorer-worktree-badge'))
    expect(badge.attributes('title')).toContain('/tmp/\\u202Elinked')
    expect(badge.attributes('aria-label')).toContain('/tmp/\\u202Elinked')
    expect(badge.attributes('data-worktree-path')).toBe(path)
    await action.trigger('click')
    expect(wrapper.emitted('inspectWorktree')).toEqual([[path]])
  })

  it('does not call a failed worktree status clean', async () => {
    commands.getWorktreeState.mockResolvedValue({ status: 'error', error: { code: 'worktree', message: 'Permission denied' } })
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    expect(commands.getWorktreeState).toHaveBeenCalledWith(REPO_PATH, LINKED_PATH)
    const rows = wrapper.findAll(ui('explorer-worktree'))
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(worktrees.length)
    const linkedRow = rows.find((row) => row.text().includes(LINKED_BRANCH))
    expect(linkedRow).toBeDefined()
    expect(linkedRow!.text()).toContain(EXPLORER_COPY.statusUnknown)
    expect(linkedRow!.text()).toContain('Permission denied')
    for (const row of rows) expect(row.text()).not.toContain(EXPLORER_COPY.clean)
  })

  it('renders a listing failure as an error instead of claiming no worktrees', async () => {
    commands.listWorktrees.mockResolvedValue({ status: 'error', error: { code: 'worktree', message: 'Listing rejected' } })
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    expect(wrapper.get('[role="alert"]').text()).toBe('Listing rejected')
    expect(wrapper.findAll(ui('explorer-worktree'))).toHaveLength(0)
    expect(wrapper.get(ui('explorer-worktrees-list')).text()).not.toContain(REPOSITORY_COPY.noWorktrees)
  })

  it('groups remotes by their actual names without guessing forge or host', async () => {
    const { store, wrapper } = mountSidebar(true)
    store.branches.push(makeBranch('upstream/main', FEATURE_SHA, 'remoteBranch'))
    await flushPromises()
    const groups = wrapper.findAll(ui('explorer-remote-group'))
    expect(groups.length).toBeGreaterThan(0)
    expect(groups).toHaveLength(2)
    expect(groups.map((group) => group.text())).toEqual(expect.arrayContaining([
      expect.stringContaining('origin'), expect.stringContaining('upstream'),
    ]))
    for (const group of groups) {
      expect(group.text()).toContain(EXPLORER_COPY.providerUnknown)
      expect(group.text()).not.toContain('GitHub')
    }
  })

  it('surfaces remote metadata errors and retries the listing from the explorer', async () => {
    const { store, wrapper } = mountSidebar(true)
    const retry = vi.spyOn(store, 'loadRemoteEntries').mockResolvedValue()
    store.remoteEntriesError = { code: 'git', message: 'remote config failed' }
    await nextTick()
    expect(wrapper.get(ui('explorer-remotes-error')).text()).toContain('remote config failed')
    expect(wrapper.find(ui('explorer-ref')).exists()).toBe(true)
    await wrapper.get(ui('explorer-remotes-retry')).trigger('click')
    expect(retry).toHaveBeenCalledOnce()
  })

  it('surfaces remote metadata errors and retries when branch loading also fails', async () => {
    const { store, wrapper } = mountSidebar(true)
    const retry = vi.spyOn(store, 'loadRemoteEntries').mockResolvedValue()
    store.branchLoadError = { code: 'git', message: 'branch listing failed' }
    store.remoteEntriesError = { code: 'git', message: 'remote config failed' }
    await nextTick()
    expect(wrapper.get(ui('explorer-branches-error')).text()).toContain('branch listing failed')
    expect(wrapper.get(ui('explorer-remotes-error')).text()).toContain('remote config failed')
    await wrapper.get(ui('explorer-remotes-retry')).trigger('click')
    expect(retry).toHaveBeenCalledOnce()
  })

  it('preserves the explicit management event and slotted manager', async () => {
    const { wrapper } = mountSidebar(true, { managingWorktrees: true, slot: '<div data-ui="test-manager">Manager</div>' })
    await flushPromises()
    expect(wrapper.get(ui('test-manager')).isVisible()).toBe(true)
    await wrapper.get(ui('explorer-manage-worktrees')).trigger('click')
    expect(wrapper.emitted('manageWorktrees')).toEqual([[]])
    expect(wrapper.get(ui('explorer-manage-worktrees')).attributes('aria-expanded')).toBe('true')
  })

  it('mounts a bounded number of remote branch rows regardless of ref population', async () => {
    const { store, wrapper } = mountSidebar(true)
    const REMOTE_REF_POPULATION = 2_000
    for (let index = 0; index < REMOTE_REF_POPULATION; index += 1) {
      store.branches.push(makeBranch(`origin/backport-${index}`, FEATURE_SHA, 'remoteBranch'))
    }
    await flushPromises()
    const expectedPopulation = store.branches.filter((branch) => branch.kind === 'remoteBranch').length
    expect(expectedPopulation).toBeGreaterThanOrEqual(REMOTE_REF_POPULATION)
    const mountedRefRows = wrapper.get(ui('explorer-remote-list')).findAll(ui('explorer-ref'))
    const boundedWindow = Math.ceil(0 / EXPLORER_REF_ROW_HEIGHT_PX) + 1 + EXPLORER_LIST_OVERSCAN_ROWS * 2
    expect(mountedRefRows.length).toBeGreaterThan(0)
    expect(mountedRefRows.length).toBeLessThanOrEqual(boundedWindow)
    expect(mountedRefRows.length).toBeLessThan(expectedPopulation)
  })

  it('bounds the combined remote header and branch population and searches past the mounted window', async () => {
    const { store, wrapper } = mountSidebar(true)
    const population = Array.from({ length: 2_000 }, (_, index) => makeBranch(`remote-${index}/topic`, index.toString(16).padStart(40, '0'), 'remoteBranch'))
    store.branches = [head, feature, tag, ...population]
    await flushPromises()
    const list = wrapper.get(ui('explorer-remote-list'))
    const totalGroups = new Set(store.remoteBranches.map(branch => branch.name.split('/')[0])).size
    expect(totalGroups).toBe(population.length)
    const bound = 1 + EXPLORER_LIST_OVERSCAN_ROWS * 2
    expect(list.findAll('[data-virtual-remote-row]').length).toBeGreaterThan(0)
    expect(list.findAll('[data-virtual-remote-row]').length).toBeLessThanOrEqual(bound)
    expect(wrapper.findAll(ui('explorer-ref')).length).toBeLessThanOrEqual(bound + 3)
    const last = population[population.length - 1]!
    expect(wrapper.find(`[data-ref="${last.fullName}"]`).exists()).toBe(false)
    list.element.scrollTop = (population.length * 2 - 1) * EXPLORER_REF_ROW_HEIGHT_PX
    await list.trigger('scroll')
    expect(list.findAll('[data-virtual-remote-row]').length).toBeLessThanOrEqual(bound)
    await list.get(`[data-ref="${last.fullName}"] ${ui('explorer-select-ref')}`).trigger('click')
    expect(wrapper.emitted('selectRef')).toEqual([[last.targetSha]])
    await wrapper.get(ui('explorer-filter')).setValue(last.name)
    expect(list.findAll('[data-virtual-remote-row]')).toHaveLength(2)
    expect(list.findAll(ui('explorer-remote-group'))).toHaveLength(1)
    expect(list.get(ui('explorer-ref')).attributes('data-ref')).toBe(last.fullName)
  })

  it('groups thousands of distinct remotes in one pass rather than rescanning the population per remote', async () => {
    const { store, wrapper } = mountSidebar(true)
    let nameReads = 0
    const population = Array.from({ length: 1_000 }, (_, index) => {
      const name = `upstream-${index}/main`
      const branch = makeBranch(name, FEATURE_SHA, 'remoteBranch')
      Object.defineProperty(branch, 'name', { get() { nameReads++; return name } })
      return branch
    })
    store.branches = population
    await flushPromises()
    expect(store.remoteBranches).toHaveLength(population.length)
    expect(wrapper.findAll(ui('explorer-remote-group')).length).toBeGreaterThan(0)
    expect(nameReads).toBeGreaterThanOrEqual(population.length)
    expect(nameReads).toBeLessThan(population.length * 8)
  })

  it('renders branch content as text and emits tag targets rather than interpreting names', async () => {
    const { store, wrapper } = mountSidebar(true)
    store.branches.push(makeBranch('<img src=x onerror=alert(1)>', FEATURE_SHA))
    await flushPromises()
    expect(wrapper.find('img').exists()).toBe(false)
    expect(wrapper.text()).toContain('<img src=x onerror=alert(1)>')
    await wrapper.get(`[data-ref="${tag.fullName}"] ${ui('explorer-select-ref')}`).trigger('click')
    expect(wrapper.emitted('selectRef')).toEqual([[FEATURE_SHA]])
  })
})

describe('GcWorkspaceSidebar submodules', () => {
  it('says nothing about submodules before a repository opens', () => {
    const { wrapper } = mountSidebar()
    expect(wrapper.get(ui('explorer-submodules-list')).text()).toContain(SUBMODULE_COPY.idle)
    expect(wrapper.findAll(ui('explorer-inspect-submodule'))).toHaveLength(0)
    expect(wrapper.get(ui('explorer-submodules-refresh')).attributes('disabled')).toBeDefined()
  })

  it('lists each declared submodule with its presence and inspects without switching repository', async () => {
    const { store, wrapper } = mountSidebar(true, { submodule: { submodules, submoduleState: 'ready' } })
    await flushPromises()
    expect(submodules.length).toBeGreaterThan(0)
    const rows = wrapper.findAll(ui('explorer-inspect-submodule'))
    expect(rows).toHaveLength(submodules.length)
    expect(rows.map(row => row.attributes('aria-label'))).toEqual(submodules.map(submodule => submodule.path))
    expect(wrapper.get(ui('explorer-submodules-list')).text()).toContain(SUBMODULE_PRESENCE_LABELS.missing)
    await rows[1]!.trigger('click')
    expect(wrapper.emitted('inspectSubmodule')).toEqual([[submodules[1]!.path]])
    expect(wrapper.emitted('selectRef')).toBeUndefined()
    expect(store.repoPath).toBe(REPO_PATH)
  })

  it('marks only the selected submodule as current', async () => {
    const selected = submodules[1]!.path
    const { wrapper } = mountSidebar(true, { submodule: { submodules, submoduleState: 'ready', selectedSubmodule: selected } })
    await flushPromises()
    const current = wrapper.findAll(ui('explorer-inspect-submodule')).filter(row => row.attributes('aria-current') === 'true')
    expect(current).toHaveLength(1)
    expect(current[0]!.attributes('aria-label')).toBe(selected)
  })

  it('reports a truncated discovery instead of implying the listing is complete', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { submodules, submoduleState: 'ready', submoduleTruncation: 'entryBudgetExhausted' } })
    await flushPromises()
    expect(wrapper.get(ui('explorer-submodules-truncated')).text()).toBe(SUBMODULE_TRUNCATION_LABELS.entryBudgetExhausted)
  })

  it('reports a failed listing rather than claiming there are no submodules', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { submoduleState: 'error', submoduleError: { code: 'git', message: 'Submodule discovery rejected' } } })
    await flushPromises()
    expect(wrapper.get(ui('explorer-submodules-error')).text()).toBe('Submodule discovery rejected')
    expect(wrapper.get(ui('explorer-submodules-list')).text()).not.toContain(SUBMODULE_COPY.empty)
  })

  it('separates an unopened repository from a repository with nothing to declare', async () => {
    const idle = mountSidebar(true, { submodule: { submoduleState: 'idle' } })
    await flushPromises()
    expect(idle.wrapper.get(ui('explorer-submodules-idle')).text()).toBe(SUBMODULE_COPY.idle)
    expect(idle.wrapper.find(ui('explorer-submodules-empty')).exists()).toBe(false)
    const ready = mountSidebar(true, { submodule: { submoduleState: 'ready' } })
    await flushPromises()
    expect(ready.wrapper.find(ui('explorer-submodules-idle')).exists()).toBe(false)
    expect(ready.wrapper.get(ui('explorer-submodules-empty')).text()).toBe(SUBMODULE_COPY.empty)
  })

  it('surfaces repository-wide discovery problems instead of claiming there are no submodules', async () => {
    const issues: SubmoduleIssue[] = [{ path: null, reason: 'gitmodulesMalformed' }, { path: null, reason: 'headUnreadable' }]
    const { wrapper } = mountSidebar(true, { submodule: { submoduleState: 'ready', submoduleIssues: issues } })
    await flushPromises()
    expect(issues.length).toBeGreaterThan(0)
    const reported = wrapper.findAll(ui('explorer-submodules-issue'))
    expect(reported).toHaveLength(issues.length)
    expect(reported.map(node => node.text())).toEqual(issues.map(issue => SUBMODULE_ISSUE_LABELS[issue.reason]))
    expect(wrapper.get(ui('explorer-submodules-issues')).attributes('aria-label')).toBe(SUBMODULE_COPY.repositoryIssues)
    expect(wrapper.find(ui('explorer-submodules-empty')).exists()).toBe(false)
    expect(wrapper.find(ui('explorer-submodules-error')).exists()).toBe(false)
  })

  it('keeps reporting problems beside the submodules it did discover', async () => {
    const issues: SubmoduleIssue[] = [{ path: null, reason: 'gitmodulesTooLarge' }]
    const { wrapper } = mountSidebar(true, { submodule: { submodules, submoduleState: 'ready', submoduleIssues: issues } })
    await flushPromises()
    expect(wrapper.findAll(ui('explorer-inspect-submodule'))).toHaveLength(submodules.length)
    expect(wrapper.get(ui('explorer-submodules-issue')).text()).toBe(SUBMODULE_ISSUE_LABELS.gitmodulesTooLarge)
    expect(wrapper.find(ui('explorer-submodules-empty')).exists()).toBe(false)
  })

  it('shows path-specific discovery issues even when their entry could not be listed', async () => {
    const issues: SubmoduleIssue[] = [{ path: 'vendor/missing', reason: 'gitmodulesMalformed' }]
    const { wrapper } = mountSidebar(true, { submodule: { submoduleState: 'ready', submoduleIssues: issues } })
    await flushPromises()
    expect(wrapper.get(ui('explorer-submodules-issue')).text()).toContain('vendor/missing')
    expect(wrapper.get(ui('explorer-submodules-issue')).text()).toContain(SUBMODULE_ISSUE_LABELS.gitmodulesMalformed)
    expect(wrapper.find(ui('explorer-submodules-empty')).exists()).toBe(false)
  })

  it('asks the parent to reload the listing', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { submodules, submoduleState: 'ready' } })
    await flushPromises()
    await wrapper.get(ui('explorer-submodules-refresh')).trigger('click')
    expect(wrapper.emitted('reloadSubmodules')).toEqual([[]])
  })
})

describe('GcWorkspaceSidebar subtrees', () => {
  const subtrees = [subtreeEntry({ prefix: 'vendor/lib', remoteHint: 'https://example.test/lib.git' })]

  it('forwards subtree props to the sidebar group', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { subtrees, subtreeState: 'ready' } })
    await flushPromises()
    const group = wrapper.getComponent(GcSubtreeSidebarGroup)
    expect(group.props('subtrees')).toEqual(subtrees)
    expect(group.props('subtreeState')).toBe('ready')
  })

  it('re-emits the sidebar group pull as pullSubtree', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { subtrees, subtreeState: 'ready' } })
    await flushPromises()
    const group = wrapper.getComponent(GcSubtreeSidebarGroup)
    group.vm.$emit('pull', 'vendor/lib', 'https://example.test/lib.git', 'HEAD', false)
    expect(wrapper.emitted('pullSubtree')).toEqual([['vendor/lib', 'https://example.test/lib.git', 'HEAD', false]])
  })

  it('re-emits the sidebar group add as addSubtree', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { subtrees, subtreeState: 'ready' } })
    await flushPromises()
    const group = wrapper.getComponent(GcSubtreeSidebarGroup)
    group.vm.$emit('add', 'vendor/new', 'https://example.test/new.git', 'HEAD', true)
    expect(wrapper.emitted('addSubtree')).toEqual([['vendor/new', 'https://example.test/new.git', 'HEAD', true]])
  })
})

describe('GcWorkspaceSidebar worktree actions', () => {
  type SidebarWrapper = ReturnType<typeof mountSidebar>['wrapper']

  async function openWorktreeMenu(wrapper: SidebarWrapper, path: string): Promise<DOMWrapper<HTMLButtonElement>[]> {
    const rows = wrapper.findAll(ui('explorer-worktree'))
    expect(rows.length).toBeGreaterThan(0)
    const row = rows.find((candidate) => candidate.find(`[title="${path}"]`).exists())
    if (row === undefined) throw new Error(`Missing worktree row: ${path}`)
    await row.trigger('contextmenu', { clientX: 40, clientY: 40 })
    const entries = wrapper.get('[role="menu"]').findAll('button')
    expect(entries.length).toBeGreaterThan(0)
    return entries
  }

  function menuEntry(entries: DOMWrapper<HTMLButtonElement>[], label: string): DOMWrapper<HTMLButtonElement> {
    const match = entries.find((entry) => entry.text() === label)
    if (match === undefined) throw new Error(`Missing worktree menu entry: ${label}`)
    return match
  }

  it('compares a selected worktree WIP with a ref and renders the returned diff', async () => {
    const { wrapper } = await mountLoaded()
    const files = [{ ...diffFile, oldPath: 'overlap.txt', newPath: 'overlap.txt' }]
    expect(files.length).toBeGreaterThan(0)
    commands.getWorktreeWipDiff.mockResolvedValue({ status: 'ok', data: files })
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.compareWip).trigger('click')
    const comparison = () => wrapper.get(ui('worktree-wip-comparison'))
    await comparison().get('input[list="worktree-wip-refs"]').setValue(ROOT_BRANCH)
    await comparison().get('form').trigger('submit')
    await flushPromises()
    expect(commands.getWorktreeWipDiff).toHaveBeenCalledWith(LINKED_PATH, ROOT_BRANCH)
    expect(comparison().text()).toContain('overlap.txt')
    expect(comparison().find('article').exists()).toBe(true)
  })

  async function mountLoaded(records: readonly Worktree[] = worktrees) {
    seedWorktrees(records)
    const mounted = mountSidebar(true)
    await flushPromises()
    expect(mounted.store.worktreeRows.length).toBe(records.length)
    return mounted
  }

  it('derives the worktree menu at runtime and enables every backed entry', async () => {
    const { wrapper } = await mountLoaded()
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    expect(entries.map((entry) => entry.text())).toEqual([
      menuLabels.openThisWorktree, menuLabels.openWorktreeInNewTab,
      WORKTREE_COPY.compareWip,
      WORKTREE_COPY.remove, menuLabels.removeWorktreeAndBranch, menuLabels.lockWorktree,
    ])
    for (const entry of entries) expect(entry.attributes('disabled')).toBeUndefined()
  })

  it('opens the linked worktree in a new tab once the admission grant succeeds', async () => {
    const { wrapper } = await mountLoaded()
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.openWorktreeInNewTab).trigger('click')
    await flushPromises()
    expect(navigation.openWorktree).toHaveBeenCalledWith(REPO_PATH, LINKED_PATH)
    expect(wrapper.find(ui('explorer-worktree-open-error')).exists()).toBe(false)
  })

  it('surfaces the admission refusal and never opens a tab for the linked worktree', async () => {
    navigation.openWorktree.mockResolvedValueOnce({ code: 'repository_not_in_session', message: 'Repository is not open in this session.' })
    const { wrapper } = await mountLoaded()
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.openWorktreeInNewTab).trigger('click')
    await flushPromises()
    expect(wrapper.get(ui('explorer-worktree-open-error')).text()).toBe('Repository is not open in this session.')
  })

  it('shows sidebar removal confirmation and cancels without invoking removal', async () => {
    const { wrapper, store } = await mountLoaded()
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.remove).trigger('click')
    await flushPromises()
    expect(commands.getWorktreeState).toHaveBeenCalledTimes(1)
    expect(commands.getWorktreeState).toHaveBeenCalledWith(REPO_PATH, LINKED_PATH)
    const dialog = wrapper.get('[role="alertdialog"]')
    expect(dialog.text()).toContain(WORKTREE_COPY.confirmRemove)
    expect(dialog.text()).toContain(LINKED_PATH)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
    await menuEntry(dialog.findAll('button'), WORKTREE_COPY.cancel).trigger('click')
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(store.worktreeConfirmation).toBeNull()
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it('shows a status inspection refusal instead of opening removal confirmation', async () => {
    const { wrapper, store } = await mountLoaded()
    const cached = store.worktreeRows.find(row => row.worktree.path === LINKED_PATH)
    expect(cached).toBeDefined()
    expect(cached!.state).not.toBeNull()
    store.worktreeRows = store.worktreeRows.map(row => row.worktree.path === LINKED_PATH
      ? { ...row, state: null, error: null } : row)
    const readsBeforeRemoval = commands.getWorktreeState.mock.calls.length
    const refusal = { code: 'worktree', message: 'Worktree status could not be inspected' }
    commands.getWorktreeState.mockResolvedValue({ status: 'error', error: refusal })
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.remove).trigger('click')
    await flushPromises()
    expect(commands.getWorktreeState).toHaveBeenCalledTimes(readsBeforeRemoval + 1)
    expect(commands.getWorktreeState).toHaveBeenLastCalledWith(REPO_PATH, LINKED_PATH)
    expect(wrapper.get('[role="alert"]').text()).toContain(refusal.message)
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it('leaves confirmation ownership to the visible worktree manager', async () => {
    const { wrapper, store } = await mountLoaded()
    await wrapper.setProps({ managingWorktrees: true })
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.remove).trigger('click')
    await flushPromises()
    expect(store.worktreeConfirmation?.paths).toEqual([LINKED_PATH])
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    await wrapper.setProps({ managingWorktrees: false })
    expect(wrapper.findAll('[role="alertdialog"]')).toHaveLength(1)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it('confirms sidebar removal through the safe store command and reloads the listing', async () => {
    const { wrapper } = await mountLoaded()
    const listings = commands.listWorktrees.mock.calls.length
    expect(listings).toBeGreaterThan(0)
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.remove).trigger('click')
    await flushPromises()
    seedWorktrees([worktrees[0]])
    await menuEntry(wrapper.get('[role="alertdialog"]').findAll('button'), WORKTREE_COPY.confirm).trigger('click')
    await flushPromises()
    expect(commands.removeWorktree).toHaveBeenCalledTimes(1)
    expect(commands.removeWorktree).toHaveBeenCalledWith(REPO_PATH, LINKED_PATH, false)
    expect(commands.listWorktrees.mock.calls.length).toBe(listings + 1)
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(wrapper.find(`[title="${LINKED_PATH}"]`).exists()).toBe(false)
  })

  it('surfaces dirty worktree refusal and retains the sidebar row', async () => {
    const refusal = { code: 'worktree', message: 'Dirty worktrees cannot be removed' }
    commands.removeWorktree.mockResolvedValue({ status: 'error', error: refusal })
    const { wrapper } = await mountLoaded()
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.remove).trigger('click')
    await flushPromises()
    await menuEntry(wrapper.get('[role="alertdialog"]').findAll('button'), WORKTREE_COPY.confirm).trigger('click')
    await flushPromises()
    expect(commands.removeWorktree).toHaveBeenCalledTimes(1)
    expect(commands.removeWorktree).toHaveBeenCalledWith(REPO_PATH, LINKED_PATH, false)
    expect(wrapper.get('[role="alert"]').text()).toContain(refusal.message)
    expect(wrapper.find(`[title="${LINKED_PATH}"]`).exists()).toBe(true)
  })

  it.each([REPO_PATH, LOCKED_PATH])('refuses ordinary removal of protected worktree %s', async (path) => {
    const { wrapper } = await mountLoaded([worktrees[0], lockedWorktree])
    const entries = await openWorktreeMenu(wrapper, path)
    const remove = menuEntry(entries, WORKTREE_COPY.remove)
    expect(remove.attributes('disabled')).toBeDefined()
    await remove.trigger('click')
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it('locks an unlocked worktree through the engine and reloads the listing', async () => {
    const { wrapper } = await mountLoaded()
    const listings = commands.listWorktrees.mock.calls.length
    expect(listings).toBeGreaterThan(0)
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.lockWorktree).trigger('click')
    await flushPromises()
    expect(commands.setWorktreeLock).toHaveBeenCalledTimes(1)
    expect(commands.setWorktreeLock).toHaveBeenCalledWith(REPO_PATH, { worktreePath: LINKED_PATH, locked: true, reason: null })
    expect(wrapper.get(ui('explorer-worktree-action.notice')).text()).toContain(LINKED_PATH)
    expect(commands.listWorktrees.mock.calls.length).toBe(listings + 1)
  })

  it('labels a locked worktree with unlock and unlocks it', async () => {
    const { wrapper } = await mountLoaded([worktrees[0], lockedWorktree])
    const entries = await openWorktreeMenu(wrapper, LOCKED_PATH)
    const labels = entries.map((entry) => entry.text())
    expect(labels).toContain(WORKTREE_COPY.unlock)
    expect(labels).not.toContain(menuLabels.lockWorktree)
    await menuEntry(entries, WORKTREE_COPY.unlock).trigger('click')
    await flushPromises()
    expect(commands.setWorktreeLock).toHaveBeenCalledTimes(1)
    expect(commands.setWorktreeLock).toHaveBeenCalledWith(REPO_PATH, { worktreePath: LOCKED_PATH, locked: false, reason: null })
  })

  it('surfaces a lock refusal instead of a silent no-op', async () => {
    const { wrapper } = await mountLoaded()
    commands.setWorktreeLock.mockResolvedValue({ status: 'error', error: lockRefusal })
    const listings = commands.listWorktrees.mock.calls.length
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.lockWorktree).trigger('click')
    await flushPromises()
    const alert = wrapper.get(ui('explorer-worktree-action.error'))
    expect(alert.text()).toContain(lockRefusal.message)
    expect(alert.text()).toContain(lockRefusal.code)
    expect(wrapper.find(ui('explorer-worktree-action.notice')).exists()).toBe(false)
    expect(commands.listWorktrees.mock.calls.length).toBe(listings)
  })

  it('never removes a worktree with its branch without a confirmed preview', async () => {
    const { wrapper } = await mountLoaded()
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    expect(commands.previewDestructiveOperation).toHaveBeenCalledTimes(1)
    expect(commands.previewDestructiveOperation).toHaveBeenCalledWith(REPO_PATH, {
      kind: 'removeWorktreeWithBranch', worktreePath: LINKED_PATH, branchName: LINKED_BRANCH,
    })
    expect(commands.removeWorktreeWithBranch).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="destructive-confirmation.description"]').text()).toContain(LINKED_PATH)
    await wrapper.get('[data-ui="destructive-confirmation.cancel"]').trigger('click')
    await flushPromises()
    expect(commands.removeWorktreeWithBranch).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="destructive-confirmation.confirm"]').exists()).toBe(false)
  })

  it('removes the worktree and its branch once the previewed consequence is confirmed', async () => {
    const { wrapper } = await mountLoaded()
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.removeWorktreeWithBranch).toHaveBeenCalledTimes(1)
    expect(commands.removeWorktreeWithBranch).toHaveBeenCalledWith(REPO_PATH, { worktreePath: LINKED_PATH, branchName: LINKED_BRANCH })
    expect(wrapper.get(ui('explorer-worktree-action.notice')).text()).toContain(LINKED_PATH)
    expect(wrapper.find('[data-ui="destructive-confirmation.confirm"]').exists()).toBe(false)
  })

  it('reports a surviving branch as its own outcome rather than a plain failure', async () => {
    const { wrapper } = await mountLoaded()
    commands.removeWorktreeWithBranch.mockResolvedValue({ status: 'error', error: branchSurvivesRefusal })
    seedWorktrees([worktrees[0]])
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    const partial = wrapper.get(ui('explorer-worktree-action.partial'))
    expect(partial.text()).toContain(WORKTREE_COPY.branchSurvives(LINKED_PATH, LINKED_BRANCH))
    expect(partial.text()).toContain(branchSurvivesRefusal.message)
    expect(wrapper.find(ui('explorer-worktree-action.error')).exists()).toBe(false)
    const rows = wrapper.findAll(ui('explorer-worktree'))
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(worktrees.length - 1)
    await wrapper.get(ui('explorer-worktree-action.dismiss')).trigger('click')
    expect(wrapper.find(ui('explorer-worktree-action.partial')).exists()).toBe(false)
  })
})

describe('GcWorkspaceSidebar remote host footer', () => {
  const PRIMARY_ENDPOINT = 'remote://session-1/repo-a'
  const SIBLING_ONE = 'remote://session-1/repo-b'
  const SIBLING_TWO = 'remote://session-1/repo-c'
  const OTHER_SESSION_ENDPOINT = 'remote://session-2/repo-z'

  function remoteRecord(endpoint: string, sessionId: string, label: string) {
    return {
      endpoint, host: 'box-96core', user: 'marc', port: 22, path: `/srv/${label}`, label,
      sessionId, incarnation: 'inc-1', daemonVersion: '0.9.3', health: { status: 'connected' as const },
    }
  }

  function seedRemoteConnections(pinia: ReturnType<typeof createPinia>) {
    const remoteConnections = useRemoteConnectionsStore(pinia)
    remoteConnections.$patch({
      connections: {
        [PRIMARY_ENDPOINT]: remoteRecord(PRIMARY_ENDPOINT, 'session-1', 'repo-a'),
        [SIBLING_ONE]: remoteRecord(SIBLING_ONE, 'session-1', 'repo-b'),
        [SIBLING_TWO]: remoteRecord(SIBLING_TWO, 'session-1', 'repo-c'),
        [OTHER_SESSION_ENDPOINT]: remoteRecord(OTHER_SESSION_ENDPOINT, 'session-2', 'repo-z'),
      },
    })
    return remoteConnections
  }

  it('says nothing about a remote host for a local repository', async () => {
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    expect(wrapper.find(ui('explorer-remote-host')).exists()).toBe(false)
  })

  it('shows the daemon version and session repository count', async () => {
    commands.remoteHostSpecs.mockResolvedValue({
      status: 'ok',
      data: { schemaVersion: 1, cpuCount: 8, totalMemoryBytes: 16 * HOST_SPECS_BYTES_PER_GIBIBYTE, osKernel: 'Linux 6.9.0 x86_64' },
    })
    const { pinia, wrapper } = mountSidebar(true, { repoPath: PRIMARY_ENDPOINT })
    seedRemoteConnections(pinia)
    await flushPromises()
    const footer = wrapper.get(ui('explorer-remote-host'))
    expect(footer.text()).toContain(EXPLORER_COPY.daemonVersion('0.9.3'))
    expect(footer.text()).toContain(EXPLORER_COPY.activeRepositories(3))
  })

  it('requests host specs for the connection identity and shows a loading state before the probe resolves', async () => {
    let resolveSpecs: ((value: { status: 'ok'; data: RemoteHostSpecs }) => void) | null = null
    commands.remoteHostSpecs.mockImplementation(() => new Promise((resolve) => { resolveSpecs = resolve }))
    const { pinia, wrapper } = mountSidebar(true, { repoPath: PRIMARY_ENDPOINT })
    seedRemoteConnections(pinia)
    await nextTick()
    expect(commands.remoteHostSpecs).toHaveBeenCalledWith({ schemaVersion: 1, host: 'box-96core', user: 'marc', port: 22 })
    const specs = wrapper.get(ui('explorer-remote-host-specs'))
    expect(specs.text()).toBe(EXPLORER_COPY.hostSpecsLoading)
    expect(specs.attributes('role')).toBe('status')
    const resolved: RemoteHostSpecs = { schemaVersion: 1, cpuCount: 8, totalMemoryBytes: 16 * HOST_SPECS_BYTES_PER_GIBIBYTE, osKernel: 'Linux 6.9.0 x86_64' }
    expect(resolveSpecs).not.toBeNull()
    resolveSpecs!({ status: 'ok', data: resolved })
    await flushPromises()
    expect(wrapper.get(ui('explorer-remote-host-specs')).text()).toBe(EXPLORER_COPY.hostSpecsSummary(resolved))
  })

  it('shows a typed failure message when the host-specs probe rejects, never a silent default', async () => {
    commands.remoteHostSpecs.mockResolvedValue({ status: 'error', error: { code: 'remote_host_specs', message: 'ssh: connection refused' } })
    const { pinia, wrapper } = mountSidebar(true, { repoPath: PRIMARY_ENDPOINT })
    seedRemoteConnections(pinia)
    await flushPromises()
    const specs = wrapper.get(ui('explorer-remote-host-specs'))
    expect(specs.text()).toBe(EXPLORER_COPY.hostSpecsFailed('ssh: connection refused'))
    expect(specs.attributes('role')).toBe('alert')
  })

  it('lists only same-session sibling repositories as one-click switch targets', async () => {
    const { pinia, wrapper } = mountSidebar(true, { repoPath: PRIMARY_ENDPOINT })
    seedRemoteConnections(pinia)
    await flushPromises()
    const switches = wrapper.findAll(ui('explorer-remote-switch'))
    expect(switches.length).toBeGreaterThan(0)
    expect(switches).toHaveLength(2)
    expect(switches.map((entry) => entry.attributes('aria-label'))).toEqual([
      EXPLORER_COPY.switchToRepository('repo-b'), EXPLORER_COPY.switchToRepository('repo-c'),
    ])
  })

  it('switches to a sibling repository through the linked-worktree admission grant', async () => {
    const { pinia, wrapper } = mountSidebar(true, { repoPath: PRIMARY_ENDPOINT })
    seedRemoteConnections(pinia)
    await flushPromises()
    await wrapper.findAll(ui('explorer-remote-switch'))[0]!.trigger('click')
    expect(navigation.openWorktree).toHaveBeenCalledWith(PRIMARY_ENDPOINT, SIBLING_ONE)
  })

  it('shows the refusal message and does not clear it on the next click when the sibling grant is refused', async () => {
    navigation.openWorktree.mockResolvedValueOnce({ code: 'repository_not_in_session', message: 'Repository is not open in this session.' })
    const { pinia, wrapper } = mountSidebar(true, { repoPath: PRIMARY_ENDPOINT })
    seedRemoteConnections(pinia)
    await flushPromises()
    await wrapper.findAll(ui('explorer-remote-switch'))[0]!.trigger('click')
    await flushPromises()
    expect(wrapper.get(ui('explorer-worktree-open-error')).text()).toBe('Repository is not open in this session.')
  })
})

describe('GcWorkspaceSidebar header label presentation', () => {
  const ENDPOINT = 'remote://session-1/grant-1'

  it('prefers catalog record label reactively while keeping repoPath title and identity intact', async () => {
    const { pinia, store, wrapper } = mountSidebar(true, { repoPath: ENDPOINT })
    const connections = useRemoteConnectionsStore(pinia)
    connections.$patch({
      connections: {
        [ENDPOINT]: {
          endpoint: ENDPOINT, host: 'box-96core', user: 'marc', port: 22, path: '/srv/repo',
          label: 'Worker QA', sessionId: 'session-1', incarnation: 'inc-1', daemonVersion: '0.9.3',
          health: { status: 'connected' },
        },
      },
    })
    await flushPromises()
    const heading = wrapper.get('header span')
    expect(heading.text()).toBe('Worker QA')
    expect(heading.attributes('title')).toBe(ENDPOINT)

    connections.connections[ENDPOINT]!.label = 'Worker QA Updated'
    await nextTick()
    expect(wrapper.get('header span').text()).toBe('Worker QA Updated')
    expect(wrapper.get('header span').attributes('title')).toBe(ENDPOINT)
    expect(store.repoPath).toBe(ENDPOINT)
  })

  it('falls back to repositoryName or default copy when record is unavailable', async () => {
    const { store, wrapper } = mountSidebar(true, { repoPath: 'remote://unknown/grant' })
    await flushPromises()
    const heading = wrapper.get('header span')
    expect(heading.text()).toBe(store.repositoryName ?? REPOSITORY_COPY.noRepositoryOpen)
  })

  it('retains local repository name for local repositories without remote catalog lookup', async () => {
    const { store, wrapper } = mountSidebar(true, { repoPath: REPO_PATH })
    await flushPromises()
    expect(wrapper.get('header span').text()).toBe(store.repositoryName)
    expect(wrapper.get('header span').attributes('title')).toBe(REPO_PATH)
  })
})
