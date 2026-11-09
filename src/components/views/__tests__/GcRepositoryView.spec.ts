import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { graphData } from '@/tests/support/graphData'
import App from '@/App.vue'
import { TOAST_COPY, useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { currentRecentRepositoriesProfile } from '@/constants/shell'
import { installLazyFileResponses, summaries } from '@/stores/__tests__/lazyDiffFixtures'
import { enableAutoUnmount, flushPromises, mount } from '@vue/test-utils'
import { createPinia, setActivePinia } from 'pinia'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { defineComponent, nextTick } from 'vue'

import { childCommit, makeBranch, rootCommit } from '@/components/molecules/__tests__/repositoryFixtures'
import { diffFile } from '@/components/molecules/__tests__/diffFixtures'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import GcCommitDiffPreview from '@/components/organisms/GcCommitDiffPreview.vue'
import GcFileInspection from '@/components/organisms/GcFileInspection.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcIndexedCommitGraph from '@/components/organisms/GcIndexedCommitGraph.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcSubmoduleInspector from '@/components/organisms/GcSubmoduleInspector.vue'
import GcWorkingChangesLists from '@/components/organisms/GcWorkingChangesLists.vue'
import GcRepositoryView from '@/components/views/GcRepositoryView.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcFilePath from '@/components/molecules/GcFilePath.vue'
import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { resetProviderAccountsBootstrap } from '@/composables/useProviderAccountsBootstrap'
import { useRepositoryAutoRefresh } from '@/composables/useRepositoryAutoRefresh'
import GcResizeHandle from '@/components/atoms/GcResizeHandle.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import { available as submoduleCheckout, entry as submoduleEntry, listing as submoduleListing, inspection as submoduleInspection, subtreeListing } from '@/composables/__tests__/submoduleFixtures'
import { SUBMODULE_COPY, SUBMODULE_DIRTY_UNKNOWN_LABELS, SUBMODULE_ISSUE_LABELS, SUBMODULE_MESSAGE_IDENTITY, SUBMODULE_REFUSAL_LABELS } from '@/constants/submodules'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useWorkspaceStore } from '@/stores/workspace'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import { useShellStore } from '@/stores/shell'
import { useStashStore } from '@/stores/stash'
import { useGlobalSearch } from '@/composables/useGlobalSearch'
import { useRecentRepositories } from '@/stores/recentRepositories'
import { DIFF_COPY } from '@/constants/diff'
import { DEPENDENCY_INSIGHTS_SCHEMA_VERSION } from '@/constants/dependencyInsights'
import { workingListScope } from '@/composables/useDiffTarget'
import { FILE_INSPECTION_COPY } from '@/constants/fileInspection'
import { BRANCH_INTEGRATION_COPY } from '@/constants/branchIntegration'
import { REPO_LAYOUT, WORKBENCH_COPY } from '@/constants/repositoryWorkbench'
import { REFRESH_COPY, REPOSITORY_UNAVAILABLE_REASON_COPY } from '@/constants/repositoryRefresh'
import { BACKGROUND_TASK_COPY } from '@/constants/backgroundTasks'
import { REPOSITORY_COPY, REPOSITORY_UNAVAILABLE_COPY } from '@/constants/copy'
import { REMOTE_CONNECT_COPY } from '@/constants/remoteConnect'
import { IPC_CONTRACT_COPY } from '@/constants/ipcContract'
import { REPOSITORY_SURFACES, type RepositorySurface } from '@/constants/repositoryView'
import { REPOSITORY_COMMAND_COPY } from '@/constants/repositoryCommands'
import { VIEW_STATE_COPY } from '@/constants/worktreeViewPersistence'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { captureHistoryScrollAnchor, historyScrollTop, registerHistoryScrollSurface } from '@/composables/historyScrollAnchor'
import * as worktreeLoadCache from '@/utils/worktreeLoadCache'
import type { DependencyAnalysisScope, DiffFile, DiffTarget, WorktreeViewState } from '@/types/generated/bindings'
import { REMOTE_STAGING_JOB_FIXTURE } from '@/tests/fixtures/remoteStagingJob'
const tokensCss = readFileSync(resolve(process.cwd(), 'src/styles/tokens.css'), 'utf8')

const commands = vi.hoisted(() => ({
  cherryPickInProgress: vi.fn(),
  getGuiBusPrincipal: vi.fn().mockResolvedValue({ status: 'ok', data: 'gui-human' }),
  getCommitGraph: vi.fn(), getCommitGraphPage: vi.fn(), getCommitGraphRefsPage: vi.fn(),
  listBranches: vi.fn(), getRepositoryStatus: vi.fn(), getRepositoryChangeToken: vi.fn(),
  stackRevision: vi.fn(), listStacksForRepository: vi.fn(), getWorktreeOverlaps: vi.fn(),
  getCommitIndexStatus: vi.fn(), getCommitIdentity: vi.fn(), canonicalizeRepositoryPath: vi.fn(),
  resolveRepositoryProviderLink: vi.fn(),
  listBranchIntegrationSessions: vi.fn(),
  openRepository: vi.fn(),
  registerWindow: vi.fn(), connect: vi.fn(),
  loadRecentRepositories: vi.fn(), replaceRecentRepositories: vi.fn(), listRepositoryGrants: vi.fn(),
  listDiffFiles: vi.fn(), getDiffFile: vi.fn(), listWorktrees: vi.fn(), getWorktreeState: vi.fn(), getWorktreeStates: vi.fn(),
  getFileHistory: vi.fn(),
  getWorktreeViewState: vi.fn(), patchWorktreeViewState: vi.fn(),
  listSubmodules: vi.fn(), inspectSubmodule: vi.fn(), cancelJob: vi.fn(), listSubtrees: vi.fn(), syncSubmoduleUrl: vi.fn(),
  getAppSettings: vi.fn(), saveAppSettings: vi.fn(), getWorkspaceSession: vi.fn(), saveWorkspaceSession: vi.fn(),
  getStoreIdentity: vi.fn(), getApplicationIdentity: vi.fn(), listProviderAccounts: vi.fn(),
  getMessageInsights: vi.fn(), getRepositoryCoupling: vi.fn(),
  analyzeDependencies: vi.fn(),
  listIssueTrackerConnections: vi.fn(), getIssueTrackerBindings: vi.fn(),
  listRemotes: vi.fn(), listStashes: vi.fn(), issueJobSequence: vi.fn(), getJobProgress: vi.fn(),
}))
vi.mock('@/types/generated/bindings', () => ({ commands, PR_INBOX_CONSTANTS: { changedEvent: 'pr-inbox-changed', listLimit: 1000 }, ISSUE_TRACKER_CONSTANTS: { maxPrefixes: 16 } }))

const watchInvalidations = vi.hoisted(() => new Map<string, () => void>())
vi.mock('@/composables/useRepositoryWatch', () => ({
  useRepositoryWatch: (tabId: string, _path: unknown, _revision: unknown, onInvalidation: () => void) => {
    watchInvalidations.set(tabId, onInvalidation)
    return { rebuild: vi.fn().mockResolvedValue(undefined), stop: vi.fn() }
  },
}))

const { useRepositoryStore } = await import('@/stores/repository')
const REMOTE_ENDPOINT = 'remote://17-session_a_1234567-incarnation_12345/grant_12345678901'
const repositorySurfaceCases = REPOSITORY_SURFACES.flatMap(({ id }): { surface: RepositorySurface; tab: 'history' | 'changes' | 'panel' }[] => id === 'graph'
  ? [{ surface: id, tab: 'history' as const }, { surface: id, tab: 'changes' as const }]
  : [{ surface: id, tab: 'panel' as const }])

afterEach(async () => { await flushPromises() })
enableAutoUnmount(afterEach)

let jobSequence = 0
beforeEach(() => {
  vi.resetAllMocks()
  commands.cherryPickInProgress.mockResolvedValue({ status: 'ok', data: false })
  watchInvalidations.clear()
  jobSequence = 0
  resetProviderAccountsBootstrap()
  commands.listBranchIntegrationSessions.mockResolvedValue({ status: 'ok', data: [] })
  commands.canonicalizeRepositoryPath.mockImplementation(async (path: string) => ({ status: 'ok', data: path }))
  commands.loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [] })
  commands.replaceRecentRepositories.mockResolvedValue({ status: 'ok', data: null })
  commands.listRepositoryGrants.mockResolvedValue({ status: 'ok', data: { grants: [], unreadableCount: 0 } })
  installLazyFileResponses(commands.listDiffFiles, commands.getDiffFile)
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
  commands.getCommitIdentity.mockResolvedValue({ status: 'ok', data: null })
  commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
    snapshot: 'indexed-repository', refs: [], indexedCount: 0, totalCount: 0, isComplete: true,
  } })
  localStorage.clear()
  commands.getWorktreeViewState.mockResolvedValue({ status: 'ok', data: { state: null, recovery: null } })
  commands.getRepositoryChangeToken.mockResolvedValue({ status: 'ok', data: childCommit.sha })
  commands.patchWorktreeViewState.mockResolvedValue({ status: 'ok', data: null })
  commands.listSubmodules.mockResolvedValue({ status: 'ok', data: submoduleListing() })
  commands.inspectSubmodule.mockResolvedValue({ status: 'ok', data: submoduleInspection() })
  commands.cancelJob.mockResolvedValue({ status: 'ok', data: { state: 'cancelled' } })
  commands.listSubtrees.mockResolvedValue({ status: 'ok', data: subtreeListing({ entries: [] }) })
  commands.getAppSettings.mockResolvedValue({ status: 'ok', data: { general: { restoreSessionOnLaunch: false }, appearance: { density: 'comfortable', theme: 'system', accent: 'violet', fontSizePx: 13, contentWidth: 'fluid' }, performance: { graphPageSize: 5000, graphNodeLimit: 200000, refreshIntervalMs: 15000, reconciliationIntervalMs: 60000 }, keyboard: { bindings: {} } } })
  commands.saveAppSettings.mockResolvedValue({ status: 'ok', data: null })
  commands.getWorkspaceSession.mockResolvedValue({ status: 'ok', data: null })
  commands.saveWorkspaceSession.mockResolvedValue({ status: 'ok', data: null })
  commands.getStoreIdentity.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'unavailable' } })
  commands.getApplicationIdentity.mockResolvedValue({ status: 'error', error: { code: 'store', message: 'unavailable' } })
  commands.listProviderAccounts.mockResolvedValue({ status: 'ok', data: { accounts: [], unavailable: [] } })
  commands.listIssueTrackerConnections.mockResolvedValue({ status: 'ok', data: [] })
  commands.getIssueTrackerBindings.mockResolvedValue({ status: 'ok', data: { bindings: [], lookupFailures: [] } })
  commands.listRemotes.mockResolvedValue({ status: 'ok', data: [] })
  commands.issueJobSequence.mockImplementation(async () => ({ status: 'ok', data: ++jobSequence }))
  commands.getJobProgress.mockImplementation(async job => ({ status: 'ok', data: {
    job, phase: { kind: 'running' }, completedUnits: 0, totalUnits: null,
  } }))
  commands.getMessageInsights.mockResolvedValue({ status: 'ok', data: {
    availability: 'noHistory', unavailableReason: null, historyComplete: true, sampledCommits: 0, conventionalPercent: 0,
    conventional: false, scopes: [], ticketKeys: [], ticketPosition: null, subjectLengths: [],
    subjectLimit: null, suggestedType: null, suggestedScope: null, warnings: [],
  } })
  commands.getRepositoryCoupling.mockResolvedValue({ status: 'ok', data: {
    status: 'ready', windowCommits: 0, eligibleCommits: 0, observedPaths: [], unobservedPaths: [], relations: [], missing: [],
  } })
  commands.listStashes.mockResolvedValue({ status: 'ok', data: { entries: [] } })
})

function mountView(attach = false) {
  const pinia = createPinia()
  setActivePinia(pinia)
  const store = useRepositoryStore(pinia)
  store.$patch({ repoPath: '/repo', loadState: 'ready' })
  const wrapper = mount(GcRepositoryView, {
    attachTo: attach ? document.body : undefined,
    global: { plugins: [pinia], stubs: { GcCommitGraphList: true } },
  })
  return { store, wrapper, pinia }
}

function readyRepositoryReads(): void {
  commands.getCommitGraph.mockResolvedValue({ status: 'ok', data: graphData([childCommit]) })
  commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
  commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: {
    head: 'main', headSha: childCommit.sha, detached: false, entries: [],
  } })
  commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [] })
}

function viewNotices(toasts: ReturnType<typeof useToastStore>) {
  return toasts.items.filter(toast => toast.key.startsWith('workspace-view:') && toast.key.endsWith(':notice'))
}

it('publishes a recovered integration worktree open failure once without inline error text', async () => {
  const request = {
    sourceRef: 'refs/heads/feature', targetRef: 'refs/heads/main',
    expectedSourceOid: childCommit.sha, expectedTargetOid: rootCommit.sha, operation: 'rebase' as const,
  }
  const path = '/recovered-integration'
  commands.listBranchIntegrationSessions.mockResolvedValueOnce({ status: 'ok', data: [
    { request, worktreePath: path, sourceWorktreePath: null, pause: null },
  ] })
  commands.getWorktreeState.mockResolvedValueOnce({
    status: 'error', error: { code: 'worktree', message: 'Recovered worktree unavailable' },
  })
  const tree = { path, branchName: 'feature', headOid: childCommit.sha,
    locked: false, lockReason: null, prunable: false }
  const { store, wrapper, pinia } = mountView()
  store.$patch({ worktreeRows: [{ worktree: tree, state: null, error: null }] })
  await flushPromises()

  await wrapper.get('[data-integration-recovered]').trigger('click')
  await flushPromises()

  const entries = useMessagesStore(pinia).items.filter(item => item.text === 'Recovered worktree unavailable')
  expect(entries).toHaveLength(1)
  expect(entries[0]?.count).toBe(1)
  expect(wrapper.text()).not.toContain('Recovered worktree unavailable')
  expect(wrapper.find('[role="alert"]').exists()).toBe(false)
})

it('publishes one store failure when removing an unavailable repository cannot persist', async () => {
  readyRepositoryReads()
  const { wrapper, pinia } = mountView()
  await flushPromises()
  const recent = useRecentRepositories(pinia)
  const messages = useMessagesStore(pinia)
  recent.recordRepository('/repo', 1)
  await recent.flush()
  expect(recent.repositories.length).toBeGreaterThan(0)
  const entry = recent.repositories.find(candidate => candidate.path === '/repo')
  if (entry === undefined) throw new Error('Recent repository fixture missing')
  entry.availability = 'missing'
  await nextTick()
  await flushPromises()
  messages.clear()
  commands.replaceRecentRepositories.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Storage blocked' } })

  await wrapper.get('[data-ui="repo.remove-unavailable"]').trigger('click')
  await flushPromises()

  expect(commands.replaceRecentRepositories.mock.calls.length).toBeGreaterThan(0)
  expect(recent.repositories.map(candidate => candidate.path)).toContain('/repo')
  expect(messages.items.length).toBeGreaterThan(0)
  const persistKey = JSON.stringify(['recent-repository', currentRecentRepositoriesProfile(), 'persist'])
  expect(messages.items.filter(item => item.key === persistKey)).toMatchObject([
    { key: persistKey, text: 'Storage blocked', count: 1 },
  ])
})

it('starts history with a compact search and a resizable persisted-width inspector', () => {
  const { wrapper } = mountView()
  const search = wrapper.get<HTMLInputElement>('.repo-viewbar input[type="search"]')
  expect(search.attributes('placeholder')).toBe(WORKBENCH_COPY.search)
  expect(search.classes()).toContain('gc-search-input__control')
  expect(wrapper.get('.repo-inspector').attributes('style')).toContain(`width: ${REPO_LAYOUT.inspector}px`)
  expect(wrapper.get('.repo-inspector').getComponent(GcSectionHeader).props('variant')).toBe('panel')
  const inspectorResize = wrapper.findAllComponents(GcResizeHandle).find(handle => handle.props('label') === WORKBENCH_COPY.resizeInspector)
  expect(inspectorResize).toBeDefined()
  expect(inspectorResize!.props('min')).toBe(REPO_LAYOUT.minInspector)
  expect(inspectorResize!.props('max')).toBe(REPO_LAYOUT.maxInspector)
})

