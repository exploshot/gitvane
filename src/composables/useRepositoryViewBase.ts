import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { commitDiffTarget, isWorkingDiffTarget } from '@/composables/useDiffTarget'
import { storeToRefs } from 'pinia'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { matchesKeyboardShortcut, REFRESH_REPOSITORY_SHORTCUT, STAGE_SELECTED_FILE_SHORTCUT, UNSTAGE_SELECTED_FILE_SHORTCUT } from '@/constants/keyboardShortcuts'
import type GcCommitComposer from '@/components/organisms/GcCommitComposer.vue'
import type { SaveWorkingFile } from '@/composables/useWorkingFileEditor'
import type GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import type GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import type { GraphRevealTarget } from '@/composables/useGraphDisplayRows'
import { useClock } from '@/composables/useClock'
import { diffFilePath } from '@/composables/useDiffStats'
import { useDiffFileStats } from '@/composables/useDiffFileStats'
import { canonicalRepositoryPath } from '@/composables/useRepositoryPath'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'
import { isSchedulerSaturated } from '@/utils/ipcError'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useOpenRepository } from '@/composables/useOpenRepository'
import { useRecentRepositories } from '@/composables/useRecentRepositories'
import { useCompactWidth } from '@/composables/useCompactWidth'
import { useWorkingTreeRows, workingTreeRowKey } from '@/composables/useWorkingTreeRows'
import { useSubmodules } from '@/composables/useSubmodules'
import { SUBMODULE_COPY, SUBTREE_ADD_ACTION_KEY, SUBTREE_PULL_ACTION_KEY_PREFIX } from '@/constants/submodules'
import { useWorktreeInspection } from '@/composables/useWorktreeInspection'
import { useRepositoryStatusTasks } from '@/composables/useRepositoryStatusTasks'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import type { NormalizedWorktreeViewState } from '@/composables/useWorktreeViewPersistence'
import type { HistoryScrollAnchor } from '@/composables/historyScrollAnchor'
import { DIFF_COPY } from '@/constants/diff'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import { DEFAULT_REPOSITORY_SURFACE } from '@/constants/repositoryView'
import { REPOSITORY_HEADER_COMPACT_BELOW_PX } from '@/constants/repositoryHeader'
import { REPO_LAYOUT, REPO_PANE_FOCUS, REPO_DIFF_RETURN_FOCUS, RESIZE_HANDLE_MIN_HIT_AREA_PX, WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import type { WorkingComparison } from '@/constants/repositoryWorkbench'
import { REFRESH_COPY, REPOSITORY_UNAVAILABLE_ERROR_CODES, REPOSITORY_UNAVAILABLE_REASON_COPY, WORKTREE_MISSING_ERROR_CODES } from '@/constants/repositoryRefresh'
import { REPOSITORY_INSPECTOR_COPY } from '@/constants/repositoryInspector'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { registerRepositorySurface, subscribeRepositoryPalette } from '@/composables/repositoryPaletteEvents'
import { useStashStore } from '@/stores/stash'
import { useWorkspaceStore } from '@/stores/workspace'
import { useRepositoryIntegration } from '@/composables/useRepositoryIntegration'
import { useRepositoryStash } from '@/composables/useRepositoryStash'

export function useRepositoryViewBase(persistence: {
  clearNotice: () => void
  interact: (event?: Event) => void
  restoreScroll: (state: Pick<NormalizedWorktreeViewState, 'graphScrollAnchor' | 'diffScrollTop' | 'diffScrollLeft'>, current: () => boolean) => Promise<void>
}) {
const repository = useRepositoryStore()
const historyPurge = useHistoryPurgeStore()
const messageStore = useMessagesStore()
const { repoPath, selectedSha, selectedPath, selectedDiffFile, commitDiffLoadState, commitDiffError, status,
  diffFiles, diffFileSummaries, workingDiffPath, diffTarget, diffLoadState, diffError, stagingError, stagingPending, discardConfirmation } = storeToRefs(repository)
const {
  integrationConflicts, branchIntegration, integrationConflictPath, integrationConflictSourcePath, inspectRecoveredIntegration, inspectIntegrationConflicts, continueIntegrationRebase, abortIntegrationRebase, continueIntegrationMerge, abortIntegrationMerge, modes, rebase, operation, rebaseMode, selectedShas, rangeEnd, compareSha, clearComparison, toggleCommitSha, selectCommitRange, compareSelected, resolveOperation, continueOperation, abortOperation, selectView,
} = useRepositoryIntegration()
watch(() => [repoPath.value, repository.refreshError?.code, repository.refreshError?.message] as const, ([path, code, failure]) => {
  if (path === null || failure === undefined || code !== undefined && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(code)) return
  messageStore.add({ key: `${path}:${failure}`, severity: 'error', source: SHELL_COPY.repository, text: failure,
    action: { label: REFRESH_COPY.retry, run: refresh } })
}, { immediate: true })
watch(() => [repoPath.value, repository.error?.code, repository.error?.message, repository.graphLoadError?.code, repository.graphLoadError?.message] as const,
  ([path, code, loadFailure, graphCode, graphFailure]) => {
    if (path === null) return
    for (const failure of new Set([(code !== undefined && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(code))
      || (repository.branchLoadError !== null && loadFailure === repository.branchLoadError.message) ? undefined : loadFailure,
      graphCode !== undefined && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(graphCode) ? undefined : graphFailure])) {
      if (failure) messageStore.add({ key: `${path}:${failure}`, severity: 'error', source: SHELL_COPY.repository, text: failure })
    }
  }, { immediate: true })
watch(() => stagingError.value?.message, failure => {
  if (failure && (repository.stagingError === null || !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.stagingError.code))
    && !repository.stagingBatch.pending) messageStore.add({ key: `${repoPath.value}:${failure}`, severity: 'error', source: SHELL_COPY.repository, text: failure })
})
watch(() => branchIntegration.error, failure => {
  if (failure && (branchIntegration.mergeRequest !== null || branchIntegration.rebaseRequest !== null)) {
    messageStore.add({ key: `${repoPath.value}:${failure}`, severity: 'error', source: SHELL_COPY.repository, text: failure })
  }
})
useBackgroundStatusTask({ kind: 'component-progress', active: () => repoPath.value !== null && repository.loadState === 'ready'
  && !repository.remoteEntriesLoaded && repository.remoteEntriesError === null,
  repoPath: () => repoPath.value, subject: () => copy.remoteLoading,
  failure: () => repository.remoteEntriesError?.code === 'scheduler_saturated' ? null : repository.remoteEntriesError?.message ?? null })
const shell = useShellStore()
const { repositorySurface: surface, managingWorktrees } = storeToRefs(shell)
const workspace = useWorkspaceStore()
const navigation = useRepositoryNavigation()
const picker = useOpenRepository()
const recentRepositories = useRecentRepositories()
const sessionGrantRequired = computed(() => repository.error?.code === 'repository_not_in_session')
const remoteRepository = computed(() => isRemoteRepository(repoPath.value))
const recentUnavailableReason = computed(() => {
  const availability = recentRepositories.repositories.find(entry => entry.path === repoPath.value)?.availability
  return availability !== undefined && availability !== 'available' ? REPOSITORY_UNAVAILABLE_REASON_COPY[availability] : null
})
const repositoryFailure = computed(() => {
  const failure = repository.loadState === 'error' ? repository.error
    : repository.refreshState === 'error' ? repository.refreshError : null
  return failure
})
const repositoryUnavailable = computed(() => recentUnavailableReason.value !== null || (sessionGrantRequired.value && remoteRepository.value)
  || (repositoryFailure.value !== null && repositoryFailure.value !== undefined
    && !sessionGrantRequired.value && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repositoryFailure.value.code)))
