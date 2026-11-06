import { computed, nextTick, onBeforeUnmount, watch } from 'vue'
import { diffFilePath } from '@/composables/useDiffStats'
import { useWorktreeViewPersistence } from '@/composables/useWorktreeViewPersistence'
import { lookupCommitNode, type CommitNodeLookup } from '@/composables/commitNodeLookup'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { normalizeExplorerExpansions } from '@/composables/explorerExpansion'
import type { NormalizedWorktreeViewState } from '@/composables/useWorktreeViewPersistence'
import { VIEW_STATE_COPY, VIEW_STATE_MAX_UNSIGNED, VIEW_STATE_RENDER_FRAMES, VIEW_STATE_RENDER_TIMEOUT_MS, VIEW_STATE_SELECTORS } from '@/constants/worktreeViewPersistence'
import type { WorktreeViewState } from '@/types/generated/bindings'
import { REPO_LAYOUT } from '@/constants/repositoryWorkbench'
import { REPOSITORY_LOSS_ERROR_CODES, WORKTREE_MISSING_ERROR_CODES } from '@/constants/repositoryRefresh'
import { UNATTACHED_TAB_KEY } from '@/constants/workspace'
import { retainOpenWorktreeTabs } from '@/utils/worktreeLoadCache'
import { captureHistoryScrollAnchor, historyScrollTop, historyScrollSurface } from '@/composables/historyScrollAnchor'
import type { RepositoryTabViewRecord, TabId } from '@/stores/workspace'
import type { useRepositoryViewBase } from '@/composables/useRepositoryViewBase'