function mountAppWithRepository(origin: 'pullRequests' | 'settings', unavailable = false) {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.$patch({ repoPath: '/repo', loadState: 'ready', branches: [{ ...makeBranch('main', rootCommit.sha), isHead: true }],
    status: { head: 'main', headSha: rootCommit.sha, detached: false, entries: [] },
    error: unavailable ? { code: 'repository_path_unavailable', message: 'Path missing' } : null })
  const shell = useShellStore(pinia)
  if (origin === 'settings') shell.openSettings()
  const wrapper = mount(App, { attachTo: document.body, global: { plugins: [pinia], stubs: {
    teleport: true, GcCommitGraphList: true, GcSettingsView: true,
    GcPullRequestsView: true, GcReviewWorkspaceView: true, GcAgentsView: true,
    GcHistoryPurgeWizard: true, GcToastHost: true, GcKeyboardShortcutsModal: true,
    GcIssueHoverWorkspace: { template: '<div><slot /></div>' }, GcNavigationRail: true, GcStatusBar: true,
    GcWorkspaceTabs: true, GcNavigationHistory: true, GcCloneModal: true,
    GcRemoteConnectDialog: true, GcWindowControls: true,
  } } })
  return { wrapper, shell }
}

describe('App repository palette transition', () => {

})

describe('GcRepositoryView', () => {
  it('covers every repository surface and graph tab', () => {
    expect(REPOSITORY_SURFACES.length).toBe(9)
    expect(repositorySurfaceCases.length).toBe(10)
    expect(new Set(repositorySurfaceCases.map(({ surface }) => surface)).size).toBe(REPOSITORY_SURFACES.length)
  })

  // see NGG-1964
  it.each(repositorySurfaceCases)('hides $surface $tab when bindings are out of date', async ({ surface, tab }) => {
    if (tab === 'history') commands.getCommitIndexStatus.mockReturnValue(new Promise(() => {}))
    else commands.getCommitIndexStatus.mockResolvedValue({ status: 'ok', data: {
      snapshot: 'indexed-repository', refs: [], indexedCount: 0, totalCount: 0, isComplete: true,
    } })
    const { store, wrapper, pinia } = mountView()
    useShellStore(pinia).navigate({ view: 'repository', surface })
    store.$patch({ repoPath: '/repo', loadState: 'ready' })
    await nextTick()
    if (tab === 'changes') await wrapper.get('[data-ui="repo.changes"]').trigger('click')
    expect(wrapper.find('[data-ui="repo.workspace"]').exists()).toBe(true)
    if (tab === 'history') {
      expect(wrapper.findComponent(GcIndexedCommitGraph).exists()).toBe(true)
      store.commitIndexError = { code: 'ipc', message: IPC_CONTRACT_COPY.recovery }
      await nextTick()
      expect(useMessagesStore(pinia).items.some(message => message.key === 'history-index:/repo')).toBe(true)
    }

    store.ipcContractState = 'bindings-out-of-date'
    await nextTick()

    expect(wrapper.find('[data-ui="repo.bindings-out-of-date"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.workspace"]').exists()).toBe(false)
    expect(wrapper.findComponent(GcIndexedCommitGraph).exists()).toBe(false)
    expect(useMessagesStore(pinia).items.some(message => message.key === 'history-index:/repo'))
      .toBe(tab === 'history')

    store.$patch({ loadState: 'error', error: { code: 'ipc', message: IPC_CONTRACT_COPY.recovery } })
    await nextTick()
    expect(wrapper.find('[data-ui="repo.bindings-out-of-date"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.workspace"]').exists()).toBe(false)
  })

  it('shows remote session recovery as unavailable without an error banner', async () => {
    const remoteEndpoint = 'remote://17-session_a_1234567-incarnation_12345/grant_12345678901'
    const { store, wrapper, pinia } = mountView()
    store.$patch({ repoPath: remoteEndpoint, loadState: 'ready' })
    await flushPromises()

    expect(commands.listBranchIntegrationSessions).not.toHaveBeenCalledWith(remoteEndpoint)
    expect(wrapper.find('[data-integration-recovery-unavailable]').exists()).toBe(false)
    expect(useMessagesStore(pinia).items.some(item => item.text === BRANCH_INTEGRATION_COPY.recoveryRemoteUnavailable)).toBe(true)
    expect(wrapper.text()).not.toContain(BRANCH_INTEGRATION_COPY.recoveryFailed)
  })

  it('shows an unavailable integration worktree beside a resumable session', async () => {
    const request = {
      sourceRef: 'refs/heads/topic', targetRef: 'refs/heads/main',
      expectedSourceOid: 'a'.repeat(40), expectedTargetOid: 'b'.repeat(40), operation: 'merge',
    }
    commands.listBranchIntegrationSessions.mockResolvedValueOnce({ status: 'ok', data: [
      { request, worktreePath: '/missing', sourceWorktreePath: null, pause: null, unavailableReason: 'missing' },
      { request, worktreePath: '/repo', sourceWorktreePath: null, pause: null },
    ] })
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', loadState: 'ready' })
    await flushPromises()

    const entries = wrapper.findAll('[data-integration-recovered]')
    expect(entries).toHaveLength(2)
    expect(entries[0]?.attributes('disabled')).toBeDefined()
    expect(entries[0]?.text()).toBe(BRANCH_INTEGRATION_COPY.recoveryWorktreeUnavailable(request.sourceRef, request.targetRef))
    expect(entries[1]?.attributes('disabled')).toBeUndefined()
    expect(entries[1]?.text()).toBe(BRANCH_INTEGRATION_COPY.resumeSession(request.sourceRef, request.targetRef))
    expect(wrapper.find('[data-integration-recovery-unavailable]').exists()).toBe(false)
  })

  it('exposes staging mutation completion independently of repository refresh', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', loadState: 'ready', stagingPending: { 'hunk:sample': true } })
    await nextTick()
    expect(wrapper.get('[data-ui="repo.workspace"]').attributes('data-staging-state')).toBe('pending')
    delete store.stagingPending['hunk:sample']
    await nextTick()
    expect(wrapper.get('[data-ui="repo.workspace"]').attributes('data-staging-state')).toBe('idle')
  })

  it.each([{ key: '+', verb: 'stage' }, { key: '-', verb: 'unstage' }] as const)('dispatches $verb only for the focused row when another file is selected', async ({ key, verb }) => {
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', loadState: 'ready', selectedSha: null, diffLoadState: 'ready', workingDiffPath: 'selected.ts',
      diffFileSummaries: [
        { oldPath: 'selected.ts', newPath: 'selected.ts', status: 'modified' },
        { oldPath: 'focused.ts', newPath: 'focused.ts', status: 'modified' },
      ] })
    const mutate = vi.spyOn(store, 'mutateFile').mockResolvedValue(true)
    await nextTick()
    const inspector = wrapper.get('.repo-inspector')
    expect(inspector.findAll('[data-comparison="workdirToIndex"] [data-commit-file-row]')).toHaveLength(2)
    await inspector.get('[data-commit-file-path="focused.ts"]').trigger('keydown', { key })

    expect(mutate).toHaveBeenCalledTimes(1)
    expect(mutate).toHaveBeenCalledWith('focused.ts', verb)
    expect(store.workingDiffPath).toBe('selected.ts')
  })

  it('keeps the selected-file shortcut fallback when no focused row handles it', async () => {
    const { store } = mountView()
    store.$patch({ repoPath: '/repo', loadState: 'ready', selectedSha: null, workingDiffPath: 'selected.ts' })
    const mutate = vi.spyOn(store, 'mutateFile').mockResolvedValue(true)
    await nextTick()
    const event = new KeyboardEvent('keydown', { key: '+', bubbles: true, cancelable: true })
    window.dispatchEvent(event)

    expect(event.defaultPrevented).toBe(true)
    expect(mutate).toHaveBeenCalledTimes(1)
    expect(mutate).toHaveBeenCalledWith('selected.ts', 'stage')
  })

  it('does not stage the selected file from repository settings controls', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', loadState: 'ready', selectedSha: null, workingDiffPath: 'selected.ts' })
    const mutate = vi.spyOn(store, 'mutateFile').mockResolvedValue(true)
    await nextTick()
    await wrapper.get('[data-ui="repo.settings.open"]').trigger('click')
    const back = wrapper.get('[data-ui="repo.settings.back"]')
    await back.trigger('keydown', { key: '+' })

    expect(mutate).not.toHaveBeenCalled()
  })

  it('opens history purge for the selected file', async () => {
    const { store, wrapper, pinia } = mountView()
    store.$patch({ repoPath: '/repo', loadState: 'ready', selectedPath: '.env' })
    await nextTick()
    expect(wrapper.find('[data-ui="repo.history.purge"]').exists()).toBe(false)
    await wrapper.get('[data-ui="repo.history.actions"] [data-ui="menu-button.trigger"]').trigger('click')
    await nextTick()
    const action = document.querySelector<HTMLButtonElement>('[data-ui="repo.history.purge"]')
    expect(action).not.toBeNull()
    action!.click()
    await nextTick()
    const purge = useHistoryPurgeStore(pinia)
    expect(purge.repoPath).toBe('/repo')
    expect(purge.pathsText).toBe('.env')
  })

  it('offers a session grant without showing conflict recovery for an ungranted repository', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/ungranted', loadState: 'error', error: { code: 'repository_not_in_session', message: 'Repository is not open in this session.' } })
    await flushPromises()
    const grant = wrapper.get('[data-ui="repo.session-grant"]').text()
    expect(wrapper.getComponent(GcFilePath).props('path')).toBe('/ungranted')
    expect(grant).not.toContain(REPOSITORY_COPY.unavailableHeading)
    expect(grant).toContain(REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session)
    expect(grant).not.toContain('not open in this session')
    expect(wrapper.findComponent(GcConflictResolutionPanel).exists()).toBe(false)
    expect(commands.listBranchIntegrationSessions).not.toHaveBeenCalledWith('/ungranted')
    commands.openRepository.mockResolvedValue({ status: 'ok', data: null })
    await wrapper.get('[data-ui="repo.grant-action"]').trigger('click')
    expect(commands.openRepository).toHaveBeenCalledOnce()
  })

  it.each(['missing', 'invalidRepository', 'permissionDenied'] as const)('shows %s recent repository as unavailable after a session refusal', async availability => {
    const path = '/unavailable-recent'
    commands.loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [{ path, openedAt: 1, availability }] })
    const { store, wrapper, pinia } = mountView()
    await useRecentRepositories(pinia).load()
    await flushPromises()
    useMessagesStore(pinia).clear()
    useToastStore(pinia).items = []
    const tab = useWorkspaceStore(pinia).openRepositoryTab(path)
    store.registerTab(tab)
    store.activateTab(tab)
    expect(store.markRecentUnavailable(path, tab)).toBe(true)
    await flushPromises()

    const unavailable = wrapper.get('[data-ui="repo.unavailable"]')
    expect(unavailable.text()).toContain(path)
    expect(unavailable.text()).toContain(REPOSITORY_UNAVAILABLE_REASON_COPY[availability])
    expect(wrapper.find('[data-ui="repo.session-grant"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.reopen"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="repo.locate"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="repo.remove-unavailable"]').exists()).toBe(true)
    const failures = useBackgroundTasksStore(pinia).failures.filter(item => item.kind === 'repository-load' && item.repoPath === path)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
    expect(failures).toHaveLength(0)
    expect(useToastStore(pinia).items).toHaveLength(0)
    expect(commands.getRepositoryStatus).not.toHaveBeenCalled()
    expect(commands.getCommitGraph).not.toHaveBeenCalled()
    expect(commands.listBranches).not.toHaveBeenCalled()
    expect(commands.listBranchIntegrationSessions).not.toHaveBeenCalledWith(path)
  })

  it('does not start repository loaders for a missing recent checkout', async () => {
    const path = '/missing-recent'
    const pinia = createPinia()
    commands.loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [{ path, openedAt: 1, availability: 'missing' }] })
    await useRecentRepositories(pinia).load()
    const repository = useRepositoryStore(pinia)
    repository.$patch({ repoPath: path, loadState: 'loading' })
    const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia] } })
    await flushPromises()
    await nextTick()
    expect(wrapper.find('[data-ui="repo.workspace"]').exists()).toBe(false)
    repository.$patch({ loadState: 'error',
      error: { code: 'repository_not_in_session', message: 'Repository is not open in this session.' } })
    await nextTick()

    const loaderCommands = [commands.getCommitIndexStatus, commands.resolveRepositoryProviderLink,
      commands.getRepositoryStatus, commands.listDiffFiles, commands.getDiffFile,
      commands.getCommitIdentity, commands.listSubmodules, commands.listSubtrees]
    expect(loaderCommands.length).toBeGreaterThanOrEqual(6)
    expect(loaderCommands.filter(command => command.mock.calls.length > 0)).toHaveLength(0)
    expect(wrapper.find('[data-ui="repo.unavailable"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="repo.workspace"]').exists()).toBe(false)
    expect(useMessagesStore(pinia).items).toHaveLength(0)
    expect(useToastStore(pinia).items).toHaveLength(0)
    expect(useBackgroundTasksStore(pinia).failures).toHaveLength(0)
  })

  it('does not admit a missing recent checkout to repository-scoped IPC', async () => {
    const path = '/missing-recent'
    const pinia = createPinia()
    setActivePinia(pinia)
    const repository = useRepositoryStore(pinia)
    const workspace = useWorkspaceStore(pinia)
    commands.loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [{ path, openedAt: 1, availability: 'missing' }] })
    await useRecentRepositories(pinia).load()
    const tab = workspace.openRepositoryTab(path)
    const loaded = await repository.loadRepository(path, tab)
    expect(loaded.status).toBe('unavailable')
    expect(repository.resolveTab(tab)?.state.error?.code).toBe('repository_not_in_session')
    const scopedCommands = [commands.getCommitGraph, commands.listBranches, commands.getRepositoryStatus,
      commands.getCommitIndexStatus, commands.resolveRepositoryProviderLink, commands.listDiffFiles,
      commands.getCommitIdentity, commands.listSubmodules, commands.listSubtrees]
    expect(scopedCommands.length).toBeGreaterThanOrEqual(6)
    expect(scopedCommands.filter(command => command.mock.calls.length > 0)).toHaveLength(0)
    expect(useMessagesStore(pinia).items.filter(item => item.failure?.code === 'repository_not_in_session')).toHaveLength(0)
    expect(useBackgroundTasksStore(pinia).failures.filter(failure => failure.kind === 'repository-load')).toHaveLength(0)
  })

  it('keeps the session grant for an available recent repository', async () => {
    const path = '/available-recent'
    commands.loadRecentRepositories.mockResolvedValue({ status: 'ok', data: [{ path, openedAt: 1, availability: 'available' }] })
    const { store, wrapper, pinia } = mountView()
    await useRecentRepositories(pinia).load()
    store.$patch({ repoPath: path, loadState: 'error',
      error: { code: 'repository_not_in_session', message: 'Repository is not open in this session.' } })
    await flushPromises()

    expect(wrapper.find('[data-ui="repo.session-grant"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="repo.unavailable"]').exists()).toBe(false)
  })

  it('keeps a disconnected remote repository free of inline recovery controls', async () => {
    const { store, wrapper, pinia } = mountView()
    const remoteConnections = useRemoteConnectionsStore(pinia)
    store.$patch({ repoPath: REMOTE_ENDPOINT, loadState: 'error',
      error: { code: 'repository_not_in_session', message: REPOSITORY_COPY.unavailableDetail } })
    remoteConnections.$patch({ connections: { [REMOTE_ENDPOINT]: {
      endpoint: REMOTE_ENDPOINT, host: 'box-96core', user: 'ada', port: 22, path: '/home/ada/project', label: 'gitvane',
      sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available',
      stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'disconnected', reason: 'transportLost', cause: null },
    } } })
    await nextTick()

    expect(wrapper.get('[data-ui="repo.unavailable"]').text()).not.toContain(REPOSITORY_COPY.unavailableDetail)
    expect(wrapper.find('[data-ui="repo.locate"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.grant-action"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connection.connect-again"]').exists()).toBe(false)
  })

  it('recovers a typed remote repository refusal from the message centre', async () => {
    readyRepositoryReads()
    const { store, wrapper, pinia } = mountView()
    const workspace = useWorkspaceStore(pinia)
    const remoteConnections = useRemoteConnectionsStore(pinia)
    remoteConnections.$patch({ connections: { [REMOTE_ENDPOINT]: {
      endpoint: REMOTE_ENDPOINT, host: 'box-96core', user: 'ada', port: 22, path: '/home/ada/project', label: 'gitvane',
      sessionId: 'session_a_1234567', incarnation: 'incarnation_12345', daemonVersion: 'daemon-1', resourceBundleStatus: 'available',
      stagingJob: REMOTE_STAGING_JOB_FIXTURE, health: { status: 'connected' },
    } } })
    const tab = workspace.openRepositoryTab(REMOTE_ENDPOINT)
    store.registerTab(tab)
    store.activateTab(tab)
    const refusal = { code: 'repository_not_in_session' as const, message: REPOSITORY_COPY.unavailableDetail }
    commands.getRepositoryStatus.mockImplementation(async (path: string) => path === REMOTE_ENDPOINT
      ? { status: 'error', error: refusal }
      : { status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
    expect((await store.loadRepository(REMOTE_ENDPOINT, tab)).status).toBe('unavailable')
    await flushPromises()
    await nextTick()

    expect(wrapper.find('[data-ui="repo.unavailable"]').exists()).toBe(true)
    expect(wrapper.find('[data-ui="remote-connection.banner"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="remote-connection.connect-again"]').exists()).toBe(false)
    const messages = useMessagesStore(pinia)
    const failures = messages.items.filter(item => item.failure?.code === refusal.code
      && item.failure.repository === REMOTE_ENDPOINT)
    expect(failures).toHaveLength(1)
    expect(failures[0]?.action).toBeDefined()
    commands.registerWindow.mockResolvedValue({ status: 'ok', data: null })
    const nextSession = 'session_b_1234567'
    const nextEndpoint = `remote://${nextSession.length}-${nextSession}-incarnation_12345/grant_12345678901`
    commands.connect.mockResolvedValue({ status: 'ok', data: {
      schemaVersion: 1, sessionId: nextSession, incarnation: 'incarnation_12345', daemonVersion: 'daemon-1',
      resourceBundleStatus: 'available', resourceStagingJob: { queryKey: 'remote-resource-staging:fixture', sequence: 1 }, repositories: [{ endpoint: nextEndpoint,
        grantId: 'grant_12345678901', label: 'gitvane', repositoryPath: '/home/ada/project' }],
    } })
    await failures[0]?.action?.run()
    await vi.waitFor(() => expect(workspace.tabFor(tab)?.repoPath).toBe(nextEndpoint))
    expect(commands.connect).toHaveBeenCalledOnce()
    expect(workspace.tabs).toHaveLength(1)
    await vi.waitFor(() => expect(messages.items.filter(item => item.failure?.code === refusal.code)).toHaveLength(0))
    expect(remoteConnections.recordFor(REMOTE_ENDPOINT)).toBeNull()
  })

  it('shows remote reopen loading in the workspace and Background jobs', async () => {
    const { store, wrapper, pinia } = mountView()
    const tasks = useBackgroundTasksStore(pinia)
    const task = tasks.begin({ phase: 'running', kind: 'component-progress', repoPath: REMOTE_ENDPOINT,
      subject: REMOTE_CONNECT_COPY.connecting, identityKey: REMOTE_ENDPOINT })
    store.$patch({ repoPath: REMOTE_ENDPOINT, loadState: 'loading' })
    await nextTick()

    expect(tasks.tasks.some(entry => entry.id === task)).toBe(true)
    expect(wrapper.text()).toContain(REPOSITORY_COPY.loading)
    expect(wrapper.find('[data-ui="repo.workspace"]').exists()).toBe(false)
  })

  it('shows a way out when an open repository disappears during refresh', async () => {
    readyRepositoryReads()
    const { store, wrapper, pinia } = mountView()
    const workspace = useWorkspaceStore(pinia)
    const recent = useRecentRepositories(pinia)
    await recent.load()
    recent.repositories = [{ path: '/missing', openedAt: 1 }]
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [] })
    commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [] })
    const tab = workspace.openRepositoryTab('/missing')
    expect(await store.loadRepository('/missing', tab)).toEqual({ status: 'ready' })
    await flushPromises()
    useMessagesStore(pinia).clear()
    useToastStore(pinia).items = []
    store.$patch({ repoPath: '/missing', loadState: 'ready', refreshState: 'idle', refreshError: null, error: null })
    commands.getRepositoryStatus.mockResolvedValue({ status: 'error', error: {
      code: 'repository_path_unavailable', message: 'Repository path is unavailable.',
    } })
    expect(await store.refreshRepository(tab)).toBe(false)
    expect(store.refreshError?.code).toBe('repository_path_unavailable')
    await nextTick()
    expect(wrapper.get('[data-ui="repo.unavailable"]').text()).not.toContain(REPOSITORY_COPY.unavailableHeading)
    expect(wrapper.get('[data-ui="repo.unavailable"]').text()).toContain('/missing')
    expect(wrapper.getComponent(GcFilePath).props('path')).toBe('/missing')
    expect(wrapper.get('[data-ui="repo.unavailable"]').text()).toContain(REPOSITORY_UNAVAILABLE_COPY.repository_path_unavailable)
    expect(useMessagesStore(pinia).items.filter(item => item.failure?.code === 'repository_path_unavailable')).toHaveLength(1)
    expect(wrapper.find('[data-ui="repo.workspace"]').exists()).toBe(false)
    commands.openRepository.mockResolvedValue({ status: 'ok', data: null })
    await wrapper.get('[data-ui="repo.reopen"]').trigger('click')
    await flushPromises()
    expect(commands.openRepository).toHaveBeenCalledOnce()
    commands.openRepository.mockReset()
    commands.openRepository.mockResolvedValue({ status: 'ok', data: null })
    await wrapper.get('[data-ui="repo.locate"]').trigger('click')
    await flushPromises()
    expect(commands.openRepository).toHaveBeenCalledOnce()
    await wrapper.get('[data-ui="repo.remove-unavailable"]').trigger('click')
    await flushPromises()
    expect(recent.repositories).toHaveLength(0)
    expect(workspace.repositoryTabFor('/missing')).toBeNull()
  })

  it('keeps the blocked tab visible when the grant picker selects another repository', async () => {
    const { store, wrapper, pinia } = mountView()
    const workspace = useWorkspaceStore(pinia)
    const tabId = workspace.openRepositoryTab('/ungranted')
    store.$patch({ repoPath: '/ungranted', loadState: 'error', error: { code: 'repository_not_in_session', message: 'Repository is not open in this session.' } })
    const load = vi.spyOn(store, 'loadRepository').mockResolvedValue({ status: 'ready' })
    commands.openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path: '/different' } })
    await flushPromises()

    await wrapper.get('[data-ui="repo.grant-action"]').trigger('click')
    await flushPromises()

    expect(workspace.activeTabId).toBe(tabId)
    expect(workspace.repositoryTabFor('/different')).toBeNull()
    expect(load).not.toHaveBeenCalled()
    expect(wrapper.get('[data-ui="repo.session-grant"]').text()).not.toContain(REPOSITORY_COPY.grantPathMismatch)
    expect(useMessagesStore(pinia).items.some(item => item.text === REPOSITORY_COPY.grantPathMismatch)).toBe(true)
  })

  it('reloads the blocked tab after its path is granted', async () => {
    readyRepositoryReads()
    const { store, wrapper, pinia } = mountView()
    const workspace = useWorkspaceStore(pinia)
    const tabId = workspace.openRepositoryTab('/ungranted')
    store.$patch({ repoPath: '/ungranted', loadState: 'error', error: { code: 'repository_not_in_session', message: 'Repository is not open in this session.' } })
    await flushPromises()
    const load = vi.spyOn(store, 'loadRepository')
    commands.openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path: '/ungranted/' } })
    commands.canonicalizeRepositoryPath.mockResolvedValue({ status: 'ok', data: '/ungranted' })

    await wrapper.get('[data-ui="repo.grant-action"]').trigger('click')
    await flushPromises()

    expect(await commands.openRepository.mock.results[0]?.value).toEqual({ status: 'ok',
      data: { kind: 'local', path: '/ungranted/' } })
    expect(workspace.activeTabId).toBe(tabId)
    expect(workspace.repositoryTabFor('/ungranted')?.id).toBe(tabId)
    await vi.waitFor(() => expect(load).toHaveBeenCalledWith('/ungranted', tabId, true))
    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.unavailableScope).toBeNull()
    expect(wrapper.find('[data-ui="repo.unavailable"]').exists()).toBe(false)
  })

  it('shows a typed unavailable state when a confirmed grant has no load error', async () => {
    const path = '/ungranted'
    const { store, wrapper } = mountView()
    const workspace = useWorkspaceStore()
    const tabId = workspace.openRepositoryTab(path)
    store.$patch({ repoPath: path, loadState: 'error', error: { code: 'repository_not_in_session',
      message: 'Repository is not open in this session.' } })
    await flushPromises()
    const load = vi.spyOn(store, 'loadRepository').mockResolvedValue({ status: 'unavailable', error: null })
    commands.openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path } })

    await wrapper.get('[data-ui="repo.grant-action"]').trigger('click')
    await flushPromises()

    expect(await commands.openRepository.mock.results[0]?.value).toEqual({ status: 'ok',
      data: { kind: 'local', path } })
    expect(load).toHaveBeenCalledWith(path, tabId, true)
    expect(store.error).toEqual({ code: 'repository_path_unavailable', message: REPOSITORY_COPY.unavailableDetail })
    expect(store.unavailableScope).toBe('repository')
    expect(wrapper.find('[data-ui="repo.session-grant"]').exists()).toBe(false)
    expect(wrapper.get('[data-ui="repo.unavailable"]').text()).not.toContain(REPOSITORY_COPY.unavailableDetail)
    expect(useMessagesStore().items.filter(item => item.identity.kind === 'repository-open'
      && item.identity.subject === path && item.text === REPOSITORY_COPY.unavailableDetail)).toHaveLength(1)
  })

  it('clears a refused history index message when a successful grant remounts the graph', async () => {
    readyRepositoryReads()
    const path = '/ungranted'
    const key = `history-index:${path}`
    const refusal = { code: 'repository_not_in_session' as const, message: 'Repository is not open in this session.' }
    commands.getCommitIndexStatus.mockResolvedValueOnce({ status: 'error', error: refusal })
      .mockResolvedValue({ status: 'ok', data: { refs: [], snapshot: 'granted', indexedCount: 0,
        totalCount: 0, isComplete: true } })
    commands.openRepository.mockResolvedValue({ status: 'ok', data: { kind: 'local', path } })
    const { store, wrapper } = mountView()
    const workspace = useWorkspaceStore()
    const messages = useMessagesStore()
    const tabId = workspace.openRepositoryTab(path)
    store.$patch({ repoPath: path, loadState: 'ready' })
    await flushPromises()

    expect(wrapper.findComponent(GcIndexedCommitGraph).exists()).toBe(true)
    expect(messages.items.find(message => message.key === key)).toBeUndefined()

    store.$patch({ loadState: 'error', error: refusal })
    await flushPromises()
    expect(wrapper.findComponent(GcIndexedCommitGraph).exists()).toBe(false)
    const load = vi.spyOn(store, 'loadRepository')

    await wrapper.get('[data-ui="repo.grant-action"]').trigger('click')
    await vi.waitFor(() => expect(wrapper.findComponent(GcIndexedCommitGraph).exists()).toBe(true))

    expect(load).toHaveBeenCalledWith(path, tabId, true)
    expect(workspace.activeTabId).toBe(tabId)
    expect(store.loadState).toBe('ready')
    expect(store.error).toBeNull()
    expect(store.unavailableScope).toBeNull()
    expect(wrapper.findComponent(GcIndexedCommitGraph).exists()).toBe(true)
    expect(messages.items.some(message => message.key === key)).toBe(false)
  })

  // see NGG-1964
  it.each(['repository_not_in_session', 'git'] as const)('publishes history load failures by typed code: %s', async code => {
    const path = '/history-failure'
    commands.getCommitIndexStatus.mockReturnValue(new Promise(() => {}))
    const { store, pinia } = mountView()
    store.$patch({ repoPath: path, loadState: 'ready' })
    store.commitIndexError = { code, message: 'History failed' }
    await flushPromises()
    expect(useMessagesStore(pinia).items.filter(item => item.key === `history-index:${path}`
      && item.text === 'History failed' && item.failure?.code === code)).toHaveLength(1)
  })


  it('shows a graph failure in the history viewport and retries it', async () => {
    const { store, wrapper } = mountView()
    store.registerTab('graph-failure')
    store.activateTab('graph-failure')
    commands.getCommitGraph.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'Graph scan failed' } })
    commands.listBranches.mockResolvedValue({ status: 'ok', data: [makeBranch('main', childCommit.sha)] })
    commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] } })
    await store.loadRepository('/repo', 'graph-failure')
    const retry = vi.spyOn(store, 'loadRepository').mockResolvedValue({ status: 'ready' })
    await flushPromises()
    const panel = wrapper.getComponent(GcCommitGraphPanel)
    expect(panel.find('[role="alert"]').exists()).toBe(false)
    const message = useMessagesStore().items.find(item => item.text === 'Graph scan failed')
    expect(message?.failure?.code).toBe('git')
    expect(panel.find('[data-index-row]').exists()).toBe(false)
    expect(panel.find('[data-ui="graph.retry"]').exists()).toBe(false)
    await message?.action?.run()
    expect(retry).toHaveBeenCalledWith('/repo', 'graph-failure', true)
  })

  it('records a refresh failure with Retry in message history', async () => {
    const { store, wrapper, pinia } = mountView()
    store.$patch({ repoPath: '/repo', loadState: 'ready' })
    commands.listBranches.mockResolvedValueOnce({ status: 'error', error: { code: 'validation', message: REFRESH_COPY.invalid } })
    commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: {} })
    commands.listWorktrees.mockResolvedValueOnce({ status: 'ok', data: [] })
    await store.refreshRepository()
    await flushPromises()

    const published = useMessagesStore(pinia).items.filter(item => item.text === REFRESH_COPY.invalid)
    expect(wrapper.get('[data-ui="repo.workspace"]').attributes('data-refresh-state')).toBe('error')
    expect(published).toHaveLength(1)
    expect(published[0]?.count).toBe(1)
    expect(published[0]?.action?.label).toBe(BACKGROUND_TASK_COPY.retry)
    expect(wrapper.find('[data-ui="repo.refresh-error"]').exists()).toBe(false)

    store.$patch({ refreshState: 'ready', refreshError: null })
    await nextTick()
    expect(wrapper.get('[data-ui="repo.workspace"]').attributes('data-refresh-state')).toBe('ready')
    expect(wrapper.find('[data-ui="repo.refresh-error"]').exists()).toBe(false)
    expect(wrapper.find('[data-ui="repo.refresh-retry"]').exists()).toBe(false)
  })

  it.each(['repo.changes', 'repo.command.commit'])('restores the historical selection after %s without exposing hidden history search', async (entry) => {
    const { store, wrapper } = mountView()
    const retained = { ...diffFile, oldPath: 'retained.ts', newPath: 'retained.ts' }
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, retained] })
    store.$patch({ repoPath: '/repo', loadState: 'ready', commitGraph: [childCommit],
      commitGraphLayout: graphData([childCommit]).layout })
    await store.selectCommit(childCommit.sha)
    await store.selectPath('retained.ts')
    await flushPromises()
    expect(store.commitDiffFileSummaries).toHaveLength(2)
    await wrapper.get('.repo-viewbar input[type="search"]').setValue('retained history query')
    await wrapper.get(`[data-ui="${entry}"]`).trigger('click')
    await flushPromises()
    expect(store.selectedSha).toBeNull()
    expect(wrapper.get('[data-ui="repo.changes"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.find('.repo-viewbar input[type="search"]').exists()).toBe(false)
    expect(wrapper.find('.repo-inspector [data-file-search]').exists()).toBe(false)
    await wrapper.get('[data-ui="repo.history"]').trigger('click')
    await flushPromises()
    expect(store.selectedSha).toBe(childCommit.sha)
    expect(store.selectedPath).toBe('retained.ts')
    expect((wrapper.get('.repo-viewbar input[type="search"]').element as HTMLInputElement).value).toBe('retained history query')
  })

  it('routes a historical diff retry through the message centre', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', loadState: 'ready', commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, selectedSha: childCommit.sha,
      commitDiffLoadState: 'idle', commitDiffError: null })
    await nextTick()
    commands.listDiffFiles.mockResolvedValue({ status: 'error', error: { code: 'git', message: 'History unavailable' } })
    await store.loadCommitDiff()
    expect(store.commitDiffError).toMatchObject({ code: 'git', message: 'History unavailable' })
    const retry = vi.spyOn(store, 'retryCommitDiff').mockResolvedValue()
    await nextTick()
    expect(wrapper.find('[data-ui="repo.diff.retry"]').exists()).toBe(false)
    const message = useMessagesStore().items.find(item => item.text === 'History unavailable')
    expect(message?.action).toBeDefined()
    await message?.action?.run()
    expect(retry).toHaveBeenCalledTimes(1)
  })

  it('opens working changes from the tab and selects a file diff', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', selectedSha: childCommit.sha, commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries([diffFile]) })
    commands.getDiffFile.mockResolvedValue({ status: 'ok', data: diffFile })
    await flushPromises()
    await wrapper.get('[data-ui="repo.changes"]').trigger('click')
    await flushPromises()
    expect(wrapper.get('[data-ui="repo.changes"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.getComponent(GcRepositoryStatusPanel).isVisible()).toBe(true)
    expect(wrapper.getComponent(GcCommitGraphPanel).isVisible()).toBe(false)
    expect(store.selectedSha).toBeNull()
    wrapper.getComponent(GcRepositoryStatusPanel).vm.$emit('select', diffFile.newPath, 'unstaged')
    await flushPromises()
    expect(wrapper.getComponent(GcRepositoryDiffPanel).props('file')).toEqual(diffFile)
    expect(wrapper.getComponent(GcRepositoryDiffPanel).props('selectable')).toBe(true)
    await wrapper.get('[data-ui="repo.history"]').trigger('click')
    expect(wrapper.getComponent(GcCommitGraphPanel).isVisible()).toBe(true)
    expect(wrapper.getComponent(GcRepositoryStatusPanel).isVisible()).toBe(false)
  })

  it('renders the staged hunk action while obsolete unstaged hydration is pending', async () => {
    let settle!: (result: { status: 'ok'; data: DiffFile }) => void
    const pending = new Promise<{ status: 'ok'; data: DiffFile }>(resolve => { settle = resolve })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: summaries([diffFile]) })
    commands.getDiffFile.mockReturnValueOnce(pending)
      .mockResolvedValueOnce({ status: 'ok', data: diffFile })
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', loadState: 'ready', selectedSha: null })
    const unstaged = store.loadDiff(false, null, diffFile.newPath)
    await flushPromises()
    expect(commands.getDiffFile).toHaveBeenCalledTimes(1)
    wrapper.getComponent(GcRepositoryStatusPanel).vm.$emit('select', diffFile.newPath, 'staged')
    await flushPromises()
    expect(store.diffLoadState).toBe('ready')
    expect(wrapper.getComponent(GcRepositoryDiffPanel).props('file')).toEqual(diffFile)
    expect(wrapper.find('[data-ui="repo.diff"] [data-staging-verb="unstage"]').exists()).toBe(true)
    settle({ status: 'ok', data: diffFile })
    await unstaged
    await flushPromises()
    expect(wrapper.find('[data-ui="repo.diff"] [data-staging-verb="unstage"]').exists()).toBe(true)
  })






  it('labels an empty-tree comparison and keeps its diff read-only', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', diffTarget: { kind: 'emptyTreeToTree', newSha: rootCommit.sha },
      diffFileSummaries: summaries([diffFile]), diffFiles: [diffFile], workingDiffPath: 'after.ts', diffLoadState: 'ready' })
    await nextTick()
    const panel = wrapper.getComponent(GcRepositoryDiffPanel)
    expect(panel.props('comparison')).toBe(DIFF_COPY.emptyTreeToTree)
    expect(panel.props('target')).toEqual({ kind: 'emptyTreeToTree', newSha: rootCommit.sha })
    expect(panel.props('editable')).toBe(false)
    expect(panel.props('selectable')).toBe(false)
    expect(panel.find('[data-ui="repo.diff.edit"]').exists()).toBe(false)
  })










  it('fuzzy-filters changed files without unloading the selected diff and clears on Escape', async () => {
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', diffLoadedFor: workingListScope('/repo', { kind: 'workdirToIndex' }), diffFileSummaries: [
      { oldPath: 'src/OldCard.vue', newPath: 'src/GcCard.vue', status: 'renamed' },
      { oldPath: 'Cargo.lock', newPath: 'Cargo.lock', status: 'modified' },
    ], diffFiles: [diffFile], workingDiffPath: 'after.ts', diffLoadState: 'ready' })
    await nextTick()
    const search = wrapper.get('.repo-inspector [data-file-search]')
    expect(wrapper.findAll('.repo-inspector [data-commit-file-row]')).toHaveLength(2)
    await search.setValue('gccrd')
    expect(wrapper.findAll('.repo-inspector [data-commit-file-row]')).toHaveLength(1)
    expect(wrapper.get('.repo-inspector [data-commit-file-row]').text()).toContain('GcCard.vue')
    expect(store.workingDiffPath).toBe('after.ts')
    expect(store.diffFiles).toHaveLength(1)
    expect(wrapper.get('.repo-inspector [data-count-badge]').text()).toBe('1 of 2 files')
    await search.setValue('missing-file')
    expect(wrapper.findAll('.repo-inspector [data-commit-file-row]')).toHaveLength(0)
    expect(wrapper.get('.repo-inspector').text()).toContain('No files match this filter.')
    await search.trigger('keydown', { key: 'Escape' })
    expect(wrapper.findAll('.repo-inspector [data-commit-file-row]')).toHaveLength(2)
  })

  it('updates the staged peer after staging without requiring a full repository refresh', async () => {
    let staged = false
    commands.listDiffFiles.mockImplementation(async (_repo: string, target: DiffTarget) => ({ status: 'ok',
      data: target.kind === 'indexToHead' ? staged ? [diffFile] : [] : staged ? [] : [diffFile] }))
    commands.getRepositoryStatus.mockResolvedValue({ status: 'ok', data: {
      head: 'main', headSha: childCommit.sha, detached: false, entries: [],
    } })
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', diffLoadState: 'ready', diffFileSummaries: summaries([diffFile]),
      workingDiffPath: diffFile.newPath, diffFiles: [diffFile] })
    await flushPromises()
    const unstagedRows = () => wrapper.findAll('[data-working-changes-lists] [data-comparison="workdirToIndex"] [data-commit-file-row]')
    const stagedRows = () => wrapper.findAll('[data-working-changes-lists] [data-comparison="indexToHead"] [data-commit-file-row]')
    expect(unstagedRows()).toHaveLength(1)
    expect(stagedRows()).toHaveLength(0)
    const revision = store.refreshRevision
    await store.mutateStaging('file:after.ts', async () => {
      staged = true
      return { status: 'ok', data: null }
    })
    await flushPromises()
    expect(store.refreshRevision).toBe(revision)
    expect(store.stagingError).toBeNull()
    expect(unstagedRows()).toHaveLength(0)
    expect(stagedRows()).toHaveLength(1)
    expect(stagedRows()[0].attributes('data-commit-file-path')).toBe('after.ts')
  })

  it.each(['history', 'changes'] as const)('global ref search reveals its commit from a mounted filtered %s view', async (surface) => {
    const { store, wrapper, pinia } = mountView()
    store.$patch({ repoPath: '/repo', loadState: 'ready', worktreeLoadState: 'ready',
      commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, branches: [makeBranch('topic', childCommit.sha)], selectedSha: childCommit.sha })
    await flushPromises()
    await wrapper.get('.repo-viewbar input[type="search"]').setValue('hides the target')
    if (surface === 'changes') await wrapper.get('[data-ui="repo.changes"]').trigger('click')
    setActivePinia(pinia)
    const search = useGlobalSearch()
    search.query.value = 'topic'
    expect(search.flatResults.value).toHaveLength(1)
    expect(search.activateCurrent()).toBe(true)
    await flushPromises()
    expect(wrapper.get('[data-ui="repo.history"]').attributes('aria-selected')).toBe('true')
    const graph = wrapper.getComponent(GcCommitGraphPanel)
    expect(graph.isVisible()).toBe(true)
    expect(graph.props('query')).toBe('')
    expect(graph.props('revealTarget')).toEqual({ kind: 'commit', sha: childCommit.sha })
    const first = graph.props('revealTarget')
    await wrapper.get('.repo-viewbar input[type="search"]').setValue('hide it again')
    expect(search.activateCurrent()).toBe(true)
    await flushPromises()
    expect(graph.props('query')).toBe('')
    expect(graph.props('revealTarget')).toEqual(first)
    expect(graph.props('revealTarget')).not.toBe(first)
    expect(useWorkspaceStore().commitRevealRequest).toBeNull()
  })

  it('wraps global search navigation from the clamped index after results shrink', async () => {
    const { store, pinia } = mountView()
    const branches = Array.from({ length: 5 }, (_, index) => makeBranch(`branch-search-shrink-${index}`, childCommit.sha))
    store.$patch({ repoPath: '/repo', branches })
    setActivePinia(pinia)
    const search = useGlobalSearch()
    search.query.value = 'branch-search-shrink'
    expect(search.flatResults.value).toHaveLength(5)

    search.moveActive(4)
    expect(search.activeIndex.value).toBe(4)
    store.$patch({ branches: branches.slice(0, 2) })
    await nextTick()
    expect(search.flatResults.value).toHaveLength(2)

    search.moveActive(1)
    expect(search.activeIndex.value).toBe(0)
  })









  it('reveals the current hash without discarding its diff and navigates to a parent', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ commitGraph: [childCommit, rootCommit], commitGraphLayout: graphData([childCommit, rootCommit]).layout, selectedSha: childCommit.sha,
      commitDiffFileSummaries: summaries([diffFile]), commitDiffFiles: [diffFile], selectedPath: 'after.ts', commitDiffLoadState: 'ready' })
    await nextTick()
    const select = vi.spyOn(store, 'selectCommit')
    await wrapper.get('[data-commit-sha] [data-ui="commit-hash.reveal"]').trigger('click')
    expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toEqual({ kind: 'commit', sha: childCommit.sha })
    expect(store.selectedPath).toBe('after.ts')
    expect(select).not.toHaveBeenCalled()
    await wrapper.get('[data-parent-sha] [data-ui="commit-hash.reveal"]').trigger('click')
    expect(select).toHaveBeenCalledWith(rootCommit.sha)
    expect(store.selectedSha).toBe(rootCommit.sha)
    expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toEqual({ kind: 'commit', sha: rootCommit.sha })
  })



  it('swaps the third column to the commit detail once a commit is selected', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, selectedSha: childCommit.sha })
    await nextTick()

    expect(wrapper.findComponent(GcCommitDetailPanel).exists()).toBe(true)
    expect(wrapper.findComponent(GcRepositoryStatusPanel).isVisible()).toBe(false)
    expect(wrapper.findComponent(GcDiffViewer).exists()).toBe(false)

    store.selectUncommitted()
    await nextTick()

    expect(wrapper.findComponent(GcCommitDetailPanel).exists()).toBe(false)
    expect(wrapper.findComponent(GcRepositoryStatusPanel).exists()).toBe(true)
  })

  it('has one scroll owner between commit content and the inspector', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, selectedSha: childCommit.sha })
    await nextTick()

    const inspector = wrapper.get('.repo-inspector').element
    const container = wrapper.get<HTMLElement>('.repo-inspector .inspector-content').element
    const panel = wrapper.getComponent(GcCommitDetailPanel)
    const content = panel.get('h2').element
    const ancestors: Element[] = []
    for (let current = content.parentElement; current !== null && current !== inspector; current = current.parentElement) {
      if (current.matches('.inspector-content, .overflow-y-auto')) ancestors.push(current)
    }

    expect(ancestors.length).toBeGreaterThan(0)
    expect(ancestors).toEqual([container])
    expect(panel.props('scrollContainer')).toBe(container)

    store.selectUncommitted()
    await nextTick()
    const changeLists = wrapper.findAll('.repo-inspector .changes-files')
    expect(changeLists.length).toBeGreaterThan(0)
    for (const list of changeLists) {
      const scrollOwners: Element[] = []
      for (let current: Element | null = list.element; current !== null && current !== inspector; current = current.parentElement) {
        if (current.matches('.changes-files, .inspector-content:not(.changes-content), .overflow-y-auto')) scrollOwners.push(current)
      }
      expect(scrollOwners).toEqual([list.element])
    }
  })

  it('uses the inspector owner for file history diffs and permits nested wheel chaining', async () => {
    const { store, wrapper } = mountView()
    const historyPath = 'package.json'
    const historyFile: DiffFile = { ...diffFile, oldPath: historyPath, newPath: historyPath, status: 'modified' }
    commands.analyzeDependencies.mockImplementation((_target: unknown, scope: DependencyAnalysisScope) => Promise.resolve({
      status: 'ok', data: { schemaVersion: DEPENDENCY_INSIGHTS_SCHEMA_VERSION, scope, insights: [], provenance: [], truncated: false },
    }))
    await flushPromises()
    store.$patch({ commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout,
      selectedSha: childCommit.sha, selectedPath: historyPath,
      commitDiffFileSummaries: summaries([historyFile]) })
    await nextTick()
    expect(store.commitDiffFileSummaries.length).toBeGreaterThan(0)
    const owner = wrapper.get<HTMLElement>('.repo-inspector .inspector-content').element
    const fileInspection = wrapper.getComponent(GcFileInspection)
    expect(fileInspection.props('scrollContainer')).toBe(owner)
    commands.getFileHistory.mockResolvedValue({ status: 'ok', data: [{ sha: childCommit.sha,
      parentSha: childCommit.parents[0], path: historyPath, summary: childCommit.summary, timestamp: 0 }] })
    commands.getDiffFile.mockResolvedValue({ status: 'ok', data: historyFile })
    await fileInspection.get('button').trigger('click')
    await flushPromises()
    await fileInspection.get(`[title="${FILE_INSPECTION_COPY.openDiff}"]`).trigger('click')
    await flushPromises()
    await vi.waitFor(() => {
      expect(fileInspection.find('[data-dependency-history]').exists()).toBe(true)
      expect(fileInspection.findAll('.diff-viewport')).toHaveLength(1)
      expect(fileInspection.findAll('[data-diff-hunk]').length).toBeGreaterThan(0)
    })
    const preview = fileInspection.getComponent(GcCommitDiffPreview)
    expect(preview.props('scrollContainer')).toBe(owner)
    expect(commands.analyzeDependencies).toHaveBeenCalledWith(
      { repoPath: '/repo', review: null },
      expect.objectContaining({ headRevision: childCommit.sha, baseRevision: childCommit.parents[0] }),
    )
    const viewports = fileInspection.findAll('.diff-viewport')
    expect(viewports).toHaveLength(1)
    const viewport = viewports[0]!
    expect(owner.contains(viewport.element)).toBe(true)
    expect(viewport.classes()).toContain('external')
    expect(viewport.classes()).not.toContain('bounded')
    const universalRules = tokensCss.match(/\*\s*\{[^}]*\}/g) ?? []
    expect(universalRules.length).toBeGreaterThan(0)
    expect(universalRules.filter(rule => rule.includes('overscroll-behavior'))).toHaveLength(0)
  })

  it('gives both time-aware panels the same clock', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, selectedSha: childCommit.sha })
    await nextTick()

    const graphNow = wrapper.getComponent(GcCommitGraphPanel).props('now')
    expect(typeof graphNow).toBe('number')
    expect(wrapper.getComponent(GcCommitDetailPanel).props('now')).toBe(graphNow)
  })

  it('opens no repository of its own', () => {
    mountView()
    expect(commands.getCommitGraph).not.toHaveBeenCalled()
    expect(commands.listBranches).not.toHaveBeenCalled()
    expect(commands.openRepository).not.toHaveBeenCalled()
  })


  it('returns focus to the selected historical file when closing its expanded diff', async () => {
    const { wrapper, store } = mountView(true)
    store.$patch({ repoPath: '/repo', loadState: 'ready', selectedSha: childCommit.sha,
      commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, commitDiffFileSummaries: summaries([diffFile]),
      commitDiffFiles: [diffFile], selectedPath: diffFile.newPath, commitDiffLoadState: 'ready' })
    await flushPromises()
    wrapper.getComponent(GcRepositoryDiffPanel).vm.$emit('focus')
    await nextTick()
    const close = wrapper.get<HTMLButtonElement>('[data-ui="repo.diff.close"]')
    close.element.focus()
    expect(document.activeElement).toBe(close.element)
    await close.trigger('click')
    await nextTick()
    expect(wrapper.find('[data-ui="repo.diff"]').exists()).toBe(false)
    expect(wrapper.get('.repo-inspector').isVisible()).toBe(true)
    expect(document.activeElement).toBe(wrapper.get('.repo-inspector [data-commit-file-row][data-selected="true"]').element)
  })


  it('reloads a tab whose refresh settled while it was parked', async () => {
    const { store } = mountView()
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo', diffLoadState: 'ready', diffFileSummaries: summaries([diffFile]), workingDiffPath: diffFile.newPath, diffFiles: [diffFile] })
    store.registerTab('tab-b')
    const parkedB = store.tabStates['tab-b']
    if (parkedB === undefined) throw new Error('Missing parked tab-b state')
    parkedB.repoPath = '/other'
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    await flushPromises()

    store.activateTab('tab-b')
    await flushPromises()
    const parkedA = store.tabStates['tab-a']
    if (parkedA === undefined) throw new Error('Missing parked tab-a state')
    const before = parkedA.refreshRevision
    parkedA.refreshRevision = before + 1
    expect(parkedA.refreshRevision).toBeGreaterThan(before)

    const loadDiff = vi.spyOn(store, 'loadDiff')
    store.activateTab('tab-a')
    await flushPromises()
    expect(loadDiff).toHaveBeenCalledWith(true)
  })

  it('does not reload the diff when a switch alone moves refreshRevision', async () => {
    const { store } = mountView()
    store.registerTab('tab-a')
    store.$patch({ repoPath: '/repo', diffLoadState: 'ready', diffFileSummaries: summaries([diffFile]), workingDiffPath: diffFile.newPath, diffFiles: [diffFile] })
    store.registerTab('tab-b')
    const parkedB = store.tabStates['tab-b']
    if (parkedB === undefined) throw new Error('Missing parked tab-b state')
    parkedB.repoPath = '/other'
    parkedB.diffLoadState = 'ready'
    parkedB.refreshRevision = store.refreshRevision + 2
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile] })
    await flushPromises()

    store.activateTab('tab-b')
    await flushPromises()
    store.activateTab('tab-a')
    await flushPromises()

    const parked = store.tabStates['tab-b']
    if (parked === undefined) throw new Error('Missing parked tab-b state')
    expect(parked.refreshRevision).not.toBe(store.refreshRevision)
    const settled = commands.listDiffFiles.mock.calls.length
    const settledBodies = commands.getDiffFile.mock.calls.length
    const loadDiff = vi.spyOn(store, 'loadDiff')
    expect(settled).toBeGreaterThan(0)

    store.activateTab('tab-b')
    await flushPromises()
    expect(loadDiff).not.toHaveBeenCalled()
    expect(commands.getDiffFile.mock.calls.length).toBe(settledBodies)
    const peerRequests = commands.listDiffFiles.mock.calls.slice(settled)
    expect(peerRequests).toHaveLength(0)
  })

  it('removes closed tabs from revision tracking', async () => {
    const { pinia } = mountView()
    const workspace = useWorkspaceStore(pinia)
    const retain = vi.spyOn(worktreeLoadCache, 'retainOpenWorktreeTabs')
    const firstTab = workspace.openRepositoryTab('/repo-a')
    const closedTab = workspace.openRepositoryTab('/repo-b')
    await nextTick()
    workspace.activateTab(firstTab)
    await nextTick()
    workspace.activateTab(closedTab)
    await nextTick()
    workspace.activateTab(firstTab)
    await nextTick()
    const tracked = retain.mock.calls.at(-1)?.[0]
    expect(tracked).toBeDefined()
    expect(tracked?.size).toBeGreaterThan(1)
    expect(tracked?.has(closedTab)).toBe(true)

    workspace.closeTab(closedTab)
    await nextTick()

    expect(tracked?.has(closedTab)).toBe(false)
  })

  it('preserves selected commit, file and graph search when returning from settings', async () => {
    const { store, wrapper } = mountView()
    store.$patch({ repoPath: '/repo', commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, selectedSha: childCommit.sha, commitDiffFileSummaries: summaries([diffFile]), commitDiffFiles: [diffFile], selectedPath: 'after.ts', commitDiffLoadState: 'ready' })
    await nextTick()
    await wrapper.get('.repo-viewbar input[type="search"]').setValue('credential')
    expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(true)
    await wrapper.get('[data-ui="repo.settings.open"]').trigger('click')
    expect(wrapper.get('[data-ui="repo.settings"]').isVisible()).toBe(true)
    expect(wrapper.get('.repo-body').attributes('style')).toContain('display: none')
    await wrapper.get('[data-ui="repo.settings.back"]').trigger('click')
    expect(wrapper.get('.repo-body').attributes('style') ?? '').not.toContain('display: none')
    expect(store.selectedSha).toBe(childCommit.sha)
    expect(store.selectedPath).toBe('after.ts')
    expect(wrapper.getComponent(GcCommitGraphPanel).props('query')).toBe('credential')
  })







})

