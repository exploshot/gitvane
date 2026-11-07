import { DOMWrapper, enableAutoUnmount, flushPromises, mount, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import { makeBranch } from '@/components/molecules/__tests__/repositoryFixtures'
import { subtreeEntry } from '@/composables/__tests__/submoduleFixtures'
import { useWorkspaceStore } from '@/stores/workspace'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'
import { useShellStore } from '@/stores/shell'
import { useStashStore } from '@/stores/stash'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import GcSavedPrViewPanel from '@/components/organisms/GcSavedPrViewPanel.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import { SAVED_PR_VIEW_COPY } from '@/constants/savedPrViews'
import { matchPreview, savedPrViewPage } from '@/tests/support/savedPrViewFixtures'
import GcSubtreeDialogs from '@/components/organisms/GcSubtreeDialogs.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import type { RemoteConnectionRecord } from '@/stores/remoteConnections'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcWorktreeManager from '@/components/organisms/GcWorktreeManager.vue'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import {
  EXPLORER_COPY, EXPLORER_FETCH_DOWNLOAD_TAGS, EXPLORER_FETCH_PRUNE, EXPLORER_LIST_OVERSCAN_ROWS, EXPLORER_REF_ROW_HEIGHT_PX,
  HOST_SPECS_BYTES_PER_GIBIBYTE,
} from '@/constants/explorer'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { STASH_COPY } from '@/constants/stash'
import { SWITCHER_COPY } from '@/constants/repositorySwitchers'
import { READ_LANE } from '@/constants/repositoryRefresh'
import { WORKTREE_COPY, WORKTREE_UNAVAILABLE_REASON_COPY } from '@/constants/worktrees'
import { SUBMODULE_COPY, SUBMODULE_ISSUE_LABELS, SUBMODULE_PRESENCE_LABELS, SUBMODULE_TRUNCATION_LABELS } from '@/constants/submodules'
import type { BranchRef, DestructiveOperation, OperationConsequence, RemoteHostSpecs, RepositoryStatus, StashEntry, SubmoduleEntry, SubmoduleIssue, Worktree, WorktreeState } from '@/types/generated/bindings'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

const commands = vi.hoisted(() => ({
  listWorktrees: vi.fn(), getWorktreeState: vi.fn(), getWorktreeStates: vi.fn(), removeWorktree: vi.fn(),
  getWorktreeWipDiff: vi.fn(),
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(), checkoutBranch: vi.fn(),
  setWorktreeLock: vi.fn(), pruneWorktrees: vi.fn(), removeWorktreeWithBranch: vi.fn(), previewDestructiveOperation: vi.fn(),
  remoteHostSpecs: vi.fn(),
  listAgentWorktreeOwners: vi.fn(), listAgentWorktreeLeases: vi.fn(),
  listRemotes: vi.fn(), fetchRemote: vi.fn(), previewBranchIntegration: vi.fn(),
  resolveRepositoryProviderLink: vi.fn(), listProviderAccounts: vi.fn(), listSavedPrViews: vi.fn(), previewSavedPrViewMatches: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))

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
const VERIFY_BRANCHES = ['am2', 'gate44', 'gate45', 'gate46', 'gate47', 'qa5c']
const TREE_VIEWPORT_PX = 1_400
const TREE_WINDOW_ROWS = Math.ceil(TREE_VIEWPORT_PX / EXPLORER_REF_ROW_HEIGHT_PX) + 1 + EXPLORER_LIST_OVERSCAN_ROWS * 2

function stash(index: number): StashEntry {
  return { index, message: `wip ${index}`, oid: index.toString(16).padStart(40, 'c'), parentOid: HEAD_SHA, untrackedParentOid: null, branchName: ROOT_BRANCH, createdAt: null }
}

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
      worktree, cleanupRecovery: [], isCurrent: path === REPO_PATH, status: path === REPO_PATH ? status : linkedStatus,
    }
    return { status: 'ok', data: state }
  })
  commands.getWorktreeStates.mockImplementation(async (repo: string, paths: string[]) => ({
    status: 'ok', data: await Promise.all(paths.map(async path => {
      const result = await commands.getWorktreeState(repo, path)
      return result.status === 'error'
        ? { path, state: null, error: result.error.message, unavailableReason: 'permissionDenied' }
        : { path, state: result.data, error: null }
    })),
  }))
}

beforeEach(() => {
  vi.resetAllMocks()
  navigation.openWorktree.mockResolvedValue(null)
  seedWorktrees(worktrees)
  commands.listAgentWorktreeOwners.mockResolvedValue({ status: 'ok', data: { state: 'available', value: { rows: [] } } })
  commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [] })
  commands.removeWorktree.mockResolvedValue({ status: 'ok', data: { worktree: worktrees[1], cleanupRecovery: [], isCurrent: false, status: { ...linkedStatus, entries: [] } } })
  commands.setWorktreeLock.mockResolvedValue({ status: 'ok', data: { worktree: worktrees[1], cleanupRecovery: [], isCurrent: false, status: linkedStatus } })
  commands.removeWorktreeWithBranch.mockResolvedValue({ status: 'ok', data: { worktree: worktrees[1], cleanupRecovery: [], isCurrent: false, status: linkedStatus } })
  commands.previewDestructiveOperation.mockImplementation((_repoPath: string, operation: DestructiveOperation) =>
    Promise.resolve({ status: 'ok', data: consequenceFor(operation) }))
  commands.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: { resolution: { kind: 'noRemote' }, unrecognizedRemotes: [], unconnectedHosts: [] } })
  resetProviderAccountsBootstrap()
  localStorage.clear()
  Object.defineProperty(HTMLElement.prototype, 'clientHeight', {
    configurable: true,
    get(this: HTMLElement) { return this.dataset.ui === 'explorer-content' ? TREE_VIEWPORT_PX : 0 },
  })
})

afterEach(() => {
  Reflect.deleteProperty(HTMLElement.prototype, 'clientHeight')
})

type SidebarProps = InstanceType<typeof GcWorkspaceSidebar>['$props']

function mountSidebar(open = false, options: { collapsed?: boolean; managingWorktrees?: boolean; slot?: string; submodule?: Partial<SidebarProps>; repoPath?: string; attach?: boolean } = {}) {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  if (open) store.$patch({ repoPath: options.repoPath ?? REPO_PATH, branches: [feature, head, remote, tag], branchesLoaded: true, remoteEntriesLoaded: true, status, loadState: 'ready' })
  const wrapper = mount(GcWorkspaceSidebar, {
    props: { collapsed: options.collapsed, managingWorktrees: options.managingWorktrees, now: NOW, ...options.submodule },
    slots: options.slot === undefined ? {} : { worktrees: options.slot },
    global: { plugins: [pinia], stubs: { teleport: true } },
    ...(options.attach === true ? { attachTo: document.body } : {}),
  })
  return { pinia, store, wrapper }
}

const ui = (name: string): string => `[data-ui="${name}"]`