async function removeUnavailableRepository(): Promise<void> {
  const path = repoPath.value
  if (path === null) return
  const removed = recentRepositories.removeRepository(path)
  if (removed !== null) {
    await recentRepositories.flush()
    if (recentRepositories.storageUnavailable) {
      recentRepositories.rollbackFailedMutation(path, 'remove')
      toasts.show({ key: `unavailable-repository:${path}`, kind: 'error', message: REPOSITORY_COPY.removeUnavailableFailed })
      return
    }
  }
  if (workspace.activeTabId !== null) navigation.closeTab(workspace.activeTabId)
}
async function reopenRepository(): Promise<void> {
  const path = repoPath.value
  if (path !== null) await picker.openRepository(path)
}
const inspection = useWorktreeInspection()
const { path: inspectionPath, operationPath: inspectionOperationPath, comparison: inspectionComparison, entries: inspectionFiles,
  selectedPath: inspectionSelectedPath, row: inspectionRow, error: inspectionError, loading: inspectionLoading } = inspection
const toasts = useToastStore()
const submodules = useSubmodules()
const stashStore = useStashStore()
const { entries: submoduleEntries, issues: submoduleIssues, truncation: submoduleTruncation, listState: submoduleListState,
  listError: submoduleListError, selectedPath: submodulePath, selectedEntry: submoduleEntry,
  inspection: submoduleInspection, inspectState: submoduleInspectState, inspectError: submoduleInspectError,
  openable: submoduleOpenable, subtrees: submoduleSubtrees, subtreeComplete: submoduleSubtreeComplete, subtreeState: submoduleSubtreeState,
  subtreeError: submoduleSubtreeError, actionError: submoduleActionError } = submodules