it('retains a locate request when refresh removes the selected commit from the loaded window', async () => {
  const { store, wrapper } = mountView()
  store.$patch({ commitGraph: [childCommit, rootCommit], commitGraphLayout: graphData([childCommit, rootCommit]).layout, selectedSha: childCommit.sha })
  await nextTick()
  store.commitGraph = [rootCommit]
  store.commitGraphLayout = graphData([rootCommit]).layout
  store.selectedSha = null
  await nextTick()
  expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toEqual({ kind: 'commit', sha: childCommit.sha })
})

const STUB_DIFF_VIEWPORT_HEIGHT = 200
const RELOAD_GRAPH_COMMIT_COUNT = 30
const RELOAD_SCROLL_ROW = 12
const RELOAD_SCROLL_OFFSET_PX = 5
const retainedFile = { ...diffFile, oldPath: 'retained.ts', newPath: 'retained.ts' }
const tabViewStubs = {
  GcCommitGraphPanel: { props: ['query', 'revealTarget', 'selectedWorktree'], template: '<div data-ui="history-scroll" />' },
  GcRepositoryDiffPanel: defineComponent({
    props: ['file', 'path', 'focused', 'error'], emits: ['close', 'focus'],
    template: '<section data-ui="repo.diff"><div class="diff-viewport" /></section>',
    mounted() {
      const viewport = (this.$el as HTMLElement).querySelector('.diff-viewport')
      if (viewport === null) throw new Error('Missing stub diff viewport')
      Object.defineProperty(viewport, 'clientHeight', { configurable: true, value: STUB_DIFF_VIEWPORT_HEIGHT })
    },
  }),
  GcCommitDetailPanel: true,
  GcRepositoryStatusPanel: true,
  GcWorkingChangesLists: true,
}