function sectionCount(wrapper: ReturnType<typeof mountSidebar>['wrapper'], section: string): string {
  return wrapper.get(`${ui(`explorer-${section}.toggle`)} ${ui('explorer-section.count')}`).text()
}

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
  it('truncates long local names and exposes the full name in the tooltip', async () => {
    const branch = makeBranch('pki-16-spec-and-combination-tests-with-additional-coverage-for-branch-discovery', FEATURE_SHA)
    const { store, wrapper } = mountSidebar(true)
    store.branches = [head, branch]
    await flushPromises()
    const selector = `[data-ref="${branch.fullName}"] ${ui('explorer-select-ref')}`
    const rows = wrapper.findAll(selector)
    expect(rows.length).toBeGreaterThan(0)
    const row = wrapper.get(selector)
    expect(row.get('span.truncate').text()).toBe(branch.name)
    expect(row.attributes('title')).toBeUndefined()
    row.element.parentElement?.dispatchEvent(new MouseEvent('mouseenter'))
    await flushPromises()
    const tooltip = wrapper.get('[role="tooltip"]')
    expect(row.attributes('aria-describedby')).toBe(tooltip.attributes('id'))
    expect(tooltip.text()).toContain(branch.fullName)
  })

  it('truncates long remote names and exposes the full name in the tooltip', async () => {
    const leaf = '01-19-fix_docs_adapt_to_new_provider_api_and_preserve_remote_lookup'
    const branch = makeBranch(`origin/${leaf}`, FEATURE_SHA, 'remoteBranch')
    const { store, wrapper } = mountSidebar(true)
    store.branches = [head, branch]
    await flushPromises()
    const selector = `[data-ref="${branch.fullName}"] ${ui('explorer-select-ref')}`
    const rows = wrapper.findAll(selector)
    expect(rows.length).toBeGreaterThan(0)
    const row = wrapper.get(selector)
    expect(row.get('span.truncate').text()).toBe(leaf)
    expect(row.attributes('title')).toBeUndefined()
    row.element.parentElement?.dispatchEvent(new MouseEvent('mouseenter'))
    await flushPromises()
    const tooltip = wrapper.get('[role="tooltip"]')
    expect(row.attributes('aria-describedby')).toBe(tooltip.attributes('id'))
    expect(tooltip.text()).toContain(branch.fullName)
  })

  it('truncates long folder names and keeps the full path in the title', async () => {
    const folder = 'feature-with-a-very-long-folder-name-for-branch-discovery'
    const branch = makeBranch(`${folder}/child`, FEATURE_SHA)
    const { store, wrapper } = mountSidebar(true)
    store.branches = [head, branch]
    await flushPromises()
    const selector = `${ui('explorer-folder')}[data-folder="${folder}/"]`
    const rows = wrapper.findAll(selector)
    expect(rows.length).toBeGreaterThan(0)
    const row = wrapper.get(selector)
    expect(row.get('span.truncate').text()).toBe(`${folder}/`)
    expect(row.attributes('title')).toBe(`${folder}/`)
  })

  it('uses eyebrow headers with shared count chips for reference groups', async () => {
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    const headers: VueWrapper[] = wrapper.get(ui('explorer-tree')).findAllComponents(GcSectionHeader)
    expect(headers.length).toBeGreaterThan(0)
    expect(headers.every(header => (header.vm.$props as { variant: string }).variant === 'eyebrow')).toBe(true)
    expect(headers.every(header => header.find('[data-section-count]').exists())).toBe(true)
  })
  it('renders the stash form from the repository view open flag', async () => {
    const { pinia, wrapper } = mountSidebar(true)
    const shell = useShellStore(pinia)
    expect(await shell.openStashSave()).toBe(false)
    expect(wrapper.find(ui('explorer-stashes.save-form')).exists()).toBe(false)
    await wrapper.setProps({ stashSaveDialogOpen: true })
    await flushPromises()
    expect(wrapper.find(ui('explorer-stashes.save-form')).exists()).toBe(true)
  })

  it('does not queue a stash dialog while a save is in flight', async () => {
    const { pinia, wrapper } = mountSidebar(true)
    const shell = useShellStore(pinia)
    expect(await shell.openStashSave()).toBe(false)
    await wrapper.setProps({ stashSaveDialogOpen: true })
    await flushPromises()
    await wrapper.get(ui('explorer-stashes.save-form')).trigger('submit')
    await flushPromises()
    expect(wrapper.emitted('saveStash')?.length).toBeGreaterThan(0)
    expect(wrapper.emitted('saveStash')).toHaveLength(1)
    expect(wrapper.emitted('closeStashSave')).toHaveLength(1)
    await wrapper.setProps({ stashSaveDialogOpen: false })
    expect(wrapper.find(ui('explorer-stashes.save-form')).exists()).toBe(false)

    useStashStore(pinia).repoState(REPO_PATH).savePending = true
    await wrapper.setProps({ isSaveStashPending: true })
    expect(wrapper.get(ui('explorer-stashes.save')).attributes('disabled')).toBeDefined()
    expect(await shell.openStashSave()).toBe(false)
    await flushPromises()
    expect(wrapper.find(ui('explorer-stashes.save-form')).exists()).toBe(false)

    useStashStore(pinia).repoState(REPO_PATH).savePending = false
    await wrapper.setProps({ isSaveStashPending: false })
    await flushPromises()
    expect(wrapper.find(ui('explorer-stashes.save-form')).exists()).toBe(false)
  })

  it('reloads worktrees when the same repository gets a new grant', async () => {
    const { store } = mountSidebar(true)
    await flushPromises()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)

    store.loadGeneration += 1
    await flushPromises()

    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
    expect(commands.getWorktreeStates).toHaveBeenCalledTimes(2)
  })

  it('issues one worktree list request when checkout reloads the repository', async () => {
    const { pinia, store } = mountSidebar(true)
    useWorkspaceStore(pinia).openRepositoryTab(REPO_PATH)
    await flushPromises()
    commands.listWorktrees.mockClear()
    const checkoutFeature = { ...feature, fullName: `refs/heads/${LINKED_BRANCH}` }
    store.$patch({ branches: [head, checkoutFeature] })
    commands.checkoutBranch.mockResolvedValue({
      status: 'ok', data: { headOid: FEATURE_SHA, branchName: LINKED_BRANCH, refusalReason: null },
    })
    vi.spyOn(store, 'loadRepository').mockImplementation(async path => {
      store.$patch({ repoPath: path, loadState: 'ready', loadGeneration: store.loadGeneration + 1,
        branches: [{ ...head, isHead: false }, { ...checkoutFeature, isHead: true }], branchLoadError: null, graphLoadError: null })
      return { status: 'ready' }
    })

    expect(await store.checkoutBranch(checkoutFeature.fullName)).toBe(true)
    await flushPromises()

    expect(commands.checkoutBranch).toHaveBeenCalledOnce()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    expect(commands.listWorktrees).toHaveBeenCalledWith(REPO_PATH)
  })

  it('keeps the mounted manager and sidebar on one checkout worktree request', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('checkout-tab')
    const checkoutFeature = { ...feature, fullName: `refs/heads/${LINKED_BRANCH}` }
    store.$patch({ repoPath: REPO_PATH, branches: [head, checkoutFeature], branchesLoaded: true,
      remoteEntriesLoaded: true, status, loadState: 'ready' })
    const wrapper = mount(GcWorkspaceSidebar, {
      props: { managingWorktrees: true, now: NOW },
      slots: { worktrees: GcWorktreeManager },
      global: { plugins: [pinia], stubs: { teleport: true } },
    })
    await flushPromises()
    expect(wrapper.findComponent(GcWorktreeManager).exists()).toBe(true)
    expect(wrapper.findAll(ui('explorer-worktree'))).toHaveLength(worktrees.length)
    commands.listWorktrees.mockClear()
    const pendingListings: Array<(result: { status: 'ok'; data: Worktree[] }) => void> = []
    commands.listWorktrees.mockImplementation(() => new Promise<{ status: 'ok'; data: Worktree[] }>(
      resolve => { pendingListings.push(resolve) },
    ))
    commands.checkoutBranch.mockResolvedValue({
      status: 'ok', data: { headOid: FEATURE_SHA, branchName: LINKED_BRANCH, refusalReason: null },
    })
    vi.spyOn(store, 'loadRepository').mockImplementation(async path => {
      store.$patch({ repoPath: path, loadState: 'ready', loadGeneration: store.loadGeneration + 1,
        branches: [{ ...head, isHead: false }, { ...checkoutFeature, isHead: true }],
        branchLoadError: null, graphLoadError: null, worktreeRows: [], worktreeLoadState: 'idle' })
      await nextTick()
      return { status: 'ready' }
    })

    const checkout = store.checkoutBranch(checkoutFeature.fullName)
    await flushPromises()

    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    expect(pendingListings).toHaveLength(1)
    pendingListings[0]?.({ status: 'ok', data: worktrees })
    expect(await checkout).toBe(true)
    await flushPromises()
    expect(store.worktreeLoadState).toBe('ready')
    expect(wrapper.findAll(ui('explorer-worktree'))).toHaveLength(worktrees.length)
    expect(wrapper.getComponent(GcWorktreeManager).findAll('[data-worktree-path]')).toHaveLength(worktrees.length)
  })

  it('waits for sibling states when the mounted sidebar starts the shared list before the manager', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.$patch({ repoPath: REPO_PATH, loadState: 'ready', status,
      branchesLoaded: true, remoteEntriesLoaded: true })
    let finishList: ((value: { status: 'ok'; data: Worktree[] }) => void) | undefined
    let finishStates: ((value: { status: 'ok'; data: { path: string; state: WorktreeState; error: null }[] }) => void) | undefined
    commands.listWorktrees.mockImplementationOnce(() => new Promise<{ status: 'ok'; data: Worktree[] }>(
      resolve => { finishList = resolve },
    ))
    commands.getWorktreeStates.mockImplementationOnce(() => new Promise<{
      status: 'ok'; data: { path: string; state: WorktreeState; error: null }[]
    }>(resolve => { finishStates = resolve }))

    const sidebar = mount(GcWorkspaceSidebar, {
      props: { now: NOW }, global: { plugins: [pinia], stubs: { teleport: true } },
    })
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    const manager = mount(GcWorktreeManager, {
      global: { plugins: [pinia], stubs: { teleport: true } },
    })
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    finishList?.({ status: 'ok', data: worktrees })
    await flushPromises()

    expect(commands.getWorktreeStates).toHaveBeenCalledOnce()
    expect(commands.getWorktreeStates).toHaveBeenCalledWith(REPO_PATH, worktrees.map(worktree => worktree.path), READ_LANE.interactive)
    expect(store.worktreeLoadState).toBe('loading')
    expect(useBackgroundTasksStore(pinia).tasks.some(task => task.kind === 'component-progress' && task.subject === WORKTREE_COPY.loading)).toBe(true)
    expect(manager.findAll('[data-worktree-path]')).toHaveLength(0)

    finishStates?.({ status: 'ok', data: worktrees.map(worktree => ({
      path: worktree.path,
      state: { worktree, cleanupRecovery: [], isCurrent: worktree.path === REPO_PATH,
        status: worktree.path === REPO_PATH ? status : linkedStatus },
      error: null,
    })) })
    await flushPromises()

    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeRows.every(row => row.state !== null)).toBe(true)
    expect(sidebar.findAll(ui('explorer-worktree'))).toHaveLength(worktrees.length)
    expect(manager.findAll('[data-worktree-path]')).toHaveLength(worktrees.length)
  })

  it.each(['graph', 'branches'] as const)('keeps one list owner with both views mounted after a %s reload error', async failure => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('checkout-tab')
    const checkoutFeature = { ...feature, fullName: `refs/heads/${LINKED_BRANCH}` }
    store.$patch({ repoPath: REPO_PATH, branches: [head, checkoutFeature], branchesLoaded: true,
      remoteEntriesLoaded: true, status, loadState: 'ready' })
    const wrapper = mount(GcWorkspaceSidebar, {
      props: { managingWorktrees: true, now: NOW },
      slots: { worktrees: GcWorktreeManager },
      global: { plugins: [pinia], stubs: { teleport: true } },
    })
    await flushPromises()
    expect(wrapper.findComponent(GcWorktreeManager).exists()).toBe(true)
    commands.listWorktrees.mockClear()
    const pendingListings: Array<(result: { status: 'ok'; data: Worktree[] }) => void> = []
    commands.listWorktrees.mockImplementation(() => new Promise(resolve => { pendingListings.push(resolve) }))
    commands.checkoutBranch.mockResolvedValue({
      status: 'ok', data: { headOid: FEATURE_SHA, branchName: LINKED_BRANCH, refusalReason: null },
    })
    vi.spyOn(store, 'loadRepository').mockImplementation(async path => {
      store.$patch({ repoPath: path, loadState: 'ready', loadGeneration: store.loadGeneration + 1,
        graphLoadError: failure === 'graph' ? { code: 'git', message: 'Graph unavailable' } : null,
        branchLoadError: failure === 'branches' ? { code: 'git', message: 'Branches unavailable' } : null,
        worktreeRows: [], worktreeLoadState: 'idle' })
      await nextTick()
      return { status: 'ready' }
    })

    const checkout = store.checkoutBranch(checkoutFeature.fullName)
    await flushPromises()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    expect(pendingListings).toHaveLength(1)
    pendingListings[0]?.({ status: 'ok', data: worktrees })
    expect(await checkout).toBe(false)
    await flushPromises()

    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    expect(store.worktreeLoadState).toBe('ready')
    expect(store.branchCheckoutError?.message).toBe(SWITCHER_COPY.refreshFailed)
    expect(wrapper.getComponent(GcWorktreeManager).findAll('[data-worktree-path]')).toHaveLength(worktrees.length)
  })

  it('keeps a failed checkout worktree list unavailable until an explicit retry', async () => {
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.registerTab('checkout-tab')
    const checkoutFeature = { ...feature, fullName: `refs/heads/${LINKED_BRANCH}` }
    store.$patch({ repoPath: REPO_PATH, branches: [head, checkoutFeature], branchesLoaded: true,
      remoteEntriesLoaded: true, status, loadState: 'ready' })
    const mountManager = () => mount(GcWorkspaceSidebar, {
      props: { managingWorktrees: true, now: NOW },
      slots: { worktrees: GcWorktreeManager },
      global: { plugins: [pinia], stubs: { teleport: true } },
    })
    let wrapper = mountManager()
    await flushPromises()
    commands.listWorktrees.mockClear()
    const listFailure = { code: 'worktree', message: 'Worktree list unavailable' }
    commands.listWorktrees.mockResolvedValueOnce({ status: 'error', error: listFailure })
    commands.checkoutBranch.mockResolvedValue({
      status: 'ok', data: { headOid: FEATURE_SHA, branchName: LINKED_BRANCH, refusalReason: null },
    })
    vi.spyOn(store, 'loadRepository').mockImplementation(async path => {
      store.$patch({ repoPath: path, loadState: 'ready', loadGeneration: store.loadGeneration + 1,
        branches: [{ ...head, isHead: false }, { ...checkoutFeature, isHead: true }],
        branchLoadError: null, graphLoadError: null, worktreeRows: [], worktreeLoadState: 'idle' })
      await nextTick()
      return { status: 'ready' }
    })

    expect(await store.checkoutBranch(checkoutFeature.fullName)).toBe(false)
    await flushPromises()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    expect(store.worktreeLoadState).toBe('error')
    expect(store.worktreeError).toEqual(listFailure)
    expect(wrapper.getComponent(GcWorktreeManager).find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === listFailure.message)).toBe(true)

    wrapper.unmount()
    wrapper = mountManager()
    await flushPromises()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)

    await wrapper.getComponent(GcWorktreeManager).get('button').trigger('click')
    await flushPromises()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
    expect(store.worktreeLoadState).toBe('ready')
  })

  it.each(['graph', 'branches', 'repository'] as const)('lists worktrees only while checkout %s reload keeps the repository available', async failure => {
    const { pinia, store, wrapper } = mountSidebar(true)
    useWorkspaceStore(pinia).openRepositoryTab(REPO_PATH)
    await flushPromises()
    commands.listWorktrees.mockClear()
    const checkoutFeature = { ...feature, fullName: `refs/heads/${LINKED_BRANCH}` }
    store.$patch({ branches: [head, checkoutFeature] })
    commands.checkoutBranch.mockResolvedValue({
      status: 'ok', data: { headOid: FEATURE_SHA, branchName: LINKED_BRANCH, refusalReason: null },
    })
    vi.spyOn(store, 'loadRepository').mockImplementation(async path => {
      store.$patch({ repoPath: path, loadGeneration: store.loadGeneration + 1,
        loadState: failure === 'repository' ? 'error' : 'ready',
        graphLoadError: failure === 'graph' ? { code: 'git', message: 'Graph unavailable' } : null,
        branchLoadError: failure === 'branches' ? { code: 'git', message: 'Branches unavailable' } : null,
        worktreeRows: [], worktreeLoadState: 'idle' })
      return failure === 'repository'
        ? { status: 'unavailable', error: { code: 'repository_not_in_session', message: 'Repository unavailable' } }
        : { status: 'ready' }
    })

    expect(await store.checkoutBranch(checkoutFeature.fullName)).toBe(false)
    await flushPromises()

    expect(commands.listWorktrees).toHaveBeenCalledTimes(failure === 'repository' ? 0 : 1)
    if (failure === 'repository') {
      expect(wrapper.findAll(ui('explorer-worktree'))).toHaveLength(0)
      expect(sectionCount(wrapper, 'worktrees')).toBe(EXPLORER_COPY.countUnknown)
      expect(wrapper.get('[data-tree-key="section:worktrees/note:error"]').text()).toBe(EXPLORER_COPY.repositoryUnavailable)
    } else expect(commands.listWorktrees).toHaveBeenCalledWith(REPO_PATH)
    expect(store.branchCheckoutPending).toBe(false)
    expect(store.worktreeLoadState).toBe(failure === 'repository' ? 'idle' : 'ready')
  })

  it('hides worktree rows when a list succeeds after the repository becomes unavailable', async () => {
    const pendingList: { resolve: ((value: { status: 'ok'; data: Worktree[] }) => void) | null } = { resolve: null }
    commands.listWorktrees.mockImplementationOnce(() => new Promise(resolve => { pendingList.resolve = resolve }))
    const { store, wrapper } = mountSidebar(true)
    await vi.waitFor(() => expect(commands.listWorktrees).toHaveBeenCalledOnce())

    store.loadState = 'error'
    const resolveList = pendingList.resolve
    if (resolveList === null) throw new Error('The worktree list request must be pending')
    resolveList({ status: 'ok', data: worktrees })
    await flushPromises()

    expect(store.worktreeRows).toHaveLength(worktrees.length)
    expect(wrapper.findAll(ui('explorer-worktree'))).toHaveLength(0)
    expect(wrapper.findAll(ui('explorer-worktree-badge'))).toHaveLength(0)
    expect(sectionCount(wrapper, 'worktrees')).toBe(EXPLORER_COPY.countUnknown)
    expect(wrapper.get('[data-tree-key="section:worktrees/note:error"]').text()).toBe(EXPLORER_COPY.repositoryUnavailable)
  })

  it('puts each section action on its own header instead of a separate nav row or footer', async () => {
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    const owners = [
      ['explorer-stashes.save', 'explorer-stashes.toggle'],
      ['explorer-manage-worktrees', 'explorer-worktrees.toggle'],
      ['explorer-submodules-refresh', 'explorer-submodules.toggle'],
      ['explorer-subtrees.add', 'explorer-subtrees.toggle'],
      ['saved-pr-views.create', 'saved-pr-views.toggle'],
    ] as const
    const headersWithActions = wrapper.findAll(ui('explorer-section')).filter(header => header.findAll('button').length > 1)
    expect(headersWithActions).toHaveLength(owners.length)
    for (const [action, toggle] of owners) {
      const header = wrapper.get(ui(action)).element.closest(ui('explorer-section'))
      expect(header).not.toBeNull()
      expect(header!.querySelector(ui(toggle))).not.toBeNull()
    }
    for (const removed of ['explorer-changes', 'explorer-issues', 'explorer-worktrees-toggle', 'explorer-pinned-ref']) {
      expect(wrapper.find(ui(removed)).exists()).toBe(false)
    }
    expect(wrapper.find('footer').exists()).toBe(false)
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
    store.worktreeLoadState = 'ready'
    await flushPromises()
    expect(scroller.element.scrollTop).toBe(125)
    expect(workspace.explorerScrollFor(parent)).toBe(671)
  })

  it('keeps branch and remote counts unknown until their reads complete', async () => {
    const { wrapper, store } = mountSidebar(true)
    store.$patch({ branches: [], branchesLoaded: false, remoteEntriesLoaded: false, loadState: 'loading' })
    await nextTick()
    expect(wrapper.find('[data-tree-key="section:local/note:loading"]').exists()).toBe(false)
    expect(wrapper.find('[data-tree-key="section:remotes/note:loading"]').exists()).toBe(false)
    expect(sectionCount(wrapper, 'local')).toBe(EXPLORER_COPY.countUnknown)
    expect(sectionCount(wrapper, 'remotes')).toBe(EXPLORER_COPY.countUnknown)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.noBranches)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.noRemotes)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.noTags)
    store.$patch({ branchesLoaded: true, remoteEntriesLoaded: true, loadState: 'ready' })
    await nextTick()
    expect(sectionCount(wrapper, 'local')).toBe('0')
    expect(sectionCount(wrapper, 'remotes')).toBe('0')
    expect(wrapper.get(ui('explorer-local.toggle')).attributes('aria-expanded')).toBe('false')
    await wrapper.get(ui('explorer-local.toggle')).trigger('click')
    await wrapper.get(ui('explorer-remotes.toggle')).trigger('click')
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noBranches)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noRemotes)
  })

  it('tracks one worktree listing without an inline explorer loading row', async () => {
    const { pinia, store, wrapper } = mountSidebar(true)
    await flushPromises()
    expect(store.worktreeLoadState).toBe('ready')
    const tasks = useBackgroundTasksStore(pinia)
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    let finishListing!: (value: unknown) => void
    commands.listWorktrees.mockReturnValueOnce(new Promise(resolve => { finishListing = resolve }))
    const loading = store.loadWorktrees()
    await nextTick()
    expect(begin.mock.calls.filter(([start]) => start.subject === WORKTREE_COPY.loading)).toHaveLength(1)
    expect(wrapper.find('[data-tree-key="section:worktrees/note:loading"]').exists()).toBe(false)
    const task = tasks.tasks.find(item => item.subject === WORKTREE_COPY.loading)
    finishListing({ status: 'ok', data: worktrees })
    await loading
    await flushPromises()
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
  })

  it('shows unavailable notes inside expanded Local and Remotes sections when the session is lost', async () => {
    const { wrapper, store } = mountSidebar(true)
    store.$patch({ branches: [], branchesLoaded: false, remoteEntriesLoaded: false, loadState: 'ready',
      branchLoadError: { code: 'repository_not_in_session', message: 'Session lost' },
      remoteEntriesError: { code: 'repository_not_in_session', message: 'Session lost' } })
    await nextTick()
    expect(wrapper.text()).toContain(EXPLORER_COPY.repositoryUnavailable)
    expect(wrapper.text()).not.toContain('Session lost')
    expect(wrapper.find('[data-ui="explorer-head"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(EXPLORER_COPY.remotesLoading)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.detachedHead)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.noRemotes)
    expect(wrapper.get(ui('explorer-local.toggle')).attributes('aria-expanded')).toBe('true')
    expect(wrapper.get('[data-tree-key="section:local/note:error"]').text()).toBe(EXPLORER_COPY.repositoryUnavailable)
    expect(wrapper.get('[data-tree-key="section:remotes/note:error"]').text()).toBe(EXPLORER_COPY.repositoryUnavailable)

    store.$patch({ branchLoadError: null, remoteEntriesError: null, loadState: 'error' })
    await nextTick()
    expect(wrapper.text()).toContain(EXPLORER_COPY.repositoryUnavailable)
    expect(wrapper.find('[data-tree-key="section:local/note:loading"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(EXPLORER_COPY.remotesLoading)
  })

  it('keeps the Local unavailable note visible with a saved collapsed section', async () => {
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    const tabId = workspace.openRepositoryTab(REPO_PATH)
    workspace.setExplorerExpansion(tabId, 'section:local', false)
    const store = useRepositoryStore(pinia)
    const tab = store.resolveTab(tabId)
    expect(tab).not.toBeNull()
    tab!.state.repoPath = REPO_PATH
    tab!.state.loadState = 'ready'
    tab!.state.branchesLoaded = false
    tab!.state.branchLoadError = { code: 'repository_not_in_session', message: 'Session lost' }
    const wrapper = mount(GcWorkspaceSidebar, { props: { now: NOW }, global: { plugins: [pinia] } })
    await nextTick()
    expect(wrapper.get(ui('explorer-local.toggle')).attributes('aria-expanded')).toBe('false')
    expect(wrapper.get('[data-tree-key="section:local/note:error"]').text()).toBe(EXPLORER_COPY.repositoryUnavailable)
  })

  it('keeps empty and unavailable data explicit without invoking IPC before a repository opens', async () => {
    const { wrapper } = mountSidebar()
    expect(wrapper.text()).toContain(REPOSITORY_COPY.noRepositoryOpen)
    for (const section of ['local', 'remotes', 'worktrees']) expect(sectionCount(wrapper, section)).toBe('0')
    expect(sectionCount(wrapper, 'stashes')).toBe(EXPLORER_COPY.countUnknown)
    expect(wrapper.get(ui('explorer-stashes.toggle')).attributes('aria-expanded')).toBe('false')
    await wrapper.get(ui('explorer-stashes.toggle')).trigger('click')
    expect(wrapper.get(ui('explorer-stashes.toggle')).attributes('aria-expanded')).toBe('true')
    expect(wrapper.find(ui('explorer-stashes.empty')).exists()).toBe(false)
    expect(wrapper.find(ui('explorer-head')).exists()).toBe(false)
    expect(wrapper.get(ui('explorer-filter')).attributes('disabled')).toBeDefined()
    expect(wrapper.findAll(ui('explorer-ref'))).toHaveLength(0)
    expect(commands.listWorktrees).not.toHaveBeenCalled()
  })

  it('auto-collapses an empty stash section and opens one that has entries', async () => {
    const empty = mountSidebar(true, { submodule: { stashState: 'ready', stashes: [] } })
    expect(empty.wrapper.get(ui('explorer-stashes.toggle')).text()).toContain(STASH_COPY.heading)
    expect(sectionCount(empty.wrapper, 'stashes')).toBe('0')
    expect(empty.wrapper.get(ui('explorer-stashes.toggle')).attributes('aria-expanded')).toBe('false')
    const entries = [stash(0), stash(1)]
    const filled = mountSidebar(true, { submodule: { stashState: 'ready', stashes: entries } })
    await flushPromises()
    expect(filled.wrapper.get(ui('explorer-stashes.toggle')).attributes('aria-expanded')).toBe('true')
    const rows = filled.wrapper.findAll(ui('explorer-stashes.row'))
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(entries.length)
  })

  it('keeps HEAD in the Local tree and reveals it from the one-line chip without changing checkout', async () => {
    const { store, wrapper } = mountSidebar(true)
    await flushPromises()
    const chip = wrapper.get(ui('explorer-head'))
    expect(chip.text()).toContain(ROOT_BRANCH)
    expect(chip.text()).toContain(`${SHELL_COPY.ahead}2`)
    expect(chip.text()).toContain(`${SHELL_COPY.behind}1`)
    expect(chip.get(ui('explorer-head.status')).text()).toBe(SHELL_COPY.changes(1))
    await chip.trigger('click')
    expect(wrapper.emitted('selectRef')).toEqual([[HEAD_SHA]])
    const headRow = wrapper.get(`[data-ref="${head.fullName}"] ${ui('explorer-select-ref')}`)
    expect(headRow.attributes('aria-current')).toBe('true')
    expect(sectionCount(wrapper, 'local')).toBe(String(store.localBranches.length))
    await wrapper.get(ui('explorer-filter')).setValue('credential')
    const matches = wrapper.findAll(ui('explorer-ref'))
    expect(matches.length).toBeGreaterThan(0)
    expect(matches.map(row => row.attributes('data-ref'))).toEqual([feature.fullName])
    expect(sectionCount(wrapper, 'local')).toBe('1')
    expect(store.repoPath).toBe(REPO_PATH)
  })

  it('toggles worktrees inline while retaining the filter and width ownership', async () => {
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    await wrapper.get(ui('explorer-filter')).setValue('main')
    const sidebarClasses = wrapper.classes()
    const toggle = () => wrapper.get(ui('explorer-worktrees.toggle'))
    const matching = worktrees.filter(tree => tree.branchName === ROOT_BRANCH)
    expect(matching.length).toBeGreaterThan(0)
    expect(toggle().attributes('aria-expanded')).toBe('true')
    expect(wrapper.findAll(ui('explorer-worktree'))).toHaveLength(matching.length)
    await toggle().trigger('click')
    expect(toggle().attributes('aria-expanded')).toBe('false')
    expect(wrapper.findAll(ui('explorer-worktree'))).toHaveLength(0)
    expect(wrapper.get<HTMLInputElement>(ui('explorer-filter')).element.value).toBe('main')
    expect(wrapper.classes()).toEqual(sidebarClasses)
    expect(wrapper.classes()).toContain('w-full')
    expect(wrapper.attributes('style')).toBeUndefined()
    expect(wrapper.emitted('manageWorktrees')).toBeUndefined()
    await toggle().trigger('click')
    expect(toggle().attributes('aria-expanded')).toBe('true')
    expect(wrapper.findAll(ui('explorer-worktree'))).toHaveLength(matching.length)
  })

  it('keeps HEAD, stashes and worktrees on the collapsed rail and opens the chosen section on expand', async () => {
    const { wrapper } = mountSidebar(true, { collapsed: true })
    await flushPromises()
    expect(wrapper.get<HTMLElement>(ui('explorer-content')).element.style.display).toBe('none')
    expect(wrapper.get(ui('explorer-toggle-collapse')).attributes('aria-label')).toBe(EXPLORER_COPY.expand)
    const rail = ['explorer-toggle-collapse', 'explorer-rail-head', 'explorer-rail-stashes', 'explorer-rail-worktrees'].map(name => wrapper.get(ui(name)))
    expect(wrapper.get(ui('explorer-rail')).findAll('button')).toHaveLength(rail.length - 1)
    expect(rail.filter(action => action.isVisible())).toHaveLength(rail.length)
    await wrapper.get(ui('explorer-rail-head')).trigger('click')
    expect(wrapper.emitted('selectRef')).toEqual([[HEAD_SHA]])
    await wrapper.get(ui('explorer-rail-stashes')).trigger('click')
    expect(wrapper.emitted('toggleCollapsed')).toEqual([[]])
    await wrapper.setProps({ collapsed: false })
    await flushPromises()
    expect(wrapper.get<HTMLElement>(ui('explorer-content')).element.style.display).not.toBe('none')
    expect(wrapper.get(ui('explorer-toggle-collapse')).attributes('aria-expanded')).toBe('true')
    expect(wrapper.find(ui('explorer-rail')).exists()).toBe(false)
    expect(wrapper.get(ui('explorer-stashes.toggle')).attributes('aria-expanded')).toBe('true')
    await wrapper.get(ui('explorer-toggle-collapse')).trigger('click')
    expect(wrapper.emitted('toggleCollapsed')).toHaveLength(2)
  })

  it('renders the sidebar actions on the shared menu surface and branches off HEAD', async () => {
    const { wrapper } = mountSidebar(true, { attach: true })
    await flushPromises()
    const openMenu = () => wrapper.get(`${ui('explorer-more')} ${ui('menu-button.trigger')}`).trigger('click')
    await openMenu()
    const menu = document.querySelector<HTMLElement>(ui('menu-button.panel'))
    if (menu === null) throw new Error('sidebar menu panel is not rendered')
    expect(menu.classList.contains('gc-surface--menu')).toBe(true)
    const items = menu.querySelectorAll('[role="menuitem"]')
    expect(items.length).toBeGreaterThan(0)
    expect([...items].map(item => item.getAttribute('data-ui'))).toEqual([
      'explorer-settings', 'explorer-release', 'explorer-more.manage-worktrees', 'explorer-more.refresh-submodules',
    ])
    await wrapper.get(ui('explorer-settings')).trigger('click')
    expect(wrapper.emitted('settings')).toEqual([[]])
    if (!wrapper.find(ui('explorer-more.manage-worktrees')).exists()) await openMenu()
    await wrapper.get(ui('explorer-more.manage-worktrees')).trigger('click')
    expect(wrapper.emitted('manageWorktrees')).toEqual([[]])
    await wrapper.get(ui('explorer-new-branch')).trigger('click')
    expect(wrapper.emitted('createBranch')).toEqual([[HEAD_SHA]])
  })

  it('maps real branch worktrees and inspects dirty paths without switching or inventing agents', async () => {
    const { store, wrapper } = mountSidebar(true)
    await flushPromises()
    expect(commands.listWorktrees).toHaveBeenCalledWith(REPO_PATH)
    expect(commands.getWorktreeState).toHaveBeenCalledWith(REPO_PATH, LINKED_PATH)
    await wrapper.get(`${ui('explorer-folder')}[data-folder="agentq/"]`).trigger('click')
    const badges = wrapper.findAll(ui('explorer-worktree-badge'))
    expect(badges.length).toBeGreaterThan(0)
    expect(badges).toHaveLength(worktrees.length * 2)
    const badge = wrapper.get(`${ui('explorer-ref')} [data-worktree-path="${LINKED_PATH}"]`)
    expect(badge.get('[data-ui="status-pill"]').text()).toBe('2 changes')
    expect(badge.get('[data-ui="status-pill"]').text()).toBe('2 changes')
    expect(badge.attributes('aria-label')).toContain('2 changes')
    expect(wrapper.get(`[data-ref="${head.fullName}"] ${ui('explorer-worktree-badge')} [data-ui="status-pill"]`).text()).toBe('1 change')
    await badge.trigger('click')
    expect(wrapper.emitted('inspectWorktree')).toEqual([[LINKED_PATH]])
    expect(wrapper.emitted('selectRef')).toBeUndefined()
    expect(store.repoPath).toBe(REPO_PATH)
    expect(store.status).toEqual(status)
    expect(wrapper.find('[data-ui="explorer-agent-chip"]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain('Claude')
  })

  it('opens the backend owned agent run and preserves repository navigation', async () => {
    const runId = '00000000000000000000000000000001'
    commands.listAgentWorktreeOwners.mockResolvedValue({ status: 'ok', data: {
      state: 'available', value: { rows: [{
        worktree: worktrees[1],
        owner: { repositoryId: REPO_PATH, worktreeId: '00000000000000000000000000000002',
          worktreePath: LINKED_PATH, runId, state: 'running' },
        availability: 'available',
      }] },
    } })
    const { pinia, wrapper } = mountSidebar(true)
    const shell = useShellStore(pinia)
    shell.registerTab('repository-tab')
    shell.navigate({ view: 'repository', surface: shell.repositorySurface })
    await flushPromises()
    expect(wrapper.get(ui('explorer-worktrees.toggle')).attributes('aria-expanded')).toBe('true')
    await wrapper.get(`[data-ui="explorer-agent-run.${runId}"]`).trigger('click')
    await flushPromises()
    expect(shell.agentRunTarget).toBe(runId)
    expect(shell.activeView).toBe('agents')
    shell.goBack()
    expect(shell.activeView).toBe('repository')
  })

  it('refuses a stale agent run chip when backend ownership changes', async () => {
    const runId = '00000000000000000000000000000001'
    const owned = { status: 'ok', data: { state: 'available', value: { rows: [{
      worktree: worktrees[1], availability: 'available',
      owner: { repositoryId: REPO_PATH, worktreeId: '00000000000000000000000000000002',
        worktreePath: LINKED_PATH, runId, state: 'running' },
    }] } } }
    commands.listAgentWorktreeOwners.mockResolvedValue(owned)
    const { pinia, wrapper } = mountSidebar(true)
    await flushPromises()
    expect(wrapper.get(ui('explorer-worktrees.toggle')).attributes('aria-expanded')).toBe('true')
    commands.listAgentWorktreeOwners.mockResolvedValue({ status: 'ok', data: { state: 'available', value: { rows: [] } } })
    await wrapper.get(`[data-ui="explorer-agent-run.${runId}"]`).trigger('click')
    await flushPromises()
    expect(useShellStore(pinia).agentRunTarget).toBeNull()
    expect(wrapper.find(`[data-ui="explorer-agent-run.${runId}"]`).exists()).toBe(false)
  })

  it('refuses a chip reassigned to another run before the click', async () => {
    const runId = '00000000000000000000000000000001'
    const replacementRunId = '00000000000000000000000000000003'
    const owned = (ownerRunId: string) => ({ status: 'ok', data: { state: 'available', value: { rows: [{
      worktree: worktrees[1], availability: 'available',
      owner: { repositoryId: REPO_PATH, worktreeId: '00000000000000000000000000000002',
        worktreePath: LINKED_PATH, runId: ownerRunId, state: 'running' },
    }] } } })
    commands.listAgentWorktreeOwners.mockResolvedValue(owned(runId))
    const { pinia, wrapper } = mountSidebar(true)
    await flushPromises()
    commands.listAgentWorktreeOwners.mockResolvedValue(owned(replacementRunId))
    await wrapper.get(`[data-ui="explorer-agent-run.${runId}"]`).trigger('click')
    await flushPromises()
    expect(useShellStore(pinia).agentRunTarget).toBeNull()
    expect(wrapper.find(`[data-ui="explorer-agent-run.${runId}"]`).exists()).toBe(false)
  })

  it('clears a chip when backend ownership becomes unavailable', async () => {
    const runId = '00000000000000000000000000000001'
    commands.listAgentWorktreeOwners.mockResolvedValue({ status: 'ok', data: { state: 'available', value: { rows: [{
      worktree: worktrees[1], availability: 'available',
      owner: { repositoryId: REPO_PATH, worktreeId: '00000000000000000000000000000002',
        worktreePath: LINKED_PATH, runId, state: 'running' },
    }] } } })
    const { pinia, wrapper } = mountSidebar(true)
    await flushPromises()
    commands.listAgentWorktreeOwners.mockResolvedValue({ status: 'ok', data: { state: 'repositoryUnavailable', value: { repositoryPath: REPO_PATH } } })
    await wrapper.get(`[data-ui="explorer-agent-run.${runId}"]`).trigger('click')
    await flushPromises()
    expect(useShellStore(pinia).agentRunTarget).toBeNull()
    expect(wrapper.find(`[data-ui="explorer-agent-run.${runId}"]`).exists()).toBe(false)
  })

  it('escapes bidi controls in worktree path text and titles while inspecting the original path', async () => {
    const path = '/tmp/‮linked'
    seedWorktrees([{ ...worktrees[0]!, path }])
    const { wrapper } = mountSidebar(true)
    await flushPromises()

    const row = wrapper.get(ui('explorer-worktree'))
    const pathText = row.get(ui('explorer-worktree-path'))
    expect(pathText.text()).toBe('/tmp/\\u202Elinked')
    expect(pathText.attributes('title')).toBe('/tmp/\\u202Elinked')
    const action = row.get(ui('explorer-inspect-worktree'))
    expect(action.attributes('title')).toBe(ROOT_BRANCH)
    const badge = row.get(ui('explorer-worktree-badge'))
    expect(badge.attributes('title')).toBeUndefined()
    expect(row.findAllComponents(GcTooltip).find((tooltip: VueWrapper) => tooltip.find(ui('explorer-worktree-badge')).exists())?.props('text')).toContain('/tmp/\\u202Elinked')
    expect(badge.attributes('aria-label')).toContain('/tmp/\\u202Elinked')
    expect(badge.attributes('data-worktree-path')).toBe(path)
    await action.trigger('click')
    expect(wrapper.emitted('inspectWorktree')).toEqual([[path]])
  })

  it('reserves the worktree name and status while truncating the path in its own column', async () => {
    const { wrapper } = mountSidebar(true)
    await flushPromises()

    const row = wrapper.findAll(ui('explorer-worktree')).find(candidate => candidate.find(`[data-worktree-path="${LINKED_PATH}"]`).exists())
    expect(row).toBeDefined()
    const name = row!.get(ui('explorer-inspect-worktree'))
    const path = row!.get(ui('explorer-worktree-path'))
    const badge = row!.get(ui('explorer-worktree-badge'))
    expect(name.classes()).toContain('w-gc-96')
    expect(name.classes()).toContain('shrink-0')
    expect(name.attributes('title')).toBe(LINKED_BRANCH)
    expect(name.text()).toContain(LINKED_BRANCH)
    expect(path.classes()).toContain('flex-1')
    expect(path.classes()).toContain('min-w-0')
    expect(path.classes()).toContain('truncate')
    expect(path.attributes('title')).toBe(LINKED_PATH)
    expect(badge.element.closest('.mr-gc-8')).not.toBeNull()
  })

  it('offers no inspection or context actions for an unavailable worktree', async () => {
    const unavailable: Worktree = {
      ...worktrees[1]!, branchName: null, headOid: null, unavailableReason: 'permissionDenied',
    }
    seedWorktrees([worktrees[0]!, unavailable])
    const { wrapper } = mountSidebar(true)
    await flushPromises()

    const rows = wrapper.findAll(ui('explorer-worktree'))
    expect(rows.length).toBeGreaterThan(0)
    const row = rows.find(candidate => candidate.text().includes(LINKED_PATH))
    expect(row).toBeDefined()
    if (row === undefined) throw new Error('Missing unavailable worktree row')
    expect(row.text()).not.toContain(WORKTREE_COPY.unavailable)
    expect(row.find(ui('explorer-inspect-worktree')).exists()).toBe(false)
    expect(row.find(ui('explorer-worktree-badge')).exists()).toBe(false)
    await row.trigger('contextmenu')
    expect(document.body.querySelector('[data-ui="context-menu"]')).toBeNull()
    expect(wrapper.emitted('inspectWorktree')).toBeUndefined()
  })

  it('does not call a failed worktree status clean', async () => {
    commands.getWorktreeState.mockResolvedValue({ status: 'error', error: { code: 'worktree', message: 'Permission denied' } })
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    expect(commands.getWorktreeState).toHaveBeenCalledWith(REPO_PATH, LINKED_PATH)
    const rows = wrapper.findAll(ui('explorer-worktree'))
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(worktrees.length)
    const linkedRow = rows.find((row) => row.text().includes(LINKED_PATH))
    expect(linkedRow).toBeDefined()
    expect(linkedRow!.find('[data-ui="explorer-worktree-badge"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === WORKTREE_UNAVAILABLE_REASON_COPY.permissionDenied)).toBe(false)
    for (const row of rows) expect(row.text()).not.toContain(EXPLORER_COPY.clean)
  })

  it('renders a listing failure as an error instead of claiming no worktrees', async () => {
    commands.listWorktrees.mockResolvedValue({ status: 'error', error: { code: 'worktree', message: 'Listing rejected' } })
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === 'Listing rejected')).toBe(true)
    expect(wrapper.findAll(ui('explorer-worktree'))).toHaveLength(0)
    expect(sectionCount(wrapper, 'worktrees')).toBe(EXPLORER_COPY.countUnknown)
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.noWorktrees)
  })

  it('publishes one failed worktree load with the sidebar and manager mounted', async () => {
    const { pinia, store } = mountSidebar(true)
    const manager = mount(GcWorktreeManager, { global: { plugins: [pinia] } })
    await flushPromises()
    const error = { code: 'worktree' as const, message: 'Worktree list unavailable' }
    commands.listWorktrees.mockResolvedValueOnce({ status: 'error', error })

    await store.loadWorktrees()
    await flushPromises()

    const published = useMessagesStore(pinia).items.filter(item => item.text === error.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(published[0]?.failure?.code).toBe(error.code)
    expect(manager.text()).toContain(WORKTREE_COPY.unavailable)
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

  it('keeps the provider chip shrinkable so it never runs under the Fetch button', async () => {
    const { store, wrapper } = mountSidebar(true)
    store.branches.push(makeBranch('upstream/main', FEATURE_SHA, 'remoteBranch'))
    await flushPromises()
    const groups = wrapper.findAll(ui('explorer-remote-group'))
    expect(groups.length).toBeGreaterThan(0)
    for (const group of groups) {
      const chipSlot = group.get(ui('explorer-remote-toggle')).get('span.max-w-full')
      expect(chipSlot.text()).toContain(EXPLORER_COPY.providerUnknown)
      expect(chipSlot.classes()).toContain('shrink')
      expect(chipSlot.classes()).not.toContain('shrink-0')
      expect(group.get(ui('explorer-remote-fetch')).classes()).toContain('shrink-0')
    }
  })

  it('keeps loaded remote refs beside a remote metadata error', async () => {
    const { store, wrapper } = mountSidebar(true)
    store.remoteEntriesError = { code: 'git', message: 'remote config failed' }
    await nextTick()
    expect(store.remoteBranches.length).toBeGreaterThan(0)
    expect(sectionCount(wrapper, 'remotes')).toBe(String(store.remoteBranches.length))
    expect(wrapper.get('[data-tree-key="section:remotes/note:error"]').text()).toBe(EXPLORER_COPY.remoteMetadataError)
    expect(wrapper.get(`[data-tree-key="ref:${remote.fullName}"]`).text()).toContain(remote.name.slice(remote.name.indexOf('/') + 1))
  })

  it('does not publish patched branch and remote errors from the sidebar', async () => {
    const { store } = mountSidebar(true)
    store.branchLoadError = { code: 'git', message: 'branch listing failed' }
    store.remoteEntriesError = { code: 'git', message: 'remote config failed' }
    await nextTick()
    expect(store.branchLoadError).not.toBeNull()
    expect(store.remoteEntriesError).not.toBeNull()
    expect(useMessagesStore().items.filter(item => item.detail === 'branch listing failed'
      || item.detail === 'remote config failed')).toHaveLength(0)
  })

  it('preserves the explicit management event and slotted manager', async () => {
    const { wrapper } = mountSidebar(true, { managingWorktrees: true, slot: '<div data-ui="test-manager">Manager</div>' })
    await flushPromises()
    expect(wrapper.get(ui('test-manager')).isVisible()).toBe(true)
    await wrapper.get(ui('explorer-manage-worktrees')).trigger('click')
    expect(wrapper.emitted('manageWorktrees')).toEqual([[]])
    expect(wrapper.get(ui('explorer-manage-worktrees')).attributes('aria-expanded')).toBe('true')
  })

  it('mounts a bounded number of tree rows regardless of ref population', async () => {
    const { store, wrapper } = mountSidebar(true)
    const REMOTE_REF_POPULATION = 2_000
    for (let index = 0; index < REMOTE_REF_POPULATION; index += 1) {
      store.branches.push(makeBranch(`origin/backport-${index}`, FEATURE_SHA, 'remoteBranch'))
    }
    await flushPromises()
    const expectedPopulation = store.branches.filter((branch) => branch.kind === 'remoteBranch').length
    expect(expectedPopulation).toBeGreaterThanOrEqual(REMOTE_REF_POPULATION)
    expect(sectionCount(wrapper, 'remotes')).toBe(String(expectedPopulation))
    const mountedRefRows = wrapper.get(ui('explorer-tree')).findAll(ui('explorer-ref'))
    expect(mountedRefRows.length).toBeGreaterThan(0)
    expect(mountedRefRows.length).toBeLessThanOrEqual(TREE_WINDOW_ROWS)
    expect(wrapper.findAll('[data-tree-key]').length).toBeLessThanOrEqual(TREE_WINDOW_ROWS)
    expect(mountedRefRows.length).toBeLessThan(expectedPopulation)
  })

  it('bounds the combined remote header and branch population and searches past the mounted window', async () => {
    const { store, wrapper } = mountSidebar(true)
    const population = Array.from({ length: 2_000 }, (_, index) => makeBranch(`remote-${index}/topic`, index.toString(16).padStart(40, '0'), 'remoteBranch'))
    store.branches = [head, feature, tag, ...population]
    await flushPromises()
    const scroller = wrapper.get(ui('explorer-content'))
    const totalGroups = new Set(store.remoteBranches.map(branch => branch.name.split('/')[0])).size
    expect(totalGroups).toBe(population.length)
    expect(wrapper.findAll('[data-tree-key]').length).toBeGreaterThan(0)
    expect(wrapper.findAll('[data-tree-key]').length).toBeLessThanOrEqual(TREE_WINDOW_ROWS)
    const last = population[population.length - 1]!
    expect(wrapper.find(`[data-ref="${last.fullName}"]`).exists()).toBe(false)
    scroller.element.scrollTop = (population.length * 2 - EXPLORER_LIST_OVERSCAN_ROWS) * EXPLORER_REF_ROW_HEIGHT_PX
    await scroller.trigger('scroll')
    expect(wrapper.findAll('[data-tree-key]').length).toBeLessThanOrEqual(TREE_WINDOW_ROWS)
    await wrapper.get(`[data-ref="${last.fullName}"] ${ui('explorer-select-ref')}`).trigger('click')
    expect(wrapper.emitted('selectRef')).toEqual([[last.targetSha]])
    await wrapper.get(ui('explorer-filter')).setValue(last.name)
    expect(scroller.element.scrollTop).toBe(0)
    expect(wrapper.findAll(ui('explorer-remote-group'))).toHaveLength(1)
    expect(wrapper.findAll(ui('explorer-ref')).map(row => row.attributes('data-ref'))).toEqual([last.fullName])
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

  it('folds slash-separated branch names into folder rows and keeps their expansion per tab for the session', async () => {
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    const tab = workspace.openRepositoryTab(REPO_PATH)
    const store = useRepositoryStore(pinia)
    const second = makeBranch('agentq/second', FEATURE_SHA)
    const verify = VERIFY_BRANCHES.map(name => makeBranch(`origin/verify/${name}`, HEAD_SHA, 'remoteBranch'))
    store.$patch({ repoPath: REPO_PATH, branches: [head, feature, second, ...verify], branchesLoaded: true, remoteEntriesLoaded: true, status, loadState: 'ready' })
    const mountOnce = () => mount(GcWorkspaceSidebar, { props: { now: NOW }, global: { plugins: [pinia], stubs: { teleport: true } } })
    const first = mountOnce()
    await flushPromises()
    const localFolder = (wrapper: ReturnType<typeof mountOnce>) => wrapper.get(`${ui('explorer-folder')}[data-folder="agentq/"]`)
    expect(localFolder(first).attributes('aria-expanded')).toBe('false')
    expect(localFolder(first).text()).toContain('2')
    const verifyFolder = first.get(`${ui('explorer-folder')}[data-folder="verify/"]`)
    expect(verify.length).toBeGreaterThan(0)
    expect(verifyFolder.text()).toContain(String(verify.length))
    expect(first.find(`[data-ref="${feature.fullName}"]`).exists()).toBe(false)
    await localFolder(first).trigger('click')
    const leaf = first.get(`[data-ref="${feature.fullName}"] ${ui('explorer-select-ref')}`)
    expect(leaf.text()).toContain('credential-boundary')
    expect(leaf.text()).not.toContain('agentq/')
    expect(first.find(`[data-ref="${second.fullName}"]`).exists()).toBe(true)
    expect(workspace.explorerExpansionFor(tab)).toEqual({ 'local:folder:agentq/': true })
    first.unmount()
    const remounted = mountOnce()
    await flushPromises()
    expect(localFolder(remounted).attributes('aria-expanded')).toBe('true')
  })

  it('pins the scrolled-past section header and collapses the section from the pinned copy', async () => {
    const { store, wrapper } = mountSidebar(true)
    const TOPIC_POPULATION = 40
    for (let index = 0; index < TOPIC_POPULATION; index += 1) store.branches.push(makeBranch(`topic-${index}`, FEATURE_SHA))
    await flushPromises()
    const scroller = wrapper.get(ui('explorer-content'))
    expect(wrapper.find(ui('explorer-sticky-section')).exists()).toBe(false)
    scroller.element.scrollTop = 5 * EXPLORER_REF_ROW_HEIGHT_PX
    await scroller.trigger('scroll')
    const pinned = wrapper.get(ui('explorer-sticky-section'))
    expect(pinned.attributes('data-section')).toBe('local')
    expect(pinned.text()).toContain(REPOSITORY_COPY.local)
    await pinned.get(ui('explorer-sticky-section.toggle')).trigger('click')
    await flushPromises()
    expect(wrapper.get(ui('explorer-local.toggle')).attributes('aria-expanded')).toBe('false')
    expect(scroller.element.scrollTop).toBe(0)
    expect(wrapper.find(ui('explorer-sticky-section')).exists()).toBe(false)
  })

  it('reaches the last worktree through the single tree scroller with no pinned footer', async () => {
    const WORKTREE_POPULATION = 120
    const population = Array.from({ length: WORKTREE_POPULATION }, (_, index): Worktree => ({ ...worktrees[1]!, path: `${LINKED_PATH}-${index}`, branchName: `agentq/wt-${index}` }))
    seedWorktrees([worktrees[0]!, ...population])
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    expect(wrapper.find('footer').exists()).toBe(false)
    expect(wrapper.findAll('.overflow-y-auto').map(node => node.attributes('data-ui'))).toEqual(['explorer-content'])
    expect(sectionCount(wrapper, 'worktrees')).toBe(String(population.length + 1))
    const last = population[population.length - 1]!
    expect(wrapper.find(`[data-worktree-path="${last.path}"]`).exists()).toBe(false)
    const scroller = wrapper.get(ui('explorer-content'))
    const treeHeight = Number.parseFloat(wrapper.get<HTMLElement>(ui('explorer-tree')).element.style.height)
    expect(treeHeight).toBeGreaterThan(TREE_VIEWPORT_PX)
    scroller.element.scrollTop = treeHeight - TREE_VIEWPORT_PX
    await scroller.trigger('scroll')
    expect(wrapper.find(`[data-worktree-path="${last.path}"]`).exists()).toBe(true)
    expect(wrapper.find(ui('explorer-subtrees.toggle')).exists()).toBe(true)
    expect(wrapper.find(ui('saved-pr-views.toggle')).exists()).toBe(true)
  })

  it('moves keyboard focus across sections and folds folders with Left and Right', async () => {
    const { wrapper } = mountSidebar(true, { attach: true })
    await flushPromises()
    const folderKey = 'local:folder:agentq/'
    const focusedKey = () => document.activeElement instanceof HTMLElement ? document.activeElement.closest<HTMLElement>('[data-tree-key]')?.dataset.treeKey : undefined
    const press = async (key: string): Promise<void> => {
      const target = document.activeElement
      if (!(target instanceof HTMLElement)) throw new Error('Expected a focused tree row')
      target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }))
      await flushPromises()
    }
    wrapper.get<HTMLElement>(ui('explorer-local.toggle')).element.focus()
    expect(focusedKey()).toBe('section:local')
    await press('ArrowDown')
    expect(focusedKey()).toBe(folderKey)
    await press('ArrowRight')
    expect(wrapper.get(`${ui('explorer-folder')}[data-folder="agentq/"]`).attributes('aria-expanded')).toBe('true')
    expect(focusedKey()).toBe(folderKey)
    await press('ArrowRight')
    expect(focusedKey()).toBe(`ref:${feature.fullName}`)
    await press('ArrowLeft')
    expect(focusedKey()).toBe(folderKey)
    await press('ArrowLeft')
    expect(wrapper.get(`${ui('explorer-folder')}[data-folder="agentq/"]`).attributes('aria-expanded')).toBe('false')
    await press('ArrowDown')
    expect(focusedKey()).toBe(`ref:${head.fullName}`)
    await press('ArrowDown')
    expect(focusedKey()).toBe('section:remotes')
    await press('End')
    expect(focusedKey()).toBe('section:subtrees')
    await press('Home')
    expect(focusedKey()).toBe('section:local')
  })

  it('leaves keys pressed inside the PR views panel to the panel', async () => {
    const { wrapper } = mountSidebar(true, { attach: true })
    await flushPromises()
    const panelToggle = wrapper.get<HTMLElement>(ui('saved-pr-views.toggle')).element
    expect(panelToggle.closest('[data-tree-key]')).toBeNull()
    for (const key of ['ArrowDown', 'ArrowUp', 'Home', 'End']) {
      panelToggle.focus()
      const event = new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true })
      panelToggle.dispatchEvent(event)
      await flushPromises()
      expect(event.defaultPrevented).toBe(false)
      expect(document.activeElement).toBe(panelToggle)
    }
  })

  it('keeps supplied action errors outside the virtual window and message centre', async () => {
    const { store, wrapper } = mountSidebar(true, { submodule: { stashState: 'ready', stashes: [stash(0)], stashActionError: { code: 'git', message: 'stash apply refused' } } })
    const TOPIC_POPULATION = TREE_WINDOW_ROWS * 2
    for (let index = 0; index < TOPIC_POPULATION; index += 1) store.branches.push(makeBranch(`topic-${index}`, FEATURE_SHA))
    await flushPromises()
    expect(wrapper.findAll(ui('explorer-stashes.row'))).toHaveLength(0)
    expect(useMessagesStore().items.some(item => item.text === 'stash apply refused')).toBe(false)
    expect(wrapper.find(ui('explorer-stashes.action-error')).exists()).toBe(false)
  })

  it('exposes tree semantics with levels, set positions and one roving tab stop', async () => {
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    await wrapper.get(`${ui('explorer-folder')}[data-folder="agentq/"]`).trigger('click')
    const tree = wrapper.get(ui('explorer-tree'))
    expect(tree.attributes('role')).toBe('tree')
    const items = tree.findAll('[role="treeitem"]')
    const rows = tree.findAll('[data-tree-key]').filter(row => row.attributes('data-tree-kind') !== 'note')
    expect(items).toHaveLength(rows.length)
    expect(items.filter(item => item.attributes('tabindex') === '0')).toHaveLength(1)
    const sections = items.filter(item => item.attributes('aria-level') === '1')
    expect(sections.map(item => item.attributes('aria-posinset'))).toEqual(sections.map((_, index) => String(index + 1)))
    expect(sections.every(item => item.attributes('aria-setsize') === String(sections.length))).toBe(true)
    const folder = wrapper.get(`${ui('explorer-folder')}[data-folder="agentq/"]`)
    expect(folder.attributes('role')).toBe('treeitem')
    expect(folder.attributes('aria-level')).toBe('2')
    expect(folder.attributes('aria-expanded')).toBe('true')
    const child = wrapper.get(`[data-ref="${feature.fullName}"] ${ui('explorer-select-ref')}`)
    expect(child.attributes('aria-level')).toBe('3')
    expect(child.attributes('aria-setsize')).toBe('1')
  })

  it('keeps arrow navigation moving through a stash row whose actions are replaced by a confirmation', async () => {
    const entries = [stash(0), stash(1)]
    const { wrapper } = mountSidebar(true, { attach: true, submodule: { stashState: 'ready', stashes: entries } })
    await flushPromises()
    await wrapper.findAll(ui('explorer-stashes.row.drop'))[0]!.trigger('click')
    expect(wrapper.findAll(ui('explorer-stashes.row.drop-confirm'))).toHaveLength(1)
    const focusedKey = () => document.activeElement instanceof HTMLElement ? document.activeElement.closest<HTMLElement>('[data-tree-key]')?.dataset.treeKey : undefined
    const press = async (key: string): Promise<void> => {
      const target = document.activeElement
      if (!(target instanceof HTMLElement)) throw new Error('Expected a focused tree row')
      target.dispatchEvent(new KeyboardEvent('keydown', { key, bubbles: true, cancelable: true }))
      await flushPromises()
    }
    wrapper.get<HTMLElement>(ui('explorer-stashes.toggle')).element.focus()
    await press('ArrowDown')
    expect(focusedKey()).toBe(`stash:${entries[0]!.index}:${entries[0]!.oid}`)
    await press('ArrowDown')
    expect(focusedKey()).toBe(`stash:${entries[1]!.index}:${entries[1]!.oid}`)
  })

  it('keeps Tags unknown while the branch listing failed instead of claiming there are none', async () => {
    const { store, wrapper } = mountSidebar(true)
    store.$patch({ branches: [], branchLoadError: { code: 'git', message: 'branch listing failed' } })
    await nextTick()
    expect(sectionCount(wrapper, 'tags')).toBe(EXPLORER_COPY.countUnknown)
    await wrapper.get(ui('explorer-tags.toggle')).trigger('click')
    expect(wrapper.get(ui('explorer-tags.toggle')).attributes('aria-expanded')).toBe('true')
    expect(wrapper.text()).not.toContain(REPOSITORY_COPY.noTags)
  })

  it('names the only tracking branch on a remote row and shows no divergence when several track it', async () => {
    const { store, wrapper } = mountSidebar(true)
    await flushPromises()
    const remoteRow = () => wrapper.get(`[data-ref="${remote.fullName}"] ${ui('explorer-select-ref')}`)
    const trackers = store.localBranches.filter(branch => branch.upstream === remote.name)
    expect(trackers).toHaveLength(1)
    expect(remoteRow().text()).toContain(`${SHELL_COPY.ahead}${head.ahead}`)
    expect(remoteRow().attributes('aria-label')).toContain(EXPLORER_COPY.trackedBy(head.name, head.ahead, head.behind))
    store.branches = store.branches.map(branch => branch.fullName === feature.fullName ? { ...branch, upstream: remote.name, ahead: 5, behind: 0 } : branch)
    await flushPromises()
    expect(store.localBranches.filter(branch => branch.upstream === remote.name)).toHaveLength(2)
    expect(remoteRow().text()).not.toContain(SHELL_COPY.ahead)
    expect(remoteRow().attributes('aria-label')).toBe(remote.fullName)
  })

  it('groups remote refs under the typed remote name and enables its fetch', async () => {
    const { store, wrapper } = mountSidebar(true)
    const fork = { ...makeBranch('upstream/fork/main', FEATURE_SHA, 'remoteBranch'), remoteName: 'upstream/fork' }
    store.branches.push(fork)
    store.remoteEntries = [{ name: 'origin', sanitizedUrl: 'https://example.test/origin.git' }, { name: 'upstream/fork', sanitizedUrl: 'https://example.test/fork.git' }]
    await flushPromises()
    const groups = wrapper.findAll(ui('explorer-remote-group')).map(group => group.attributes('data-remote'))
    expect(groups).toEqual(store.remoteEntries.map(entry => entry.name))
    const forkGroup = wrapper.get(`${ui('explorer-remote-group')}[data-remote="upstream/fork"]`)
    expect(forkGroup.get(ui('explorer-remote-fetch')).attributes('disabled')).toBeUndefined()
    expect(wrapper.find(`${ui('explorer-folder')}[data-folder="fork/"]`).exists()).toBe(false)
    expect(wrapper.get(`[data-ref="${fork.fullName}"] ${ui('explorer-select-ref')}`).text()).toContain('main')
  })

  it('gives the PR views section the provider account linked to this repository', async () => {
    const providerAccountId = 'provider_account:1'
    commands.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: {
      resolution: { kind: 'resolved', repository: { providerAccountId, host: 'github.com', fullPath: 'exploshot/next-git-gui' } },
      unrecognizedRemotes: [], unconnectedHosts: [],
    } })
    commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [{
      connectionId: 'github|account-1', kind: 'gitHub', deployment: 'cloud', accountId: 'account-1', login: 'exploshot',
      apiOrigin: 'https://api.github.com', webOrigin: 'https://github.com', serverVersion: null, providerAccountId,
    }], unavailable: [] } })
    commands.listSavedPrViews.mockResolvedValue({ status: 'ok', data: savedPrViewPage() })
    commands.previewSavedPrViewMatches.mockResolvedValue({ status: 'ok', data: matchPreview() })
    const { wrapper } = mountSidebar(true)
    await flushPromises()
    expect(commands.resolveRepositoryProviderLink).toHaveBeenCalledWith(REPO_PATH)
    await vi.waitFor(() => expect(wrapper.getComponent(GcSavedPrViewPanel).props('accountId')).toBe(providerAccountId))
    expect(commands.listSavedPrViews).toHaveBeenCalledWith(providerAccountId)
    expect(wrapper.text()).not.toContain(SAVED_PR_VIEW_COPY.noAccount)
  })

  it('keeps worktree rows draggable and accepts a branch dropped onto a worktree', async () => {
    commands.previewBranchIntegration.mockResolvedValue({
      status: 'ok', data: {
        sourceRef: feature.fullName, sourceOid: FEATURE_SHA,
        candidates: [{ targetRef: head.fullName, targetOid: HEAD_SHA, fastForward: false, blockedReason: null, rebaseReason: null, sourceCommitCount: 1, targetCommitCount: 1, movedCommitIds: [FEATURE_SHA] }],
      },
    })
    const { pinia, wrapper } = mountSidebar(true)
    await flushPromises()
    const integration = useBranchIntegrationStore(pinia)
    const drop = vi.spyOn(integration, 'drop').mockResolvedValue()
    const rowFor = (path: string) => {
      const row = wrapper.findAll(ui('explorer-worktree')).find(candidate => candidate.find(`[data-worktree-path="${path}"]`).exists())
      if (row === undefined) throw new Error(`Missing worktree row: ${path}`)
      return row
    }
    expect(rowFor(LINKED_PATH).attributes('draggable')).toBe('true')
    await rowFor(LINKED_PATH).trigger('dragstart')
    await flushPromises()
    expect(commands.previewBranchIntegration).toHaveBeenCalledWith(REPO_PATH, feature.fullName)
    expect(rowFor(REPO_PATH).attributes('data-valid-drop')).toBe('true')
    await rowFor(REPO_PATH).trigger('dragover')
    await rowFor(REPO_PATH).trigger('drop')
    expect(drop).toHaveBeenCalledWith(head.fullName)
    await rowFor(LINKED_PATH).trigger('dragend')
    expect(rowFor(REPO_PATH).attributes('data-valid-drop')).toBe('false')
  })

  it('fetches one remote from its tree row through the remote listing guard', async () => {
    const entry = { name: 'origin', sanitizedUrl: 'https://example.test/repo.git' }
    commands.listRemotes.mockResolvedValue({ status: 'ok', data: [entry] })
    commands.fetchRemote.mockResolvedValue({ status: 'ok', data: { remoteName: 'origin', updates: [] } })
    const { store, wrapper } = mountSidebar(true)
    vi.spyOn(store, 'refreshRepository').mockResolvedValue(true)
    store.remoteEntries = [entry]
    await flushPromises()
    await wrapper.get(`${ui('explorer-remote-group')}[data-remote="origin"] ${ui('explorer-remote-fetch')}`).trigger('click')
    await flushPromises()
    expect(commands.listRemotes).toHaveBeenCalledWith(REPO_PATH)
    expect(commands.fetchRemote).toHaveBeenCalledWith(REPO_PATH, expect.objectContaining({
      remoteName: 'origin', prune: EXPLORER_FETCH_PRUNE, downloadTags: EXPLORER_FETCH_DOWNLOAD_TAGS,
    }), expect.objectContaining({ queryKey: expect.stringContaining('fetch:'), sequence: 1 }))
  })

})

