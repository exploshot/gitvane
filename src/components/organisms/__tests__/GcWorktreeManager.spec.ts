import { graphData } from '@/tests/support/graphData'
import { enableAutoUnmount, flushPromises, mount, type DOMWrapper, type VueWrapper } from '@vue/test-utils'
import { createPinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { nextTick } from 'vue'

import GcWorktreeManager from '@/components/organisms/GcWorktreeManager.vue'
import GcDestructiveConfirmation from '@/components/organisms/GcDestructiveConfirmation.vue'
import GcWorkingTreeRow from '@/components/molecules/GcWorkingTreeRow.vue'
import { AGENT_LEASE_COPY } from '@/constants/agentWorktreeLease'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import { DESTRUCTIVE_CONFIRMATION_COPY } from '@/constants/destructiveConfirmation'
import { WORKTREE_COPY, WORKTREE_UNAVAILABLE_REASON_COPY } from '@/constants/worktrees'
import { REPOSITORY_STATUS_COPY, REPOSITORY_STATUS_GROUPS } from '@/constants/repositoryStatus'
import { REPOSITORY_UNAVAILABLE_COPY } from '@/constants/repositoryUnavailable'
import { TRANSIENT_READ_RETRY } from '@/constants/repositoryRefresh'
import { transientRetryDelayMs } from '@/utils/ipcError'
import { WORKING_TREE_COPY } from '@/constants/workingTree'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRemoteWorkersStore } from '@/stores/remoteWorkers'
import { useWorkspaceStore } from '@/stores/workspace'
import type { WorktreeDraft } from '@/stores/repository'
import type { AgentWorktreeLease, DestructiveOperation, OperationConsequence, RepositoryStatus, Worktree, WorktreeState } from '@/types/generated/bindings'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'

const commands = vi.hoisted(() => ({
  getCommitGraph: vi.fn(), listBranches: vi.fn(), getRepositoryStatus: vi.fn(),
  listWorktrees: vi.fn(), getWorktreeState: vi.fn(), getWorktreeStates: vi.fn(), addWorktree: vi.fn(),
  removeWorktree: vi.fn(), removeWorktreeRegistration: vi.fn(), pruneWorktrees: vi.fn(),
  setWorktreeLock: vi.fn(), removeWorktreeWithBranch: vi.fn(), previewDestructiveOperation: vi.fn(),
  listAgentWorktreeLeases: vi.fn(), breakAgentWorktreeLease: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 } }))

enableAutoUnmount(afterEach)
afterEach(() => { vi.useRealTimers() })

const current: Worktree = { path: '/repo', branchName: 'main', headOid: null, locked: false, lockReason: null, prunable: false }
const linkedBranch = 'feature'
const linked: Worktree = { ...current, path: '/repo/linked', branchName: linkedBranch }
const locked: Worktree = { ...linked, path: '/repo/locked', locked: true }
const prunable: Worktree = { ...linked, path: '/repo/prunable', prunable: true }
const detached: Worktree = { ...linked, path: '/repo/detached', branchName: null }
const records = [current, linked, locked, prunable, detached]
const menuLabels = CONTEXT_MENU_COPY.labels
const menuUnavailable = CONTEXT_MENU_COPY.unavailable
const lockRefusal = { code: 'worktree_lock_refused', message: 'The worktree is already locked' }
const branchSurvivesFailure = {
  code: 'worktree_removal_partially_succeeded',
  message: "worktree '/repo/linked' was removed, but branch 'feature' could not be deleted: branch survives",
}

function consequenceFor(operation: DestructiveOperation): OperationConsequence {
  return {
    operation,
    discardedCommits: [],
    deletedRefs: [],
    discardedPaths: [],
    changedPaths: [],
    removedWorktreePaths: [],
    truncated: false,
    blockers: [],
  }
}
const status: RepositoryStatus = {
  head: 'main', headSha: null, detached: false,
  entries: [
    { path: 'staged.ts', origPath: null, indexStatus: 'added', worktreeStatus: 'unmodified' },
    { path: 'changed.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'modified' },
    { path: 'new.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'untracked' },
  ],
}
const failure = { code: 'worktree', message: 'The directory cannot be removed' }
const AGENT_LEASE: AgentWorktreeLease = {
  leaseId: 'lease-1', worktreePath: linked.path, owner: 'agent-alpha', taskId: 'NGG-243',
  remainingMs: 125_000, status: 'active',
}
const occupiedRefusal = {
  code: 'worktree_occupied_by_agent',
  message: `Worktree '${linked.path}' is reserved by agent 'agent-alpha' for task 'NGG-243'`,
}
const DRAFT_FIELDS = { name: 'worktreeName', path: 'worktreePath', branch: 'worktreeBranch' } as const
const EMPTY_DRAFT: WorktreeDraft = { name: '', path: '', branch: '' }
const DRAFT_A: WorktreeDraft = { name: 'alpha', path: 'trees/alpha', branch: 'alpha-branch' }
const DRAFT_B: WorktreeDraft = { name: 'beta', path: 'trees/beta', branch: 'beta-branch' }

beforeEach(() => {
  vi.resetAllMocks()
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: status })
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: records })
  commands.getWorktreeState.mockImplementation(async (_repo: string, path: string) => {
    const worktree = records.find((record) => record.path === path)
    if (worktree === undefined) throw new Error('Missing test record')
    return { status: 'ok', data: { worktree, cleanupRecovery: [], isCurrent: path === current.path, status } }
  })
  commands.getWorktreeStates.mockImplementation(async (repo: string, paths: string[]) => ({
    status: 'ok', data: await Promise.all(paths.map(async path => {
      const result = await commands.getWorktreeState(repo, path)
      return result.status === 'error'
        ? { path, state: null, error: result.error.message, unavailableReason: 'missing' }
        : { path, state: result.data, error: null }
    })),
  }))
  commands.addWorktree.mockResolvedValue({ status: 'ok', data: { worktree: linked, cleanupRecovery: [], isCurrent: false, status } })
  commands.removeWorktree.mockResolvedValue({ status: 'ok', data: { worktree: linked, cleanupRecovery: [], isCurrent: false, status } })
  commands.removeWorktreeRegistration.mockResolvedValue({ status: 'ok', data: { worktree: linked, cleanupRecovery: [], isCurrent: false, status } })
  commands.pruneWorktrees.mockResolvedValue({ status: 'ok', data: {
    cleanupRecovery: [],
    prunedRegistrations: [prunable], recoveredStagedPaths: [], unrecoveredStagedPaths: [], stagedPathOutcomes: [],
  } })
  commands.setWorktreeLock.mockResolvedValue({ status: 'ok', data: { worktree: locked, cleanupRecovery: [], isCurrent: false, status } })
  commands.removeWorktreeWithBranch.mockResolvedValue({ status: 'ok', data: { worktree: linked, cleanupRecovery: [], isCurrent: false, status } })
  commands.previewDestructiveOperation.mockImplementation((_repo: string, operation: DestructiveOperation) =>
    Promise.resolve({ status: 'ok', data: consequenceFor(operation) }))
  commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [] })
  commands.breakAgentWorktreeLease.mockResolvedValue({ status: 'ok', data: undefined })
})

async function openRowMenu(wrapper: ManagerWrapper, path: string): Promise<DOMWrapper<HTMLButtonElement>[]> {
  await wrapper.get(`[data-worktree-path="${path}"]`).trigger('contextmenu', { clientX: 40, clientY: 40 })
  const entries = wrapper.get('[role="menu"]').findAll('button')
  expect(entries.length).toBeGreaterThan(0)
  return entries
}

function menuEntry(entries: DOMWrapper<HTMLButtonElement>[], label: string): DOMWrapper<HTMLButtonElement> {
  const match = entries.find((entry) => entry.text() === label)
  if (match === undefined) throw new Error(`Missing worktree menu entry: ${label}`)
  return match
}