async function tabbedView() {
  const pinia = createPinia()
  const workspace = useWorkspaceStore(pinia)
  const first = workspace.openRepositoryTab('/repo-a')
  const store = useRepositoryStore(pinia)
  store.$patch({ repoPath: '/repo-a', loadState: 'ready', worktreeLoadState: 'ready',
    commitGraph: [childCommit, rootCommit], commitGraphLayout: graphData([childCommit, rootCommit]).layout, selectedSha: childCommit.sha, selectedPath: 'retained.ts',
    commitDiffFileSummaries: summaries([diffFile, retainedFile]), commitDiffFiles: [retainedFile], commitDiffLoadState: 'ready' })
  const second = workspace.openRepositoryTab('/repo-b')
  store.$patch({ repoPath: '/repo-b', loadState: 'ready', worktreeLoadState: 'ready',
    commitGraph: [rootCommit], commitGraphLayout: graphData([rootCommit]).layout, selectedSha: rootCommit.sha, selectedPath: 'after.ts',
    commitDiffFileSummaries: summaries([diffFile]), commitDiffFiles: [diffFile], commitDiffLoadState: 'ready' })
  workspace.activateTab(first)
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await flushPromises()
  return { wrapper, workspace, store, first, second, pinia }
}

async function scrollView(wrapper: Awaited<ReturnType<typeof tabbedView>>['wrapper'], graphTop: number, diffTop: number, diffLeft: number, graphHook = 'history-scroll') {
  const graph = wrapper.get<HTMLElement>(`[data-ui="${graphHook}"]`)
  const diff = wrapper.get<HTMLElement>('.diff-viewport')
  Object.defineProperty(graph.element, 'clientHeight', { configurable: true, value: 200 })
  Object.defineProperty(diff.element, 'clientHeight', { configurable: true, value: 200 })
  graph.element.scrollTop = graphTop
  diff.element.scrollTop = diffTop
  diff.element.scrollLeft = diffLeft
  await graph.trigger('scroll')
  await diff.trigger('scroll')
}