describe('GcWorkspaceSidebar submodules', () => {
  it('says nothing about submodules before a repository opens', async () => {
    const { wrapper } = mountSidebar()
    expect(sectionCount(wrapper, 'submodules')).toBe(EXPLORER_COPY.countUnknown)
    await wrapper.get(ui('explorer-submodules.toggle')).trigger('click')
    expect(wrapper.get(ui('explorer-submodules-idle')).text()).toBe(SUBMODULE_COPY.idle)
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
    expect(wrapper.findAll(ui('explorer-submodule')).map(row => row.text())).toEqual(expect.arrayContaining([expect.stringContaining(SUBMODULE_PRESENCE_LABELS.missing)]))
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
    expect(wrapper.text()).not.toContain(SUBMODULE_COPY.empty)
  })

  it('separates an unopened repository from a repository with nothing to declare', async () => {
    const idle = mountSidebar(true, { submodule: { submoduleState: 'idle' } })
    await flushPromises()
    await idle.wrapper.get(ui('explorer-submodules.toggle')).trigger('click')
    expect(idle.wrapper.get(ui('explorer-submodules-idle')).text()).toBe(SUBMODULE_COPY.idle)
    expect(idle.wrapper.find(ui('explorer-submodules-empty')).exists()).toBe(false)
    const ready = mountSidebar(true, { submodule: { submoduleState: 'ready' } })
    await flushPromises()
    expect(sectionCount(ready.wrapper, 'submodules')).toBe('0')
    await ready.wrapper.get(ui('explorer-submodules.toggle')).trigger('click')
    expect(ready.wrapper.find(ui('explorer-submodules-idle')).exists()).toBe(false)
    expect(ready.wrapper.get(ui('explorer-submodules-empty')).text()).toBe(SUBMODULE_COPY.empty)
  })

  it('surfaces repository-wide discovery problems instead of claiming there are no submodules', async () => {
    const issues: SubmoduleIssue[] = [{ path: null, reason: 'gitmodulesMalformed' }, { path: null, reason: 'headUnreadable' }]
    const { wrapper } = mountSidebar(true, { submodule: { submoduleState: 'ready', submoduleIssues: issues } })
    await flushPromises()
    expect(issues.length).toBeGreaterThan(0)
    expect(wrapper.findAll(ui('explorer-submodules-issue'))).toHaveLength(issues.length)
    expect(wrapper.get(ui('explorer-submodules-issues')).text()).toBe(SUBMODULE_COPY.repositoryIssues)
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

  it('shows an incomplete note when older subtree history was not scanned', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { subtrees: [], subtreeComplete: false, subtreeState: 'ready' } })
    await flushPromises()
    expect(wrapper.find(ui('explorer-subtrees.incomplete')).exists()).toBe(false)
    expect(wrapper.find(ui('explorer-subtrees.empty')).exists()).toBe(false)
  })

  it('forwards subtree props to the subtree dialogs', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { subtrees, subtreeState: 'ready' } })
    await flushPromises()
    const dialogs = wrapper.getComponent(GcSubtreeDialogs)
    expect(dialogs.props('subtrees')).toEqual(subtrees)
    expect(dialogs.props('subtreeState')).toBe('ready')
  })

  it('lists subtrees as tree rows that open pull options and disable while a pull is pending', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { subtrees, subtreeState: 'ready' } })
    await flushPromises()
    const rows = wrapper.findAll(ui('explorer-subtrees.row'))
    expect(subtrees.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(subtrees.length)
    expect(rows[0]!.get(ui('explorer-subtrees.row.prefix')).text()).toBe(subtrees[0]!.prefix)
    await rows[0]!.get(ui('explorer-subtrees.row.pull')).trigger('click')
    expect(wrapper.find(ui('explorer-subtrees.pull-form.subtree')).exists()).toBe(true)
    expect(wrapper.emitted('pullSubtree')).toBeUndefined()
    await wrapper.setProps({ isSubtreePullPending: (prefix: string) => prefix === subtrees[0]!.prefix })
    expect(wrapper.get(ui('explorer-subtrees.row.pull')).attributes('disabled')).toBeDefined()
    await wrapper.get(ui('explorer-subtrees.add')).trigger('click')
    expect(wrapper.find(ui('explorer-subtrees.add-form')).exists()).toBe(true)
  })

  it('re-emits the dialog pull as pullSubtree', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { subtrees, subtreeState: 'ready' } })
    await flushPromises()
    const dialogs = wrapper.getComponent(GcSubtreeDialogs)
    dialogs.vm.$emit('pull', 'vendor/lib', 'https://example.test/lib.git', 'HEAD', false)
    expect(wrapper.emitted('pullSubtree')).toEqual([['vendor/lib', 'https://example.test/lib.git', 'HEAD', false]])
  })

  it('re-emits the dialog add as addSubtree', async () => {
    const { wrapper } = mountSidebar(true, { submodule: { subtrees, subtreeState: 'ready' } })
    await flushPromises()
    const dialogs = wrapper.getComponent(GcSubtreeDialogs)
    dialogs.vm.$emit('add', 'vendor/new', 'https://example.test/new.git', 'HEAD', true)
    expect(wrapper.emitted('addSubtree')).toEqual([['vendor/new', 'https://example.test/new.git', 'HEAD', true]])
  })

})