function menuReasons(wrapper: ManagerWrapper): string[] {
  const reasons = wrapper.get('[role="menu"]').findAll('.sr-only').map((reason) => reason.text())
  expect(reasons.length).toBeGreaterThan(0)
  return reasons
}

async function mountManager() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  const workspace = useWorkspaceStore(pinia)
  store.repoPath = current.path
  store.loadState = 'ready'
  const wrapper = mount(GcWorktreeManager, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
  await flushPromises()
  expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
  const rows = wrapper.findAll('[data-worktree-path]')
  expect(rows.length).toBeGreaterThan(0)
  expect(rows).toHaveLength(records.length)
  return { wrapper, store, workspace, pinia }
}

it('escapes bidi controls in manager path text while retaining the worktree identity', async () => {
  const { wrapper, store } = await mountManager()
  const path = '/repo/\u202Elinked'
  store.worktreeRows = store.worktreeRows.map(row => row.worktree.path === linked.path
    ? { ...row, worktree: { ...row.worktree, path } }
    : row)
  await flushPromises()

  const row = wrapper.get(`[data-worktree-path="${path}"]`)
  expect(row.get('p.font-mono').text()).toBe('/repo/\\u202Elinked')
  expect(row.attributes('data-worktree-path')).toBe(path)
})

type ManagerWrapper = Awaited<ReturnType<typeof mountManager>>['wrapper']

it('shows an unreadable linked worktree without a message or toast', async () => {
  const unavailable = { ...linked, unavailableReason: 'permissionDenied' as const }
  commands.listAgentWorktreeLeases.mockResolvedValueOnce({ status: 'ok', data: [AGENT_LEASE] })
  commands.listWorktrees.mockResolvedValueOnce({ status: 'ok', data: records.map(record =>
    record.path === linked.path ? unavailable : record) })
  commands.getWorktreeState.mockImplementation(async (_repo: string, path: string) => {
    const worktree = path === linked.path ? unavailable : records.find(record => record.path === path)
    if (worktree === undefined) throw new Error('Missing test record')
    return { status: 'ok', data: { worktree, cleanupRecovery: [], isCurrent: path === current.path, status } }
  })

  const { wrapper } = await mountManager()
  const row = wrapper.get(`[data-worktree-path="${linked.path}"]`)
  expect(row.get('[data-worktree-state="unavailable"]').text()).toBe(WORKTREE_UNAVAILABLE_REASON_COPY.permissionDenied)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useToastStore().items).toHaveLength(0)
  expect(row.find('[data-worktree-remove]').exists()).toBe(false)
  expect(row.find('[data-worktree-break-lease]').exists()).toBe(false)
  expect(row.text()).not.toContain(REPOSITORY_STATUS_COPY.clean)
  await row.trigger('contextmenu')
  expect(document.body.querySelector('[data-ui="context-menu"]')).toBeNull()
})

it('unlocks a permission-denied worktree and confirms registration-only removal', async () => {
  const inaccessible = { ...locked, branchName: null, headOid: null, lockReason: 'agent session', unavailableReason: 'permissionDenied' as const }
  const unlocked = { ...inaccessible, locked: false, lockReason: null }
  let active: Worktree = inaccessible
  commands.listWorktrees.mockImplementation(async () => ({ status: 'ok', data: records.map(record =>
    record.path === locked.path ? active : record) }))
  commands.getWorktreeState.mockImplementation(async (_repo: string, path: string) => {
    const worktree = path === locked.path ? active : records.find(record => record.path === path)
    if (worktree === undefined) throw new Error('Missing test record')
    return { status: 'ok', data: { worktree, cleanupRecovery: [], isCurrent: path === current.path, status } }
  })
  commands.setWorktreeLock.mockImplementationOnce(async () => {
    active = unlocked
    return { status: 'ok', data: { worktree: unlocked, cleanupRecovery: [], isCurrent: false, status } }
  })
  const { wrapper } = await mountManager()
  const row = wrapper.get(`[data-worktree-path="${locked.path}"]`)
  expect(row.find('[data-worktree-state="locked"]').exists()).toBe(true)
  expect(row.get('[data-worktree-state="unavailable"]').text()).toBe(WORKTREE_UNAVAILABLE_REASON_COPY.permissionDenied)
  expect(useMessagesStore().items).toHaveLength(0)
  expect(useToastStore().items).toHaveLength(0)
  await menuEntry(await openRowMenu(wrapper, locked.path), WORKTREE_COPY.unlock).trigger('click')
  await flushPromises()
  expect(commands.setWorktreeLock).toHaveBeenCalledWith(current.path, {
    worktreePath: locked.path, locked: false, reason: null,
  })
  const entries = await openRowMenu(wrapper, locked.path)
  expect(entries.map(entry => entry.text())).toContain(WORKTREE_COPY.removeRegistration)
  await menuEntry(entries, WORKTREE_COPY.removeRegistration).trigger('click')
  expect(wrapper.get('[role="alertdialog"]').text()).toContain(WORKTREE_COPY.confirmRemoveRegistration)
  expect(commands.removeWorktree).not.toHaveBeenCalled()
  await button(wrapper, WORKTREE_COPY.confirm).trigger('click')
  await flushPromises()
  expect(commands.removeWorktreeRegistration).toHaveBeenCalledWith(current.path, locked.path)
  expect(commands.removeWorktree).not.toHaveBeenCalled()
  expect(commands.pruneWorktrees).not.toHaveBeenCalled()
})

async function mountTabbedManager() {
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  store.registerTab('tab-a')
  store.repoPath = current.path
  store.loadState = 'ready'
  store.registerTab('tab-b')
  const parked = store.tabStates['tab-b']
  if (parked === undefined) throw new Error('Missing parked tab-b state')
  parked.repoPath = current.path
  parked.loadState = 'ready'
  const wrapper = mount(GcWorktreeManager, { global: { plugins: [pinia], stubs: { teleport: true } } })
  await flushPromises()
  expect(store.activeTabId).toBe('tab-a')
  expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
  return { wrapper, store }
}

async function setDraft(wrapper: ManagerWrapper, draft: WorktreeDraft): Promise<void> {
  await wrapper.get(`[name="${DRAFT_FIELDS.name}"]`).setValue(draft.name)
  await wrapper.get(`[name="${DRAFT_FIELDS.path}"]`).setValue(draft.path)
  await wrapper.get(`[name="${DRAFT_FIELDS.branch}"]`).setValue(draft.branch)
}

function draftValues(wrapper: ManagerWrapper): WorktreeDraft {
  const field = (name: string): string => wrapper.get<HTMLInputElement>(`[name="${name}"]`).element.value
  return { name: field(DRAFT_FIELDS.name), path: field(DRAFT_FIELDS.path), branch: field(DRAFT_FIELDS.branch) }
}

function button(wrapper: ManagerWrapper | Omit<DOMWrapper<Element>, 'exists'>, label: string) {
  const buttons = wrapper.findAll('button')
  expect(buttons.length).toBeGreaterThan(0)
  const matches = buttons.filter((candidate) => candidate.text() === label)
  expect(matches).toHaveLength(1)
  const [target] = matches
  if (target === undefined) throw new Error(`Missing button: ${label}`)
  return target
}

