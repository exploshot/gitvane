<script setup lang="ts">
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { TOAST_COPY, useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { commitDiffTarget, isWorkingDiffTarget } from '@/composables/useDiffTarget'
import { storeToRefs } from 'pinia'
import { computed, nextTick, onBeforeUnmount, onMounted, ref, shallowRef, useId, watch } from 'vue'

import GcMenuButton from '@/components/atoms/GcMenuButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import { REPOSITORY_COPY, REPOSITORY_UNAVAILABLE_COPY, SHELL_COPY } from '@/constants/copy'
import GcWorkspaceToolbar from '@/components/molecules/GcWorkspaceToolbar.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcResizeHandle from '@/components/atoms/GcResizeHandle.vue'
import GcDiscardConfirmation from '@/components/molecules/GcDiscardConfirmation.vue'
import GcRemoteConnectionBanner from '@/components/organisms/GcRemoteConnectionBanner.vue'
import GcRepositoryOperationBanner from '@/components/molecules/GcRepositoryOperationBanner.vue'
import GcRepositoryViewSwitcher from '@/components/molecules/GcRepositoryViewSwitcher.vue'
import { matchesKeyboardShortcut, REFRESH_REPOSITORY_SHORTCUT, STAGE_SELECTED_FILE_SHORTCUT, UNSTAGE_SELECTED_FILE_SHORTCUT } from '@/constants/keyboardShortcuts'
import GcRebasePreview from '@/components/organisms/GcRebasePreview.vue'
import GcWorkingChangesLists from '@/components/organisms/GcWorkingChangesLists.vue'
import GcCommitComposer from '@/components/organisms/GcCommitComposer.vue'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcBranchIntegrationDialog from '@/components/organisms/GcBranchIntegrationDialog.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRebaseModeBar from '@/components/organisms/GcRebaseModeBar.vue'
import GcRebasePanel from '@/components/organisms/GcRebasePanel.vue'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'
import GcRepositoryPullRequestsPanel from '@/components/organisms/GcRepositoryPullRequestsPanel.vue'
import GcStackPanel from '@/components/organisms/GcStackPanel.vue'
import GcRepositoryInsights from '@/components/organisms/GcRepositoryInsights.vue'
import GcBranchHealthPanel from '@/components/organisms/GcBranchHealthPanel.vue'
import type { SaveWorkingFile } from '@/composables/useWorkingFileEditor'
import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import GcRepositorySwitchers from '@/components/organisms/GcRepositorySwitchers.vue'
import GcRepositorySettings from '@/components/organisms/GcRepositorySettings.vue'
import GcIssueIntake from '@/components/organisms/GcIssueIntake.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import { HISTORY_PURGE_COPY } from '@/constants/historyPurge'
import { useHistoryPurgeStore } from '@/stores/historyPurge'
import GcSubmoduleInspector from '@/components/organisms/GcSubmoduleInspector.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import GcWorktreeManager from '@/components/organisms/GcWorktreeManager.vue'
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
import { useRepositoryModes } from '@/composables/useRepositoryModes'
import { useRepositoryOperation } from '@/composables/useRepositoryOperation'
import { useWorkingTreeRows, workingTreeRowKey } from '@/composables/useWorkingTreeRows'
import { useSubmodules } from '@/composables/useSubmodules'
import { SUBMODULE_COPY, SUBTREE_ADD_ACTION_KEY, SUBTREE_PULL_ACTION_KEY_PREFIX } from '@/constants/submodules'
import { useWorktreeInspection } from '@/composables/useWorktreeInspection'
import { useWorktreeViewPersistence } from '@/composables/useWorktreeViewPersistence'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { normalizeExplorerExpansions } from '@/composables/explorerExpansion'
import { WORKTREE_VIEW_SEARCH_MAX_LENGTH } from '@/constants/explorer'
import type { NormalizedWorktreeViewState } from '@/composables/useWorktreeViewPersistence'
import { VIEW_STATE_COPY, VIEW_STATE_MAX_UNSIGNED, VIEW_STATE_RENDER_FRAMES, VIEW_STATE_SELECTORS } from '@/constants/worktreeViewPersistence'
import type { WorktreeViewState } from '@/types/generated/bindings'
import { BRANCH_INTEGRATION_COPY } from '@/constants/branchIntegration'
import { DIFF_COPY } from '@/constants/diff'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import { DEFAULT_REPOSITORY_SURFACE } from '@/constants/repositoryView'
import type { RepositorySurface } from '@/constants/repositoryView'
import { REBASE_MODE_SURFACE, REPOSITORY_HEADER_COMPACT_BELOW_PX, REPOSITORY_HEADER_COPY } from '@/constants/repositoryHeader'
import { REPO_LAYOUT, REPO_PANE_FOCUS, REPO_DIFF_RETURN_FOCUS, RESIZE_HANDLE_MIN_HIT_AREA_PX, WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import type { WorkingComparison } from '@/constants/repositoryWorkbench'
import { REFRESH_COPY, REPOSITORY_LOSS_ERROR_CODES, REPOSITORY_UNAVAILABLE_ERROR_CODES, WORKTREE_MISSING_ERROR_CODES, REPOSITORY_UNAVAILABLE_REASON_COPY } from '@/constants/repositoryRefresh'
import { REPOSITORY_INSPECTOR_COPY } from '@/constants/repositoryInspector'
import { STASH_COPY } from '@/constants/stash'
import { HISTORY_SEARCH_COPY } from '@/constants/historySearch'
import { hunkControlLabel, hunkDiscardText, hunkStageText, stagingKey } from '@/constants/staging'
import { UNATTACHED_TAB_KEY } from '@/constants/workspace'
import { retainOpenWorktreeTabs } from '@/utils/worktreeLoadCache'
import { useRepositoryStore } from '@/stores/repository'
import { useConflictStore } from '@/stores/conflict'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'
import { useRebaseStore } from '@/stores/rebase'
import { useShellStore } from '@/stores/shell'
import { registerRepositorySurface, subscribeRepositoryPalette } from '@/composables/repositoryPaletteEvents'
import { useStashStore } from '@/stores/stash'
import { useWorkspaceStore } from '@/stores/workspace'
import type { RepositoryTabViewRecord, TabId } from '@/stores/workspace'

const repository = useRepositoryStore()
const historyPurge = useHistoryPurgeStore()
const messageStore = useMessagesStore()
const integrationConflicts = useConflictStore()
const branchIntegration = useBranchIntegrationStore()
const { repoPath, selectedSha, selectedPath, selectedDiffFile, commitDiffLoadState, commitDiffError, status,
  diffFiles, diffFileSummaries, workingDiffPath, diffTarget, diffLoadState, diffError, stagingError, stagingPending, discardConfirmation } = storeToRefs(repository)
watch(() => [repoPath.value, repository.refreshError?.code, repository.refreshError?.message] as const, ([path, code, failure]) => {
  if (path === null || failure === undefined || code !== undefined && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(code)) return
  messageStore.add({ key: `${path}:${failure}`, severity: 'error', source: SHELL_COPY.repository, text: failure,
    action: { label: REFRESH_COPY.retry, run: refresh } })
}, { immediate: true })
watch(() => [repoPath.value, repository.error?.code, repository.error?.message, repository.graphLoadError?.code, repository.graphLoadError?.message] as const,
  ([path, code, loadFailure, graphCode, graphFailure]) => {
    if (path === null) return
    for (const failure of new Set([code !== undefined && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(code) ? undefined : loadFailure,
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
    && REPOSITORY_UNAVAILABLE_ERROR_CODES.has(repositoryFailure.value.code)))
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
const integrationConflictPath = ref<string | null>(null)
const integrationConflictSourcePath = ref<string | null>(null)
watch([repoPath, () => repository.loadState], ([path, loadState]) => {
  integrationConflictPath.value = null
  integrationConflictSourcePath.value = null
  branchIntegration.end()
  void branchIntegration.recover(loadState === 'ready' ? path : null)
}, { immediate: true })
async function inspectRecoveredIntegration(index: number): Promise<void> {
  const session = branchIntegration.selectSession(index)
  if (session === null) return
  await inspectIntegrationConflicts(session.worktreePath, session.sourceWorktreePath)
}
async function inspectIntegrationConflicts(path: string, sourceWorktreePath: string | null): Promise<void> {
  const parent = repoPath.value
  if (parent === null) return
  if (sourceWorktreePath !== null || branchIntegration.mergeRequest !== null) {
    integrationConflictPath.value = path
    integrationConflictSourcePath.value = sourceWorktreePath
  } else if (path !== parent && repository.worktreeRows.some(row => row.worktree.path === path)) {
    const failure = await navigation.openWorktree(parent, path)
    if (failure !== null) { branchIntegration.error = failure.message; return }
    integrationConflictPath.value = null
    integrationConflictSourcePath.value = null
  } else {
    integrationConflictPath.value = path === parent ? null : path
    integrationConflictSourcePath.value = null
  }
  shell.navigate({ view: 'repository', surface: 'conflicts' })
}
async function continueIntegrationRebase(): Promise<void> {
  const parent = repoPath.value
  if (parent === null) return
  const outcome = await branchIntegration.continueRebase()
  if (outcome === null) return
  if (outcome.kind === 'conflicted') {
    integrationConflictPath.value = outcome.worktreePath
    integrationConflictSourcePath.value = outcome.sourceWorktreePath
    if (outcome.sourceWorktreePath !== null
      && branchIntegration.rebaseRequest !== null && branchIntegration.rebasePause !== null) {
      await integrationConflicts.loadConflicts(outcome.worktreePath, null,
        { repoPath: parent, sourceWorktreePath: outcome.sourceWorktreePath,
          request: branchIntegration.rebaseRequest, pause: branchIntegration.rebasePause })
    }
    branchIntegration.dismiss()
    return
  }
  integrationConflictPath.value = null
  integrationConflictSourcePath.value = null
  shell.navigate({ view: 'repository', surface: 'graph' })
}
async function abortIntegrationRebase(): Promise<void> {
  if (!await branchIntegration.abortRebase()) return
  integrationConflictPath.value = null
  integrationConflictSourcePath.value = null
  shell.navigate({ view: 'repository', surface: 'graph' })
}
async function continueIntegrationMerge(): Promise<void> {
  if (!await branchIntegration.continueMerge()) return
  integrationConflictPath.value = null
  integrationConflictSourcePath.value = null
  shell.navigate({ view: 'repository', surface: 'graph' })
}
async function abortIntegrationMerge(): Promise<void> {
  if (!await branchIntegration.abortMerge()) return
  integrationConflictPath.value = null
  integrationConflictSourcePath.value = null
  shell.navigate({ view: 'repository', surface: 'graph' })
}
const modes = useRepositoryModes()
const rebase = useRebaseStore()
const operation = useRepositoryOperation()
const rebaseMode = computed(() => surface.value === REBASE_MODE_SURFACE)
const selectedShas = ref<ReadonlySet<string>>(new Set())
const rangeEnd = ref<string | null>(null)
const compareSha = computed(() => {
  if (rangeEnd.value !== null) return rangeEnd.value
  const [partner, extra] = [...selectedShas.value].filter(sha => sha !== selectedSha.value)
  return partner !== undefined && extra === undefined ? partner : null
})
function clearComparison(): void {
  selectedShas.value = new Set()
  rangeEnd.value = null
}
function toggleCommitSha(sha: string): void {
  const next = new Set(selectedShas.value)
  if (selectedSha.value !== null) next.add(selectedSha.value)
  if (next.has(sha)) next.delete(sha)
  else next.add(sha)
  selectedShas.value = next
  rangeEnd.value = null
}
function selectCommitRange(selection: { end: string; shas: readonly string[] }): void {
  selectedShas.value = new Set(selection.shas)
  rangeEnd.value = selection.end
}
watch([() => repository.activeTabId, repoPath, () => repository.loadGeneration], clearComparison)
watch(selectedSha, clearComparison)
function compareSelected(): void {
  const anchor = selectedSha.value
  const partner = compareSha.value
  if (anchor === null || partner === null) return
  clearComparison()
  modes.compareCommits(anchor, partner)
}
async function resolveOperation(): Promise<void> {
  const current = operation.value
  if (current?.kind === 'interactiveRebase') { shell.navigate({ view: 'repository', surface: REBASE_MODE_SURFACE }); return }
  const request = branchIntegration.rebaseRequest ?? branchIntegration.mergeRequest
  const index = request === null || integrationConflictPath.value !== null ? -1 : branchIntegration.sessions.findIndex(session =>
    session.request.sourceRef === request.sourceRef && session.request.targetRef === request.targetRef)
  if (index >= 0) { await inspectRecoveredIntegration(index); return }
  const outcome = branchIntegration.outcome
  if (request !== null && integrationConflictPath.value === null && outcome?.kind === 'conflicted') {
    await inspectIntegrationConflicts(outcome.worktreePath, outcome.sourceWorktreePath)
    return
  }
  shell.navigate({ view: 'repository', surface: 'conflicts' })
}
async function continueOperation(): Promise<void> {
  const current = operation.value
  if (current === null || !current.canContinue) return
  if (current.kind === 'rebase') await continueIntegrationRebase()
  else if (current.kind === 'merge') await continueIntegrationMerge()
  else if (current.kind === 'interactiveRebase' && repoPath.value !== null) await rebase.continuePlan(repoPath.value, repository.activeTabId)
}
async function abortOperation(): Promise<void> {
  const current = operation.value
  if (current === null || !current.canAbort) return
  if (current.kind === 'rebase') await abortIntegrationRebase()
  else if (current.kind === 'merge') await abortIntegrationMerge()
  else if (current.kind === 'interactiveRebase' && repoPath.value !== null) {
    rebase.requestAbort(repoPath.value)
    shell.navigate({ view: 'repository', surface: REBASE_MODE_SURFACE })
  }
}
function selectView(target: RepositorySurface): void {
  if (target === 'conflicts' && operation.value !== null) { void resolveOperation(); return }
  shell.navigate({ view: 'repository', surface: target })
}
const inspection = useWorktreeInspection()
const { path: inspectionPath, operationPath: inspectionOperationPath, comparison: inspectionComparison, entries: inspectionFiles,
  selectedPath: inspectionSelectedPath, row: inspectionRow, error: inspectionError, loading: inspectionLoading } = inspection
useBackgroundStatusTask({ kind: 'component-progress', active: () => inspectionLoading.value,
  repoPath: () => repoPath.value, subject: () => copy.loading,
  identityKey: () => inspectionPath.value, failure: () => isSchedulerSaturated(inspectionError.value) ? null : inspectionError.value?.message ?? null,
  failureCode: () => inspectionError.value?.code ?? null })
const toasts = useToastStore()
const submodules = useSubmodules()
const stashStore = useStashStore()
const { entries: submoduleEntries, issues: submoduleIssues, truncation: submoduleTruncation, listState: submoduleListState,
  listError: submoduleListError, selectedPath: submodulePath, selectedEntry: submoduleEntry,
  inspection: submoduleInspection, inspectState: submoduleInspectState, inspectError: submoduleInspectError,
  openable: submoduleOpenable, subtrees: submoduleSubtrees, subtreeComplete: submoduleSubtreeComplete, subtreeState: submoduleSubtreeState,
  subtreeError: submoduleSubtreeError, actionError: submoduleActionError } = submodules
const submoduleActionPending = computed(() => submodulePath.value !== null && submodules.isActionPending(submodulePath.value))
useBackgroundStatusTask({ kind: 'component-progress', active: () => submoduleListState.value === 'loading',
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.loading,
  failure: () => isSchedulerSaturated(submoduleListError.value) ? null : submoduleListError.value?.message ?? null,
  failureCode: () => submoduleListError.value?.code ?? null })
useBackgroundStatusTask({ kind: 'component-progress', active: () => submoduleInspectState.value === 'loading',
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.loadingInspection,
  identityKey: () => submodulePath.value, failure: () => isSchedulerSaturated(submoduleInspectError.value) ? null : submoduleInspectError.value?.message ?? null,
  failureCode: () => submoduleInspectError.value?.code ?? null })
useBackgroundStatusTask({ kind: 'component-progress', active: () => submoduleSubtreeState.value === 'loading',
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.subtreesLoading,
  failure: () => isSchedulerSaturated(submoduleSubtreeError.value) ? null : submoduleSubtreeError.value?.message ?? null,
  failureCode: () => submoduleSubtreeError.value?.code ?? null })
useBackgroundStatusTask({ kind: 'component-progress', active: () => submoduleActionPending.value,
  repoPath: () => repoPath.value, subject: () => SUBMODULE_COPY.actionPending,
  identityKey: () => submodulePath.value, failure: () => isSchedulerSaturated(submoduleActionError.value) ? null : submoduleActionError.value?.message ?? null,
  failureCode: () => submoduleActionError.value?.code ?? null })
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
const graphScrollTop = ref(0)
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
  viewPersistence.interact(event)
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
  viewPersistence.clearNotice()
}
function rememberHistorySelection(): void {
  if (tab.value !== 'history' || repoPath.value === null || selectedSha.value === null) return
  repository.historySelection = {
    repoPath: repoPath.value, loadGeneration: repository.loadGeneration,
    sha: selectedSha.value, path: selectedPath.value, node: repository.selectedCommit ?? null,
    graphScrollTop: graphScrollTop.value, diffScrollTop: diffScrollTop.value, diffScrollLeft: diffScrollLeft.value,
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
  graphScrollTop.value = saved.graphScrollTop
  diffScrollTop.value = saved.diffScrollTop
  diffScrollLeft.value = saved.diffScrollLeft
  await restoreScroll(saved, current)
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
  if (failure !== null) toasts.show({ key: `submodule-open:${repoPath.value}`, kind: 'error', message: failure.message })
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
const stashRepoState = computed(() => stashStore.stateFor(repoPath.value))
const stashEntries = computed(() => stashRepoState.value.entries)
const stashListState = computed(() => stashRepoState.value.loadState)
const stashListError = computed(() => stashRepoState.value.loadError)
const stashMutationError = computed(() => stashRepoState.value.mutationError)
const isSaveStashPending = computed(() => stashRepoState.value.savePending)
function isStashActionPending(index: number): boolean { return stashStore.isPendingFor(repoPath.value, index) }
watch([repoPath, repositoryUnavailable, () => repository.loadState], ([path, unavailable, loadState]) => {
  if (path !== null && loadState === 'ready' && !unavailable) void stashStore.load(path)
}, { immediate: true })
function saveStash(message: string, includeUntracked: boolean): void {
  if (repoPath.value !== null) void stashStore.save(repoPath.value, message, includeUntracked)
}
function applyStash(index: number, oid: string): void {
  if (repoPath.value !== null) void stashStore.apply(repoPath.value, index, oid, false)
}
function popStash(index: number, oid: string): void {
  if (repoPath.value !== null) void stashStore.pop(repoPath.value, index, oid, false)
}
function dropStash(index: number, oid: string): void {
  if (repoPath.value !== null) void stashStore.drop(repoPath.value, index, oid)
}
type StashPreviewPart = 'tracked' | 'untracked'
interface StashPreview {
  oid: string
  parentOid: string
  untrackedParentOid: string | null
  repoPath: string
  tabId: TabId | null
  loadGeneration: number
}
const stashPreview = shallowRef<StashPreview | null>(null)
const stashPreviewPart = ref<StashPreviewPart>('tracked')
const activeStashPreview = computed(() => {
  const preview = stashPreview.value
  if (preview === null || surface.value !== 'compare' || repoPath.value !== preview.repoPath
    || repository.activeTabId !== preview.tabId || repository.loadGeneration !== preview.loadGeneration) return null
  const target = diffTarget.value
  return (target.kind === 'treeToTree' && target.oldSha === preview.parentOid && target.newSha === preview.oid)
    || (target.kind === 'emptyTreeToTree' && target.newSha === preview.untrackedParentOid) ? preview : null
})
watch([repoPath, () => repository.activeTabId, surface, diffTarget], () => {
  if (activeStashPreview.value === null) stashPreview.value = null
})
watch(selectedSha, () => { stashPreview.value = null })
async function showStashPart(part: StashPreviewPart, useUntrackedWhenEmpty = false): Promise<void> {
  const preview = stashPreview.value
  if (preview === null || repoPath.value !== preview.repoPath || repository.activeTabId !== preview.tabId
    || repository.loadGeneration !== preview.loadGeneration || surface.value !== 'compare') return
  if (part === 'untracked' && preview.untrackedParentOid === null) return
  stashPreviewPart.value = part
  repository.setDiffTarget(part === 'untracked' && preview.untrackedParentOid !== null
    ? { kind: 'emptyTreeToTree', newSha: preview.untrackedParentOid }
    : { kind: 'treeToTree', oldSha: preview.parentOid, newSha: preview.oid })
  const loading = repository.loadDiff()
  const generation = repository.diffGeneration
  await loading
  if (activeStashPreview.value !== preview || repository.diffGeneration !== generation) return
  if (useUntrackedWhenEmpty && part === 'tracked' && preview.untrackedParentOid !== null
    && diffLoadState.value === 'ready' && diffFileSummaries.value.length === 0) await showStashPart('untracked')
}
function selectStash(oid: string, parentOid: string, untrackedParentOid: string | null): void {
  if (repoPath.value === null) return
  submodules.clearInspection()
  inspection.close()
  shell.navigate({ view: 'repository', surface: 'compare' })
  stashPreview.value = { oid, parentOid, untrackedParentOid, repoPath: repoPath.value,
    tabId: repository.activeTabId, loadGeneration: repository.loadGeneration }
  diffClosed.value = false
  void showStashPart('tracked', true)
}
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
    && !inspectionLoading.value && inspectionError.value === null) viewPersistence.clearNotice()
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
watch(() => [repository.activeTabId, selectedSha.value] as const, ([owner, sha], [previousOwner, previousSha]) => {
  if (owner === previousOwner && sha !== previousSha && sha !== null) { inspection.close(); tab.value = 'history'; diffClosed.value = false; focused.value = false }
})
watch(() => repository.commitGraph, commits => {
  if (repository.activeTabId !== viewOwnerTab) return
  const sha = selectedSha.value
  if (sha !== null && !commits.some(commit => commit.sha === sha)) graphReveal.value = { kind: 'commit', sha }
}, { flush: 'sync' })
const reloadedRevision = new Map<TabId, number>()
watch(() => [repository.activeTabId, Object.keys(repository.tabStates)] as const, ([activeTabId, parkedTabIds]) => {
  const openTabIds = activeTabId === null
    ? [...parkedTabIds, UNATTACHED_TAB_KEY]
    : [...parkedTabIds, activeTabId]
  retainOpenWorktreeTabs(reloadedRevision, openTabIds)
}, { immediate: true })
// NGG-150
watch(
  () => [repository.activeTabId, repository.refreshRevision] as const,
  ([tabId, revision]) => {
    const key = tabId ?? UNATTACHED_TAB_KEY
    if (reloadedRevision.get(key) === revision) return
    reloadedRevision.set(key, revision)
    if (inspectionPath.value !== null) void inspection.load(true)
    else if (selectedSha.value === null && diffLoadState.value !== 'idle') void repository.loadDiff(true)
  },
)
let viewOwnerTab = repository.activeTabId
let viewRestoreGeneration = 0
watch(() => [repository.activeTabId, selectedPath.value] as const, ([owner, path], [previousOwner, previousPath]) => {
  if (owner === previousOwner && path !== null && previousPath !== null && path !== previousPath) diffClosed.value = false
})
function snapshotRepositoryView(): RepositoryTabViewRecord {
  return {
    surface: tab.value, search: search.value, graphReveal: graphReveal.value,
    workingPath: workingPath.value, workingRowKey: workingRowKey.value, diffClosed: diffClosed.value,
    explorerWidth: leftWidth.value, inspectorWidth: rightWidth.value, diffHeight: diffHeight.value,
    explorerQuery: explorerQuery.value, graphScrollTop: graphScrollTop.value,
    diffScrollTop: diffScrollTop.value, diffScrollLeft: diffScrollLeft.value,
    explorerCollapsed: leftCollapsed.value, inspectorCollapsed: rightCollapsed.value, focused: focused.value,
  }
}
function applyRepositoryView(view: RepositoryTabViewRecord | null): void {
  tab.value = view?.surface ?? 'history'
  search.value = view?.search ?? ''
  graphReveal.value = view?.graphReveal ?? null
  workingPath.value = view?.workingPath ?? null
  workingRowKey.value = view?.workingRowKey ?? null
  diffClosed.value = view?.diffClosed ?? false
  leftWidth.value = view?.explorerWidth ?? REPO_LAYOUT.explorer
  rightWidth.value = view?.inspectorWidth ?? REPO_LAYOUT.inspector
  diffHeight.value = view?.diffHeight ?? REPO_LAYOUT.diff
  explorerQuery.value = view?.explorerQuery ?? ''
  graphScrollTop.value = view?.graphScrollTop ?? 0
  diffScrollTop.value = view?.diffScrollTop ?? 0
  diffScrollLeft.value = view?.diffScrollLeft ?? 0
  leftCollapsed.value = view?.explorerCollapsed ?? false
  rightCollapsed.value = view?.inspectorCollapsed ?? false
  focused.value = view?.focused ?? false
}
// NGG-151
watch(
  () => [repository.activeTabId, repoPath.value] as const,
  (current, previous) => {
    if (previous && current.every((value, index) => value === previous[index])) return
    const [currentTabId] = current
    const previousTabId = previous?.[0] ?? null
    const generation = ++viewRestoreGeneration
    if (previousTabId !== null && previousTabId !== currentTabId) workspace.setRepositoryView(previousTabId, snapshotRepositoryView())
    viewOwnerTab = currentTabId
    settingsOpen.value = false
    applyRepositoryView(previousTabId === currentTabId || currentTabId === null ? null : workspace.repositoryViewFor(currentTabId))
    void restoreScroll({ graphScrollTop: graphScrollTop.value, diffScrollTop: diffScrollTop.value, diffScrollLeft: diffScrollLeft.value },
      () => generation === viewRestoreGeneration && repository.activeTabId === currentTabId)
  },
)

function scrollPosition(value: number): number { return Math.max(0, Math.min(VIEW_STATE_MAX_UNSIGNED, Math.round(value))) }
function captureScroll(event: Event): void {
  const element = event.target
  if (!(element instanceof HTMLElement)) return
  if (element.matches(VIEW_STATE_SELECTORS.graph)) graphScrollTop.value = scrollPosition(element.scrollTop)
  if (element.matches(VIEW_STATE_SELECTORS.diff)) {
    diffScrollTop.value = scrollPosition(element.scrollTop)
    diffScrollLeft.value = scrollPosition(element.scrollLeft)
  }
}
function captureView(): WorktreeViewState {
  const tabId = workspace.activeTabId
  return {
    worktreePath: repoPath.value ?? '', surface: tab.value, search: search.value, explorerQuery: explorerQuery.value,
    graphReveal: graphReveal.value, selectedSha: selectedSha.value,
    workingPath: selectedSha.value === null ? workingPath.value : selectedPath.value,
    workingRowKey: workingRowKey.value,
    workingComparison: diffTarget.value.kind === 'indexToHead' ? 'indexToHead' : 'workdirToIndex',
    inspection: inspectionPath.value === null ? null : { path: inspectionPath.value, comparison: inspectionComparison.value, selectedPath: inspectionSelectedPath.value },
    graphScrollTop: graphScrollTop.value, diffScrollTop: diffScrollTop.value, diffScrollLeft: diffScrollLeft.value,
    explorerSections: tabId === null ? {} : normalizeExplorerExpansions(workspace.explorerExpansionFor(tabId)),
    layout: { explorerWidth: Math.round(leftWidth.value), inspectorWidth: Math.round(rightWidth.value), diffHeight: Math.round(diffHeight.value),
      explorerCollapsed: leftCollapsed.value, inspectorCollapsed: rightCollapsed.value, diffClosed: diffClosed.value },
  }
}
async function restoreScroll(state: Pick<NormalizedWorktreeViewState, 'graphScrollTop' | 'diffScrollTop' | 'diffScrollLeft'>, current: () => boolean): Promise<void> {
  graphScrollTop.value = state.graphScrollTop
  diffScrollTop.value = state.diffScrollTop
  diffScrollLeft.value = state.diffScrollLeft
  for (let frame = 0; frame < VIEW_STATE_RENDER_FRAMES && current(); frame += 1) {
    await nextTick()
    if (!current()) return
    if (workspaceElement.value?.querySelector(VIEW_STATE_SELECTORS.preparing)) {
      await new Promise<void>(resolve => requestAnimationFrame(() => resolve()))
      continue
    }
    const graph = workspaceElement.value?.querySelector<HTMLElement>(VIEW_STATE_SELECTORS.graph)
    const diff = workspaceElement.value?.querySelector<HTMLElement>(VIEW_STATE_SELECTORS.diff)
    if (graph && graph.clientHeight > 0) { graph.scrollTop = state.graphScrollTop; graph.dispatchEvent(new Event('scroll')) }
    if (diff && diff.clientHeight > 0) { diff.scrollTop = state.diffScrollTop; diff.scrollLeft = state.diffScrollLeft; diff.dispatchEvent(new Event('scroll')) }
    return
  }
}
async function restoreView(state: NormalizedWorktreeViewState, current: () => boolean): Promise<string | null> {
  if (!current()) return null
  const notices = new Set<string>()
  let deferredCommit = false
  const scopedTab = repository.activeTabId
  const worktreeLoadState = repository.worktreeLoadState
  const worktreeRows = repository.worktreeRows
  if (workspace.activeTabId !== null) workspace.restoreExplorerExpansions(workspace.activeTabId, state.explorerSections)
  inspection.close()
  graphReveal.value = null
  search.value = state.search
  explorerQuery.value = state.explorerQuery
  focused.value = false
  workingPath.value = null
  workingRowKey.value = null
  if (state.inspection !== null) {
    repository.selectUncommitted(scopedTab)
    const candidate = worktreeRows.find(row => row.worktree.path === state.inspection?.path)
    if (candidate !== undefined || worktreeLoadState !== 'ready') {
      await inspection.inspect(state.inspection.path, state.inspection)
      if (!current()) return null
      const missingWorktree = inspectionError.value !== null && WORKTREE_MISSING_ERROR_CODES.has(inspectionError.value.code)
        || candidate?.error != null && WORKTREE_MISSING_ERROR_CODES.has(candidate.error.code)
      if (!missingWorktree && inspectionError.value !== null) notices.add(VIEW_STATE_COPY.comparisonUnavailable)
      if (!missingWorktree && (worktreeLoadState !== 'ready' || candidate?.error !== null || inspectionError.value !== null)) notices.add(VIEW_STATE_COPY.worktreeUnavailable(state.inspection.path))
      if (missingWorktree || inspectionError.value !== null && REPOSITORY_LOSS_ERROR_CODES.has(inspectionError.value.code)) {
        inspection.close()
      } else if (inspectionError.value !== null) {
        inspectionSelectedPath.value = state.inspection.selectedPath
      } else if (state.inspection.selectedPath !== null && inspectionFiles.value.some(entry => diffFilePath(entry) === state.inspection?.selectedPath)) {
        inspectionSelectedPath.value = state.inspection.selectedPath
      } else if (state.inspection.selectedPath !== null) {
        inspectionSelectedPath.value = null
        notices.add(VIEW_STATE_COPY.fileUnavailable(state.inspection.selectedPath))
      }
    }
  } else if (state.selectedSha !== null && state.surface === 'history') {
    const knownCommit = repository.commitGraph.some(commit => commit.sha === state.selectedSha)
      || repository.indexedCommits.some(commit => commit.sha === state.selectedSha)
    if (knownCommit) {
      await repository.selectCommit(state.selectedSha, scopedTab)
      if (!current()) return null
      if (repository.commitDiffError !== null) notices.add(VIEW_STATE_COPY.comparisonUnavailable)
      else if (state.workingPath !== null && repository.commitDiffFileSummaries.some(entry => diffFilePath(entry) === state.workingPath)) {
        await repository.selectPath(state.workingPath, scopedTab)
        if (!current()) return null
        if (repository.commitDiffError !== null) notices.add(VIEW_STATE_COPY.comparisonUnavailable)
      } else if (state.workingPath !== null) notices.add(VIEW_STATE_COPY.fileUnavailable(state.workingPath))
    } else {
      repository.resetCommitDiff(scopedTab)
      repository.selectedSha = state.selectedSha
      graphReveal.value = { kind: 'commit', sha: state.selectedSha }
      search.value = ''
      deferredCommit = true
      notices.add(VIEW_STATE_COPY.commitNotLoaded(state.selectedSha))
      if (state.workingPath !== null) notices.add(VIEW_STATE_COPY.comparisonUnavailable)
    }
  } else {
    repository.selectUncommitted(scopedTab)
    repository.setDiffTarget({ kind: state.workingComparison }, scopedTab)
    if (state.surface === 'changes' || state.workingPath !== null) {
      await repository.loadDiff(false, scopedTab, state.workingPath)
      if (!current()) return null
      if (diffError.value !== null) notices.add(VIEW_STATE_COPY.comparisonUnavailable)
      else if (state.workingPath !== null && diffFileSummaries.value.some(entry => diffFilePath(entry) === state.workingPath)) {
        workingPath.value = state.workingPath
        workingRowKey.value = statusRows.value.find(row => row.key === state.workingRowKey && row.entry.path === state.workingPath)?.key ?? null
      } else if (state.workingPath !== null) notices.add(VIEW_STATE_COPY.fileUnavailable(state.workingPath))
    }
  }
  if (!current()) return null
  const clamp = (value: number, min: number, max: number) => Math.max(min, Math.min(max, value))
  leftWidth.value = clamp(state.layout.explorerWidth, REPO_LAYOUT.minExplorer, REPO_LAYOUT.maxExplorer)
  rightWidth.value = clamp(state.layout.inspectorWidth, REPO_LAYOUT.minInspector, REPO_LAYOUT.maxInspector)
  diffHeight.value = clamp(state.layout.diffHeight, REPO_LAYOUT.minDiff, REPO_LAYOUT.maxDiff)
  leftCollapsed.value = state.layout.explorerCollapsed
  rightCollapsed.value = state.layout.inspectorCollapsed
  diffClosed.value = state.layout.diffClosed
  tab.value = state.surface
  if (state.graphReveal !== null && !deferredCommit) {
    const reveal = state.graphReveal
    if (reveal.kind === 'commit') {
      if (!repository.commitGraph.some(commit => commit.sha === reveal.sha) && !repository.indexedCommits.some(commit => commit.sha === reveal.sha)) notices.add(VIEW_STATE_COPY.commitNotLoaded(reveal.sha))
      graphReveal.value = reveal
    } else {
      const row = worktreeRows.find(entry => entry.worktree.path === reveal.path)
      if (worktreeLoadState !== 'ready' || (row !== undefined && row.error !== null)) notices.add(VIEW_STATE_COPY.worktreeUnavailable(reveal.path))
      if (worktreeLoadState !== 'ready' || row !== undefined) graphReveal.value = reveal
    }
  }
  await restoreScroll(state, current)
  return notices.size > 0 ? [...notices].join(' ') : null
}
const viewPersistence = useWorktreeViewPersistence({
  key: computed(() => repoPath.value === null ? null : JSON.stringify([repository.activeTabId, repoPath.value, repository.loadGeneration])),
  path: repoPath,
  ready: computed(() => repository.loadState === 'ready' && ['ready', 'error'].includes(repository.worktreeLoadState)),
  capture: captureView,
  restore: restoreView,
})
const { restoring: restoringView, error: viewStateError, notice: viewStateNotice } = viewPersistence
useBackgroundStatusTask({
  kind: 'workspace-restore',
  status: () => ({ state: restoringView.value, error: viewPersistence.restoreFailure.value,
    cancelled: viewPersistence.restoreOutcome.value === 'cancelled' }),
  repoPath: () => viewPersistence.restoreTask.value?.path ?? null,
  identityKey: () => viewPersistence.restoreTask.value === null ? null
    : JSON.stringify([repository.activeTabId, viewPersistence.restoreTask.value.path]),
})
watch(() => [workspace.commitRevealRequest, repository.activeTabId, repoPath.value,
  repository.loadState, repository.worktreeLoadState, repository.loadGeneration] as const, () => {
  const request = workspace.commitRevealRequest
  if (request === null || request.tabId !== repository.activeTabId || request.repoPath !== repoPath.value) return
  if (request.loadGeneration !== repository.loadGeneration) { workspace.commitRevealRequest = null; return }
  if (repository.loadState !== 'ready' || !['ready', 'error'].includes(repository.worktreeLoadState)) return
  viewPersistence.interact()
  settingsOpen.value = false
  selectRef(request.sha)
  if (workspace.commitRevealRequest === request) workspace.commitRevealRequest = null
}, { immediate: true, flush: 'post' })
const persistenceToastKey = `workspace-view:${useId()}`
const persistenceNoticeKey = `${persistenceToastKey}:notice`
let persistenceToastOwner = 0
let persistenceDisposed = false
watch([viewStateError, viewStateNotice, repoPath, () => repository.activeTabId, () => repository.loadGeneration], ([error, notice]) => {
  const owner = ++persistenceToastOwner
  if (error) {
    toasts.show({ key: persistenceToastKey, kind: 'error', message: error, action: {
      label: VIEW_STATE_COPY.retry,
      run: async () => {
        if (owner !== persistenceToastOwner) return
        const path = repoPath.value
        const tabId = repository.activeTabId
        const generation = repository.loadGeneration
        await viewPersistence.retry()
        await nextTick()
        if (persistenceDisposed || repoPath.value !== path || repository.activeTabId !== tabId || repository.loadGeneration !== generation) return
        if (viewStateError.value === null) toasts.show({ key: persistenceToastKey, kind: 'success', message: TOAST_COPY.recovered })
      },
    } })
  } else toasts.remove(persistenceToastKey)
  if (notice) toasts.show({ key: persistenceNoticeKey, kind: 'warning', message: notice })
  else toasts.remove(persistenceNoticeKey)
}, { immediate: true })
onBeforeUnmount(() => {
  persistenceDisposed = true
  persistenceToastOwner += 1
  toasts.remove(persistenceToastKey)
  toasts.remove(persistenceNoticeKey)
})
watch(() => [repository.activeTabId, filePath.value, diffContextKey.value] as const, ([owner, path, context], [previousOwner, previousPath, previousContext]) => {
  if (owner === previousOwner && (path !== previousPath || context !== previousContext) && !restoringView.value) { diffScrollTop.value = 0; diffScrollLeft.value = 0 }
})
watch(tab, async value => {
  if (value !== 'history' || restoringView.value) return
  await nextTick()
  const graph = workspaceElement.value?.querySelector<HTMLElement>(VIEW_STATE_SELECTORS.graph)
  if (graph) { graph.scrollTop = graphScrollTop.value; graph.dispatchEvent(new Event('scroll')) }
})

</script>

<template>
  <template v-if="repository.ipcContractState === 'bindings-out-of-date'"></template>
  <div v-else-if="sessionGrantRequired && !repositoryUnavailable" data-ui="repo.session-grant" class="flex flex-1 flex-col items-center justify-center gap-gc-8 p-gc-22">
    <p class="break-all" data-ui="repo.unavailable-path">{{ repoPath }}</p>
    <GcEmptyState icon="warning" :line="REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session" />
    <GcButton data-ui="repo.grant-action" :disabled="picker.opening.value" @click="reopenRepository">{{ REPOSITORY_COPY.sessionGrantAction }}</GcButton>
  </div>
  <div v-else-if="repositoryUnavailable" data-ui="repo.unavailable" class="flex flex-1 flex-col items-center justify-center gap-gc-8 p-gc-22">
    <p class="break-all" data-ui="repo.unavailable-path">{{ repoPath }}</p>
    <GcEmptyState icon="warning" :line="recentUnavailableReason ?? REPOSITORY_UNAVAILABLE_COPY[repositoryFailure?.code ?? ''] ?? REPOSITORY_COPY.unavailableDetail" />
    <GcRemoteConnectionBanner :repo-path="repoPath" :unavailable-reason="repositoryFailure?.code ?? null" />
    <div class="flex gap-gc-8">
      <GcButton v-if="!remoteRepository" data-ui="repo.reopen" :disabled="picker.opening.value" @click="reopenRepository">{{ REPOSITORY_COPY.reopenRepository }}</GcButton>
      <GcButton v-if="!remoteRepository" data-ui="repo.locate" :disabled="picker.opening.value" @click="picker.openRepository()">{{ REPOSITORY_COPY.locateRepository }}</GcButton>
      <GcButton data-ui="repo.remove-unavailable" @click="removeUnavailableRepository">{{ REPOSITORY_COPY.removeUnavailable }}</GcButton>
    </div>
  </div>
  <GcEmptyState v-else-if="repository.loadState === 'loading' || repository.loadState === 'idle'" icon="repository" :line="REPOSITORY_COPY.loading" />
  <div v-else ref="workspaceElement" class="repo-workspace" data-ui="repo.workspace" :data-refresh-state="repository.refreshState" :data-staging-state="Object.values(stagingPending).some(Boolean) ? 'pending' : 'idle'" @scroll.capture="captureScroll" @pointerdown.capture="viewPersistence.interact" @click.capture="viewPersistence.interact" @keydown.capture="onWorkspaceKeydown">
    <GcWorkspaceToolbar class="repo-toolbar">
      <GcButton unstyled v-if="parentTab" data-ui="repo.back-to-parent" class="parent-link inline-flex items-center gap-gc-4" :aria-label="SUBMODULE_COPY.backToParent(parentTab.label)" :title="SUBMODULE_COPY.backToParent(parentTab.label)" @click="backToParent"><GcIcon name="chevronLeft" aria-hidden="true" /><span>{{ parentTab.label }}</span></GcButton>
      <div data-ui="repo.pickers" class="header-pickers" :class="{ 'mode-locked': rebaseMode }" :inert="rebaseMode || undefined">
        <GcRepositorySwitchers @switched="sha => { surface = 'graph'; settingsOpen = false; if (sha !== null) selectRef(sha) }" />
      </div>
      <span aria-hidden="true" class="header-divider" />
      <GcRebaseModeBar v-if="rebaseMode" />
      <GcRepositoryViewSwitcher v-else :surface="surface" :conflicts="operation !== null || surface === 'conflicts'"
        :conflict-count="operation?.conflicts ?? null" :compare="surface === 'compare'" @select="selectView" />
      <div class="repo-tools">
        <GcButton unstyled data-ui="repo.refresh" :aria-label="copy.refresh" :title="copy.refresh" :disabled="repository.loadState === 'loading' || repoPath === null" @click="refresh">↻<template v-if="!compactHeader">&nbsp;{{ copy.refresh }}</template></GcButton>
        <GcRepositoryCommands ref="repositoryCommands" inline-commit :compact="compactHeader" :locked="rebaseMode" @focus-commit="focusCommit"
          @rebase-interactive="modes.openInteractiveRebase()" @compare-with-current="modes.compareWithCurrent()" />
      </div>
      <GcMenuButton v-if="repository.remoteEntriesLoaded && !repository.remoteEntriesError" :label="REPOSITORY_HEADER_COPY.remotesMenu" data-ui="repo.remotes" panel-class="min-w-gc-150" trigger-class="remote-label">
        <GcIcon name="remote" size="branch" /><span>{{ REPOSITORY_HEADER_COPY.remotes(repository.remoteEntries.length) }}</span><GcIcon name="chevronDown" size="tiny" />
        <template #panel><GcButton unstyled v-for="entry in repository.remoteEntries" :key="entry.name" type="button" role="menuitem" class="block w-full text-left" :title="entry.name" @click="settingsOpen = true">{{ entry.name }}</GcButton><GcButton unstyled v-if="repository.remoteEntries.length === 0" type="button" role="menuitem" @click="settingsOpen = true">{{ copy.noRemotes }}</GcButton></template>
      </GcMenuButton>
      <GcButton unstyled data-ui="repo.settings.open" :aria-label="copy.settings" @click="settingsOpen = true"><GcIcon name="settings" size="control" /></GcButton>
    </GcWorkspaceToolbar>
    <GcRepositoryOperationBanner v-if="operation !== null" :operation="operation"
      :resolving="surface === 'conflicts' || operation.kind === 'interactiveRebase' && rebaseMode"
      @resolve="resolveOperation" @continue="continueOperation" @abort="abortOperation" />
    <GcRemoteConnectionBanner :repo-path="repoPath" />
    <GcBranchIntegrationDialog @inspect-conflicts="inspectIntegrationConflicts" />
    <div v-if="branchIntegration.sessions.length > 0" class="flex flex-wrap gap-gc-8 px-gc-8 py-gc-6">
      <GcButton unstyled v-for="(session, index) in branchIntegration.sessions" :key="session.worktreePath" type="button"
        class="gc-settings-button" data-integration-recovered :disabled="session.unavailableReason != null" @click="inspectRecoveredIntegration(index)">
        {{ session.unavailableReason == null
          ? BRANCH_INTEGRATION_COPY.resumeSession(session.request.sourceRef, session.request.targetRef)
          : BRANCH_INTEGRATION_COPY.recoveryWorktreeUnavailable(session.request.sourceRef, session.request.targetRef) }}
      </GcButton>
    </div>
    <GcRepositorySettings
      v-if="settingsOpen"
      :submodules="submoduleEntries" :submodule-state="submoduleListState" :submodule-error="submoduleListError"
      :submodule-issues="submoduleIssues" :submodule-truncation="submoduleTruncation" :selected-submodule="submodulePath"
      :submodule-entry="submoduleEntry" :submodule-inspection="submoduleInspection" :submodule-inspect-state="submoduleInspectState"
      :submodule-inspect-error="submoduleInspectError" :submodule-issues-for="submodules.issuesFor" :submodule-openable="submoduleOpenable"
      :submodule-action-pending="submoduleActionPending" :submodule-action-error="submoduleActionError"
      :subtrees="submoduleSubtrees" :subtree-complete="submoduleSubtreeComplete" :subtree-state="submoduleSubtreeState" :subtree-error="submoduleSubtreeError"
      :is-subtree-pull-pending="isSubtreePullPending" :is-add-subtree-pending="isAddSubtreePending"
      @back="settingsOpen = false" @select-submodule="inspectSubmodule" @close-submodule="submodules.clearInspection()"
      @retry-submodule="retrySubmodule" @open-submodule="openSubmodule" @init-submodule="initSubmodule"
      @sync-submodule-url="syncSubmoduleUrl" @update-submodule="updateSubmodule" @remove-submodule="removeSubmodule"
      @pull-subtree="pullSubtree" @add-subtree="addSubtree" @reload-submodules="submodules.reload()"
    />
    <div v-show="!settingsOpen" class="repo-body">
      <div v-if="surface === 'graph'" ref="columnsElement" class="repo-columns">
        <GcIsland v-show="!expandedDiff" class="explorer-column" :style="{ width: `${leftCollapsed ? REPO_LAYOUT.rail : leftWidth}px` }">
          <GcWorkspaceSidebar ref="workspaceSidebar" v-model:query="explorerQuery" :collapsed="leftCollapsed" :managing-worktrees="managingWorktrees" :now="now"
            :submodules="submoduleEntries" :submodule-state="submoduleListState" :submodule-error="submoduleListError"
            :submodule-issues="submoduleIssues"
            :submodule-truncation="submoduleTruncation" :selected-submodule="submodulePath"
            :subtrees="submoduleSubtrees" :subtree-complete="submoduleSubtreeComplete" :subtree-state="submoduleSubtreeState" :subtree-error="submoduleSubtreeError"
            :is-subtree-pull-pending="isSubtreePullPending" :is-add-subtree-pending="isAddSubtreePending"
            :stashes="stashEntries" :stash-state="stashListState" :stash-error="stashListError"
            :is-stash-action-pending="isStashActionPending" :stash-action-error="stashMutationError" :is-save-stash-pending="isSaveStashPending"
            :stash-save-dialog-open="stashSaveDialogOpen" @close-stash-save="stashSaveDialogOpen = false"
            @toggle-collapsed="leftCollapsed = !leftCollapsed" @settings="settingsOpen = true"
            @inspect-worktree="inspectWorktree($event, true)" @inspect-submodule="inspectSubmodule" @reload-submodules="submodules.reload()"
            @pull-subtree="pullSubtree" @add-subtree="addSubtree"
            @save-stash="saveStash" @apply-stash="applyStash" @pop-stash="popStash" @drop-stash="dropStash" @select-stash="selectStash"
            @select-ref="selectRef" @create-branch="createBranchAt" @checkout-branch="checkoutBranch" @create-worktree="createWorktreeFromBranch" @manage-worktrees="managingWorktrees = !managingWorktrees">
            <template v-if="managingWorktrees" #worktrees><GcWorktreeManager :initial-branch="worktreeInitialBranch" /></template>
          </GcWorkspaceSidebar>
        </GcIsland>
        <GcResizeHandle v-if="!leftCollapsed && !expandedDiff" v-model="leftWidth" :min="REPO_LAYOUT.minExplorer" :max="REPO_LAYOUT.maxExplorer" :label="copy.resizeExplorer" />
        <GcIsland as="section" class="repo-center" :aria-label="copy.history">
          <div class="repo-viewbar">
            <GcButton unstyled data-ui="repo.history" :aria-pressed="tab === 'history'" @click="showHistory">{{ REPOSITORY_INSPECTOR_COPY.commits }}</GcButton>
            <GcButton unstyled data-ui="repo.changes" :aria-pressed="tab === 'changes'" @click="showChanges">{{ REPOSITORY_INSPECTOR_COPY.workingChanges }} <small>{{ changeCount ?? copy.unknownCount }}</small></GcButton>
            <GcIconButton v-if="tab === 'history'" icon="search" :label="HISTORY_SEARCH_COPY.open" data-ui="repo.history.code-search" :aria-pressed="historySearchOpen" @click="historySearchOpen = !historySearchOpen" />
            <GcMenuButton v-if="tab === 'history' && repoPath !== null" :label="copy.historyActions" data-ui="repo.history.actions" trigger-class="p-gc-4" panel-class="min-w-gc-210">
              <span aria-hidden="true">⋯</span>
              <template #panel><GcButton unstyled type="button" role="menuitem" data-ui="repo.history.purge" class="text-red" @click="historyPurge.open(repoPath, selectedPath === null ? [] : [selectedPath])">{{ HISTORY_PURGE_COPY.action }}</GcButton></template>
            </GcMenuButton>
            <GcButton unstyled v-if="tab === 'history' && compareSha !== null && selectedSha !== null" data-ui="repo.history.compare" :title="rangeEnd === null ? REPOSITORY_HEADER_COPY.compareSelectedTitle : REPOSITORY_HEADER_COPY.compareRangeTitle" @click="compareSelected">{{ REPOSITORY_HEADER_COPY.compareSelected }}</GcButton>
            <GcTextInput v-if="tab === 'history'" v-model="search" type="search" :maxlength="WORKTREE_VIEW_SEARCH_MAX_LENGTH" :aria-label="copy.search" :placeholder="copy.search" :title="copy.searchScope" />
          </div>
          <GcCommitGraphPanel v-show="tab === 'history' && !(focused && showDiff)" :now="now" :query="search" :search-open="historySearchOpen" :reveal-target="graphReveal" :selected-worktree="inspectionPath ?? (selectedSha === null ? repoPath : null)" :compare-sha="compareSha" :selection-shas="selectedShas" @inspect-worktree="inspectWorktree" @toggle-selection="toggleCommitSha" @select-range="selectCommitRange" @range-unavailable="clearComparison" @close-search="historySearchOpen = false" @reveal="selectRef" @select="clearComparison(); acceptSelection(); graphReveal = null; inspection.close(); submodules.clearInspection(); diffClosed = false" />
          <div v-show="tab === 'changes' && !(focused && showDiff)" class="working-changes">
            <GcRepositoryStatusPanel v-model:query="fileQuery" :selected-key="workingRowKey" @select="selectStatusFile" />
          </div>
          <GcDiscardConfirmation v-if="discardConfirmation && canStage" :confirmation="discardConfirmation" @cancel="repository.cancelDiscard()" @confirm="repository.confirmDiscard()" />
          <GcResizeHandle v-if="showDiff && !focused" :model-value="displayedDiffHeight" axis="y" @update:model-value="diffHeight = $event" :direction="-1" :min="REPO_LAYOUT.minDiff" :max="availableDiffHeight" :label="copy.resizeDiff" />
          <div v-if="showDiff" class="repo-diff-slot" :class="{ focused }" :style="focused ? {} : { height: `${displayedDiffHeight}px` }">
            <GcRepositoryDiffPanel :repo-path="inspectionPath !== null ? inspectionOperationPath : repoPath" :file="file" :path="filePath ?? DIFF_COPY.heading" :loading="paneLoading" :hydration-status="hydrationStatus" :error="paneError" :comparison="comparisonLabel" :context-key="diffContextKey" :target="comparisonTarget" :focused="focused" :selectable="canStage" :editable="canEditSource" :edit-pending="diffLoadState !== 'ready'" :save="saveWorkingFile" :selection-disabled="diffLoadState !== 'ready' || Object.values(stagingPending).some(Boolean)" @close="closeDiff" @focus="focused = !focused" @retry="retryDiff">
              <template #actions="{ hunk, selection, selectedCount }">
                <div v-if="canStage && selection !== null" class="hunk-actions">
                  <GcButton :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', selection.id)]" :data-staging-verb="diffTarget.kind === 'indexToHead' ? 'unstage' : 'stage'" :aria-label="hunkControlLabel(hunkStageText(diffTarget.kind === 'indexToHead', selectedCount), filePath ?? DIFF_COPY.heading, hunk)" @click="repository.mutateHunk(selection.id, diffTarget.kind === 'indexToHead' ? 'unstage' : 'stage', null, selection.lines)">{{ hunkStageText(diffTarget.kind === 'indexToHead', selectedCount) }}</GcButton>
                  <GcButton v-if="diffTarget.kind === 'workdirToIndex'" :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', selection.id)]" :aria-label="hunkControlLabel(hunkDiscardText(selectedCount), filePath ?? DIFF_COPY.heading, hunk)" @click="repository.requestDiscard(selection.id, null, selection.lines)">{{ hunkDiscardText(selectedCount) }}</GcButton>
                </div>
              </template>
            </GcRepositoryDiffPanel>
          </div>
        </GcIsland>
        <GcResizeHandle v-if="!rightCollapsed && !expandedDiff" v-model="rightWidth" :direction="-1" :min="REPO_LAYOUT.minInspector" :max="REPO_LAYOUT.maxInspector" :label="copy.resizeInspector" />
        <GcIsland v-show="!expandedDiff" as="aside" class="repo-inspector" :class="{ collapsed: rightCollapsed }" :style="{ width: `${rightCollapsed ? REPO_LAYOUT.rail : rightWidth}px` }">
          <header><GcButton unstyled data-ui="repo.inspector.toggle" :aria-expanded="!rightCollapsed" :aria-label="rightCollapsed ? copy.expandInspector : copy.collapseInspector" @click="rightCollapsed = !rightCollapsed"><GcIcon :name="rightCollapsed ? 'chevronsLeft' : 'chevronsRight'" aria-hidden="true" /></GcButton><span v-if="!rightCollapsed">{{ inspectorHeading }}</span></header>
          <div v-if="submodulePath !== null" v-show="!rightCollapsed" class="inspector-content" :aria-busy="submoduleInspectState === 'loading'">
            <GcSubmoduleInspector :path="submodulePath" :entry="submoduleEntry" :inspection="submoduleInspection"
              :state="submoduleInspectState" :error="submoduleInspectError" :issues="submodules.issuesFor(submodulePath)" :openable="submoduleOpenable"
              :subtrees="submoduleSubtrees" :subtree-complete="submoduleSubtreeComplete" :subtree-state="submoduleSubtreeState" :subtree-error="submoduleSubtreeError"
              :repo-path="repoPath"
              :is-subtree-pull-pending="isSubtreePullPending"
              :action-pending="submoduleActionPending"
              @close="submodules.clearInspection()" @retry="retrySubmodule" @open="openSubmodule"
              @init="initSubmodule" @sync-url="syncSubmoduleUrl" @update="updateSubmodule" @remove="removeSubmodule"
              @pull-subtree="pullSubtree" />
          </div>
          <div v-else ref="inspectorContent" v-show="!rightCollapsed" class="inspector-content" :class="{ 'changes-content': inspectionPath !== null || selectedSha === null }" :aria-busy="inspectionPath !== null ? inspectionLoading : selectedSha !== null ? commitDiffLoadState === 'loading' : diffLoadState === 'loading'">
            <template v-if="inspectionPath !== null">
              <div class="inspection-summary"><b>{{ inspectionRow?.worktree.branchName ?? copy.detached }}</b><p>{{ visibleRepositoryText(inspectionPath) }}</p><template v-if="repoPath === null || canonicalRepositoryPath(inspectionPath) !== canonicalRepositoryPath(repoPath)"><GcButton unstyled data-ui="inspection.open-worktree" class="inline-flex items-center gap-gc-3" @click="openInspectedWorktree()"><span>{{ copy.openWorktree }}</span><GcIcon name="externalLink" aria-hidden="true" size="utility" /></GcButton><small>{{ copy.inspecting }}</small></template></div>
            </template>
            <GcCommitDetailPanel v-else-if="selectedSha !== null" :now="now" :inline-diff="false" :scroll-container="inspectorContent" @select-file="acceptSelection(); diffClosed = false" @navigate="selectRef" />
            <template v-if="inspectionPath !== null || selectedSha === null">
              <GcButton unstyled v-if="inspectionError || inspectionPath === null && diffError" class="inspection-note" @click="inspectionPath ? retryInspection() : repository.loadDiff(true)">{{ copy.retry }}</GcButton>
              <GcWorkingChangesLists v-if="(tab !== 'changes' || inspectionPath !== null) && (inspectionPath !== null ? inspectionOperationPath : repoPath) !== null" v-model:query="fileQuery"
                :repo-path="(inspectionPath !== null ? inspectionOperationPath : repoPath)!" :active-comparison="workingComparison" :entries="inspectorEntries"
                :stats="inspectionPath !== null ? inspection.counts.stats.value : workingStats"
                :active-updating="inspectionPath !== null ? inspection.counts.updating.value : workingCounts.updating.value"
                :selected-path="inspectionPath !== null ? inspectionSelectedPath : workingDiffPath"
                :staging-enabled="inspectionPath === null && repoPath !== null"
                :loaded-for="inspectionPath !== null ? inspection.loadedFor.value : repository.diffLoadedFor"
                :target="inspectionPath !== null ? { kind: workingComparison } : diffTarget"
                :revision="repository.refreshRevision" :collection-revision="inspectionPath === null ? repository.diffGeneration : repository.worktreeGeneration" @select="selectChangesFile"
                @prioritize="paths => inspectionPath !== null ? inspection.counts.prioritize(paths) : workingCounts.prioritize(paths)"
                @mutate-file="(path, verb) => repository.mutateFile(path, verb)"
                :mutate-file="mutateWorkingFile"
                :mutate-files="mutateWorkingFiles" :staging-batch="inspectionPath === null ? repository.stagingBatch : undefined"
                @ignore-file="ignoreWorkingFile" />
            </template>
          </div>
          <div v-if="!rightCollapsed && inspectionPath === null && selectedSha === null && repoPath !== null" class="inspector-composer">
            <GcCommitComposer ref="commitComposer" @committed="repository.loadDiff(true)" />
          </div>
        </GcIsland>
      </div>
      <div v-else-if="surface === 'rebase'" class="flex min-h-0 flex-1">
        <div class="min-w-0 flex-1 overflow-y-auto px-gc-22 py-gc-18"><GcRebasePanel /></div>
        <aside class="w-gc-392 shrink-0 overflow-y-auto border-l border-bd bg-panel"><GcRebasePreview /></aside>
      </div>
      <div v-else-if="surface === 'compare'" class="flex min-h-0 min-w-0 flex-1 flex-col">
        <div v-if="activeStashPreview" role="group" :aria-label="STASH_COPY.preview" class="flex items-center gap-gc-8 border-b border-bd p-gc-12">
          <span>{{ STASH_COPY.preview }}</span>
          <GcButton data-stash-preview="tracked" :aria-pressed="stashPreviewPart === 'tracked'" @click="showStashPart('tracked')">{{ STASH_COPY.trackedChanges }}</GcButton>
          <GcButton v-if="activeStashPreview.untrackedParentOid !== null" data-stash-preview="untracked" :aria-pressed="stashPreviewPart === 'untracked'" @click="showStashPart('untracked')">{{ STASH_COPY.untrackedChanges }}</GcButton>
        </div>
        <GcDiffViewer :fixed-target="activeStashPreview !== null" />
      </div>
      <GcRepositoryPullRequestsPanel v-else-if="surface === 'pullRequests'" :repo-path="repoPath" />
      <div v-else-if="surface === 'issues'" class="min-h-0 min-w-0 flex-1"><GcIssueIntake :repo-path="repoPath" /></div>
      <GcStackPanel v-else-if="surface === 'stacks'" :repo-path="repoPath" @open-history="openStackHistory" @open-diff="openStackDiff" />
      <GcRepositoryInsights v-else-if="surface === 'insights'" :repo-path="repoPath" @open-commit="openStackHistory" />
      <GcBranchHealthPanel v-else-if="surface === 'branchHealth'" :repo-path="repoPath" active @open-graph="openStackHistory" />
      <div v-else class="flex min-h-0 min-w-0 flex-1 flex-col">
        <div v-if="branchIntegration.mergeRequest !== null" class="flex shrink-0 items-center gap-gc-8 border-b border-bd bg-panel px-gc-12 py-gc-8">
          <span class="text-gc-12 text-tx2">{{ BRANCH_INTEGRATION_COPY.mergeResolution }}</span>
          <GcButton unstyled type="button" class="gc-settings-button" data-integration-continue-merge
            :disabled="branchIntegration.pending || integrationConflicts.loadState !== 'ready' || integrationConflicts.conflicts.length > 0"
            @click="continueIntegrationMerge">{{ BRANCH_INTEGRATION_COPY.continueMerge }}</GcButton>
          <GcButton unstyled type="button" class="gc-settings-button" data-integration-abort-merge :disabled="branchIntegration.pending"
            @click="abortIntegrationMerge">{{ BRANCH_INTEGRATION_COPY.abortMerge }}</GcButton>
        </div>
        <div v-else-if="branchIntegration.rebaseRequest !== null" class="flex shrink-0 items-center gap-gc-8 border-b border-bd bg-panel px-gc-12 py-gc-8">
          <span class="text-gc-12 text-tx2">{{ BRANCH_INTEGRATION_COPY.rebaseResolution }}</span>
          <GcButton variant="primary" data-integration-continue-rebase
            :disabled="branchIntegration.pending || integrationConflicts.loadState !== 'ready' || integrationConflicts.conflicts.length > 0"
            @click="continueIntegrationRebase">{{ BRANCH_INTEGRATION_COPY.continueRebase }}</GcButton>
          <GcButton unstyled type="button" class="gc-settings-button" data-integration-abort-rebase :disabled="branchIntegration.pending"
            @click="abortIntegrationRebase">{{ BRANCH_INTEGRATION_COPY.abortRebase }}</GcButton>
        </div>
        <GcConflictResolutionPanel :repo-path="integrationConflictPath ?? repoPath"
          :scope-repo-path="integrationConflictSourcePath !== null || branchIntegration.mergeRequest !== null ? repoPath : null"
          :source-worktree-path="integrationConflictSourcePath" :merge-request="branchIntegration.mergeRequest"
          :rebase-request="branchIntegration.rebaseRequest" :rebase-pause="branchIntegration.rebasePause"
          :our-label="repository.status?.head ?? null"
          :their-label="repository.status?.mergeState?.sourceRef ?? null" />
      </div>
    </div>
  </div>
</template>

<style scoped>
.inspector-content.changes-content { display: flex; flex-direction: column; min-height: 0; overflow: hidden; }
.changes-content > .inspection-summary, .changes-content > .inspection-note { flex: none; }
.inspector-composer { flex: none; max-height: 45%; overflow-y: auto; border-top: var(--gc-size-1) solid var(--gc-bd); padding: var(--gc-size-8); }
.repo-workspace { height: 100%; min-height: 0; display: flex; flex-direction: column; gap: var(--gc-island-gap); font-size: var(--gc-size-12); }
.repo-workspace > .repo-toolbar { flex-wrap: nowrap; white-space: nowrap; }
.header-divider { flex: none; width: var(--gc-size-1); height: var(--gc-size-18); background: var(--gc-bd); }
.header-pickers { display: flex; align-items: center; flex: none; min-width: 0; }
.mode-locked { opacity: .5; }
.parent-link { flex: none; max-width: var(--gc-size-210); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-11); color: var(--gc-tx2); }
.repo-tools { display: flex; flex: none; flex-wrap: nowrap; align-items: center; gap: var(--gc-size-4); margin-left: auto; }
button { padding: var(--gc-size-4) var(--gc-size-8); border-radius: var(--gc-size-3); }
button:hover:not(:disabled), button[aria-pressed=true] { background: var(--gc-acbg); color: var(--gc-ac2); }
button:disabled { opacity: .4; cursor: default; }
.remote-label { display: flex; gap: var(--gc-size-6); align-items: center; flex: none; color: var(--gc-tx2); }
.repo-body { gap: var(--gc-island-gap); display: flex; flex: 1; min-height: 0; flex-direction: column; }
.repo-columns { display: flex; flex: 1; min-height: 0; overflow-x: auto; overflow-y: hidden; }
.explorer-column, .repo-inspector { flex: none; min-height: 0; overflow: hidden; }
.repo-center { display: flex; flex-direction: column; min-width: var(--gc-size-280); min-height: 0; flex: 1; overflow: hidden; }
.repo-viewbar { min-height: var(--gc-size-36); flex-wrap: wrap; display: flex; align-items: center; gap: var(--gc-size-5); padding: var(--gc-size-3) var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd2); flex: none; }
.repo-viewbar input { margin-left: auto; background: var(--gc-elev); border: var(--gc-size-1) solid var(--gc-bd); padding: var(--gc-size-3) var(--gc-size-8); width: min(var(--gc-size-260),45%); min-width: var(--gc-size-90); border-radius: var(--gc-size-3); font-size: var(--gc-size-12); }
.repo-viewbar small { padding: 0 var(--gc-size-4); background: var(--gc-elev2); border-radius: var(--gc-size-3); }
.working-changes { min-height: 0; flex: 1; overflow: hidden; display: flex; }
.repo-diff-slot { flex: none; min-height: var(--gc-size-140); max-height: calc(100% - var(--gc-size-75)); }
.repo-diff-slot.focused { flex: 1; max-height: none; }
.repo-inspector { display: flex; flex-direction: column; }
.repo-inspector>header { display: flex; align-items: center; gap: var(--gc-size-10); height: var(--gc-size-36); border-bottom: var(--gc-size-1) solid var(--gc-bd2); padding: var(--gc-size-4); color: var(--gc-tx2); flex: none; }
.inspector-content { flex: 1; min-height: 0; overflow: auto; }
.inspector-content :deep(aside) { width: 100%; border: 0; background: transparent; }
.inspection-summary { padding: var(--gc-size-14) var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.inspection-summary p { overflow-wrap: anywhere; font-size: var(--gc-size-11); color: var(--gc-tx2); margin: var(--gc-size-8) 0; }
.inspection-summary small { display: block; color: var(--gc-tx2); margin-top: var(--gc-size-12); }
.inspection-note { padding: var(--gc-size-12); font-size: var(--gc-size-12); }
.comparison-tabs { display: flex; gap: var(--gc-size-6); padding: var(--gc-size-8); border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.hunk-actions { padding: var(--gc-size-4) var(--gc-size-12); }
.hunk-actions :deep(button) { height: var(--gc-size-24); font-size: var(--gc-size-11); border-radius: var(--gc-size-3); }
@media(max-width:1000px) { .remote-label { max-width: var(--gc-size-150); } }
</style>