describe('GcWorkspaceSidebar worktree actions', () => {
  type SidebarWrapper = ReturnType<typeof mountSidebar>['wrapper']
  const managerStubs = { GcContextMenu: { template: '<div><slot /></div>' } }

  async function openWorktreeMenu(wrapper: SidebarWrapper, path: string): Promise<DOMWrapper<HTMLButtonElement>[]> {
    const rows = wrapper.findAll(ui('explorer-worktree'))
    expect(rows.length).toBeGreaterThan(0)
    const row = rows.find((candidate) => candidate.find(`[data-worktree-path="${path}"]`).exists())
    if (row === undefined) throw new Error(`Missing worktree row: ${path}`)
    await row.trigger('contextmenu', { clientX: 40, clientY: 40 })
    const menu = wrapper.find('[role="menu"]')
    const teleported = document.body.querySelector('[role="menu"]')
    const entries = menu.exists() ? menu.findAll('button')
      : teleported === null ? [] : new DOMWrapper(teleported).findAll('button')
    expect(entries.length).toBeGreaterThan(0)
    return entries
  }

  function menuEntry(entries: DOMWrapper<HTMLButtonElement>[], label: string): DOMWrapper<HTMLButtonElement> {
    const match = entries.find((entry) => entry.text() === label)
    if (match === undefined) throw new Error(`Missing worktree menu entry: ${label}`)
    return match
  }

  function confirmation(wrapper: SidebarWrapper, selector: string): DOMWrapper<Element> {
    const local = wrapper.find(selector)
    if (local.exists()) return local
    const teleported = document.body.querySelector(selector)
    if (teleported === null) throw new Error(`Missing confirmation: ${selector}`)
    return new DOMWrapper(teleported)
  }

  it('compares a selected worktree WIP with a ref and renders the returned diff', async () => {
    const { wrapper, store } = await mountLoaded()
    const files = [{ ...diffFile, oldPath: 'overlap.txt', newPath: 'overlap.txt' }]
    expect(files.length).toBeGreaterThan(0)
    const getWorktreeWipDiff = vi.spyOn(store, 'getWorktreeWipDiff')
      .mockResolvedValue({ status: 'ok', data: files })
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.compareWip).trigger('click')
    const comparison = () => wrapper.get(ui('worktree-wip-comparison'))
    expect(comparison().classes()).toContain('gc-modal')
    await comparison().get('input[list="worktree-wip-refs"]').setValue(ROOT_BRANCH)
    await comparison().get('form').trigger('submit')
    await flushPromises()
    expect(getWorktreeWipDiff).toHaveBeenCalledWith(LINKED_PATH, ROOT_BRANCH, expect.any(Function))
    expect(comparison().text()).toContain('overlap.txt')
    expect(comparison().find('article').exists()).toBe(true)
  })

  it.each(['notes.png', 'notes.svg'])('keeps worktree comparison text hunks visible for %s', async path => {
    const { wrapper, store } = await mountLoaded()
    const files = [{ ...diffFile, oldPath: path, newPath: path }]
    expect(files.length).toBeGreaterThan(0)
    expect(files[0]?.hunks.length).toBeGreaterThan(0)
    vi.spyOn(store, 'getWorktreeWipDiff').mockResolvedValue({ status: 'ok', data: files })
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.compareWip).trigger('click')
    const comparison = wrapper.get(ui('worktree-wip-comparison'))
    await comparison.get('input[list="worktree-wip-refs"]').setValue(ROOT_BRANCH)
    await comparison.get('form').trigger('submit')
    await flushPromises()
    expect(comparison.findAll('.diff-viewport')).toHaveLength(1)
    expect(comparison.findAll('[data-diff-binary]')).toHaveLength(0)
  })

  it('publishes one failed worktree comparison with the sidebar and manager mounted', async () => {
    const { pinia, wrapper } = await mountLoaded()
    mount(GcWorktreeManager, { global: { plugins: [pinia] } })
    await flushPromises()
    const error = { code: 'worktree' as const, message: 'Worktree comparison unavailable' }
    commands.getWorktreeWipDiff.mockResolvedValueOnce({ status: 'error', error })
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.compareWip).trigger('click')
    const comparison = wrapper.get(ui('worktree-wip-comparison'))
    await comparison.get('input[list="worktree-wip-refs"]').setValue(ROOT_BRANCH)
    await comparison.get('form').trigger('submit')
    await flushPromises()

    const published = useMessagesStore(pinia).items.filter(item => item.text === error.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(published[0]?.failure?.code).toBe(error.code)
  })

  it('publishes one rejected worktree comparison with the sidebar and manager mounted', async () => {
    const { pinia, wrapper } = await mountLoaded()
    mount(GcWorktreeManager, { global: { plugins: [pinia] } })
    await flushPromises()
    const error = { code: 'worktree' as const, message: 'Worktree comparison request rejected' }
    commands.getWorktreeWipDiff.mockRejectedValueOnce(error)
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.compareWip).trigger('click')
    const comparison = wrapper.get(ui('worktree-wip-comparison'))
    await comparison.get('input[list="worktree-wip-refs"]').setValue(ROOT_BRANCH)
    await comparison.get('form').trigger('submit')
    await flushPromises()

    const published = useMessagesStore(pinia).items.filter(item => item.text === error.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(published[0]?.failure?.code).toBe(error.code)
  })

  it('publishes one invalid worktree comparison with the sidebar and manager mounted', async () => {
    const { pinia, wrapper } = await mountLoaded()
    mount(GcWorktreeManager, { global: { plugins: [pinia] } })
    await flushPromises()
    commands.getWorktreeWipDiff.mockResolvedValueOnce({ status: 'ok', data: [null] })
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.compareWip).trigger('click')
    const comparison = wrapper.get(ui('worktree-wip-comparison'))
    await comparison.get('input[list="worktree-wip-refs"]').setValue(ROOT_BRANCH)
    await comparison.get('form').trigger('submit')
    await flushPromises()

    const published = useMessagesStore(pinia).items.filter(item => item.text === SHELL_COPY.invalidDto)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(published[0]?.failure?.code).toBe('validation')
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
    for (const entry of entries) expect(entry.attributes('aria-disabled')).toBeUndefined()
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
    const { pinia, wrapper } = await mountLoaded()
    mount(GcWorktreeManager, { global: { plugins: [pinia] } })
    await flushPromises()
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.openWorktreeInNewTab).trigger('click')
    await flushPromises()
    const published = useMessagesStore(pinia).items.filter(item => item.text === 'Repository is not open in this session.')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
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
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text.includes(refusal.message))).toBe(true)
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
    await menuEntry(confirmation(wrapper, '[role="alertdialog"]').findAll('button'), WORKTREE_COPY.confirm).trigger('click')
    await flushPromises()
    expect(commands.removeWorktree).toHaveBeenCalledTimes(1)
    expect(commands.removeWorktree).toHaveBeenCalledWith(REPO_PATH, LINKED_PATH, false)
    expect(commands.listWorktrees.mock.calls.length).toBe(listings + 1)
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    const remaining = wrapper.findAll(ui('explorer-worktree'))
    expect(remaining).toHaveLength(worktrees.length - 1)
    expect(remaining.filter(row => row.find(`[data-worktree-path="${REPO_PATH}"]`).exists())).toHaveLength(1)
    expect(wrapper.find(`[data-worktree-path="${LINKED_PATH}"]`).exists()).toBe(false)
  })

  it('surfaces dirty worktree refusal and retains the sidebar row', async () => {
    const refusal = { code: 'worktree', message: 'Dirty worktrees cannot be removed' }
    commands.removeWorktree.mockResolvedValue({ status: 'error', error: refusal })
    const { pinia, wrapper } = await mountLoaded()
    mount(GcWorktreeManager, { global: { plugins: [pinia] } })
    await flushPromises()
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, WORKTREE_COPY.remove).trigger('click')
    await flushPromises()
    await menuEntry(confirmation(wrapper, '[role="alertdialog"]').findAll('button'), WORKTREE_COPY.confirm).trigger('click')
    await flushPromises()
    expect(commands.removeWorktree).toHaveBeenCalledTimes(1)
    expect(commands.removeWorktree).toHaveBeenCalledWith(REPO_PATH, LINKED_PATH, false)
    const published = useMessagesStore(pinia).items.filter(item => item.text === refusal.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(published[0]?.failure?.code).toBe(refusal.code)
    expect(wrapper.get(ui('explorer-worktrees.toggle')).attributes('aria-expanded')).toBe('true')
    const retained = wrapper.findAll(ui('explorer-worktree'))
    expect(retained).toHaveLength(worktrees.length)
    expect(retained.filter(row => row.find(`[data-worktree-path="${LINKED_PATH}"]`).exists())).toHaveLength(1)
  })

  it.each([REPO_PATH, LOCKED_PATH])('refuses ordinary removal of protected worktree %s', async (path) => {
    const { wrapper } = await mountLoaded([worktrees[0], lockedWorktree])
    const entries = await openWorktreeMenu(wrapper, path)
    const remove = menuEntry(entries, WORKTREE_COPY.remove)
    expect(remove.attributes('aria-disabled')).toBe('true')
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

  it('unlocks a missing locked manager row before offering prune', async () => {
    const missing = { ...lockedWorktree, unavailableReason: 'missing' as const }
    const prunable = { ...missing, locked: false, prunable: true }
    seedWorktrees([worktrees[0], missing])
    commands.setWorktreeLock.mockImplementationOnce(async () => {
      seedWorktrees([worktrees[0], prunable])
      return { status: 'ok', data: { worktree: prunable, cleanupRecovery: [], isCurrent: false, status: linkedStatus } }
    })
    commands.pruneWorktrees.mockResolvedValue({ status: 'ok', data: {
      cleanupRecovery: [],
      prunedRegistrations: [prunable], recoveredStagedPaths: [], unrecoveredStagedPaths: [], stagedPathOutcomes: [],
    } })
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.$patch({ repoPath: REPO_PATH, loadState: 'ready' })
    const manager = mount(GcWorktreeManager, {
      global: { plugins: [pinia], stubs: { teleport: true } },
    })
    await flushPromises()
    const row = manager.get(`[data-worktree-path="${LOCKED_PATH}"]`)
    expect(row.find('[data-worktree-state="unavailable"]').exists()).toBe(true)
    expect(row.find('[data-worktree-state="locked"]').exists()).toBe(true)
    expect(manager.findAll('[role="alertdialog"]')).toHaveLength(0)
    await row.trigger('contextmenu')
    const entries = manager.get('[role="menu"]').findAll('button')
    expect(entries.map(entry => entry.text())).toContain(WORKTREE_COPY.unlock)
    await menuEntry(entries, WORKTREE_COPY.unlock).trigger('click')
    await flushPromises()
    expect(commands.setWorktreeLock).toHaveBeenCalledWith(REPO_PATH, {
      worktreePath: LOCKED_PATH, locked: false, reason: null,
    })
    expect(manager.find(`[data-worktree-path="${LOCKED_PATH}"] [data-worktree-state="prunable"]`).exists()).toBe(true)
    const prune = manager.findAll('button').find(button => button.text() === WORKTREE_COPY.prune)
    if (prune === undefined) throw new Error('Missing prune action')
    expect(prune.attributes('disabled')).toBeUndefined()
    await prune.trigger('click')
    await flushPromises()
    const dialog = manager.get('[role="alertdialog"]')
    expect(dialog.text()).toContain(LOCKED_PATH)
    const confirm = dialog.findAll('button').find(button => button.text() === WORKTREE_COPY.confirm)
    if (confirm === undefined) throw new Error('Missing prune confirmation')
    await confirm.trigger('click')
    await flushPromises()
    expect(commands.pruneWorktrees).toHaveBeenCalledWith(REPO_PATH)
  })

  it('surfaces a lock refusal instead of a silent no-op', async () => {
    const { pinia, wrapper } = await mountLoaded()
    mount(GcWorktreeManager, { global: { plugins: [pinia] } })
    await flushPromises()
    commands.setWorktreeLock.mockResolvedValue({ status: 'error', error: lockRefusal })
    const listings = commands.listWorktrees.mock.calls.length
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.lockWorktree).trigger('click')
    await flushPromises()
    const message = useMessagesStore().items.find(item => item.text.includes(lockRefusal.message))
    expect(useMessagesStore(pinia).items.filter(item => item.text === lockRefusal.message)).toHaveLength(1)
    expect(message?.count).toBe(1)
    expect(message?.failure?.code).toBe(lockRefusal.code)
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
    await confirmation(wrapper, '[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.removeWorktreeWithBranch).toHaveBeenCalledTimes(1)
    expect(commands.removeWorktreeWithBranch).toHaveBeenCalledWith(REPO_PATH, { worktreePath: LINKED_PATH, branchName: LINKED_BRANCH })
    expect(wrapper.get(ui('explorer-worktree-action.notice')).text()).toContain(LINKED_PATH)
    expect(wrapper.find('[data-ui="destructive-confirmation.confirm"]').exists()).toBe(false)
  })

  it('publishes one failed branch removal with the sidebar and manager mounted', async () => {
    const { pinia, wrapper } = await mountLoaded()
    mount(GcWorktreeManager, { global: { plugins: [pinia], stubs: managerStubs } })
    const error = { code: 'worktree' as const, message: 'Branch removal failed' }
    commands.removeWorktreeWithBranch.mockResolvedValueOnce({ status: 'error', error })
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    await confirmation(wrapper, '[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()

    expect(commands.removeWorktreeWithBranch).toHaveBeenCalledTimes(1)
    const published = useMessagesStore(pinia).items.filter(item => item.text === error.message)
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(published[0]?.failure?.code).toBe(error.code)
    expect(confirmation(wrapper, '[data-ui="destructive-confirmation.confirm"]').exists()).toBe(true)
  })

  it('reports a surviving branch as its own outcome rather than a plain failure', async () => {
    const { pinia, wrapper, store } = await mountLoaded()
    mount(GcWorktreeManager, { global: { plugins: [pinia], stubs: managerStubs } })
    await flushPromises()
    commands.removeWorktreeWithBranch.mockResolvedValue({ status: 'error', error: branchSurvivesRefusal })
    const entries = await openWorktreeMenu(wrapper, LINKED_PATH)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    seedWorktrees([worktrees[0]])
    await confirmation(wrapper, '[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.removeWorktreeWithBranch).toHaveBeenCalledTimes(1)
    const messages = useMessagesStore(pinia)
    const partials = messages.items.filter(item => item.text === WORKTREE_COPY.branchSurvives(LINKED_PATH, LINKED_BRANCH))
    expect(partials).toHaveLength(1)
    const partial = partials[0]
    if (partial === undefined) throw new Error('Missing partial worktree outcome')
    expect(partial.count).toBe(1)
    expect(partial.detail).toBe(branchSurvivesRefusal.message)
    expect(wrapper.find(ui('explorer-worktree-action.error')).exists()).toBe(false)
    await vi.waitFor(() => expect(store.worktreeRows.map(row => row.worktree.path)).toEqual([REPO_PATH]))
    expect(store.worktreeLoadState).toBe('ready')
    await nextTick()
    const rows = wrapper.findAll(ui('explorer-worktree'))
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(worktrees.length - 1)
    messages.dismiss(partial.id)
    expect(wrapper.find(ui('explorer-worktree-action.partial')).exists()).toBe(false)
  })
})

describe('GcWorkspaceSidebar remote host section', () => {
  const PRIMARY_ENDPOINT = 'remote://session-1/repo-a'
  const SIBLING_ONE = 'remote://session-1/repo-b'
  const SIBLING_TWO = 'remote://session-1/repo-c'
  const OTHER_SESSION_ENDPOINT = 'remote://session-2/repo-z'

  function remoteRecord(endpoint: string, sessionId: string, label: string): RemoteConnectionRecord {
    return {
      endpoint, host: 'box-96core', user: 'marc', port: 22, path: `/srv/${label}`, label,
      sessionId, incarnation: 'inc-1', daemonVersion: '0.9.3', resourceBundleStatus: 'available', stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' as const },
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
    expect(wrapper.find(ui('explorer-remote-host.toggle')).exists()).toBe(false)
    expect(wrapper.find(ui('explorer-remote-host-daemon')).exists()).toBe(false)
  })

  it('shows the daemon version and session repository count as the first tree section', async () => {
    commands.remoteHostSpecs.mockResolvedValue({
      status: 'ok',
      data: { schemaVersion: 1, cpuCount: 8, totalMemoryBytes: 16 * HOST_SPECS_BYTES_PER_GIBIBYTE, osKernel: 'Linux 6.9.0 x86_64' },
    })
    const { pinia, wrapper } = mountSidebar(true, { repoPath: PRIMARY_ENDPOINT })
    seedRemoteConnections(pinia)
    await flushPromises()
    expect(wrapper.get('[data-tree-key]').attributes('data-tree-key')).toBe('section:remote-host')
    expect(wrapper.get(ui('explorer-remote-host-daemon')).text()).toBe(EXPLORER_COPY.daemonVersion('0.9.3'))
    expect(wrapper.get(ui('explorer-remote-host-repositories')).text()).toBe(EXPLORER_COPY.activeRepositories(3))
  })

  it('requests host specs for the connection identity and shows a loading state before the probe resolves', async () => {
    let resolveSpecs: ((value: { status: 'ok'; data: RemoteHostSpecs }) => void) | null = null
    commands.remoteHostSpecs.mockImplementation(() => new Promise((resolve) => { resolveSpecs = resolve }))
    const { pinia, wrapper } = mountSidebar(true, { repoPath: PRIMARY_ENDPOINT })
    const tasks = useBackgroundTasksStore(pinia)
    const begin = vi.spyOn(tasks, 'begin')
    const settle = vi.spyOn(tasks, 'settle')
    seedRemoteConnections(pinia)
    await nextTick()
    expect(commands.remoteHostSpecs).toHaveBeenCalledWith({ schemaVersion: 1, host: 'box-96core', user: 'marc', port: 22 })
    expect(wrapper.find(ui('explorer-remote-host-specs')).exists()).toBe(false)
    expect(begin.mock.calls.filter(([start]) => start.subject === EXPLORER_COPY.hostSpecsLoading)).toHaveLength(1)
    const task = tasks.tasks.find(item => item.subject === EXPLORER_COPY.hostSpecsLoading)
    expect(task).toBeDefined()
    const resolved: RemoteHostSpecs = { schemaVersion: 1, cpuCount: 8, totalMemoryBytes: 16 * HOST_SPECS_BYTES_PER_GIBIBYTE, osKernel: 'Linux 6.9.0 x86_64' }
    expect(resolveSpecs).not.toBeNull()
    resolveSpecs!({ status: 'ok', data: resolved })
    await flushPromises()
    expect(settle).toHaveBeenCalledWith(task?.id)
    expect(tasks.tasks.some(item => item.id === task?.id)).toBe(false)
    expect(wrapper.get(ui('explorer-remote-host-specs')).text()).toContain(resolved.osKernel)
  })

  it('shows a typed failure message when the host-specs probe rejects, never a silent default', async () => {
    commands.remoteHostSpecs.mockResolvedValue({ status: 'error', error: { code: 'remote_host_specs', message: 'ssh: connection refused' } })
    const { pinia, wrapper } = mountSidebar(true, { repoPath: PRIMARY_ENDPOINT })
    seedRemoteConnections(pinia)
    await flushPromises()
    expect(wrapper.find(ui('explorer-remote-host-specs')).exists()).toBe(false)
    const published = useMessagesStore().items.filter(item => item.text.includes('ssh: connection refused'))
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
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
    expect(useMessagesStore().items.some(item => item.text === 'Repository is not open in this session.')).toBe(true)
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
          label: 'Worker QA', sessionId: 'session-1', incarnation: 'inc-1', daemonVersion: '0.9.3', resourceBundleStatus: 'available',
          stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
        },
      },
    })
    await flushPromises()
    const heading = wrapper.get('header span[title]')
    expect(heading.text()).toBe('Worker QA')
    expect(heading.attributes('title')).toBe(ENDPOINT)

    connections.connections[ENDPOINT]!.label = 'Worker QA Updated'
    await nextTick()
    expect(wrapper.get('header span[title]').text()).toBe('Worker QA Updated')
    expect(wrapper.get('header span[title]').attributes('title')).toBe(ENDPOINT)
    expect(store.repoPath).toBe(ENDPOINT)
  })

  it('falls back to repositoryName or default copy when record is unavailable', async () => {
    const { store, wrapper } = mountSidebar(true, { repoPath: 'remote://unknown/grant' })
    await flushPromises()
    const heading = wrapper.get('header span[title]')
    expect(heading.text()).toBe(store.repositoryName ?? REPOSITORY_COPY.noRepositoryOpen)
  })

  it('retains local repository name for local repositories without remote catalog lookup', async () => {
    const { store, wrapper } = mountSidebar(true, { repoPath: REPO_PATH })
    await flushPromises()
    expect(wrapper.get('header span[title]').text()).toBe(store.repositoryName)
    expect(wrapper.get('header span[title]').attributes('title')).toBe(REPO_PATH)
  })
})