const submoduleActionPending = computed(() => submodulePath.value !== null && submodules.isActionPending(submodulePath.value))
useRepositoryStatusTasks(inspection, submodules, submoduleActionPending)
const isSubtreePullPending = (prefix: string): boolean => submodules.isActionPending(`${SUBTREE_PULL_ACTION_KEY_PREFIX}${prefix}`)
const isAddSubtreePending = computed(() => submodules.isActionPending(SUBTREE_ADD_ACTION_KEY))
const inspectorContent = ref<HTMLElement | null>(null)
const commitComposer = ref<InstanceType<typeof GcCommitComposer> | null>(null)
const repositoryCommands = ref<InstanceType<typeof GcRepositoryCommands> | null>(null)
const workspaceSidebar = ref<InstanceType<typeof GcWorkspaceSidebar> | null>(null)
const worktreeInitialBranch = ref('')
const inspectedWorktreeOpenError = ref<string | null>(null)
watch(inspectedWorktreeOpenError, failure => {
  if (failure) messageStore.add({ key: `${repoPath.value}:${failure}`, severity: 'error', source: SHELL_COPY.repository, text: failure })
})
const now = useClock()
const leftWidth = ref<number>(REPO_LAYOUT.explorer)
const rightWidth = ref<number>(REPO_LAYOUT.inspector)
const diffHeight = ref<number>(REPO_LAYOUT.diff)
const leftCollapsed = ref(false)
const rightCollapsed = ref(false)
const settingsOpen = ref(false)
const stashSaveDialogOpen = ref(false)
const stashDialogAvailable = computed(() => repoPath.value !== null && repository.loadState === 'ready'
  && !repositoryUnavailable.value
  && (repository.error === null || !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repository.error.code))
  && shell.activeView === 'repository' && surface.value === DEFAULT_REPOSITORY_SURFACE)
let stopStashSave: (() => void) | null = null
let stopRepositorySurface: (() => void) | null = null
onMounted(() => {
  stopRepositorySurface = registerRepositorySurface(shell, kind => repositoryCommands.value !== null
    && (kind !== 'stash' || stashDialogAvailable.value && workspaceSidebar.value !== null
      && repoPath.value !== null && !stashStore.stateFor(repoPath.value).savePending))
  stopStashSave = subscribeRepositoryPalette((owner, kind) => {
    if (owner !== shell || kind !== 'stash' || !stashDialogAvailable.value) return
    settingsOpen.value = false
    stashSaveDialogOpen.value = true
  })
})
watch([repoPath, () => repository.activeTabId, () => repository.loadGeneration, stashDialogAvailable],
  ([path, tabId, generation, available], previous) => {
    if (!available || previous === undefined || path !== previous[0] || tabId !== previous[1] || generation !== previous[2]) {
      stashSaveDialogOpen.value = false
    }
  }, { flush: 'sync' })
onBeforeUnmount(() => {
  stopRepositorySurface?.()
  stopRepositorySurface = null
  stopStashSave?.()
  stopStashSave = null
  stashSaveDialogOpen.value = false
})
const tab = ref<'history' | 'changes'>('history')
const historySearchOpen = ref(false)
const search = ref('')
const explorerQuery = ref('')
const workspaceElement = ref<HTMLElement | null>(null)
const compactHeader = useCompactWidth(workspaceElement, REPOSITORY_HEADER_COMPACT_BELOW_PX)
const graphScrollAnchor = ref<HistoryScrollAnchor | null>(null)
const diffScrollTop = ref(0)
const diffScrollLeft = ref(0)
const graphReveal = ref<GraphRevealTarget | null>(null)
const focused = ref(false)
const diffClosed = ref(false)
const columnsElement = ref<HTMLElement | null>(null)
const columnsHeight = ref<number | null>(null)
watch(columnsElement, (element, _, onCleanup) => {
  columnsHeight.value = element !== null && element.clientHeight > 0 ? element.clientHeight : null
  if (element === null || typeof ResizeObserver === 'undefined') return
  const observer = new ResizeObserver(entries => {
    const entry = entries.find(item => item.target === element)
    if (entry !== undefined && entry.contentRect.height > 0) columnsHeight.value = entry.contentRect.height
  })
  observer.observe(element)
  onCleanup(() => observer.disconnect())
})
const availableDiffHeight = computed(() => columnsHeight.value === null ? REPO_LAYOUT.maxDiff
  : Math.max(REPO_LAYOUT.minDiff, Math.min(REPO_LAYOUT.maxDiff, columnsHeight.value
    - Math.min(REPO_LAYOUT.minGraph, columnsHeight.value * REPO_LAYOUT.graphHeightRatio)
    - REPO_LAYOUT.viewbar - RESIZE_HANDLE_MIN_HIT_AREA_PX)))