describe('repository view tab round trips', () => {

  it.each([[0, 'history-scroll'], [448, 'history-scroll'], [0, 'indexed-history-scroll'], [448, 'indexed-history-scroll']] as const)('restores history scroll %s from %s without a competing commit reveal', async (scrollTop, graphHook) => {
    const { wrapper, store } = await tabbedView()
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, retainedFile] })
    expect(store.commitDiffFileSummaries).toHaveLength(2)
    const graph = wrapper.get<HTMLElement>('[data-ui="history-scroll"]')
    graph.element.setAttribute('data-ui', graphHook)
    const unregister = graphHook === 'indexed-history-scroll'
      ? registerHistoryScrollSurface(graph.element, {
        capture: top => captureHistoryScrollAnchor(store.commitGraph, top),
        restore: anchor => historyScrollTop(store.commitGraph, anchor),
      }) : null
    await scrollView(wrapper, scrollTop, 140, 36, graphHook)
    await wrapper.get('[data-ui="repo.changes"]').trigger('click')
    await flushPromises()
    expect(store.selectedSha).toBeNull()
    expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toBeNull()
    expect(store.historySelection?.graphScrollAnchor).toBeNull()
    graph.element.scrollTop = 900
    await wrapper.get('[data-ui="repo.history"]').trigger('click')
    await flushPromises()
    expect(store.selectedSha).toBe(childCommit.sha)
    expect(store.selectedPath).toBe('retained.ts')
    expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toBeNull()
    expect(graph.element.scrollTop).toBe(0)
    expect(wrapper.get<HTMLElement>('.diff-viewport').element.scrollTop).toBe(140)
    expect(wrapper.get<HTMLElement>('.diff-viewport').element.scrollLeft).toBe(36)
    unregister?.()
  })

  it.each([
    { label: 'the first file', savedPath: 'after.ts', expectedPath: 'after.ts', target: 'workdirToIndex', missing: false, failed: false },
    { label: 'a later staged file', savedPath: 'retained.ts', expectedPath: 'retained.ts', target: 'indexToHead', missing: false, failed: false },
    { label: 'a missing file', savedPath: 'missing.ts', expectedPath: 'after.ts', target: 'workdirToIndex', missing: true, failed: false },
    { label: 'a file whose hydration fails', savedPath: 'retained.ts', expectedPath: 'retained.ts', target: 'workdirToIndex', missing: false, failed: true },
  ] as const)('hydrates only once when restoring $label', async ({ savedPath, expectedPath, target, missing, failed }) => {
    const pinia = createPinia()
    useWorkspaceStore(pinia).openRepositoryTab('/repo-a')
    const store = useRepositoryStore(pinia)
    const toasts = useToastStore(pinia)
    store.$patch({ repoPath: '/repo-a', loadState: 'ready', worktreeLoadState: 'ready', worktreeRows: [] })
    const saved: WorktreeViewState = {
      worktreePath: '/repo-a', surface: 'changes', search: '', explorerQuery: '',
      graphReveal: null, selectedSha: null, workingPath: savedPath, workingRowKey: null,
      workingComparison: target, inspection: null,
      graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
      explorerSections: { 'section:tags': false, 'remote:origin': true },
      layout: { explorerWidth: 280, inspectorWidth: 380, diffHeight: 240, explorerCollapsed: false, inspectorCollapsed: false, diffClosed: false },
    }
    commands.getWorktreeViewState.mockResolvedValueOnce({ status: 'ok', data: { state: saved, recovery: null } })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, retainedFile] })
    if (failed) commands.getDiffFile.mockResolvedValueOnce({ status: 'error', error: { code: 'git', message: 'Hydration failed' } })
    const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
    await flushPromises()

    expect(commands.getWorktreeViewState).toHaveBeenCalledWith('/repo-a')
    expect(commands.listDiffFiles).toHaveBeenCalledTimes(1)
    expect(commands.listDiffFiles).toHaveBeenCalledWith('/repo-a', { kind: target }, expect.objectContaining({ queryKey: expect.any(String) }))
    expect(commands.getDiffFile).toHaveBeenCalledTimes(1)
    expect(commands.getDiffFile).toHaveBeenCalledWith('/repo-a', { kind: target }, expectedPath, expect.objectContaining({ queryKey: expect.any(String) }))
    expect(store.workingDiffPath).toBe(expectedPath)
    expect(store.diffLoadState).toBe(failed ? 'error' : 'ready')
    if (failed) expect(store.diffError?.message).toContain('Hydration failed')
    else {
      expect(store.diffError).toBeNull()
      expect(store.diffFiles).toHaveLength(1)
      expect(store.diffFiles[0]?.newPath).toBe(expectedPath)
    }
    const expectedNotice = failed ? VIEW_STATE_COPY.comparisonUnavailable : missing ? VIEW_STATE_COPY.fileUnavailable(savedPath) : null
    if (expectedNotice === null) expect(viewNotices(toasts)).toHaveLength(0)
    else {
      expect(viewNotices(toasts)).toHaveLength(1)
      expect(viewNotices(toasts)[0]?.message).toBe(expectedNotice)
    }
    const workspace = useWorkspaceStore(pinia)
    const owner = workspace.activeTabId
    expect(owner).not.toBeNull()
    expect(workspace.explorerExpansionFor(owner!)).toEqual(saved.explorerSections)
    workspace.setExplorerExpansion(owner!, 'section:stashes', true)
    wrapper.unmount()
    await flushPromises()
    expect(commands.patchWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({
      changes: expect.objectContaining({ explorerSections: { 'section:stashes': true } }),
    }))
  })

  it('silently drops saved inspection and reveal for a pruned worktree', async () => {
    const pinia = createPinia()
    useWorkspaceStore(pinia).openRepositoryTab('/repo-a')
    const store = useRepositoryStore(pinia)
    const toasts = useToastStore(pinia)
    store.$patch({ repoPath: '/repo-a', loadState: 'ready', worktreeLoadState: 'ready', worktreeRows: [] })
    const saved: WorktreeViewState = {
      worktreePath: '/repo-a', surface: 'history', search: '', explorerQuery: '',
      graphReveal: { kind: 'worktree', path: '/pruned' }, selectedSha: null, workingPath: null, workingRowKey: null,
      workingComparison: 'workdirToIndex', inspection: { path: '/pruned', comparison: 'workdirToIndex', selectedPath: null },
      graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
      explorerSections: { 'section:tags': false, 'remote:origin': true },
      layout: { explorerWidth: 280, inspectorWidth: 380, diffHeight: 240, explorerCollapsed: false, inspectorCollapsed: false, diffClosed: false },
    }
    commands.getWorktreeViewState.mockResolvedValueOnce({ status: 'ok', data: { state: saved, recovery: null } })
    const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
    await flushPromises()
    expect(commands.getWorktreeViewState).toHaveBeenCalledWith('/repo-a')
    expect(commands.getWorktreeState).not.toHaveBeenCalledWith('/repo-a', '/pruned')
    expect(useWorkspaceStore(pinia).explorerExpansionFor(useWorkspaceStore(pinia).activeTabId!)).toEqual({ 'section:tags': false, 'remote:origin': true })
    expect(wrapper.getComponent(GcCommitGraphPanel).props('selectedWorktree')).toBe('/repo-a')
    expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toBeNull()
    expect(viewNotices(toasts)).toHaveLength(0)
  })

  it.each(['failed listing', 'errored row'])('retains a saved reveal and warns after a %s', async failure => {
    const pinia = createPinia()
    useWorkspaceStore(pinia).openRepositoryTab('/repo-a')
    const store = useRepositoryStore(pinia)
    const toasts = useToastStore(pinia)
    const tree = { path: '/linked', branchName: 'feature', headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }
    store.$patch({ repoPath: '/repo-a', loadState: 'ready', worktreeLoadState: failure === 'failed listing' ? 'error' : 'ready',
      worktreeRows: failure === 'failed listing' ? [] : [{ worktree: tree, state: null, error: { code: 'worktree', message: 'Unavailable' } }] })
    const saved: WorktreeViewState = {
      worktreePath: '/repo-a', surface: 'history', search: '', explorerQuery: '',
      graphReveal: { kind: 'worktree', path: '/linked' }, selectedSha: null, workingPath: null, workingRowKey: null,
      workingComparison: 'workdirToIndex', inspection: null,
      graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
      explorerSections: {},
      layout: { explorerWidth: 280, inspectorWidth: 380, diffHeight: 240, explorerCollapsed: false, inspectorCollapsed: false, diffClosed: false },
    }
    commands.getWorktreeViewState.mockResolvedValueOnce({ status: 'ok', data: { state: saved, recovery: null } })
    const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
    await flushPromises()
    expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toEqual(saved.graphReveal)
    expect(viewNotices(toasts).map(toast => toast.message)).toEqual([VIEW_STATE_COPY.worktreeUnavailable('/linked')])
    await wrapper.get('[data-ui="repo.changes"]').trigger('click')
    await flushPromises()
    expect(viewNotices(toasts)).toHaveLength(0)
    expect(useMessagesStore(pinia).items.filter(item => item.text === VIEW_STATE_COPY.worktreeUnavailable('/linked'))).toHaveLength(0)
  })

  it('warns when inspection fails for a listed worktree', async () => {
    const pinia = createPinia()
    useWorkspaceStore(pinia).openRepositoryTab('/repo-a')
    const store = useRepositoryStore(pinia)
    const toasts = useToastStore(pinia)
    const tree = { path: '/linked', branchName: 'feature', headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }
    store.$patch({ repoPath: '/repo-a', loadState: 'ready', worktreeLoadState: 'ready',
      worktreeRows: [{ worktree: tree, state: null, error: null }] })
    const saved: WorktreeViewState = {
      worktreePath: '/repo-a', surface: 'history', search: '', explorerQuery: '',
      graphReveal: null, selectedSha: null, workingPath: null, workingRowKey: null,
      workingComparison: 'workdirToIndex', inspection: { path: '/linked', comparison: 'workdirToIndex', selectedPath: null },
      graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
      explorerSections: {},
      layout: { explorerWidth: 280, inspectorWidth: 380, diffHeight: 240, explorerCollapsed: false, inspectorCollapsed: false, diffClosed: false },
    }
    commands.getWorktreeViewState.mockResolvedValueOnce({ status: 'ok', data: { state: saved, recovery: null } })
    commands.getWorktreeState.mockResolvedValueOnce({ status: 'error', error: { code: 'worktree', message: 'Inspection failed' } })
      .mockResolvedValueOnce({ status: 'ok', data: { worktree: tree, cleanupRecovery: [], isCurrent: false,
        status: { head: 'feature', headSha: childCommit.sha, detached: false, entries: [] } } })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
    const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
    await flushPromises()
    expect(commands.getWorktreeState).toHaveBeenCalledWith('/repo-a', '/linked')
    expect(viewNotices(toasts).map(toast => toast.message)).toEqual([
      `${VIEW_STATE_COPY.comparisonUnavailable} ${VIEW_STATE_COPY.worktreeUnavailable('/linked')}`,
    ])
    expect(wrapper.find('button.inspection-note').exists()).toBe(false)
    const message = useMessagesStore(pinia).items.find(item => item.text.includes('Inspection failed'))
    expect(message?.action).toBeDefined()
    await message?.action?.run()
    await flushPromises()
    expect(commands.getWorktreeState).toHaveBeenCalledTimes(2)
    expect(viewNotices(toasts)).toHaveLength(0)
  })

  it('uses the same worktree listing through an asynchronous inspection restore', async () => {
    const pinia = createPinia()
    useWorkspaceStore(pinia).openRepositoryTab('/repo-a')
    const store = useRepositoryStore(pinia)
    const toasts = useToastStore(pinia)
    const tree = { path: '/linked', branchName: 'feature', headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }
    store.$patch({ repoPath: '/repo-a', loadState: 'ready', worktreeLoadState: 'ready',
      worktreeRows: [{ worktree: tree, state: null, error: null }] })
    const saved: WorktreeViewState = {
      worktreePath: '/repo-a', surface: 'history', search: '', explorerQuery: '',
      graphReveal: { kind: 'worktree', path: '/linked' }, selectedSha: null, workingPath: null, workingRowKey: null,
      workingComparison: 'workdirToIndex', inspection: { path: '/linked', comparison: 'workdirToIndex', selectedPath: null },
      graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
      explorerSections: {},
      layout: { explorerWidth: 280, inspectorWidth: 380, diffHeight: 240, explorerCollapsed: false, inspectorCollapsed: false, diffClosed: false },
    }
    commands.getWorktreeViewState.mockResolvedValueOnce({ status: 'ok', data: { state: saved, recovery: null } })
    let resolveState: (value: unknown) => void = () => { throw new Error('worktree state not requested') }
    commands.getWorktreeState.mockImplementationOnce(() => new Promise<unknown>(resolve => { resolveState = resolve }))
    const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
    await flushPromises()
    expect(commands.getWorktreeState).toHaveBeenCalledWith('/repo-a', '/linked')
    store.$patch({ worktreeLoadState: 'error' })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
    resolveState({ status: 'ok', data: { worktree: tree, cleanupRecovery: [], isCurrent: false,
      status: { head: 'feature', headSha: childCommit.sha, detached: false, entries: [] } } })
    await flushPromises()
    expect(wrapper.getComponent(GcCommitGraphPanel).props('selectedWorktree')).toBe('/linked')
    expect(wrapper.getComponent(GcCommitGraphPanel).props('revealTarget')).toEqual(saved.graphReveal)
    expect(toasts.items.some(toast => toast.message === VIEW_STATE_COPY.missing)).toBe(false)
  })


  it('restores the Changes surface after switching repository tabs', async () => {
    const { wrapper, workspace, first, second } = await tabbedView()
    await wrapper.get('[data-ui="repo.changes"]').trigger('click')
    await flushPromises()
    expect(wrapper.getComponent(GcRepositoryStatusPanel).isVisible()).toBe(true)
    workspace.activateTab(second)
    await flushPromises()
    expect(wrapper.get('[data-ui="repo.history"]').attributes('aria-selected')).toBe('true')
    workspace.activateTab(first)
    await flushPromises()
    expect(wrapper.get('[data-ui="repo.changes"]').attributes('aria-selected')).toBe('true')
    expect(wrapper.getComponent(GcRepositoryStatusPanel).isVisible()).toBe(true)
  })

  it('keeps an explicitly closed diff closed after visiting another selected commit', async () => {
    const { wrapper, workspace, first, second } = await tabbedView()
    wrapper.getComponent(GcRepositoryDiffPanel).vm.$emit('close')
    await nextTick()
    expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(false)
    workspace.activateTab(second)
    await flushPromises()
    expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(true)
    workspace.activateTab(first)
    await flushPromises()
    expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(false)
    expect(workspace.repositoryViewFor(first)?.diffClosed).toBe(true)
  })

  it('does not reset the current view when a rapid A to B to A switch is batched in one tick', async () => {
    const { wrapper, workspace, first, second } = await tabbedView()
    await wrapper.get('.repo-viewbar input').setValue('keep this search')
    wrapper.getComponent(GcRepositoryDiffPanel).vm.$emit('close')
    await nextTick()
    workspace.activateTab(second)
    workspace.activateTab(first)
    await flushPromises()
    expect(wrapper.getComponent(GcCommitGraphPanel).props('query')).toBe('keep this search')
    expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(false)
  })

  it('hydrates a lazy worktree while restoring its durable staged comparison and selected file', async () => {
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    workspace.openRepositoryTab('/repo-a')
    const store = useRepositoryStore(pinia)
    const tree = { path: '/linked', branchName: 'feature', headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }
    store.$patch({ repoPath: '/repo-a', loadState: 'ready', worktreeLoadState: 'ready', commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, worktreeRows: [{ worktree: tree, state: null, error: null }] })
    const saved: WorktreeViewState = {
      worktreePath: '/repo-a', surface: 'history', search: 'saved query', explorerQuery: 'linked',
      graphReveal: { kind: 'worktree', path: '/linked' }, selectedSha: null, workingPath: null, workingRowKey: null,
      workingComparison: 'workdirToIndex', inspection: { path: '/linked', comparison: 'indexToHead', selectedPath: 'retained.ts' },
      graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
      explorerSections: {},
      layout: { explorerWidth: 280, inspectorWidth: 380, diffHeight: 240, explorerCollapsed: false, inspectorCollapsed: false, diffClosed: false },
    }
    commands.getWorktreeViewState.mockResolvedValueOnce({ status: 'ok', data: { state: saved, recovery: null } })
    commands.getWorktreeState.mockResolvedValueOnce({ status: 'ok', data: { worktree: tree, cleanupRecovery: [], isCurrent: false,
      status: { head: 'feature', headSha: childCommit.sha, detached: false, entries: [{ path: 'after.ts', origPath: null, indexStatus: 'unmodified', worktreeStatus: 'modified' }] } } })
    commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, retainedFile] })
    commands.getDiffFile.mockResolvedValue({ status: 'ok', data: retainedFile })
    const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
    await flushPromises()
    expect(commands.getWorktreeState).toHaveBeenCalledWith('/repo-a', '/linked')
    expect(commands.listDiffFiles).toHaveBeenCalledWith('/linked', { kind: 'indexToHead' }, null)
    expect(commands.getDiffFile).toHaveBeenCalledWith('/linked', { kind: 'indexToHead' }, 'retained.ts', null)
    expect(wrapper.getComponent(GcRepositoryDiffPanel).props('path')).toBe('retained.ts')
    expect(wrapper.getComponent(GcCommitGraphPanel).props('selectedWorktree')).toBe('/linked')
    expect(wrapper.getComponent(GcCommitGraphPanel).props('query')).toBe('saved query')
    expect(wrapper.text()).not.toContain(VIEW_STATE_COPY.missing)
    expect(store.worktreeRows[0].state).not.toBeNull()
  })

  it.each([
    { code: 'repository_path_unavailable', dropsSelection: true },
    { code: 'repository_not_found', dropsSelection: true },
    { code: 'git', dropsSelection: false },
    { code: 'ipc', dropsSelection: false },
  ])('restores a worktree inspection after a $code error', async ({ code, dropsSelection }) => {
    const pinia = createPinia()
    const workspace = useWorkspaceStore(pinia)
    const toasts = useToastStore(pinia)
    const tasks = useBackgroundTasksStore(pinia)
    const begin = vi.spyOn(tasks, 'begin')
    workspace.openRepositoryTab('/repo-a')
    const store = useRepositoryStore(pinia)
    const tree = { path: '/linked', branchName: 'feature', headOid: childCommit.sha, locked: false, lockReason: null, prunable: false }
    store.$patch({ repoPath: '/repo-a', loadState: 'ready', worktreeLoadState: 'ready', commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout, worktreeRows: [{ worktree: tree, state: null, error: null }] })
    const saved: WorktreeViewState = {
      worktreePath: '/repo-a', surface: 'history', search: '', explorerQuery: '',
      graphReveal: null, selectedSha: null, workingPath: null, workingRowKey: null,
      workingComparison: 'workdirToIndex', inspection: { path: '/linked', comparison: 'indexToHead', selectedPath: 'lost.ts' },
      graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0,
      explorerSections: {},
      layout: { explorerWidth: 280, inspectorWidth: 380, diffHeight: 240, explorerCollapsed: false, inspectorCollapsed: false, diffClosed: false },
    }
    commands.getWorktreeViewState.mockResolvedValueOnce({ status: 'ok', data: { state: saved, recovery: null } })
    commands.getWorktreeState.mockResolvedValueOnce({ status: 'error', error: { code, message: 'inspection failed' } })
    if (dropsSelection) commands.listWorktrees.mockResolvedValue({ status: 'ok', data: [] })
    const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
    await flushPromises()
    expect(commands.getWorktreeState).toHaveBeenCalledWith('/repo-a', '/linked')
    expect(begin.mock.calls.filter(([start]) => start.kind === 'workspace-restore')).toHaveLength(1)
    await vi.waitFor(() => expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(0))
    await vi.waitFor(() => {
      if (dropsSelection) expect(viewNotices(toasts)).toHaveLength(0)
      else expect(viewNotices(toasts).map(item => item.message)).toEqual([
        `${VIEW_STATE_COPY.comparisonUnavailable} ${VIEW_STATE_COPY.worktreeUnavailable('/linked')}`,
      ])
    })
    expect(wrapper.getComponent(GcCommitGraphPanel).props('selectedWorktree')).toBe(dropsSelection ? '/repo-a' : '/linked')
    if (dropsSelection) expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(false)
    else {
      expect(wrapper.getComponent(GcRepositoryDiffPanel).props('path')).toBe('lost.ts')
      expect(wrapper.getComponent(GcRepositoryDiffPanel).props('error')).toEqual({ code, message: 'inspection failed' })
    }
  })
})