export function useRepositoryViewState(
  state: ReturnType<typeof useRepositoryViewBase>,
  bind: (controls: Parameters<typeof useRepositoryViewBase>[0]) => void,
) {
const {
  repository, workspace, inspection, surface, leftWidth, rightWidth, diffHeight, leftCollapsed,
  rightCollapsed, settingsOpen, tab, search, explorerQuery, workspaceElement, graphScrollAnchor, diffScrollTop,
  diffScrollLeft, graphReveal, focused, diffClosed, workingPath, workingRowKey, filePath, diffContextKey,
  selectRef, repoPath, selectedSha, selectedPath, diffFileSummaries,
  diffTarget, diffLoadState, diffError, inspectionPath, inspectionComparison, inspectionFiles, inspectionSelectedPath,
  inspectionError, statusRows,
} = state
watch(() => [repository.activeTabId, selectedSha.value] as const, ([owner, sha], [previousOwner, previousSha]) => {
  if (owner === previousOwner && sha !== previousSha && sha !== null) { inspection.close(); tab.value = 'history'; diffClosed.value = false; focused.value = false }
})
watch(() => [repository.commitGraph, repository.loadState] as const, ([commits, loadState]) => {
  if (repository.activeTabId !== viewOwnerTab || loadState === 'loading') return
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
    explorerQuery: explorerQuery.value, graphScrollAnchor: graphScrollAnchor.value,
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
  graphScrollAnchor.value = view?.graphScrollAnchor ?? null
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
    void restoreScroll({ graphScrollAnchor: graphScrollAnchor.value, diffScrollTop: diffScrollTop.value, diffScrollLeft: diffScrollLeft.value },
      () => generation === viewRestoreGeneration && repository.activeTabId === currentTabId)
  },
)

function scrollPosition(value: number): number { return Math.max(0, Math.min(VIEW_STATE_MAX_UNSIGNED, Math.round(value))) }
function captureScroll(event: Event): void {
  const element = event.target
  if (!(element instanceof HTMLElement)) return
  if (element.matches(VIEW_STATE_SELECTORS.graph)) {
    const surface = historyScrollSurface(element)
    graphScrollAnchor.value = surface === undefined
      ? captureHistoryScrollAnchor(repository.commitGraph, element.scrollTop) : surface.capture(element.scrollTop)
  }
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
    graphScrollAnchor: graphScrollAnchor.value, diffScrollTop: diffScrollTop.value, diffScrollLeft: diffScrollLeft.value,
    explorerSections: tabId === null ? {} : normalizeExplorerExpansions(workspace.explorerExpansionFor(tabId)),
    layout: { explorerWidth: Math.round(leftWidth.value), inspectorWidth: Math.round(rightWidth.value), diffHeight: Math.round(diffHeight.value),
      explorerCollapsed: leftCollapsed.value, inspectorCollapsed: rightCollapsed.value, diffClosed: diffClosed.value },
  }
}
function waitForRenderFrame(deadline: number): Promise<void> {
  return new Promise<void>(resolve => {
    const complete = () => {
      cancelAnimationFrame(frame)
      clearTimeout(timeout)
      resolve()
    }
    const frame = requestAnimationFrame(complete)
    const timeout = setTimeout(complete, Math.max(0, deadline - Date.now()))
  })
}
async function restoreScroll(state: Pick<NormalizedWorktreeViewState, 'graphScrollAnchor' | 'diffScrollTop' | 'diffScrollLeft'>, current: () => boolean): Promise<void> {
  graphScrollAnchor.value = state.graphScrollAnchor
  diffScrollTop.value = state.diffScrollTop
  diffScrollLeft.value = state.diffScrollLeft
  const deadline = Date.now() + VIEW_STATE_RENDER_TIMEOUT_MS
  for (let frame = 0; frame < VIEW_STATE_RENDER_FRAMES && Date.now() < deadline && current(); frame += 1) {
    await nextTick()
    if (!current()) return
    if (workspaceElement.value?.querySelector(VIEW_STATE_SELECTORS.preparing)) {
      await waitForRenderFrame(deadline)
      continue
    }
    const graph = workspaceElement.value?.querySelector<HTMLElement>(VIEW_STATE_SELECTORS.graph)
    const diff = workspaceElement.value?.querySelector<HTMLElement>(VIEW_STATE_SELECTORS.diff)
    if (graph && graph.clientHeight > 0) {
      const surface = historyScrollSurface(graph)
      if (surface === undefined && graph.matches(VIEW_STATE_SELECTORS.indexedGraph)) {
        await waitForRenderFrame(deadline)
        continue
      }
      const position = surface === undefined
        ? historyScrollTop(repository.commitGraph, state.graphScrollAnchor) : surface.restore(state.graphScrollAnchor)
      if (position !== null) { graph.scrollTop = position; graph.dispatchEvent(new Event('scroll')) }
    }
    if (diff && diff.clientHeight > 0) { diff.scrollTop = state.diffScrollTop; diff.scrollLeft = state.diffScrollLeft; diff.dispatchEvent(new Event('scroll')) }
    return
  }
}
async function restoreView(state: NormalizedWorktreeViewState, current: () => boolean): Promise<string | null> {
  if (!current()) return null
  const notices = new Set<string>()
  let deferredCommit = false
  const savedCommitLookups = new Map<string, Promise<CommitNodeLookup>>()
  function resolveSavedCommit(sha: string): Promise<CommitNodeLookup | { status: 'loaded' }> {
    const known = repository.commitGraph.some(commit => commit.sha === sha) || repository.indexedCommits.some(commit => commit.sha === sha)
    if (known) return Promise.resolve({ status: 'loaded' })
    const cached = savedCommitLookups.get(sha)
    if (cached !== undefined) return cached
    const path = repoPath.value
    const lookup = path === null ? Promise.resolve<CommitNodeLookup>({ status: 'stale' }) : lookupCommitNode(path, sha, current, { pollIndex: false })
    savedCommitLookups.set(sha, lookup)
    return lookup
  }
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
      const missingWorktree = inspectionPath.value !== state.inspection.path
        || inspectionError.value !== null && WORKTREE_MISSING_ERROR_CODES.has(inspectionError.value.code)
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
    const lookup = await resolveSavedCommit(state.selectedSha)
    if (!current()) return null
    if (lookup.status === 'stale') return null
    if (lookup.status === 'found' || lookup.status === 'loaded') {
      if (lookup.status === 'found') repository.rememberIndexedCommit(lookup.node, scopedTab)
      await repository.selectCommit(state.selectedSha, scopedTab)
      if (!current()) return null
      if (lookup.status === 'found') graphReveal.value = { kind: 'commit', sha: state.selectedSha }
      if (repository.commitDiffError !== null) notices.add(VIEW_STATE_COPY.comparisonUnavailable)
      else if (state.workingPath !== null && repository.commitDiffFileSummaries.some(entry => diffFilePath(entry) === state.workingPath)) {
        await repository.selectPath(state.workingPath, scopedTab)
        if (!current()) return null
        if (repository.commitDiffError !== null) notices.add(VIEW_STATE_COPY.comparisonUnavailable)
      } else if (state.workingPath !== null) notices.add(VIEW_STATE_COPY.fileUnavailable(state.workingPath))
    } else {
      repository.resetCommitDiff(scopedTab)
      if (lookup.status === 'missing') notices.add(VIEW_STATE_COPY.commitUnavailable(state.selectedSha))
      else {
        repository.selectedSha = state.selectedSha
        graphReveal.value = { kind: 'commit', sha: state.selectedSha }
        search.value = ''
        deferredCommit = true
        if (lookup.status === 'failed') notices.add(VIEW_STATE_COPY.commitLookupFailed(state.selectedSha))
      }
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
      const lookup = await resolveSavedCommit(reveal.sha)
      if (!current()) return null
      if (lookup.status === 'missing') notices.add(VIEW_STATE_COPY.commitUnavailable(reveal.sha))
      else if (lookup.status === 'failed') notices.add(VIEW_STATE_COPY.commitLookupFailed(reveal.sha))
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
  key: computed(() => repoPath.value === null ? null : JSON.stringify([repository.activeTabId, repoPath.value])),
  path: repoPath,
  ready: computed(() => repository.loadState === 'ready' && ['ready', 'error'].includes(repository.worktreeLoadState)),
  failed: computed(() => repository.loadState === 'error'),
  capture: captureView,
  restore: restoreView,
})
bind({ clearNotice: viewPersistence.clearNotice, interact: viewPersistence.interact, restoreScroll })
const restoringView = viewPersistence.restoring
let reloadScroll: {
  tabId: TabId | null
  path: string
  generation: number
  state: Pick<NormalizedWorktreeViewState, 'graphScrollAnchor' | 'diffScrollTop' | 'diffScrollLeft'>
} | null = null
watch(() => [repository.activeTabId, repoPath.value, repository.loadGeneration, repository.loadState] as const,
  ([tabId, path, generation, loadState], previous) => {
    if (previous === undefined) return
    if (generation !== previous[2]) {
      if (tabId !== previous[0] || path === null || path !== previous[1]) {
        reloadScroll = null
        return
      }
      if (previous[3] === 'ready') {
        const graph = workspaceElement.value?.querySelector<HTMLElement>(VIEW_STATE_SELECTORS.graph) ?? null
        const diff = workspaceElement.value?.querySelector<HTMLElement>(VIEW_STATE_SELECTORS.diff) ?? null
        reloadScroll = {
          tabId, path, generation,
          state: {
            graphScrollAnchor: graph === null ? graphScrollAnchor.value
              : historyScrollSurface(graph)?.capture(graph.scrollTop)
                ?? captureHistoryScrollAnchor(repository.commitGraph, graph.scrollTop),
            diffScrollTop: diff === null ? diffScrollTop.value : scrollPosition(diff.scrollTop),
            diffScrollLeft: diff === null ? diffScrollLeft.value : scrollPosition(diff.scrollLeft),
          },
        }
      } else if (reloadScroll?.tabId === tabId && reloadScroll.path === path) reloadScroll.generation = generation
    }
    const pending = reloadScroll
    if (pending === null) return
    if (loadState === 'error') { reloadScroll = null; return }
    if (loadState !== 'ready' || previous[3] === 'ready' || pending.tabId !== tabId
      || pending.path !== path || pending.generation !== generation) return
    reloadScroll = null
    if (!restoringView.value) void restoreScroll(pending.state,
      () => repository.activeTabId === tabId && repoPath.value === path && repository.loadGeneration === generation)
  }, { flush: 'sync' })