const displayedDiffHeight = computed(() => Math.min(diffHeight.value, availableDiffHeight.value))
function returnCollapsedPaneFocus(pane: keyof typeof REPO_PANE_FOCUS): void {
  const selectors = REPO_PANE_FOCUS[pane]
  const region = workspaceElement.value?.querySelector(selectors.pane)
  if (region?.contains(document.activeElement) !== true) return
  void nextTick(() => workspaceElement.value?.querySelector<HTMLElement>(selectors.toggle)?.focus())
}
watch(leftCollapsed, collapsed => { if (collapsed) returnCollapsedPaneFocus('explorer') })
watch(rightCollapsed, collapsed => { if (collapsed) returnCollapsedPaneFocus('inspector') })
const workingPath = ref<string | null>(null)
const workingRowKey = ref<string | null>(null)
const { rows: statusRows } = useWorkingTreeRows()
const workingCounts = useDiffFileStats()
const { stats: workingStats } = workingCounts
watch(() => [repository.activeTabId, repoPath.value, repository.diffGeneration, diffFileSummaries.value, selectedSha.value, inspectionPath.value] as const,
  (current, previous) => {
    if (previous && current.every((value, index) => value === previous[index])) return
    if (!previous || current[0] !== previous[0] || current[1] !== previous[1] || current[4] !== previous[4] || current[5] !== previous[5]) workingCounts.stop()
    else workingCounts.invalidate()
    const path = repoPath.value
    if (path === null || repository.loadState !== 'ready' || repositoryUnavailable.value || selectedSha.value !== null || inspectionPath.value !== null) return
    const owner = repository.activeTabId
    const generation = repository.diffGeneration
    workingCounts.start(path, diffTarget.value, diffFileSummaries.value,
      () => repository.activeTabId === owner && repoPath.value === path && repository.diffGeneration === generation, true)
    if (diffLoadState.value === 'loading') workingCounts.pause()
    else if (diffFiles.value[0] !== undefined) workingCounts.hydrate(diffFiles.value[0])
  }, { immediate: true, flush: 'sync' })
watch(diffLoadState, state => { if (state === 'loading') workingCounts.pause(); else workingCounts.resume() })
watch(diffFiles, files => { if (files[0] !== undefined && diffLoadState.value === 'ready') workingCounts.hydrate(files[0]) })
watch(workingDiffPath, path => { if (path !== null) workingCounts.prioritize([path]) })
const workingFile = computed(() => diffFiles.value.find(file => diffFilePath(file) === workingDiffPath.value))
watch(workingDiffPath, path => { workingPath.value = path })
const file = computed(() => inspectionPath.value !== null ? inspection.selectedFile.value : selectedSha.value !== null ? selectedDiffFile.value : workingFile.value)
const filePath = computed(() => (inspectionPath.value !== null ? inspectionSelectedPath.value
  : selectedSha.value !== null ? selectedPath.value : workingDiffPath.value)
  ?? (file.value === undefined ? null : diffFilePath(file.value)))
const paneLoading = computed(() => inspectionPath.value !== null ? inspectionLoading.value
  : (selectedSha.value !== null ? commitDiffLoadState.value : diffLoadState.value) === 'loading')
const paneError = computed(() => inspectionPath.value !== null ? inspectionError.value
  : selectedSha.value !== null ? commitDiffError.value : diffError.value)
const hydrationStatus = computed(() => ({
  state: inspectionPath.value === null && filePath.value !== null && paneLoading.value && file.value === undefined,
  error: inspectionPath.value === null && !isSchedulerSaturated(paneError.value) ? paneError.value?.message ?? null : null,
}))
const showDiff = computed(() => repoPath.value !== null && !diffClosed.value && (filePath.value !== null
  || (selectedSha.value !== null || inspectionPath.value !== null) && (paneLoading.value || paneError.value !== null)))
const expandedDiff = computed(() => focused.value && showDiff.value)
const canStage = computed(() => inspectionPath.value === null && selectedSha.value === null && isWorkingDiffTarget(diffTarget.value))
const canEditSource = computed(() => canStage.value && diffTarget.value.kind === 'workdirToIndex')
const saveWorkingFile: SaveWorkingFile = (path, content, version) => repository.saveWorkingFile(path, content, version)
const diffContextKey = computed(() => JSON.stringify([repoPath.value,
  inspectionPath.value !== null ? inspectionOperationPath.value : null,
  selectedSha.value,
  inspectionPath.value !== null ? inspectionComparison.value : diffTarget.value]))
const comparisonLabel = computed(() => inspectionPath.value !== null
  ? `${visibleRepositoryText(inspectionRow.value?.worktree.branchName ?? inspectionPath.value)} · ${DIFF_COPY[inspectionComparison.value]}`
  : selectedSha.value !== null ? `${selectedSha.value} · ${copy.history}` : DIFF_COPY[diffTarget.value.kind])