it('registers one workspace restore task and one message for a failed read', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const toasts = useToastStore(pinia)
  const messages = useMessagesStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  const begin = vi.spyOn(tasks, 'begin')
  const fail = vi.spyOn(tasks, 'fail')
  repository.$patch({ repoPath: '/toast-repo', loadState: 'ready', worktreeLoadState: 'ready' })
  commands.getWorktreeViewState.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Storage offline' } })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await flushPromises()
  const restoreToasts = () => toasts.items.filter(item => item.key.startsWith('workspace-view:') && !item.key.endsWith(':notice'))
  const failures = () => messages.items.filter(item => item.key === 'workspace-view:restore:/toast-repo')
  expect(begin.mock.calls.filter(([start]) => start.kind === 'workspace-restore')).toHaveLength(1)
  expect(begin).toHaveBeenCalledWith(expect.objectContaining({ kind: 'workspace-restore', repoPath: '/toast-repo' }))
  const restoreCall = begin.mock.calls.findIndex(([start]) => start.kind === 'workspace-restore')
  expect(fail).toHaveBeenCalledWith(begin.mock.results[restoreCall]?.value, expect.stringContaining('Storage offline'),
    expect.objectContaining({ available: expect.any(Function), run: expect.any(Function) }),
    false, undefined, false, expect.stringContaining('/toast-repo'))
  expect(fail.mock.calls.filter(([id]) => id === begin.mock.results[restoreCall]?.value)).toHaveLength(1)
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(0)
  const restoreFailures = tasks.failures.filter(entry => entry.kind === 'workspace-restore')
  expect(restoreFailures).toHaveLength(1)
  expect(restoreFailures[0]?.retry?.available()).toBe(true)
  expect(useMessagesStore(pinia).items.filter(item => item.key.startsWith('workspace-view:') && item.key.includes('/toast-repo'))).toHaveLength(1)
  expect(wrapper.find('.view-state-note').exists()).toBe(false)
  expect(failures()).toHaveLength(1)
  expect(failures()[0]?.count).toBe(1)
  expect(failures()[0]?.text).toContain('Storage offline')
  expect(messages.items.filter(item => item.text.includes('Storage offline'))).toHaveLength(1)
  expect(restoreToasts()).toHaveLength(0)
  expect(wrapper.find('[data-ui="repo.view-state.retry"]').exists()).toBe(false)
  const failure = failures()[0]
  if (failure === undefined) throw new Error('Missing persistence message')
  await messages.act(failure.id)
  await flushPromises()
  expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(2)
  expect(begin.mock.calls.filter(([start]) => start.kind === 'workspace-restore')).toHaveLength(2)
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(0)
  expect(tasks.failures.filter(entry => entry.kind === 'workspace-restore')).toHaveLength(0)
  expect(failures()).toHaveLength(0)
  expect(restoreToasts()).toHaveLength(1)
  expect(restoreToasts()[0]?.kind).toBe('success')
  expect(restoreToasts()[0]?.message).toBe(TOAST_COPY.recovered)
  wrapper.unmount()
})

it('publishes one restore failure when a repaired view is invalid', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const messages = useMessagesStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  repository.$patch({ repoPath: '/toast-repo', loadState: 'ready', worktreeLoadState: 'ready' })
  commands.getWorktreeViewState.mockResolvedValueOnce({ status: 'ok', data: {
    state: { worktreePath: '/toast-repo', layout: null },
    recovery: { message: 'Corrupt row removed at /private/recovery-path' },
  } })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await flushPromises()

  expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(1)
  const failures = messages.items.filter(item => item.key === 'workspace-view:restore:/toast-repo')
  expect(failures).toHaveLength(1)
  expect(failures[0]?.count).toBe(1)
  expect(failures[0]?.text).toBe(VIEW_STATE_COPY.invalid)
  expect(messages.items.map(item => item.text).join(' ')).not.toContain('/private/recovery-path')
  expect(tasks.failures.filter(entry => entry.kind === 'workspace-restore')).toHaveLength(1)
  expect(wrapper.find('.view-state-note').exists()).toBe(false)
  wrapper.unmount()
})

it('attributes a failed save to its original repository after switching tabs', async () => {
  const { wrapper, workspace, first, second, pinia } = await tabbedView()
  const messages = useMessagesStore(pinia)
  const toasts = useToastStore(pinia)
  commands.patchWorktreeViewState.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Disk full' } })
  workspace.setExplorerExpansion(first, 'section:stashes', true)
  await nextTick()
  workspace.activateTab(second)
  await flushPromises()
  expect(commands.patchWorktreeViewState).toHaveBeenCalledWith(expect.objectContaining({ worktreePath: '/repo-a' }))
  const failures = messages.items.filter(item => item.text.includes('Disk full'))
  expect(failures).toHaveLength(1)
  expect(failures[0]?.count).toBe(1)
  expect(failures[0]?.key).toBe('workspace-view:save:/repo-a')
  expect(failures[0]?.identity.subject).toBe(JSON.stringify(['save', '/repo-a']))
  expect(messages.items.filter(item => item.key === 'workspace-view:save:/repo-b')).toHaveLength(0)
  expect(toasts.items.filter(item => item.kind === 'error')).toHaveLength(0)
  wrapper.unmount()
})

it('retains a workspace restore failure after unmount until its message is dismissed', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  repository.$patch({ repoPath: '/restore-failure', loadState: 'ready', worktreeLoadState: 'ready' })
  commands.getWorktreeViewState.mockResolvedValueOnce({ status: 'error', error: { code: 'store', message: 'Storage offline' } })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await flushPromises()
  const messages = useMessagesStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  const failure = messages.items.find(item => item.key.startsWith('workspace-view:') && item.key.includes('/restore-failure'))
  expect(failure).toBeDefined()
  expect(tasks.failures.filter(item => item.kind === 'workspace-restore')).toHaveLength(1)

  wrapper.unmount()
  expect(messages.items.find(item => item.id === failure?.id)).toBeDefined()
  expect(tasks.failures.filter(item => item.kind === 'workspace-restore')).toHaveLength(1)
  messages.dismiss(failure!.id)
  expect(tasks.failures.filter(item => item.kind === 'workspace-restore')).toHaveLength(0)
})