let persistenceDisposed = false
onBeforeUnmount(() => { persistenceDisposed = true })
let failedInspectionOwner: string | null = null
watch(() => [inspectionError.value, inspection.loading.value, repoPath.value,
  repository.activeTabId, repository.loadGeneration] as const, ([error, loading, path, tabId, generation]) => {
  const owner = JSON.stringify([path, tabId, generation])
  if (error !== null) failedInspectionOwner = owner
  else if (!loading && failedInspectionOwner === owner) {
    failedInspectionOwner = null
    const recoveredNotice = inspectionPath.value === null ? null
      : `${VIEW_STATE_COPY.comparisonUnavailable} ${VIEW_STATE_COPY.worktreeUnavailable(inspectionPath.value)}`
    if (recoveredNotice !== null && viewPersistence.notice.value === recoveredNotice) viewPersistence.clearNotice()
  }
}, { flush: 'post' })
useStoreStatusTask({
  kind: 'workspace-restore',
  status: () => ({ state: restoringView.value, error: viewPersistence.restoreFailure.value,
    cancelled: viewPersistence.restoreOutcome.value === 'cancelled' }),
  repoPath: () => viewPersistence.restoreTask.value?.path ?? null,
  identityKey: () => viewPersistence.restoreTask.value === null ? null
    : JSON.stringify([repository.activeTabId, viewPersistence.restoreTask.value.path]),
  publishMessage: false,
  linkedMessageKey: () => viewPersistence.restoreTask.value === null ? null
    : `workspace-view:restore:${viewPersistence.restoreTask.value.path}`,
  retry: () => {
    const task = viewPersistence.restoreTask.value
    if (task === null) return null
    const tabId = repository.activeTabId
    const available = () => !persistenceDisposed && viewPersistence.restoreTask.value === task
      && repository.activeTabId === tabId && repoPath.value === task.path
    return { available, run: () => { if (available()) void viewPersistence.retry() } }
  },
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
watch([tab, diffContextKey, surface], ([view, comparison, repositorySurface], previous) => {
  if (previous !== undefined && (view !== previous[0] || comparison !== previous[1]
    || repositorySurface !== previous[2]) && !restoringView.value) {
    viewPersistence.clearNotice()
  }
})
watch(() => [repository.activeTabId, filePath.value, diffContextKey.value] as const, ([owner, path, context], [previousOwner, previousPath, previousContext]) => {
  if (owner === previousOwner && (path !== previousPath || context !== previousContext) && !restoringView.value) { diffScrollTop.value = 0; diffScrollLeft.value = 0 }
})
watch(tab, async value => {
  if (value !== 'history' || restoringView.value) return
  await restoreScroll({ graphScrollAnchor: graphScrollAnchor.value, diffScrollTop: diffScrollTop.value,
    diffScrollLeft: diffScrollLeft.value }, () => tab.value === 'history' && !restoringView.value)
})
return {
  viewPersistence, restoreScroll, captureScroll,
}
}