const comparisonTarget = computed(() => inspectionPath.value !== null ? null
  : selectedSha.value === null ? diffTarget.value
    : repository.selectedCommit === undefined ? null : commitDiffTarget(repository.selectedCommit))
const inspectorHeading = computed(() => submodulePath.value !== null ? SUBMODULE_COPY.inspector
  : inspectionPath.value !== null ? copy.worktree
    : selectedSha.value !== null ? REPOSITORY_INSPECTOR_COPY.commitDetails : REPOSITORY_INSPECTOR_COPY.workingChanges)
const inspectorEntries = computed(() => inspectionPath.value !== null ? inspectionFiles.value : diffFileSummaries.value)
const fileQuery = ref('')
const workingComparison = computed<WorkingComparison>(() => inspectionPath.value !== null ? inspectionComparison.value : diffTarget.value.kind === 'indexToHead' ? 'indexToHead' : 'workdirToIndex')
const REPOSITORY_STAGING_SHORTCUT_BLOCKED_SELECTOR = [
  'a[href]', 'button', 'input', 'select', 'textarea', '[role="button"]',
  '[role="link"]', '[role="menuitem"]', '[contenteditable="true"]', '[contenteditable=""]',
].join(', ')
function onWorkspaceStagingShortcut(event: KeyboardEvent): void {
  if (event.defaultPrevented) return
  if (event.target instanceof HTMLInputElement || event.target instanceof HTMLTextAreaElement || event.target instanceof HTMLSelectElement) return
  if (event.target instanceof Element && event.target.closest(REPOSITORY_STAGING_SHORTCUT_BLOCKED_SELECTOR) !== null) return
  if (settingsOpen.value) return
  const unstage = matchesKeyboardShortcut(event, UNSTAGE_SELECTED_FILE_SHORTCUT)
  if (!unstage && !matchesKeyboardShortcut(event, STAGE_SELECTED_FILE_SHORTCUT)) return
  if (!canStage.value || workingDiffPath.value === null) return
  event.preventDefault()
  if (repository.stagingBatch.pending) return
  const verb = unstage ? 'unstage' : 'stage'
  void repository.mutateFile(workingDiffPath.value, verb)
}
function onRefreshShortcut(event: KeyboardEvent): void {
  if (event.defaultPrevented || settingsOpen.value || !matchesKeyboardShortcut(event, REFRESH_REPOSITORY_SHORTCUT)) return
  event.preventDefault()
  void repository.refreshRepository()
}
function onWorkspaceKeydown(event: KeyboardEvent): void {
  persistence.interact(event)
}
onMounted(() => {
  window.addEventListener('keydown', onWorkspaceStagingShortcut)
  window.addEventListener('keydown', onRefreshShortcut)
})
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onWorkspaceStagingShortcut)
  window.removeEventListener('keydown', onRefreshShortcut)
})
watch(() => [repository.activeTabId, repoPath.value, inspectionPath.value], (current, previous) => {
  if (previous && current.every((value, index) => value === previous[index])) return
  fileQuery.value = '' })
const changeCount = computed(() => status.value !== null && stagingError.value === null
  ? status.value.entries.filter(entry => entry.indexStatus !== 'ignored' && entry.worktreeStatus !== 'ignored').length : null)