it('keeps one workspace restore task for the full request and settles it on success', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  const begin = vi.spyOn(tasks, 'begin')
  const settle = vi.spyOn(tasks, 'settle')
  let finish!: (value: { status: 'ok'; data: { state: null; recovery: null } }) => void
  commands.getWorktreeViewState.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
  repository.$patch({ repoPath: '/restore-repo', loadState: 'ready', worktreeLoadState: 'ready' })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await nextTick()
  expect(begin.mock.calls.filter(([start]) => start.kind === 'workspace-restore')).toHaveLength(1)
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(1)
  const restoreId = tasks.tasks.find(task => task.kind === 'workspace-restore')?.id
  expect(wrapper.find('.view-state-note').exists()).toBe(false)
  finish({ status: 'ok', data: { state: null, recovery: null } })
  await flushPromises()
  expect(settle).toHaveBeenCalledWith(restoreId)
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(0)
})

it('waits for reloaded worktree rows before applying a pending inspection restore', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  const toasts = useToastStore(pinia)
  const abandon = vi.spyOn(tasks, 'abandon')
  const settle = vi.spyOn(tasks, 'settle')
  const tree = { path: '/linked', branchName: 'feature', headOid: childCommit.sha,
    locked: false, lockReason: null, prunable: false }
  const row = { worktree: tree, state: null, error: null }
  const saved: WorktreeViewState = {
    worktreePath: '/restore-repo', surface: 'history', search: 'saved query', explorerQuery: '',
    graphReveal: { kind: 'worktree', path: '/linked' }, selectedSha: null, workingPath: null, workingRowKey: null,
    workingComparison: 'workdirToIndex', inspection: { path: '/linked', comparison: 'workdirToIndex', selectedPath: null },
    graphScrollAnchor: null, diffScrollTop: 0, diffScrollLeft: 0, explorerSections: {},
    layout: { explorerWidth: 280, inspectorWidth: 380, diffHeight: 240,
      explorerCollapsed: false, inspectorCollapsed: false, diffClosed: false },
  }
  let finish!: (value: { status: 'ok'; data: { state: WorktreeViewState; recovery: null } }) => void
  commands.getWorktreeViewState.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
  repository.$patch({ repoPath: '/restore-repo', loadState: 'ready', worktreeLoadState: 'ready', worktreeRows: [row] })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await nextTick()
  const taskId = tasks.tasks.find(task => task.kind === 'workspace-restore')?.id
  expect(taskId).toBeDefined()

  repository.$patch({ loadState: 'loading', worktreeLoadState: 'loading', worktreeRows: [] })
  finish({ status: 'ok', data: { state: saved, recovery: null } })
  await flushPromises()
  expect(commands.getWorktreeState).not.toHaveBeenCalled()
  expect(abandon).not.toHaveBeenCalledWith(taskId)
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(1)
  expect(wrapper.find('[data-ui="empty-state"]').exists()).toBe(true)
  expect(repository.repoPath).toBe('/restore-repo')

  commands.getWorktreeState.mockResolvedValueOnce({ status: 'ok', data: { worktree: tree, cleanupRecovery: [], isCurrent: false,
    status: { head: 'feature', headSha: childCommit.sha, detached: false, entries: [] } } })
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [] })
  repository.$patch({ loadState: 'ready', worktreeLoadState: 'ready', worktreeRows: [row] })
  await flushPromises()
  expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(1)
  expect(commands.getWorktreeState).toHaveBeenCalledWith('/restore-repo', '/linked')
  expect(wrapper.getComponent(GcCommitGraphPanel).props('selectedWorktree')).toBe('/linked')
  expect(wrapper.getComponent(GcCommitGraphPanel).props('query')).toBe('saved query')
  expect(viewNotices(toasts)).toHaveLength(0)
  expect(settle).toHaveBeenCalledWith(taskId)
  wrapper.unmount()
})

it('ends a pending workspace restore when its repository reload fails', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  const messages = useMessagesStore(pinia)
  let finish!: (value: { status: 'ok'; data: { state: null; recovery: null } }) => void
  commands.getWorktreeViewState.mockReturnValueOnce(new Promise(resolve => { finish = resolve }))
  repository.$patch({ repoPath: '/restore-repo', loadState: 'ready', worktreeLoadState: 'ready' })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await nextTick()
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(1)
  repository.$patch({ loadState: 'loading', worktreeLoadState: 'loading' })
  finish({ status: 'ok', data: { state: null, recovery: null } })
  await flushPromises()
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(1)
  repository.$patch({ loadState: 'error', error: { code: 'git', message: 'Reload failed' } })
  await flushPromises()
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(0)
  expect(tasks.failures.filter(task => task.kind === 'workspace-restore')).toHaveLength(1)
  expect(messages.items.filter(item => item.key === 'workspace-view:restore:/restore-repo')).toHaveLength(1)
  wrapper.unmount()
})


it('restores the current history scroll anchor after a same-tab repository reload', async () => {
  const pinia = createPinia()
  const workspace = useWorkspaceStore(pinia)
  const tabId = workspace.openRepositoryTab('/restore-repo')
  const repository = useRepositoryStore(pinia)
  const commits = Array.from({ length: RELOAD_GRAPH_COMMIT_COUNT }, (_, index) => ({ ...childCommit,
    sha: index.toString(16).padStart(40, 'a') }))
  repository.$patch({ repoPath: '/restore-repo', loadState: 'ready', worktreeLoadState: 'ready',
    commitGraph: commits, commitGraphLayout: graphData(commits).layout })
  const graphStub = defineComponent({
    props: ['query', 'revealTarget', 'selectedWorktree'],
    template: '<div data-ui="history-scroll" />',
    mounted() { Object.defineProperty(this.$el, 'clientHeight', { configurable: true, value: STUB_DIFF_VIEWPORT_HEIGHT }) },
  })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia],
    stubs: { ...tabViewStubs, GcCommitGraphPanel: graphStub } } })
  await flushPromises()
  const graph = wrapper.get<HTMLElement>('[data-ui="history-scroll"]')
  graph.element.scrollTop = COMMIT_ROW_HEIGHT_PX * RELOAD_SCROLL_ROW + RELOAD_SCROLL_OFFSET_PX
  await graph.trigger('scroll')
  readyRepositoryReads()
  const nextCommits = [{ ...childCommit, sha: 'f'.repeat(40) }, ...commits]
  commands.getCommitGraph.mockResolvedValueOnce({ status: 'ok', data: graphData(nextCommits) })
  expect(await repository.loadRepository('/restore-repo', tabId)).toEqual({ status: 'ready' })
  await flushPromises()
  expect(wrapper.get<HTMLElement>('[data-ui="history-scroll"]').element.scrollTop).toBe(COMMIT_ROW_HEIGHT_PX * (RELOAD_SCROLL_ROW + 1) + RELOAD_SCROLL_OFFSET_PX)
  expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(1)
  wrapper.unmount()
})

it('keeps the selected working file after a same-tab repository reload', async () => {
  const pinia = createPinia()
  const workspace = useWorkspaceStore(pinia)
  const tabId = workspace.openRepositoryTab('/restore-repo')
  const repository = useRepositoryStore(pinia)
  repository.$patch({ repoPath: '/restore-repo', loadState: 'ready', worktreeLoadState: 'ready',
    workingDiffPath: retainedFile.newPath, diffFileSummaries: summaries([diffFile, retainedFile]),
    diffFiles: [retainedFile], diffLoadState: 'ready' })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await flushPromises()
  readyRepositoryReads()
  commands.listDiffFiles.mockResolvedValue({ status: 'ok', data: [diffFile, retainedFile] })
  commands.getDiffFile.mockResolvedValue({ status: 'ok', data: retainedFile })
  expect(await repository.loadRepository('/restore-repo', tabId)).toEqual({ status: 'ready' })
  await flushPromises()
  expect(repository.workingDiffPath).toBe(retainedFile.newPath)
  expect(repository.diffFiles).toEqual([retainedFile])
  expect(wrapper.getComponent(GcRepositoryDiffPanel).props('path')).toBe(retainedFile.newPath)
  expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(1)
  wrapper.unmount()
})

it('keeps the history scroll anchor when a second reload starts while loading', async () => {
  const pinia = createPinia()
  const workspace = useWorkspaceStore(pinia)
  workspace.openRepositoryTab('/restore-repo')
  const repository = useRepositoryStore(pinia)
  const commits = Array.from({ length: RELOAD_GRAPH_COMMIT_COUNT }, (_, index) => ({ ...childCommit,
    sha: index.toString(16).padStart(40, 'a') }))
  repository.$patch({ repoPath: '/restore-repo', loadState: 'ready', worktreeLoadState: 'ready',
    commitGraph: commits, commitGraphLayout: graphData(commits).layout })
  const graphStub = defineComponent({
    props: ['query', 'revealTarget', 'selectedWorktree'],
    template: '<div data-ui="history-scroll" />',
    mounted() { Object.defineProperty(this.$el, 'clientHeight', { configurable: true, value: STUB_DIFF_VIEWPORT_HEIGHT }) },
  })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia],
    stubs: { ...tabViewStubs, GcCommitGraphPanel: graphStub } } })
  await flushPromises()
  const graph = wrapper.get<HTMLElement>('[data-ui="history-scroll"]')
  graph.element.scrollTop = COMMIT_ROW_HEIGHT_PX * RELOAD_SCROLL_ROW + RELOAD_SCROLL_OFFSET_PX
  await graph.trigger('scroll')
  repository.$patch({ loadGeneration: repository.loadGeneration + 1, loadState: 'loading' })
  await nextTick()
  repository.$patch({ loadGeneration: repository.loadGeneration + 1 })
  const nextCommits = [{ ...childCommit, sha: 'f'.repeat(40) }, ...commits]
  repository.$patch({ commitGraph: nextCommits, commitGraphLayout: graphData(nextCommits).layout,
    loadState: 'ready' })
  await flushPromises()
  expect(wrapper.get<HTMLElement>('[data-ui="history-scroll"]').element.scrollTop)
    .toBe(COMMIT_ROW_HEIGHT_PX * (RELOAD_SCROLL_ROW + 1) + RELOAD_SCROLL_OFFSET_PX)
  expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(1)
  wrapper.unmount()
})

it('does not restore again after three linked-worktree commits reload an open repository', async () => {
  const pinia = createPinia()
  const workspace = useWorkspaceStore(pinia)
  const tabId = workspace.openRepositoryTab('/restore-repo')
  const repository = useRepositoryStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  const messages = useMessagesStore(pinia)
  const begin = vi.spyOn(tasks, 'begin')
  const addMessage = vi.spyOn(messages, 'add')
  repository.$patch({ repoPath: '/restore-repo', loadState: 'ready', worktreeLoadState: 'ready',
    commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout,
    selectedSha: childCommit.sha, selectedPath: 'retained.ts',
    commitDiffFileSummaries: summaries([retainedFile]), commitDiffFiles: [retainedFile], commitDiffLoadState: 'ready' })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await flushPromises()
  const restores = () => begin.mock.calls.filter(([start]) => start.kind === 'workspace-restore')
  const viewMessages = () => messages.items.filter(item => item.key.startsWith('workspace-view:'))
  expect(restores()).toHaveLength(1)
  expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(1)
  await wrapper.get('.repo-viewbar input').setValue('current session')
  await flushPromises()
  const initialMessages = messages.items.map(item => ({ key: item.key, id: item.id, count: item.count }))
  const initialMessageCalls = addMessage.mock.calls.length
  readyRepositoryReads()
  const generations: number[] = []
  for (const head of [rootCommit, childCommit, { ...childCommit, sha: 'c'.repeat(40) }]) {
    commands.getCommitGraph.mockResolvedValueOnce({ status: 'ok', data: graphData([head]) })
    commands.listBranches.mockResolvedValueOnce({ status: 'ok', data: [makeBranch('linked', head.sha)] })
    commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: {
      head: 'linked', headSha: head.sha, detached: false, entries: [],
    } })
    commands.getRepositoryChangeToken.mockResolvedValueOnce({ status: 'ok', data: head.sha })
    expect(await repository.loadRepository('/restore-repo', tabId)).toEqual({ status: 'ready' })
    generations.push(repository.loadGeneration)
    await flushPromises()
    expect(repository.commitGraph[0]?.sha).toBe(head.sha)
    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.selectedCommit?.sha).toBe(childCommit.sha)
    expect(repository.selectedPath).toBe('retained.ts')
    expect(wrapper.get<HTMLInputElement>('.repo-viewbar input').element.value).toBe('current session')
    expect(restores()).toHaveLength(1)
    expect(messages.items.map(item => ({ key: item.key, id: item.id, count: item.count }))).toEqual(initialMessages)
    expect(addMessage.mock.calls).toHaveLength(initialMessageCalls)
  }
  expect(new Set(generations).size).toBeGreaterThanOrEqual(3)
  expect(restores()).toHaveLength(1)
  expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(1)
  expect(viewMessages()).toHaveLength(0)
  wrapper.unmount()
  await flushPromises()
  expect(commands.patchWorktreeViewState).toHaveBeenCalled()
  const savedSelections = commands.patchWorktreeViewState.mock.calls.map(([patch]) => patch.changes.selectedSha)
  expect(savedSelections).not.toContain(null)
})

it('keeps the current view and adds no restore jobs or messages through linked-worktree invalidations', async () => {
  const pinia = createPinia()
  const workspace = useWorkspaceStore(pinia)
  const tabId = workspace.openRepositoryTab('/restore-repo')
  const repository = useRepositoryStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  const messages = useMessagesStore(pinia)
  const begin = vi.spyOn(tasks, 'begin')
  const addMessage = vi.spyOn(messages, 'add')
  const refresh = vi.spyOn(repository, 'refreshRepository')
  readyRepositoryReads()
  commands.resolveRepositoryProviderLink.mockResolvedValue({ status: 'ok', data: {
    resolution: { kind: 'noRemote' }, unrecognizedRemotes: [], unconnectedHosts: [],
  } })
  const linkedCommits = [childCommit, rootCommit]
  let linkedHead = childCommit
  commands.getCommitGraphPage.mockImplementation(async () => {
    const graph = graphData([...linkedCommits])
    return { status: 'ok', data: { snapshotId: linkedHead.sha, refs: [], ...graph,
      openingRails: [], nextCursor: null, hasMore: false, truncation: null } }
  })
  commands.getCommitGraphRefsPage.mockImplementation(async (_path, request) => ({ status: 'ok', data: {
    snapshotId: request.snapshotId, refs: [], totalRefs: 0, nextOffset: null,
  } }))
  commands.stackRevision.mockResolvedValue({ status: 'ok', data: 0 })
  commands.listStacksForRepository.mockResolvedValue({ status: 'ok', data: {
    stacks: [], candidates: [], rejected: [], discoveryState: 'available',
  } })
  commands.getWorktreeOverlaps.mockResolvedValue({ status: 'ok', data: {
    generation: 'overlap-generation', overlaps: [], unavailable: [], truncated: [],
  } })
  repository.$patch({ repoPath: '/restore-repo', loadState: 'ready', worktreeLoadState: 'ready',
    loadChangeToken: childCommit.sha, commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout,
    branches: [{ ...makeBranch('main', childCommit.sha), isHead: true }],
    status: { head: 'main', headSha: childCommit.sha, detached: false, entries: [] },
    selectedSha: childCommit.sha, selectedPath: 'retained.ts',
    commitDiffFileSummaries: summaries([retainedFile]), commitDiffFiles: [retainedFile], commitDiffLoadState: 'ready' })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  const controller = mount(defineComponent({ setup() { useRepositoryAutoRefresh(); return () => null } }),
    { global: { plugins: [pinia] } })
  repository.setTabWatchStatus(tabId, { kind: 'active', message: '' })
  await flushPromises()
  const initialRestores = begin.mock.calls.filter(([start]) => start.kind === 'workspace-restore').length
  const viewMessageCalls = () => addMessage.mock.calls.filter(([item]) => item.key.startsWith('workspace-view:'))
  expect(initialRestores).toBe(1)
  expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(1)
  await wrapper.get('.repo-viewbar input').setValue('current session')
  await flushPromises()
  const initialMessages = messages.items.map(item => ({ key: item.key, id: item.id, count: item.count }))
  const initialMessageCalls = addMessage.mock.calls.length
  const initialViewMessageCalls = viewMessageCalls().length
  const initialRefreshCalls = refresh.mock.calls.length
  const revisions: number[] = []
  const generations: number[] = []
  for (const sha of ['c', 'd', 'e']) {
    const head = { ...childCommit, sha: sha.repeat(40), parents: [linkedHead.sha] }
    linkedCommits.unshift(head)
    linkedHead = head
    commands.getCommitGraph.mockResolvedValueOnce({ status: 'ok', data: graphData([...linkedCommits]) })
    commands.listBranches.mockResolvedValueOnce({ status: 'ok', data: [
      { ...makeBranch('main', childCommit.sha), isHead: true }, makeBranch('linked', head.sha),
    ] })
    commands.getRepositoryStatus.mockResolvedValueOnce({ status: 'ok', data: {
      head: 'main', headSha: childCommit.sha, detached: false, entries: [],
    } })
    const invalidate = watchInvalidations.get(tabId)
    if (invalidate === undefined) throw new Error('Missing repository invalidation listener')
    invalidate()
    await flushPromises()
    revisions.push(repository.refreshRevision)
    expect(repository.commitGraph[0]?.sha).toBe(head.sha)
    expect(repository.commitGraph.some(commit => commit.sha === childCommit.sha)).toBe(true)
    expect(repository.status?.headSha).toBe(childCommit.sha)
    expect(repository.branches.some(branch => branch.name === 'linked' && branch.targetSha === head.sha)).toBe(true)
    expect(repository.selectedSha).toBe(childCommit.sha)
    expect(repository.selectedCommit?.sha).toBe(childCommit.sha)
    expect(repository.selectedPath).toBe('retained.ts')
    expect(wrapper.get<HTMLInputElement>('.repo-viewbar input').element.value).toBe('current session')
    expect(begin.mock.calls.filter(([start]) => start.kind === 'workspace-restore')).toHaveLength(initialRestores)
    expect(JSON.stringify(addMessage.mock.calls.slice(initialMessageCalls)
      .map(([item]) => ({ key: item.key, source: item.source, text: item.text })))).toBe('[]')
    expect(messages.items.map(item => ({ key: item.key, id: item.id, count: item.count }))).toEqual(initialMessages)
    expect(addMessage.mock.calls).toHaveLength(initialMessageCalls)
    expect(viewMessageCalls()).toHaveLength(initialViewMessageCalls)
    readyRepositoryReads()
    commands.getCommitGraph.mockResolvedValueOnce({ status: 'ok', data: graphData([...linkedCommits]) })
    commands.listBranches.mockResolvedValueOnce({ status: 'ok', data: [
      { ...makeBranch('main', childCommit.sha), isHead: true }, makeBranch('linked', head.sha),
    ] })
    expect(await repository.loadRepository('/restore-repo', tabId)).toEqual({ status: 'ready' })
    generations.push(repository.loadGeneration)
    await flushPromises()
    expect(begin.mock.calls.filter(([start]) => start.kind === 'workspace-restore')).toHaveLength(initialRestores)
    expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(1)
    expect(JSON.stringify(addMessage.mock.calls.slice(initialMessageCalls)
      .map(([item]) => ({ key: item.key, source: item.source, text: item.text })))).toBe('[]')
    expect(messages.items.map(item => ({ key: item.key, id: item.id, count: item.count }))).toEqual(initialMessages)
    expect(addMessage.mock.calls).toHaveLength(initialMessageCalls)
  }
  expect(refresh.mock.calls.length - initialRefreshCalls).toBeGreaterThanOrEqual(3)
  expect(new Set(revisions).size).toBeGreaterThanOrEqual(3)
  expect(generations.length).toBeGreaterThanOrEqual(3)
  expect(new Set(generations).size).toBeGreaterThanOrEqual(3)
  expect(commands.getWorktreeViewState).toHaveBeenCalledTimes(1)
  controller.unmount()
  wrapper.unmount()
})