describe('GcWorktreeManager', () => {
  it.each([
    { code: 'worktree_not_a_working_tree', scope: 'worktree', loadState: 'ready', title: 'Worktree unavailable' },
    { code: 'repository_path_unavailable', scope: 'repository', loadState: 'error', title: 'Repository unavailable' },
  ])('renders $scope scope for $code worktree load failure', async ({ code, scope, loadState, title }) => {
    const { wrapper, store } = await mountManager()
    commands.listWorktrees.mockResolvedValueOnce({ status: 'error', error: { code, message: 'path unavailable' } })

    await store.loadWorktrees()
    await flushPromises()

    expect(store.unavailableScope).toBe(scope)
    expect(store.loadState).toBe(loadState)
    expect(store.worktreeLoadState).toBe('error')
    expect(wrapper.get('[data-repository-unavailable]').text()).toContain(title)
    expect(wrapper.find('[data-worktree-retry]').exists()).toBe(false)
    if (scope === 'worktree') {
      await store.loadWorktrees()
      await flushPromises()
      expect(store.unavailableScope).toBeNull()
      expect(store.worktreeLoadState).toBe('ready')
      expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(false)
    }
  })

  it('keeps generic worktree load failures neutral and publishes one message', async () => {
    const { wrapper, store, pinia } = await mountManager()
    const messages = useMessagesStore(pinia)
    const error = { code: 'worktree', message: 'Worktree scan failed' }
    commands.listWorktrees.mockResolvedValueOnce({ status: 'error', error })

    await store.loadWorktrees()
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(1)
    await flushPromises()

    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
    expect(store.worktreeLoadState).toBe('error')
    expect(wrapper.find('[data-repository-unavailable]').exists()).toBe(false)
    expect(wrapper.find('[data-worktree-retry]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(error.message)
    expect(wrapper.text()).not.toContain(WORKTREE_COPY.idle)
    expect(messages.items).toHaveLength(1)
    expect(messages.items[0]?.count).toBe(1)
    expect(messages.items[0]?.failure?.code).toBe(error.code)
    expect(messages.items.filter(item => item.text === error.message)).toHaveLength(1)
  })

  it('does not publish a worktree error patched into the component', async () => {
    const { store, pinia } = await mountManager()
    store.worktreeError = { code: 'worktree', message: 'Patched worktree error' }
    await flushPromises()

    expect(useMessagesStore(pinia).items).toHaveLength(0)
  })

  it('hides a worktree list that completes after the repository becomes unavailable', async () => {
    let finishList: ((result: { status: 'ok'; data: Worktree[] }) => void) | undefined
    commands.listWorktrees.mockImplementationOnce(() => new Promise<{ status: 'ok'; data: Worktree[] }>(
      resolve => { finishList = resolve },
    ))
    const pinia = createPinia()
    const store = useRepositoryStore(pinia)
    store.$patch({ repoPath: current.path, loadState: 'ready' })
    const wrapper = mount(GcWorktreeManager, { attachTo: document.body, global: { plugins: [pinia], stubs: { teleport: true } } })
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
    store.$patch({ loadState: 'error', error: { code: 'repository_not_in_session', message: 'Repository unavailable' } })
    expect(finishList).toBeTypeOf('function')
    finishList?.({ status: 'ok', data: records })
    await flushPromises()

    expect(store.worktreeLoadState).toBe('ready')
    expect(store.worktreeRows).toHaveLength(records.length)
    expect(wrapper.get('[data-repository-unavailable]').text()).toContain(REPOSITORY_UNAVAILABLE_COPY.repository.title)
    expect(wrapper.find('[data-worktree-repository-retry]').exists()).toBe(false)
    expect(wrapper.text()).not.toContain(WORKTREE_COPY.repositoryUnavailable)
    expect(wrapper.findAll('[data-worktree-path]')).toHaveLength(0)
    expect(wrapper.find('form').exists()).toBe(false)
    expect(button(wrapper, WORKTREE_COPY.refresh).attributes('disabled')).toBeDefined()
    expect(wrapper.text()).not.toContain(WORKTREE_COPY.prune)

    store.$patch({ loadState: 'ready', error: null })
    await flushPromises()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
    expect(wrapper.findAll('[data-worktree-path]')).toHaveLength(records.length)
  })

  it('offers meaningful worktree actions from the context menu', async () => {
    const { wrapper, store, workspace } = await mountManager()
    const row = wrapper.get(`[data-worktree-path="${linked.path}"]`)
    await row.trigger('contextmenu', { clientX: 40, clientY: 40 })
    const menu = wrapper.get('[role="menu"]')
    expect(menu.text()).toContain(WORKTREE_COPY.open)
    expect(menu.text()).toContain(WORKTREE_COPY.remove)
    await wrapper.get(`[data-worktree-path="${linked.path}"]`).trigger('contextmenu', { clientX: 40, clientY: 40 })
    const remove = wrapper.get('[role="menu"]').findAll('button')
      .find((button) => button.text() === WORKTREE_COPY.remove)
    if (remove === undefined) throw new Error('Missing remove context-menu action')
    await remove.trigger('click')
    await flushPromises()
    expect(store.worktreeConfirmation?.kind).toBe('remove')

    const currentRow = wrapper.get(`[data-worktree-path="${current.path}"]`)
    await currentRow.trigger('contextmenu', { clientX: 40, clientY: 40 })
    const currentRemove = wrapper.get('[role="menu"]').findAll('button')
      .find((button) => button.text() === WORKTREE_COPY.remove)
    expect(currentRemove).toBeDefined()
    expect(currentRemove?.attributes('aria-disabled')).toBe('true')
    expect(wrapper.findAll('[role="menu"]')).toHaveLength(1)
    store.cancelWorktreeConfirmation()
    await flushPromises()
    document.dispatchEvent(new MouseEvent('pointerdown', { button: 2, bubbles: true }))
    await flushPromises()
    expect(wrapper.findAll('[role="menu"]')).toHaveLength(0)
    await wrapper.get(`[data-worktree-path="${linked.path}"]`).trigger('contextmenu', { clientX: 40, clientY: 40 })
    expect(wrapper.findAll('[role="menu"]')).toHaveLength(1)
    const open = menuEntry(wrapper.get('[role="menu"]').findAll('button'), WORKTREE_COPY.open)
    expect(open.attributes('disabled')).toBeUndefined()
    await open.trigger('click')
    await flushPromises()
    expect(workspace.repositoryTabFor(linked.path)).not.toBeNull()
    expect(store.repoPath).toBe(linked.path)

    document.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await flushPromises()
    expect(wrapper.findAll('[role="menu"]')).toHaveLength(0)
  })

  it('does not show a worktree open failure after switching repositories', async () => {
    let finishOpen: ((result: { status: 'error', error: typeof lockRefusal }) => void) | undefined
    const { wrapper, store } = await mountTabbedManager()
    const parked = store.tabStates['tab-b']
    if (parked === undefined) throw new Error('Missing parked tab-b state')
    parked.repoPath = '/other'
    commands.getWorktreeState.mockImplementationOnce(() => new Promise<{ status: 'error', error: typeof lockRefusal }>(
      resolve => { finishOpen = resolve },
    ))
    await wrapper.get(`[data-worktree-path="${linked.path}"]`).trigger('contextmenu', { clientX: 40, clientY: 40 })
    await menuEntry(wrapper.get('[role="menu"]').findAll('button'), WORKTREE_COPY.open).trigger('click')
    store.activateTab('tab-b')
    await wrapper.vm.$nextTick()
    expect(finishOpen).toBeTypeOf('function')
    finishOpen?.({ status: 'error', error: lockRefusal })
    await flushPromises()

    expect(useMessagesStore().items).toHaveLength(0)
    expect(wrapper.find('[data-ui="worktree-open.error"]').exists()).toBe(false)
  })

  it('clears a displayed worktree open failure when switching repositories', async () => {
    const { wrapper, store } = await mountTabbedManager()
    const parked = store.tabStates['tab-b']
    if (parked === undefined) throw new Error('Missing parked tab-b state')
    parked.repoPath = '/other'
    commands.getWorktreeState.mockResolvedValueOnce({ status: 'error', error: lockRefusal })
    await wrapper.get(`[data-worktree-path="${linked.path}"]`).trigger('contextmenu', { clientX: 40, clientY: 40 })
    await menuEntry(wrapper.get('[role="menu"]').findAll('button'), WORKTREE_COPY.open).trigger('click')
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect(useMessagesStore().items[0]?.failure?.code).toBe(lockRefusal.code)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)

    store.activateTab('tab-b')
    await flushPromises()
    expect(wrapper.find('[data-ui="worktree-open.error"]').exists()).toBe(false)
  })

  it('grants session admission through getWorktreeState before opening a linked worktree', async () => {
    const { wrapper, workspace } = await mountManager()
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, WORKTREE_COPY.open).trigger('click')
    await flushPromises()
    expect(commands.getWorktreeState).toHaveBeenCalledWith(current.path, linked.path)
    expect(workspace.repositoryTabFor(linked.path)).not.toBeNull()
  })

  it('surfaces the admission refusal and never opens a tab for a refused linked worktree', async () => {
    const { wrapper, workspace } = await mountManager()
    commands.getWorktreeState.mockImplementation(async (_repo: string, path: string) => {
      if (path === linked.path) return { status: 'error', error: failure }
      const worktree = records.find((record) => record.path === path)
      if (worktree === undefined) throw new Error('Missing test record')
      return { status: 'ok', data: { worktree, cleanupRecovery: [], isCurrent: path === current.path, status } }
    })
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, WORKTREE_COPY.open).trigger('click')
    await flushPromises()
    expect(useMessagesStore().items.some(item => item.text === failure.message)).toBe(true)
    expect(workspace.repositoryTabFor(linked.path)).toBeNull()
  })

  it('keeps every worktree row a direct list item of its list', async () => {
    const { wrapper } = await mountManager()
    const list = wrapper.get(`[data-worktree-path="${current.path}"]`).element.closest('ul')
    expect(list).not.toBeNull()
    const children = [...(list?.children ?? [])]
    expect(children.length).toBeGreaterThan(0)
    expect(children).toHaveLength(records.length)
    expect(children.filter((child) => child.tagName === 'LI')).toHaveLength(children.length)
  })

  it('renders locked as its own state', async () => {
    const { wrapper } = await mountManager()
    const badges = wrapper.findAll('[data-worktree-state="locked"]')
    expect(badges.length).toBeGreaterThan(0)
    expect(badges).toHaveLength(records.filter((record) => record.locked).length)
    expect(wrapper.get(`[data-worktree-path="${locked.path}"]`).get('[data-worktree-state="locked"]').text()).toBe(WORKTREE_COPY.locked)
    expect(wrapper.get(`[data-worktree-path="${prunable.path}"]`).find('[data-worktree-state="locked"]').exists()).toBe(false)
  })

  it('renders prunable as a distinct state', async () => {
    const { wrapper } = await mountManager()
    const badges = wrapper.findAll('[data-worktree-state="prunable"]')
    expect(badges.length).toBeGreaterThan(0)
    expect(badges).toHaveLength(records.filter((record) => record.prunable).length)
    expect(wrapper.get(`[data-worktree-path="${prunable.path}"]`).get('[data-worktree-state="prunable"]').text()).toBe(WORKTREE_COPY.prunable)
    expect(wrapper.get(`[data-worktree-path="${locked.path}"]`).find('[data-worktree-state="prunable"]').exists()).toBe(false)
  })

  it('visually identifies the current worktree and offers no remove affordance', async () => {
    const { wrapper } = await mountManager()
    const row = wrapper.get(`[data-worktree-path="${current.path}"]`)
    expect(row.attributes('data-current')).toBe('true')
    expect(row.classes()).toContain('border-ac')
    expect(row.get('[data-worktree-state="current"]').text()).toBe(WORKTREE_COPY.current)
    expect(wrapper.findAll('[data-worktree-remove]').length).toBeGreaterThan(0)
    expect(row.find('[data-worktree-remove]').exists()).toBe(false)
  })

  it('renders per-worktree status through the shared working-tree rows', async () => {
    const { wrapper } = await mountManager()
    const rows = wrapper.findAll('[data-worktree-path]')
    expect(rows.length).toBeGreaterThan(0)
    expect(REPOSITORY_STATUS_GROUPS.length).toBeGreaterThan(0)
    for (const row of rows) {
      const entries = row.findAllComponents(GcWorkingTreeRow)
      expect(entries.length).toBeGreaterThan(0)
      expect(entries).toHaveLength(row.findAll('[data-working-tree-row]').length)
      const groups = entries.map((entry: VueWrapper<InstanceType<typeof GcWorkingTreeRow>>) => entry.props('group'))
      expect(new Set(groups)).toEqual(new Set(REPOSITORY_STATUS_GROUPS))
      expect(row.findAll('[data-working-tree-header] [role="columnheader"]').length).toBeGreaterThan(0)
      const region = row.get('section[aria-label]')
      expect(region.attributes('aria-label')).toBe(REPOSITORY_STATUS_COPY.heading)
      expect(entries.every((entry: VueWrapper<InstanceType<typeof GcWorkingTreeRow>>) => entry.props('interactive') === false)).toBe(true)
      for (const entry of row.findAll('[data-working-tree-row]')) {
        expect(entry.findAll('button')).toHaveLength(0)
        expect(entry.html()).not.toContain(WORKING_TREE_COPY.inspect(''))
      }
    }
  })

  it('submits all three form fields through IPC', async () => {
    const { wrapper } = await mountManager()
    expect(wrapper.get('[name="worktreePath"]').element.closest('label')?.textContent)
      .toContain('Path relative to the repository parent, or an absolute path')
    await wrapper.get('[name="worktreeName"]').setValue('feature')
    await wrapper.get('[name="worktreePath"]').setValue('trees/feature')
    await wrapper.get('[name="worktreeBranch"]').setValue('feature-branch')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.addWorktree).toHaveBeenCalledTimes(1)
    expect(commands.addWorktree).toHaveBeenCalledWith('/repo', 'feature', 'trees/feature', 'feature-branch')
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
  })

  it.each(['worktreeName', 'worktreePath', 'worktreeBranch'])('rejects an empty %s in the form', async (emptyField) => {
    const { wrapper } = await mountManager()
    const inputs = wrapper.findAll('input')
    expect(inputs.length).toBeGreaterThan(0)
    for (const input of inputs) await input.setValue(input.attributes('name') === emptyField ? '' : 'feature')
    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.addWorktree).not.toHaveBeenCalled()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === WORKTREE_COPY.required)).toBe(true)
  })

  it.each(['remove', 'prune'] as const)('names the exact path in %s confirmation and cancels without mutation IPC', async (kind) => {
    const { wrapper, store } = await mountManager()
    if (kind === 'remove') await wrapper.get(`[data-worktree-path="${linked.path}"] [data-worktree-remove]`).trigger('click')
    else await button(wrapper, WORKTREE_COPY.prune).trigger('click')
    expect(wrapper.findAll('[role="alertdialog"]')).toHaveLength(1)
    const confirmation = wrapper.get('[role="alertdialog"]')
    expect(store.worktreeConfirmation?.kind).toBe(kind)
    expect(confirmation.text()).toContain(kind === 'remove' ? linked.path : prunable.path)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
    expect(commands.pruneWorktrees).not.toHaveBeenCalled()
    await button(confirmation, WORKTREE_COPY.cancel).trigger('click')
    expect(store.worktreeConfirmation).toBeNull()
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(commands.removeWorktree).not.toHaveBeenCalled()
    expect(commands.pruneWorktrees).not.toHaveBeenCalled()
  })

  it.each(['button', 'menu'] as const)('loads an unhydrated worktree before %s removal', async (action) => {
    const { wrapper, store } = await mountManager()
    store.worktreeRows = store.worktreeRows.map(row => row.worktree.path === linked.path
      ? { ...row, state: null, error: null }
      : row)
    commands.getWorktreeState.mockClear()
    await nextTick()

    const row = wrapper.get(`[data-worktree-path="${linked.path}"]`)
    expect(store.worktreeRows.find(item => item.worktree.path === linked.path)?.state).toBeNull()
    expect(row.get('[data-worktree-remove]').attributes('disabled')).toBeUndefined()
    if (action === 'button') await row.get('[data-worktree-remove]').trigger('click')
    else await menuEntry(await openRowMenu(wrapper, linked.path), WORKTREE_COPY.remove).trigger('click')
    await flushPromises()

    expect(commands.getWorktreeState).toHaveBeenCalledTimes(1)
    expect(commands.getWorktreeState).toHaveBeenCalledWith(current.path, linked.path)
    expect(store.worktreeRows.find(item => item.worktree.path === linked.path)?.state?.worktree.path).toBe(linked.path)
    expect(store.worktreeConfirmation?.paths).toEqual([linked.path])
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it.each(['remove', 'prune'] as const)('executes %s only after confirmation and refreshes', async (kind) => {
    const { wrapper } = await mountManager()
    if (kind === 'remove') await wrapper.get(`[data-worktree-path="${linked.path}"] [data-worktree-remove]`).trigger('click')
    else await button(wrapper, WORKTREE_COPY.prune).trigger('click')
    await button(wrapper, WORKTREE_COPY.confirm).trigger('click')
    await flushPromises()
    if (kind === 'remove') {
      expect(commands.removeWorktree).toHaveBeenCalledTimes(1)
      expect(commands.removeWorktree).toHaveBeenCalledWith('/repo', linked.path, false)
    } else {
      expect(commands.pruneWorktrees).toHaveBeenCalledTimes(1)
      expect(commands.pruneWorktrees).toHaveBeenCalledWith('/repo')
    }
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
  })

  it('renders a typed failed mutation without removing the worktree row', async () => {
    const { wrapper } = await mountManager()
    commands.removeWorktree.mockResolvedValue({ status: 'error', error: failure })
    await wrapper.get(`[data-worktree-path="${linked.path}"] [data-worktree-remove]`).trigger('click')
    await button(wrapper, WORKTREE_COPY.confirm).trigger('click')
    await flushPromises()
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text === failure.message)).toBe(true)
    expect(wrapper.find('[role="alert"]').exists()).toBe(false)
    expect(useMessagesStore().items.some(item => item.text.includes(failure.message))).toBe(true)
    const rows = wrapper.findAll('[data-worktree-path]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(records.length)
    expect(wrapper.find(`[data-worktree-path="${linked.path}"]`).exists()).toBe(true)
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
  })

  it('loads each tab once and reissues listWorktrees only on a genuine reload', async () => {
    const { store } = await mountTabbedManager()
    const afterMount = commands.listWorktrees.mock.calls.length
    expect(afterMount).toBeGreaterThan(0)

    store.activateTab('tab-b')
    await flushPromises()
    const afterFirstVisit = commands.listWorktrees.mock.calls.length
    expect(afterFirstVisit).toBeGreaterThan(afterMount)

    store.activateTab('tab-a')
    await flushPromises()
    store.activateTab('tab-b')
    await flushPromises()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(afterFirstVisit)

    store.$patch({ loadGeneration: store.loadGeneration + 1 })
    await flushPromises()
    expect(commands.listWorktrees).toHaveBeenCalledTimes(afterFirstVisit + 1)
  })

  it('parks each tab worktree draft with its tab and submits only the active one', async () => {
    const { store, wrapper } = await mountTabbedManager()
    await setDraft(wrapper, DRAFT_A)
    expect(draftValues(wrapper)).toEqual(DRAFT_A)

    store.activateTab('tab-b')
    await flushPromises()
    expect(draftValues(wrapper)).toEqual(EMPTY_DRAFT)
    await setDraft(wrapper, DRAFT_B)

    store.activateTab('tab-a')
    await flushPromises()
    expect(draftValues(wrapper)).toEqual(DRAFT_A)

    await wrapper.get('form').trigger('submit')
    await flushPromises()
    expect(commands.addWorktree).toHaveBeenCalledTimes(1)
    expect(commands.addWorktree).toHaveBeenCalledWith(current.path, DRAFT_A.name, DRAFT_A.path, DRAFT_A.branch)
    expect(commands.addWorktree).not.toHaveBeenCalledWith(current.path, DRAFT_B.name, DRAFT_B.path, DRAFT_B.branch)
    expect(draftValues(wrapper)).toEqual(EMPTY_DRAFT)

    store.activateTab('tab-b')
    await flushPromises()
    expect(draftValues(wrapper)).toEqual(DRAFT_B)
  })

  it('keeps a typed worktree draft across a same-tab reload', async () => {
    const { store, wrapper } = await mountManager()
    await setDraft(wrapper, DRAFT_A)
    expect(draftValues(wrapper)).toEqual(DRAFT_A)

    const callsBeforeReload = commands.listWorktrees.mock.calls.length
    store.$patch({ loadGeneration: store.loadGeneration + 1 })
    await flushPromises()

    expect(commands.listWorktrees).toHaveBeenCalledTimes(callsBeforeReload + 1)
    expect(draftValues(wrapper)).toEqual(DRAFT_A)
  })

  it('renders missing-directory status as unavailable without a toast', async () => {
    commands.getWorktreeState.mockResolvedValue({ status: 'error', error: failure })
    const { wrapper } = await mountManager()
    const rows = wrapper.findAll('[data-worktree-path]')
    expect(rows.length).toBeGreaterThan(0)
    for (const row of rows) {
      expect(row.find('[role="alert"]').exists()).toBe(false)
      expect(row.get('[data-worktree-state="unavailable"]').text()).toBe(WORKTREE_UNAVAILABLE_REASON_COPY.missing)
      expect(row.find('[data-worktree-remove]').exists()).toBe(false)
    }
    expect(useMessagesStore().items).toHaveLength(0)
    expect(useToastStore().items).toHaveLength(0)
    expect(button(wrapper, WORKTREE_COPY.prune).attributes('disabled')).toBeUndefined()
  })

  it('derives the full worktree menu at runtime and enables every backed entry', async () => {
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, linked.path)
    const labels = entries.map((entry) => entry.text())
    expect(labels).toEqual([
      WORKTREE_COPY.open, WORKTREE_COPY.remove, menuLabels.lockWorktree, menuLabels.removeWorktreeAndBranch,
    ])
    for (const entry of entries) expect(entry.attributes('aria-disabled')).toBeUndefined()
    expect(wrapper.get('[role="menu"]').findAll('.sr-only')).toHaveLength(0)
  })

  it('locks an unlocked worktree through the engine', async () => {
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.lockWorktree).trigger('click')
    await flushPromises()
    expect(commands.setWorktreeLock).toHaveBeenCalledTimes(1)
    expect(commands.setWorktreeLock).toHaveBeenCalledWith('/repo', { worktreePath: linked.path, locked: true, reason: null })
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect((useMessagesStore().items.filter(item => item.severity === 'info').at(-1)?.text ?? '')).toContain(linked.path)
    expect(commands.listWorktrees).toHaveBeenCalledTimes(2)
  })

  it('labels the locked worktree with unlock and unlocks it', async () => {
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, locked.path)
    const labels = entries.map((entry) => entry.text())
    expect(labels).toContain(WORKTREE_COPY.unlock)
    expect(labels).not.toContain(menuLabels.lockWorktree)
    await menuEntry(entries, WORKTREE_COPY.unlock).trigger('click')
    await flushPromises()
    expect(commands.setWorktreeLock).toHaveBeenCalledTimes(1)
    expect(commands.setWorktreeLock).toHaveBeenCalledWith('/repo', { worktreePath: locked.path, locked: false, reason: null })
  })

  it('surfaces a lock refusal instead of a silent no-op', async () => {
    const { wrapper } = await mountManager()
    commands.setWorktreeLock.mockResolvedValue({ status: 'error', error: lockRefusal })
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.lockWorktree).trigger('click')
    await flushPromises()
    expect(useMessagesStore().items).toHaveLength(1)
    expect(useMessagesStore().items[0]?.count).toBe(1)
    expect(useMessagesStore().items[0]?.failure?.code).toBe(lockRefusal.code)
    expect(useBackgroundTasksStore().failures).toHaveLength(1)
    expect(wrapper.find('[data-ui="worktree-action.notice"]').exists()).toBe(false)
    expect(commands.listWorktrees).toHaveBeenCalledTimes(1)
  })

  it('never removes a worktree with its branch without a confirmed preview', async () => {
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    expect(commands.previewDestructiveOperation).toHaveBeenCalledTimes(1)
    expect(commands.previewDestructiveOperation).toHaveBeenCalledWith('/repo', {
      kind: 'removeWorktreeWithBranch', worktreePath: linked.path, branchName: linked.branchName,
    })
    expect(commands.removeWorktreeWithBranch).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="destructive-confirmation.description"]').text()).toContain(linked.path)
    await wrapper.get('[data-ui="destructive-confirmation.cancel"]').trigger('click')
    await flushPromises()
    expect(commands.removeWorktreeWithBranch).not.toHaveBeenCalled()
    expect(wrapper.find('[data-ui="destructive-confirmation.confirm"]').exists()).toBe(false)
  })

  it('removes the worktree and its branch once the previewed consequence is confirmed', async () => {
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect(commands.removeWorktreeWithBranch).toHaveBeenCalledTimes(1)
    expect(commands.removeWorktreeWithBranch).toHaveBeenCalledWith('/repo', { worktreePath: linked.path, branchName: linked.branchName })
    expect((useMessagesStore().items.filter(item => item.severity === 'info').at(-1)?.text ?? '')).toContain(linked.path)
    expect(wrapper.find('[data-ui="destructive-confirmation.confirm"]').exists()).toBe(false)
  })

  it('warns about cleanup recovery after removing a worktree with its branch', async () => {
    const recovery = {
      path: '/repo/stale journal', status: 'requiresAttention', errorCode: 'merge_cleanup_recovery',
      detail: 'Invalid journal', recoveryCommand: ['gv', '--repo', '/repo with space', 'worktree', 'prune'],
    }
    commands.removeWorktreeWithBranch.mockResolvedValueOnce({ status: 'ok', data: {
      worktree: linked, cleanupRecovery: [recovery], isCurrent: false, status,
    } })
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()

    const warnings = useMessagesStore().items.filter(item => item.severity === 'warning' && item.text.includes(recovery.path))
    expect(warnings).toHaveLength(1)
    expect(warnings[0]?.text).toContain("'gv' '--repo' '/repo with space' 'worktree' 'prune'")
    expect(wrapper.find('[data-ui="destructive-confirmation.confirm"]').exists()).toBe(false)
  })

  it('keeps published merge cleanup failures out of the removal confirmation error', async () => {
    const error = { code: 'merge_cleanup_recovery', message: 'Merge cleanup needs attention' }
    commands.removeWorktreeWithBranch.mockResolvedValueOnce({ status: 'error', error })
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()

    expect(wrapper.getComponent(GcDestructiveConfirmation).props('error')).toBeNull()
    expect(wrapper.find('[data-ui="destructive-confirmation.confirm"]').exists()).toBe(true)
    const messages = useMessagesStore().items.filter(item => item.text === error.message)
    expect(messages).toHaveLength(1)
    expect(messages[0]?.failure?.code).toBe(error.code)
  })

  it('keeps a confirmed removal result with its originating repository tab', async () => {
    const { wrapper, store } = await mountTabbedManager()
    const refresh = vi.spyOn(store, 'loadWorktrees').mockResolvedValue()
    let finishRemoval: ((result: { status: 'ok'; data: WorktreeState }) => void) | undefined
    commands.removeWorktreeWithBranch.mockReturnValueOnce(new Promise(resolve => { finishRemoval = resolve }))
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await nextTick()
    store.activateTab('tab-b')
    finishRemoval?.({ status: 'ok', data: { worktree: linked, cleanupRecovery: [], isCurrent: false, status } })
    await flushPromises()

    expect(refresh.mock.calls).toEqual([[], ['tab-a']])
    expect(wrapper.find('[data-ui="worktree-action.notice"]').exists()).toBe(false)
  })

  it('renders engine blockers and refuses to confirm through them', async () => {
    const { wrapper } = await mountManager()
    commands.previewDestructiveOperation.mockImplementation((_repo: string, operation: DestructiveOperation) =>
      Promise.resolve({ status: 'ok', data: { ...consequenceFor(operation), blockers: [{ kind: 'worktreeLocked' }], truncated: true } }))
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    const blockers = useMessagesStore().items.filter(item => item.text.includes('locked'))
    expect(blockers).toHaveLength(1)
    expect(blockers[0]?.count).toBe(1)
    const truncated = useMessagesStore().items.filter(item => item.text === DESTRUCTIVE_CONFIRMATION_COPY.truncated)
    expect(truncated).toHaveLength(1)
    expect(truncated[0]?.count).toBe(1)
    const confirm = wrapper.get('[data-ui="destructive-confirmation.confirm"]')
    expect(confirm.attributes('disabled')).toBeDefined()
    await confirm.trigger('click')
    await flushPromises()
    expect(commands.removeWorktreeWithBranch).not.toHaveBeenCalled()
  })

  it('reports a surviving branch as its own outcome rather than a plain failure', async () => {
    const { wrapper } = await mountManager()
    commands.removeWorktreeWithBranch.mockResolvedValue({ status: 'error', error: branchSurvivesFailure })
    commands.listWorktrees.mockResolvedValue({ status: 'ok', data: records.filter((record) => record.path !== linked.path) })
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    const partial = useMessagesStore().items.find(item => item.text === WORKTREE_COPY.branchSurvives(linked.path, linkedBranch))
    expect(useMessagesStore().items.filter(item => item.text === WORKTREE_COPY.branchSurvives(linked.path, linkedBranch))).toHaveLength(1)
    expect(partial?.count).toBe(1)
    expect(partial?.text).toContain(linked.path)
    expect(partial?.detail).toContain(branchSurvivesFailure.message)
    expect(wrapper.find('[data-ui="worktree-action.error"]').exists()).toBe(false)
    const rows = wrapper.findAll('[data-worktree-path]')
    expect(rows.length).toBeGreaterThan(0)
    expect(rows).toHaveLength(records.length - 1)
    expect(wrapper.find(`[data-worktree-path="${linked.path}"]`).exists()).toBe(false)
  })

  it('keeps a still-present worktree on the confirmation error path', async () => {
    const { wrapper } = await mountManager()
    commands.removeWorktreeWithBranch.mockResolvedValue({ status: 'error', error: failure })
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    await wrapper.get('[data-ui="destructive-confirmation.confirm"]').trigger('click')
    await flushPromises()
    expect((useMessagesStore().items.filter(item => item.severity === 'error').at(-1)?.text ?? '')).toContain(failure.message)
    expect(wrapper.find('[data-ui="worktree-action.partial"]').exists()).toBe(false)
    expect(wrapper.find(`[data-worktree-path="${linked.path}"]`).exists()).toBe(true)
  })

  it('disables removing the worktree with its branch when the worktree has no branch', async () => {
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, detached.path)
    const entry = menuEntry(entries, menuLabels.removeWorktreeAndBranch)
    expect(entry.attributes('aria-disabled')).toBe('true')
    expect(menuReasons(wrapper)).toContain(WORKTREE_COPY.noBranch)
    await entry.trigger('click')
    await flushPromises()
    expect(commands.previewDestructiveOperation).not.toHaveBeenCalled()
    expect(commands.removeWorktreeWithBranch).not.toHaveBeenCalled()
  })

  it('disables removing the worktree with its branch when the worktree is locked', async () => {
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, locked.path)
    const entry = menuEntry(entries, menuLabels.removeWorktreeAndBranch)
    expect(entry.attributes('aria-disabled')).toBe('true')
    expect(menuReasons(wrapper)).toContain(menuUnavailable.worktreeRemoval)
    expect(menuReasons(wrapper)).not.toContain(WORKTREE_COPY.noBranch)
    await entry.trigger('click')
    await flushPromises()
    expect(commands.previewDestructiveOperation).not.toHaveBeenCalled()
    expect(commands.removeWorktreeWithBranch).not.toHaveBeenCalled()
  })

  it('disables removing the worktree with its branch for the current worktree', async () => {
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, current.path)
    const entry = menuEntry(entries, menuLabels.removeWorktreeAndBranch)
    expect(entry.attributes('aria-disabled')).toBe('true')
    expect(menuReasons(wrapper)).toContain(menuUnavailable.worktreeRemoval)
    expect(menuReasons(wrapper)).not.toContain(WORKTREE_COPY.noBranch)
    await entry.trigger('click')
    await flushPromises()
    expect(commands.previewDestructiveOperation).not.toHaveBeenCalled()
    expect(commands.removeWorktreeWithBranch).not.toHaveBeenCalled()
  })

  it('disables every worktree menu entry while a destructive confirmation is open', async () => {
    const { wrapper } = await mountManager()
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.removeWorktreeAndBranch).trigger('click')
    await flushPromises()
    const reopened = await openRowMenu(wrapper, linked.path)
    expect(reopened).toHaveLength(entries.length)
    for (const entry of reopened) expect(entry.attributes('aria-disabled')).toBe('true')
    expect(menuReasons(wrapper)).toContain(menuUnavailable.worktreeBusy)
    expect(commands.setWorktreeLock).not.toHaveBeenCalled()
  })

  it('renders no agent lease badge when no worktree is leased', async () => {
    const { wrapper } = await mountManager()
    expect(commands.listAgentWorktreeLeases).toHaveBeenCalledTimes(1)
    expect(wrapper.findAll('[data-ui="worktree-lease-badge"]')).toHaveLength(0)
  })

  it('renders the agent lease badge with owner, task and a live countdown', async () => {
    vi.useFakeTimers()
    vi.setSystemTime(new Date('2026-09-10T00:00:00.000Z'))
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [AGENT_LEASE] })
    const { wrapper } = await mountManager()
    const row = wrapper.get(`[data-worktree-path="${linked.path}"]`)
    expect(row.attributes('data-worktree-leased')).toBe('true')
    const badge = row.get('[data-ui="worktree-lease-badge"]')
    expect(badge.text()).toContain(AGENT_LEASE_COPY.statusTag('active'))
    expect(badge.get('[data-ui="worktree-lease-owner"]').text()).toBe(AGENT_LEASE_COPY.owner(AGENT_LEASE.owner))
    expect(badge.get('[data-ui="worktree-lease-task"]').text()).toBe(AGENT_LEASE_COPY.task(AGENT_LEASE.taskId))
    expect(badge.get('[data-ui="worktree-lease-remaining"]').text()).toBe(AGENT_LEASE_COPY.remaining('2m 05s'))
    vi.useRealTimers()
  })

  it('disables destructive worktree actions with an explanatory tooltip while leased', async () => {
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [AGENT_LEASE] })
    const { wrapper } = await mountManager()
    const row = wrapper.get(`[data-worktree-path="${linked.path}"]`)
    const remove = row.get('[data-worktree-remove]')
    expect(remove.attributes('disabled')).toBeDefined()
    const entries = await openRowMenu(wrapper, linked.path)
    const removeEntry = menuEntry(entries, WORKTREE_COPY.remove)
    expect(removeEntry.attributes('aria-disabled')).toBe('true')
    expect(menuReasons(wrapper)).toContain(AGENT_LEASE_COPY.mutationBlocked)
    await removeEntry.trigger('click')
    await flushPromises()
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it('disables remove and lock while lease status could not be confirmed', async () => {
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'error', error: failure })
    const { wrapper } = await mountManager()
    const row = wrapper.get(`[data-worktree-path="${linked.path}"]`)
    const remove = row.get('[data-worktree-remove]')
    expect(remove.attributes('disabled')).toBeDefined()
    const entries = await openRowMenu(wrapper, linked.path)
    expect(menuReasons(wrapper)).toContain(AGENT_LEASE_COPY.leaseStatusUnknown)
    expect(menuEntry(entries, WORKTREE_COPY.remove).attributes('aria-disabled')).toBe('true')
    expect(menuEntry(entries, menuLabels.lockWorktree).attributes('aria-disabled')).toBe('true')
    await menuEntry(entries, WORKTREE_COPY.remove).trigger('click')
    await flushPromises()
    expect(commands.removeWorktree).not.toHaveBeenCalled()
  })

  it('keeps a worktree-occupied-by-agent refusal waiting in Background jobs until the lease clears', async () => {
    const leaseWaitResponses = TRANSIENT_READ_RETRY.attempts * 4
    for (let index = 0; index < leaseWaitResponses; index += 1) {
      commands.setWorktreeLock.mockResolvedValueOnce({ status: 'error', error: occupiedRefusal })
    }
    commands.setWorktreeLock.mockResolvedValueOnce({ status: 'ok', data: {
      worktree: locked, cleanupRecovery: [], isCurrent: false, status,
    } })
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const { wrapper, pinia } = await mountManager()
    const messages = useMessagesStore(pinia)
    const tasks = useBackgroundTasksStore(pinia)
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.lockWorktree).trigger('click')
    await flushPromises()
    expect(commands.setWorktreeLock).toHaveBeenCalledTimes(1)
    for (let attempt = 1; attempt <= leaseWaitResponses; attempt += 1) {
      expect(tasks.tasks.filter(task => task.subject === WORKTREE_COPY.heading && task.outcome === null)).toHaveLength(1)
      await vi.advanceTimersByTimeAsync(transientRetryDelayMs(attempt))
      expect(commands.setWorktreeLock).toHaveBeenCalledTimes(attempt + 1)
      expect(tasks.failures).toHaveLength(0)
      expect(messages.items.filter(item => item.severity === 'error')).toHaveLength(0)
    }
    await flushPromises()
    expect(commands.setWorktreeLock).toHaveBeenCalledTimes(leaseWaitResponses + 1)
    expect(tasks.tasks.filter(task => task.subject === WORKTREE_COPY.heading && task.outcome === null)).toHaveLength(0)
    expect(tasks.failures).toHaveLength(0)
    expect(messages.items.filter(item => item.text === occupiedRefusal.message)).toHaveLength(0)
  })

  it('stops a worktree lease wait when its Background job is cancelled', async () => {
    commands.setWorktreeLock.mockResolvedValue({ status: 'error', error: occupiedRefusal })
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout'] })
    const { wrapper, pinia } = await mountManager()
    const messages = useMessagesStore(pinia)
    const tasks = useBackgroundTasksStore(pinia)
    const entries = await openRowMenu(wrapper, linked.path)
    await menuEntry(entries, menuLabels.lockWorktree).trigger('click')
    await flushPromises()
    const waiting = tasks.tasks.filter(task => task.subject === WORKTREE_COPY.heading && task.outcome === null)
    expect(waiting).toHaveLength(1)
    tasks.cancel(waiting[0]!.id)
    await vi.advanceTimersByTimeAsync(transientRetryDelayMs(1))
    await flushPromises()
    expect(commands.setWorktreeLock).toHaveBeenCalledTimes(1)
    expect(tasks.tasks.filter(task => task.subject === WORKTREE_COPY.heading && task.outcome === 'cancelled')).toHaveLength(1)
    expect(tasks.failures).toHaveLength(0)
    expect(messages.items.filter(item => item.text === occupiedRefusal.message)).toHaveLength(0)
  })

  it('sends the exact lease id when stopping an agent, honestly labeled and confirm-gated', async () => {
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [AGENT_LEASE] })
    const { wrapper, store } = await mountManager()
    const breakButton = wrapper.get('[data-worktree-break-lease]')
    expect(breakButton.text()).toBe(AGENT_LEASE_COPY.breakLease)
    expect(breakButton.text()).not.toContain('Take control')
    expect(breakButton.text()).not.toContain('Break lease & take control')
    await breakButton.trigger('click')
    await flushPromises()
    expect(commands.breakAgentWorktreeLease).not.toHaveBeenCalled()
    const dialog = wrapper.get('[role="alertdialog"]')
    expect(dialog.text()).toContain(AGENT_LEASE_COPY.confirmBreakLeaseBody)
    expect(dialog.text()).toContain(AGENT_LEASE.owner)
    expect(dialog.text()).toContain(AGENT_LEASE.taskId)
    const confirm = button(wrapper, WORKTREE_COPY.confirm)
    expect(document.activeElement).not.toBe(confirm.element)
    document.activeElement?.dispatchEvent(new KeyboardEvent('keydown', { key: 'Escape', bubbles: true }))
    await flushPromises()
    expect(wrapper.find('[role="alertdialog"]').exists()).toBe(false)
    expect(commands.breakAgentWorktreeLease).not.toHaveBeenCalled()

    await wrapper.get('[data-worktree-break-lease]').trigger('click')
    await flushPromises()
    await button(wrapper, WORKTREE_COPY.confirm).trigger('click')
    await flushPromises()
    expect(commands.breakAgentWorktreeLease).toHaveBeenCalledTimes(1)
    expect(commands.breakAgentWorktreeLease).toHaveBeenCalledWith('/repo', AGENT_LEASE.leaseId)
    expect(store.worktreeConfirmation).toBeNull()
  })

  it.each([
    ['active', 'Agent active', true],
    ['draining', 'Agent draining (reserved)', true],
    ['broken', 'Agent broken (reserved)', false],
    ['expired', 'Agent expired (reserved)', false],
    ['ownerClosed', 'Owner closed (reserved)', false],
  ] as const)('retains %s lease reservation with finite status label and blocks mutations', async (status, label, stoppable) => {
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [{ ...AGENT_LEASE, status }] })
    const { wrapper } = await mountManager()
    const row = wrapper.get(`[data-worktree-path="${linked.path}"]`)
    expect(row.attributes('data-worktree-leased')).toBe('true')
    const badge = row.get('[data-ui="worktree-lease-badge"]')
    expect(badge.text()).toContain(label)
    if (status !== 'active') {
      expect(badge.text()).toContain('(reserved)')
      expect(badge.text()).not.toContain('Agent active')
    }
    expect(badge.get('[data-ui="worktree-lease-owner"]').text()).toBe(AGENT_LEASE_COPY.owner(AGENT_LEASE.owner))
    expect(badge.get('[data-ui="worktree-lease-task"]').text()).toBe(AGENT_LEASE_COPY.task(AGENT_LEASE.taskId))
    expect(row.get('[data-worktree-remove]').attributes('disabled')).toBeDefined()
    await openRowMenu(wrapper, linked.path)
    expect(menuReasons(wrapper)).toContain(AGENT_LEASE_COPY.mutationBlocked)

    const breakButton = row.get('[data-worktree-break-lease]')
    if (stoppable) expect(breakButton.attributes('disabled')).toBeUndefined()
    else expect(breakButton.attributes('disabled')).toBeDefined()
  })

  it('transitions active to broken to authoritative absence without premature control release', async () => {
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [{ ...AGENT_LEASE, status: 'active' }] })
    const { wrapper, store } = await mountManager()
    const row = wrapper.get(`[data-worktree-path="${linked.path}"]`)
    expect(row.get('[data-ui="worktree-lease-badge"]').text()).toContain('Agent active')
    expect(row.get('[data-worktree-break-lease]').attributes('disabled')).toBeUndefined()
    expect(row.get('[data-worktree-remove]').attributes('disabled')).toBeDefined()

    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [{ ...AGENT_LEASE, status: 'broken' }] })
    await store.loadAgentWorktreeLeases()
    await flushPromises()
    expect(row.get('[data-ui="worktree-lease-badge"]').text()).toContain('Agent broken (reserved)')
    expect(row.get('[data-ui="worktree-lease-badge"]').text()).not.toContain('Agent active')
    expect(row.get('[data-worktree-break-lease]').attributes('disabled')).toBeDefined()
    expect(row.get('[data-worktree-remove]').attributes('disabled')).toBeDefined()

    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [] })
    await store.loadAgentWorktreeLeases()
    await flushPromises()
    expect(row.find('[data-ui="worktree-lease-badge"]').exists()).toBe(false)
    expect(row.get('[data-worktree-remove]').attributes('disabled')).toBeUndefined()
  })

  it('does not release UI controls when lease remaining countdown reaches zero', async () => {
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [{ ...AGENT_LEASE, remainingMs: 0, status: 'active' }] })
    const { wrapper } = await mountManager()
    const row = wrapper.get(`[data-worktree-path="${linked.path}"]`)
    expect(row.get('[data-ui="worktree-lease-remaining"]').text()).toBe(AGENT_LEASE_COPY.remaining('0m 00s'))
    expect(row.attributes('data-worktree-leased')).toBe('true')
    expect(row.get('[data-worktree-remove]').attributes('disabled')).toBeDefined()
    await openRowMenu(wrapper, linked.path)
    expect(menuReasons(wrapper)).toContain(AGENT_LEASE_COPY.mutationBlocked)
  })
})