let historyReturnGeneration = 0
function acceptSelection(): void {
  historyReturnGeneration += 1
  persistence.clearNotice()
}
function rememberHistorySelection(): void {
  if (tab.value !== 'history' || repoPath.value === null || selectedSha.value === null) return
  repository.historySelection = {
    repoPath: repoPath.value, loadGeneration: repository.loadGeneration,
    sha: selectedSha.value, path: selectedPath.value, node: repository.selectedCommit ?? null,
    graphScrollAnchor: graphScrollAnchor.value, diffScrollTop: diffScrollTop.value, diffScrollLeft: diffScrollLeft.value,
  }
}
async function focusCommit(): Promise<void> {
  rememberHistorySelection()
  acceptSelection()
  shell.navigate({ view: 'repository', surface: 'graph' })
  graphReveal.value = null
  inspection.close()
  submodules.clearInspection()
  repository.selectUncommitted()
  tab.value = 'changes'
  rightCollapsed.value = false
  focused.value = false
  void repository.loadDiff(true)
  await nextTick()
  commitComposer.value?.focus()
}
async function showChanges(): Promise<void> {
  rememberHistorySelection()
  acceptSelection()
  graphReveal.value = null
  inspection.close()
  submodules.clearInspection()
  repository.selectUncommitted()
  tab.value = 'changes'
  focused.value = false
  diffClosed.value = false
  await repository.loadDiff()
}
async function showHistory(): Promise<void> {
  if (tab.value === 'history') return
  acceptSelection()
  const request = historyReturnGeneration
  const owner = repository.activeTabId
  const saved = repository.historySelection
  graphReveal.value = null
  tab.value = 'history'
  focused.value = false
  if (saved === null || saved.repoPath !== repoPath.value || saved.loadGeneration !== repository.loadGeneration) return
  const current = () => request === historyReturnGeneration && repository.activeTabId === owner
    && repoPath.value === saved.repoPath && repository.loadGeneration === saved.loadGeneration
    && tab.value === 'history' && selectedSha.value === saved.sha
    && inspectionPath.value === null && submodulePath.value === null
  if (saved.node !== null) repository.rememberIndexedCommit(saved.node, owner)
  if (!repository.commitGraph.some(node => node.sha === saved.sha) && !repository.indexedCommits.some(node => node.sha === saved.sha)) {
    graphReveal.value = { kind: 'commit', sha: saved.sha }
    repository.selectedSha = saved.sha
    return
  }
  await repository.selectCommit(saved.sha, owner)
  if (!current()) return
  if (saved.path !== null && repository.commitDiffFileSummaries.some(file => diffFilePath(file) === saved.path)) {
    await repository.selectPath(saved.path, owner)
    if (!current()) return
  }
  graphScrollAnchor.value = saved.graphScrollAnchor
  diffScrollTop.value = saved.diffScrollTop
  diffScrollLeft.value = saved.diffScrollLeft
  await persistence.restoreScroll(saved, current)
}
function createBranchAt(sha: string): void { repositoryCommands.value?.openBranch(sha) }
async function checkoutBranch(target: string): Promise<void> { await repository.checkoutBranch(target) }
function createWorktreeFromBranch(branch: string): void {
  worktreeInitialBranch.value = branch
  managingWorktrees.value = true
}
watch(managingWorktrees, (managing) => { if (!managing) worktreeInitialBranch.value = '' })
async function inspectWorktree(path: string, reveal = false): Promise<void> {
  acceptSelection()
  submodules.clearInspection()
  graphReveal.value = reveal ? { kind: 'worktree', path } : null
  if (reveal) search.value = ''
  tab.value = 'history'
  focused.value = false
  diffClosed.value = false
  rightCollapsed.value = false
  if (repoPath.value !== null && canonicalRepositoryPath(path) === canonicalRepositoryPath(repoPath.value)) {
    inspection.close()
    repository.selectUncommitted()
    await repository.loadDiff()
    return
  }
  await inspection.inspect(path)
  if (inspectionPath.value === path && inspectionError.value !== null && WORKTREE_MISSING_ERROR_CODES.has(inspectionError.value.code)) {
    inspection.close()
    repository.selectUncommitted()
    await repository.loadWorktrees()
  }
}
async function selectStatusFile(path: string, group: RepositoryStatusGroup): Promise<void> {
  acceptSelection()
  submodules.clearInspection()
  repository.setDiffTarget({ kind: group === 'staged' ? 'indexToHead' : 'workdirToIndex' })
  workingPath.value = path
  workingRowKey.value = workingTreeRowKey(group, path)
  diffClosed.value = false
  await repository.loadDiff(false, null, path)
}
function selectWorkingFile(path: string): void {
  const staged = diffTarget.value.kind === 'indexToHead'
  workingPath.value = path
  void repository.selectDiffPath(path)
  workingRowKey.value = statusRows.value
    .find(row => row.entry.path === path && (row.group === 'staged') === staged)?.key ?? null
  diffClosed.value = false
}
async function selectChangesFile(path: string, comparison: WorkingComparison): Promise<void> {
  acceptSelection()
  diffClosed.value = false
  if (comparison === workingComparison.value) {
    if (inspectionPath.value !== null) selectInspectedFile(path)
    else selectWorkingFile(path)
    return
  }
  if (inspectionPath.value !== null) {
    await inspection.inspect(inspectionPath.value, { comparison, selectedPath: path })
  } else {
    repository.setDiffTarget({ kind: comparison })
    await repository.loadDiff(false, null, path)
  }
}
async function ignoreWorkingFile(path: string): Promise<void> {
  if (inspectionPath.value !== null) return
  await repository.ignoreFile(path)
}
function mutateWorkingFile(path: string, verb: 'stage' | 'unstage'): Promise<boolean> {
  return repository.mutateFile(path, verb)
}
function mutateWorkingFiles(paths: readonly string[], verb: 'stage' | 'unstage'): Promise<void> {
  return repository.mutateFiles(paths, verb)
}
function selectInspectedFile(path: string): void { void inspection.selectFile(path); diffClosed.value = false }
function selectRef(sha: string): void {
  acceptSelection()
  stashPreview.value = null
  inspection.close()
  submodules.clearInspection()
  tab.value = 'history'
  focused.value = false
  diffClosed.value = false
  search.value = ''
  graphReveal.value = { kind: 'commit', sha }
  const loaded = repository.commitGraph.some(node => node.sha === sha) || repository.indexedCommits.some(node => node.sha === sha)
  if (!loaded) {
    repository.resetCommitDiff()
    repository.selectedSha = sha
  } else if (repository.selectedSha !== sha || repository.commitDiffLoadState === 'error' || repository.commitDiffLoadState === 'idle') {
    void repository.selectCommit(sha)
  }
}
function openStackHistory(sha: string): void {
  selectView('graph')
  selectRef(sha)
}
async function openStackDiff(oldSha: string, newSha: string): Promise<void> {
  repository.setDiffTarget({ kind: 'treeToTree', oldSha, newSha })
  selectView('compare')
  await repository.loadDiff()
}
function inspectSubmodule(path: string): void {
  acceptSelection()
  rightCollapsed.value = false
  void submodules.select(path)
}
function retrySubmodule(): void {
  if (submodulePath.value !== null) void submodules.select(submodulePath.value)
}
async function openSubmodule(workdirPath: string): Promise<void> {
  const parentTabId = workspace.activeTabId
  if (parentTabId === null || submodulePath.value === null || !submodules.openable.value
    || submodules.checkout.value?.workdirPath !== workdirPath || repoPath.value === null) return
  const failure = await navigation.openSubmodule(repoPath.value, workdirPath, parentTabId)
  if (failure !== null) messageStore.add({ key: `submodule-open:${repoPath.value}`,
    severity: 'error', source: SUBMODULE_COPY.inspector, text: failure.message })
}
async function openInspectedWorktree(): Promise<void> {
  const worktreePath = inspectionPath.value
  if (worktreePath === null || repoPath.value === null) return
  inspectedWorktreeOpenError.value = null
  const failure = await navigation.openWorktree(repoPath.value, worktreePath)
  if (failure !== null) inspectedWorktreeOpenError.value = failure.message
}
function initSubmodule(): void {
  if (submodulePath.value !== null) void submodules.initSubmodule(submodulePath.value)
}
function syncSubmoduleUrl(): void {
  if (submodulePath.value !== null) void submodules.syncSubmoduleUrl(submodulePath.value)
}
function updateSubmodule(): void {
  if (submodulePath.value !== null) void submodules.updateSubmoduleToRecordedCommit(submodulePath.value)
}
function removeSubmodule(): void {
  if (submodulePath.value !== null) void submodules.removeSubmodule(submodulePath.value)
}
function pullSubtree(prefix: string, remoteUrl: string, gitRef: string, squash: boolean): void {
  void submodules.pullSubtree(prefix, remoteUrl, gitRef, squash)
}
function addSubtree(prefix: string, remoteUrl: string, gitRef: string, squash: boolean): void {
  void submodules.addSubtree(prefix, remoteUrl, gitRef, squash)
}
const {
  stashEntries, stashListState, stashListError, stashMutationError, isSaveStashPending, isStashActionPending, saveStash, applyStash, popStash, dropStash, stashPreview, stashPreviewPart, activeStashPreview, showStashPart, selectStash,
} = useRepositoryStash(inspection, submodules, diffClosed, repositoryUnavailable)
const parentTab = computed(() => workspace.activeTabId === null ? null : workspace.parentTabFor(workspace.activeTabId))
function backToParent(): void {
  const parent = parentTab.value
  if (parent !== null) navigation.activateTab(parent.id)
}
watch(() => [repository.activeTabId, repository.activeTabEpoch, repoPath.value, repository.loadGeneration, repository.refreshRevision,
  repository.loadState, repositoryUnavailable.value] as const,
  (current, previous) => {
    if (previous && current.every((value, index) => value === previous[index])) return
    if (repoPath.value === null || repository.loadState !== 'ready' || repositoryUnavailable.value) return
    void submodules.reload()
  }, { immediate: true })