it('abandons the prior workspace restore on supersession and unmount', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  const begin = vi.spyOn(tasks, 'begin')
  const abandon = vi.spyOn(tasks, 'abandon')
  commands.getWorktreeViewState.mockImplementation(() => new Promise(() => {}))
  repository.$patch({ repoPath: '/first-repo', loadState: 'ready', worktreeLoadState: 'ready' })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await nextTick()
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(1)
  const firstId = tasks.tasks.find(task => task.kind === 'workspace-restore')?.id
  repository.$patch({ repoPath: '/second-repo', loadGeneration: repository.loadGeneration + 1 })
  await nextTick()
  expect(begin.mock.calls.filter(([start]) => start.kind === 'workspace-restore')).toHaveLength(2)
  expect(abandon).toHaveBeenCalledWith(firstId)
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(1)
  expect(tasks.tasks.find(task => task.kind === 'workspace-restore')?.repoPath).toBe('/second-repo')
  const secondId = tasks.tasks.find(task => task.kind === 'workspace-restore')?.id
  wrapper.unmount()
  expect(abandon).toHaveBeenCalledWith(secondId)
  expect(tasks.tasks.filter(task => task.kind === 'workspace-restore')).toHaveLength(0)
})

it('keeps the pending restore task bound to its request until the new path activates', async () => {
  const pinia = createPinia()
  const repository = useRepositoryStore(pinia)
  const tasks = useBackgroundTasksStore(pinia)
  const begin = vi.spyOn(tasks, 'begin')
  commands.getWorktreeViewState.mockImplementation(() => new Promise(() => {}))
  repository.$patch({ repoPath: '/first-repo', loadState: 'ready', worktreeLoadState: 'ready' })
  const wrapper = mount(GcRepositoryView, { global: { plugins: [pinia], stubs: tabViewStubs } })
  await nextTick()
  const restores = () => begin.mock.calls.filter(([start]) => start.kind === 'workspace-restore')
  expect(restores()).toHaveLength(1)
  repository.repoPath = '/second-repo'
  expect(restores()).toHaveLength(1)
  await nextTick()
  expect(restores()).toHaveLength(2)
  expect(restores().map(([start]) => start.repoPath)).toEqual(['/first-repo', '/second-repo'])
  wrapper.unmount()
})


function pendingFile() {
  let resolve!: (value: { status: 'ok'; data: DiffFile } | { status: 'error'; error: { code: 'git'; message: string } }) => void
  const promise = new Promise<Parameters<typeof resolve>[0]>(done => { resolve = done })
  return { promise, resolve }
}

it('tracks direct diff file reads through supersession, failure and retry success', async () => {
  const first = diffFile
  const second = { ...diffFile, oldPath: 'second.ts', newPath: 'second.ts' }
  const third = { ...diffFile, oldPath: 'third.ts', newPath: 'third.ts' }
  const pinia = createPinia()
  const store = useRepositoryStore(pinia)
  vi.spyOn(store, 'loadDiff').mockResolvedValue()
  const wrapper = mount(GcRepositoryView, {
    global: { plugins: [pinia], stubs: { ...tabViewStubs, GcRepositoryDiffPanel: false } },
  })
  const tasks = useBackgroundTasksStore(pinia)
  const begin = vi.spyOn(tasks, 'begin')
  const abandon = vi.spyOn(tasks, 'abandon')
  const fail = vi.spyOn(tasks, 'fail')
  const settle = vi.spyOn(tasks, 'settle')
  store.$patch({ repoPath: '/repo', loadState: 'ready', workingDiffPath: first.newPath, diffFiles: [first],
    diffFileSummaries: summaries([first, second, third]), diffLoadState: 'ready' })
  await flushPromises()
  await wrapper.get('[data-ui="repo.changes"]').trigger('click')
  const secondRead = pendingFile()
  const thirdRead = pendingFile()
  commands.getDiffFile.mockImplementation((_repo: string, _target: DiffTarget, path: string) => path === second.newPath ? secondRead.promise : thirdRead.promise)
  const secondRequest = store.selectDiffPath(second.newPath)
  await nextTick()
  const directTasks = () => tasks.tasks.filter(task => task.subject === DIFF_COPY.loadingFile)
  expect(directTasks()).toHaveLength(1)
  const secondId = directTasks()[0]!.id
  const thirdRequest = store.selectDiffPath(third.newPath)
  await nextTick()
  expect(abandon).toHaveBeenCalledWith(secondId)
  expect(directTasks()).toHaveLength(1)
  const thirdId = directTasks()[0]!.id
  expect(thirdId).not.toBe(secondId)
  secondRead.resolve({ status: 'ok', data: second })
  thirdRead.resolve({ status: 'error', error: { code: 'git', message: 'third unavailable' } })
  await Promise.all([secondRequest, thirdRequest])
  await flushPromises()
  expect(abandon).toHaveBeenCalledWith(thirdId)
  expect(fail.mock.calls.some(([id]) => id === thirdId)).toBe(false)
  expect(store.diffError?.message).toContain('third unavailable')
  expect(useMessagesStore(pinia).items.filter(item => item.text.includes('third unavailable'))).toHaveLength(1)
  expect(directTasks()).toHaveLength(0)
  const retryRead = pendingFile()
  commands.getDiffFile.mockReturnValue(retryRead.promise)
  const retry = store.selectDiffPath(third.newPath)
  await nextTick()
  const retryId = directTasks()[0]?.id
  expect(retryId).toBeDefined()
  retryRead.resolve({ status: 'ok', data: third })
  await retry
  await flushPromises()
  expect(settle).toHaveBeenCalledWith(retryId)
  expect(begin.mock.calls.filter(([start]) => start.subject === DIFF_COPY.loadingFile)).toHaveLength(3)
  wrapper.unmount()
})

it.each(['commit', 'working'] as const)('keeps the %s diff shell mounted through file loads, stale replies, errors and close', async kind => {
  const first = diffFile
  const second = { ...diffFile, oldPath: 'second.ts', newPath: 'second.ts' }
  const third = { ...diffFile, oldPath: 'third.ts', newPath: 'third.ts', binary: true, hunks: [] }
  const { store, wrapper } = mountView()
  store.$patch({ repoPath: '/repo', commitGraph: [childCommit], commitGraphLayout: graphData([childCommit]).layout,
    selectedSha: kind === 'commit' ? childCommit.sha : null,
    selectedPath: kind === 'commit' ? first.newPath : null,
    commitDiffFiles: kind === 'commit' ? [first] : [],
    commitDiffFileSummaries: summaries([first, second, third]), commitDiffLoadState: 'ready',
    workingDiffPath: kind === 'working' ? first.newPath : null,
    diffFiles: kind === 'working' ? [first] : [],
    diffFileSummaries: summaries([first, second, third]), diffLoadState: 'ready' })
  await flushPromises()
  const panel = wrapper.getComponent(GcRepositoryDiffPanel)
  const element = panel.element
  const slot = wrapper.get('.repo-diff-slot').element
  const height = wrapper.get('.repo-diff-slot').attributes('style')
  const secondLoad = pendingFile()
  const thirdLoad = pendingFile()
  commands.getDiffFile.mockImplementation((_repo: string, _target: DiffTarget, path: string) => path === second.newPath ? secondLoad.promise : thirdLoad.promise)
  const select = (path: string) => kind === 'commit' ? store.selectPath(path) : store.selectDiffPath(path)
  const secondRequest = select(second.newPath)
  await nextTick()
  expect(wrapper.getComponent(GcRepositoryDiffPanel).element).toBe(element)
  expect(wrapper.get('.repo-diff-slot').element).toBe(slot)
  expect(wrapper.get('.repo-diff-slot').attributes('style')).toBe(height)
  expect(panel.props('path')).toBe(second.newPath)
  expect(panel.find('[data-ui="repo.diff.loading"]').exists()).toBe(false)
  expect(panel.text()).not.toMatch(/Loading diff/i)
  expect(panel.findComponent({ name: 'GcVirtualDiff' }).exists()).toBe(false)
  const thirdRequest = select(third.newPath)
  await nextTick()
  expect(commands.getDiffFile.mock.calls.filter(call => call[2] === third.newPath)).toHaveLength(1)
  expect(commands.getDiffFile.mock.calls.filter(call => call[2] === second.newPath)).toHaveLength(1)
  thirdLoad.resolve({ status: 'ok', data: third })
  secondLoad.resolve({ status: 'ok', data: second })
  await Promise.all([secondRequest, thirdRequest])
  await flushPromises()
  expect(panel.props('path')).toBe(third.newPath)
  expect(panel.props('file')).toEqual(third)
  expect(panel.element).toBe(element)
  const failed = pendingFile()
  commands.getDiffFile.mockReturnValue(failed.promise)
  const failedRequest = select(second.newPath)
  await nextTick()
  failed.resolve({ status: 'error', error: { code: 'git', message: 'selected file unavailable' } })
  await failedRequest
  await flushPromises()
  expect(panel.props('path')).toBe(second.newPath)
  expect(panel.find('[data-ui="repo.diff.loading"]').exists()).toBe(false)
    expect(panel.text()).not.toContain('selected file unavailable')
  expect(panel.props('file')).toBeUndefined()
  expect(wrapper.get('.repo-diff-slot').element).toBe(slot)
  const retry = pendingFile()
  commands.getDiffFile.mockReturnValue(retry.promise)
  const retryRequest = select(second.newPath)
  await nextTick()
  await panel.get('[data-ui="repo.diff.close"]').trigger('click')
  retry.resolve({ status: 'ok', data: second })
  await retryRequest
  await flushPromises()
  expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(false)
})

it('retains diff geometry while another revision lists files, and removes it for an empty comparison', async () => {
  const { store, wrapper } = mountView()
  store.$patch({ repoPath: '/repo', commitGraph: [childCommit, rootCommit], commitGraphLayout: graphData([childCommit, rootCommit]).layout, selectedSha: childCommit.sha,
    selectedPath: diffFile.newPath, commitDiffFiles: [diffFile],
    commitDiffFileSummaries: summaries([diffFile]), commitDiffLoadState: 'ready' })
  await flushPromises()
  const panel = wrapper.getComponent(GcRepositoryDiffPanel)
  const element = panel.element
  let finish!: (value: { status: 'ok'; data: [] }) => void
  commands.listDiffFiles.mockReturnValue(new Promise(done => { finish = done }))
  const request = store.selectCommit(rootCommit.sha)
  await nextTick()
  expect(wrapper.getComponent(GcRepositoryDiffPanel).element).toBe(element)
  expect(panel.props('path')).toBe(DIFF_COPY.heading)
  expect(panel.props('comparison')).toContain(rootCommit.sha)
  expect(panel.find('[data-ui="repo.diff.loading"]').exists()).toBe(false)
  expect(panel.props('file')).toBeUndefined()
  finish({ status: 'ok', data: [] })
  await request
  await flushPromises()
  expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(false)
  store.$patch({ repoPath: null })
  await nextTick()
  expect(wrapper.find('.repo-diff-slot').exists()).toBe(false)
})


it('does not reopen an intentionally closed pane when a revision listing completes', async () => {
  const { store, wrapper } = mountView()
  store.$patch({ repoPath: '/repo', commitGraph: [childCommit, rootCommit], commitGraphLayout: graphData([childCommit, rootCommit]).layout, selectedSha: childCommit.sha,
    selectedPath: diffFile.newPath, commitDiffFiles: [diffFile],
    commitDiffFileSummaries: summaries([diffFile]), commitDiffLoadState: 'ready' })
  await flushPromises()
  let finish!: (value: { status: 'ok'; data: ReturnType<typeof summaries> }) => void
  commands.listDiffFiles.mockReturnValue(new Promise(done => { finish = done }))
  commands.getDiffFile.mockResolvedValue({ status: 'ok', data: diffFile })
  const request = store.selectCommit(rootCommit.sha)
  await nextTick()
  await wrapper.get('[data-ui="repo.diff.close"]').trigger('click')
  finish({ status: 'ok', data: summaries([diffFile]) })
  await request
  await flushPromises()
  expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(false)
  wrapper.getComponent(GcCommitDetailPanel).vm.$emit('selectFile', diffFile.newPath)
  await nextTick()
  expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(true)
})

it('shows the requested working file while the status selection is still listing its comparison', async () => {
  const { store, wrapper } = mountView()
  store.$patch({ repoPath: '/repo', workingDiffPath: diffFile.newPath, diffFiles: [diffFile],
    diffFileSummaries: summaries([diffFile]), diffLoadState: 'ready' })
  await flushPromises()
  const element = wrapper.getComponent(GcRepositoryDiffPanel).element
  let finish!: (value: { status: 'ok'; data: ReturnType<typeof summaries> }) => void
  commands.listDiffFiles.mockReturnValue(new Promise(done => { finish = done }))
  wrapper.getComponent(GcRepositoryStatusPanel).vm.$emit('select', 'pending.ts', 'staged')
  await nextTick()
  const panel = wrapper.getComponent(GcRepositoryDiffPanel)
  expect(panel.element).toBe(element)
  expect(panel.props('path')).toBe('pending.ts')
  expect(panel.props('comparison')).toBe(DIFF_COPY.indexToHead)
  expect(panel.find('[data-ui="repo.diff.loading"]').exists()).toBe(false)
  expect(panel.props('file')).toBeUndefined()
  finish({ status: 'ok', data: [] })
  await flushPromises()
  expect(wrapper.findComponent(GcRepositoryDiffPanel).exists()).toBe(false)
})

describe('remote worktree inspection and submodule coherence', () => {
  const PARENT_ENDPOINT = 'remote://17-session_a_1234567-incarnation_12345/grant_parent_12345'
  const CHILD_ENDPOINT = 'remote://17-session_a_1234567-incarnation_12345/grant_child_123456'
  const REMOTE_WT_PATH = '/remote/worktree'






})