it('keeps remote task fields disabled for every retained state and releases only on authoritative absence', async () => {
  const endpoint = 'remote://session-123456789/grant-12345678901'
  const { wrapper, store, pinia } = await mountManager()
  const connections = useRemoteConnectionsStore(pinia)
  connections.connections[endpoint] = {
    endpoint, host: 'worker-host', user: null, port: 22, path: current.path, label: 'Worker QA',
    sessionId: 'session-123456789', incarnation: 'incarnation-123456', daemonVersion: '0.9.3', resourceBundleStatus: 'available',
    stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
  }
  const workers = useRemoteWorkersStore(pinia)
  vi.spyOn(workers, 'loadProfiles').mockResolvedValue(undefined)
  workers.profiles[endpoint] = { sessionId: 'session-123456789', incarnation: 'incarnation-123456', loading: false, error: null, profiles: [{ profileId: 'worker', label: 'Worker' }] }
  store.repoPath = endpoint
  await flushPromises()
  const row = wrapper.get(`[data-worktree-path="${current.path}"]`)
  expect(row.findAll('textarea')).toHaveLength(1)
  expect(row.get('textarea').attributes('disabled')).toBeUndefined()
  for (const leaseStatus of ['active', 'broken', 'expired', 'ownerClosed', 'draining'] as const) {
    commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [{ ...AGENT_LEASE, worktreePath: current.path, remainingMs: 0, status: leaseStatus }] })
    await store.loadAgentWorktreeLeases()
    await flushPromises()
    expect(store.agentWorktreeLeases).toHaveLength(1)
    expect(row.get('[data-ui="worktree-lease-badge"]').attributes('data-lease-status')).toBe(leaseStatus)
    expect(row.get('textarea').attributes('disabled')).toBeDefined()
    expect(row.get('select').attributes('disabled')).toBeDefined()
  }
  commands.listAgentWorktreeLeases.mockResolvedValue({ status: 'ok', data: [] })
  await store.loadAgentWorktreeLeases()
  await flushPromises()
  expect(store.agentWorktreeLeases).toHaveLength(0)
  expect(row.find('[data-ui="worktree-lease-badge"]').exists()).toBe(false)
  expect(row.get('textarea').attributes('disabled')).toBeUndefined()
  expect(row.get('select').attributes('disabled')).toBeUndefined()
})