function closeDiff(): void {
  const restoreFocus = workspaceElement.value?.querySelector(REPO_DIFF_RETURN_FOCUS.diff)?.contains(document.activeElement) === true
  diffClosed.value = true
  focused.value = false
  if (!restoreFocus) return
  void nextTick(() => {
    const selected = tab.value === 'changes' ? REPO_DIFF_RETURN_FOCUS.workingFile
      : !rightCollapsed.value ? REPO_DIFF_RETURN_FOCUS.historicalFile : null
    const selectedElement = selected === null ? null : workspaceElement.value?.querySelector<HTMLElement>(selected)
    const target = selectedElement ?? workspaceElement.value?.querySelector<HTMLElement>(REPO_DIFF_RETURN_FOCUS[tab.value])
    target?.focus()
  })
}
async function retryInspection(): Promise<void> {
  const path = inspectionPath.value
  if (path === null || inspectionLoading.value) return
  const owner = repository.activeTabId
  const generation = repository.loadGeneration
  await inspection.inspect(path, { comparison: inspectionComparison.value, selectedPath: inspectionSelectedPath.value })
  if (inspectionPath.value === path && repository.activeTabId === owner && repository.loadGeneration === generation
    && !inspectionLoading.value && inspectionError.value === null) persistence.clearNotice()
}
async function retryDiff(): Promise<void> {
  if (inspectionPath.value !== null) await retryInspection()
  else if (selectedSha.value !== null) await repository.retryCommitDiff()
  else if (diffLoadState.value === 'error') await repository.loadDiff(true)
}
async function refresh(): Promise<void> {
  const owner = repository.activeTabId
  const path = repoPath.value
  if (path === null) return
  const sha = selectedSha.value
  const generation = repository.loadGeneration
  const diffGeneration = repository.commitDiffGeneration
  const retryHistory = commitDiffLoadState.value === 'error' && sha !== null
  await repository.refreshRepository(owner)
  const live = repository.resolveTab(owner)
  if (retryHistory && (owner !== null || repository.activeTabId === null) && live !== null
    && live.state.repoPath === path && live.handles.loadGeneration === generation
    && live.handles.commitDiffGeneration === diffGeneration && live.state.selectedSha === sha) await repository.retryCommitDiff(owner)
}
return {
  repository, historyPurge, workspace, picker, sessionGrantRequired, remoteRepository, recentUnavailableReason, repositoryFailure, repositoryUnavailable, removeUnavailableRepository, reopenRepository, inspection,
  toasts, submodules, submoduleActionPending, isSubtreePullPending, isAddSubtreePending, inspectorContent, commitComposer, repositoryCommands, workspaceSidebar, worktreeInitialBranch, now, leftWidth,
  rightWidth, diffHeight, leftCollapsed, rightCollapsed, settingsOpen, stashSaveDialogOpen, tab, historySearchOpen, search, explorerQuery, workspaceElement, compactHeader,
  graphScrollAnchor, diffScrollTop, diffScrollLeft, graphReveal, focused, diffClosed, columnsElement, availableDiffHeight, displayedDiffHeight, workingPath, workingRowKey, workingCounts,
  file, filePath, paneLoading, paneError, hydrationStatus, showDiff, expandedDiff, canStage, canEditSource, saveWorkingFile, diffContextKey, comparisonLabel,
  comparisonTarget, inspectorHeading, inspectorEntries, fileQuery, workingComparison, onWorkspaceKeydown, changeCount, acceptSelection, focusCommit, showChanges, showHistory, createBranchAt,
  checkoutBranch, createWorktreeFromBranch, inspectWorktree, selectStatusFile, selectChangesFile, ignoreWorkingFile, mutateWorkingFile, mutateWorkingFiles, selectRef, openStackHistory, openStackDiff, inspectSubmodule,
  retrySubmodule, openSubmodule, openInspectedWorktree, initSubmodule, syncSubmoduleUrl, updateSubmodule, removeSubmodule, pullSubtree, addSubtree, parentTab, backToParent, closeDiff,
  retryInspection, retryDiff, refresh, repoPath, selectedSha, selectedPath, commitDiffLoadState, commitDiffError, status, diffFileSummaries, workingDiffPath, diffTarget,
  diffLoadState, diffError, stagingPending, discardConfirmation, surface, managingWorktrees, integrationConflicts, branchIntegration, integrationConflictPath, integrationConflictSourcePath, inspectRecoveredIntegration, inspectIntegrationConflicts,
  continueIntegrationRebase, abortIntegrationRebase, continueIntegrationMerge, abortIntegrationMerge, modes, rebase, operation, rebaseMode, selectedShas, rangeEnd, compareSha, clearComparison,
  toggleCommitSha, selectCommitRange, compareSelected, resolveOperation, continueOperation, abortOperation, selectView, inspectionPath, inspectionOperationPath, inspectionComparison, inspectionFiles, inspectionSelectedPath,
  inspectionRow, inspectionError, inspectionLoading, submoduleEntries, submoduleIssues, submoduleTruncation, submoduleListState, submoduleListError, submodulePath, submoduleEntry, submoduleInspection, submoduleInspectState,
  submoduleInspectError, submoduleOpenable, submoduleSubtrees, submoduleSubtreeComplete, submoduleSubtreeState, submoduleSubtreeError, submoduleActionError, stashEntries, stashListState, stashListError, stashMutationError, isSaveStashPending,
  isStashActionPending, saveStash, applyStash, popStash, dropStash, stashPreviewPart, activeStashPreview, showStashPart, selectStash, statusRows, workingStats,

}
}
