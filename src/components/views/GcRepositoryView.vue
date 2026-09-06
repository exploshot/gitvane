<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, nextTick, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcResizeHandle from '@/components/atoms/GcResizeHandle.vue'
import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import GcDiscardConfirmation from '@/components/molecules/GcDiscardConfirmation.vue'
import { LINE_SELECTION_COPY } from '@/constants/lineSelection'
import GcRebasePreview from '@/components/molecules/GcRebasePreview.vue'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRebasePanel from '@/components/organisms/GcRebasePanel.vue'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'
import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import GcRepositorySwitchers from '@/components/organisms/GcRepositorySwitchers.vue'
import GcRepositorySettings from '@/components/organisms/GcRepositorySettings.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import GcWorktreeManager from '@/components/organisms/GcWorktreeManager.vue'
import type { GraphRevealTarget } from '@/composables/useGraphDisplayRows'
import { useClock } from '@/composables/useClock'
import { diffFilePath } from '@/composables/useDiffStats'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useWorkingTreeRows, workingTreeRowKey } from '@/composables/useWorkingTreeRows'
import { useWorktreeInspection } from '@/composables/useWorktreeInspection'
import { useWorktreeViewPersistence } from '@/composables/useWorktreeViewPersistence'
import type { NormalizedWorktreeViewState } from '@/composables/useWorktreeViewPersistence'
import { VIEW_STATE_COPY, VIEW_STATE_MAX_UNSIGNED, VIEW_STATE_RENDER_FRAMES, VIEW_STATE_SELECTORS } from '@/constants/worktreeViewPersistence'
import type { WorktreeViewState } from '@/types/generated/bindings'
import { CONFLICT_COPY } from '@/constants/conflict'
import { DIFF_COPY } from '@/constants/diff'
import type { RepositoryStatusGroup } from '@/constants/repositoryStatus'
import { REPOSITORY_SURFACES, REPOSITORY_SURFACE_COPY } from '@/constants/repositoryView'
import { REPO_LAYOUT, WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import type { WorkingComparison } from '@/constants/repositoryWorkbench'
import { REFRESH_COPY } from '@/constants/repositoryRefresh'
import { STAGING_COPY, stagingKey } from '@/constants/staging'
import { UNATTACHED_TAB_KEY } from '@/constants/workspace'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import type { RepositoryTabViewRecord, TabId } from '@/stores/workspace'

const repository = useRepositoryStore()
const { repoPath, selectedSha, selectedPath, selectedDiffFile, remoteNames, status,
  diffFiles, diffTarget, diffLoadState, diffError, stagingError, stagingPending, discardConfirmation } = storeToRefs(repository)
const shell = useShellStore()
const { repositorySurface: surface, managingWorktrees } = storeToRefs(shell)
const workspace = useWorkspaceStore()
const navigation = useRepositoryNavigation()
const inspection = useWorktreeInspection()
const { path: inspectionPath, comparison: inspectionComparison, files: inspectionFiles,
  selectedPath: inspectionSelectedPath, row: inspectionRow, error: inspectionError, loading: inspectionLoading } = inspection
const now = useClock()
const leftWidth = ref<number>(REPO_LAYOUT.explorer)
const rightWidth = ref<number>(REPO_LAYOUT.inspector)
const diffHeight = ref<number>(REPO_LAYOUT.diff)
const leftCollapsed = ref(false)
const rightCollapsed = ref(false)
const settingsOpen = ref(false)
const tab = ref<'history' | 'changes'>('history')
const search = ref('')
const explorerQuery = ref('')
const workspaceElement = ref<HTMLElement | null>(null)
const graphScrollTop = ref(0)
const diffScrollTop = ref(0)
const diffScrollLeft = ref(0)
const graphReveal = ref<GraphRevealTarget | null>(null)
const focused = ref(false)
const diffClosed = ref(false)
const workingPath = ref<string | null>(null)
const workingRowKey = ref<string | null>(null)
const { rows: statusRows } = useWorkingTreeRows()
const workingFile = computed(() => workingPath.value === null ? diffFiles.value[0] : diffFiles.value.find(file => diffFilePath(file) === workingPath.value))
const file = computed(() => inspectionPath.value !== null ? inspection.selectedFile.value : selectedSha.value !== null ? selectedDiffFile.value : workingFile.value)
const filePath = computed(() => file.value === undefined ? null : diffFilePath(file.value))
const showDiff = computed(() => !diffClosed.value && file.value !== undefined && filePath.value !== null)
const canStage = computed(() => inspectionPath.value === null && selectedSha.value === null && diffTarget.value.kind !== 'treeToTree')
const diffContextKey = computed(() => JSON.stringify([repoPath.value, inspectionPath.value, selectedSha.value,
  inspectionPath.value !== null ? inspectionComparison.value : diffTarget.value]))
const comparisonLabel = computed(() => inspectionPath.value !== null
  ? `${inspectionRow.value?.worktree.branchName ?? inspectionPath.value} · ${DIFF_COPY[inspectionComparison.value]}`
  : selectedSha.value !== null ? `${selectedSha.value} · ${copy.history}` : DIFF_COPY[diffTarget.value.kind])
const inspectedFiles = computed(() => inspectionFiles.value.flatMap(entry => {
  const path = diffFilePath(entry)
  return path === null ? [] : [{ file: entry, path }]
}))
const changeCount = computed(() => status.value?.entries.filter(entry => entry.indexStatus !== 'ignored' && entry.worktreeStatus !== 'ignored').length ?? 0)

async function showChanges(): Promise<void> {
  graphReveal.value = null
  inspection.close()
  repository.selectUncommitted()
  tab.value = 'changes'
  focused.value = false
  diffClosed.value = false
  await repository.loadDiff()
}
function showHistory(): void { tab.value = 'history'; focused.value = false }
async function inspectWorktree(path: string, reveal = false): Promise<void> {
  graphReveal.value = reveal ? { kind: 'worktree', path } : null
  if (reveal) search.value = ''
  tab.value = 'history'
  focused.value = false
  diffClosed.value = false
  rightCollapsed.value = false
  await inspection.inspect(path)
}
async function selectStatusFile(path: string, group: RepositoryStatusGroup): Promise<void> {
  repository.setDiffTarget({ kind: group === 'staged' ? 'indexToHead' : 'workdirToIndex' })
  workingPath.value = path
  workingRowKey.value = workingTreeRowKey(group, path)
  diffClosed.value = false
  await repository.loadDiff()
}
function selectWorkingFile(path: string): void {
  const staged = diffTarget.value.kind === 'indexToHead'
  workingPath.value = path
  workingRowKey.value = statusRows.value
    .find(row => row.entry.path === path && (row.group === 'staged') === staged)?.key ?? null
  diffClosed.value = false
}
async function selectWorkingComparison(kind: WorkingComparison): Promise<void> {
  diffClosed.value = false
  workingPath.value = null
  workingRowKey.value = null
  if (inspectionPath.value !== null) { inspectionComparison.value = kind; await inspection.load() }
  else { repository.setDiffTarget({ kind }); await repository.loadDiff() }
}
function selectInspectedFile(path: string): void { inspectionSelectedPath.value = path; diffClosed.value = false }
function selectRef(sha: string): void {
  inspection.close()
  tab.value = 'history'
  focused.value = false
  diffClosed.value = false
  search.value = ''
  graphReveal.value = { kind: 'commit', sha }
  if (repository.selectedSha !== sha || repository.commitDiffLoadState === 'error' || repository.commitDiffLoadState === 'idle') {
    void repository.selectCommit(sha)
  }
}
function closeDiff(): void { diffClosed.value = true; focused.value = false }
async function refresh(): Promise<void> { if (repoPath.value !== null) await repository.refreshRepository() }
watch(selectedSha, sha => { if (sha !== null) { inspection.close(); tab.value = 'history'; diffClosed.value = false; focused.value = false } })
watch(() => repository.commitGraph, commits => {
  const sha = selectedSha.value
  if (sha !== null && !commits.some(commit => commit.sha === sha)) graphReveal.value = { kind: 'commit', sha }
}, { flush: 'sync' })
const reloadedRevision = new Map<TabId, number>()
// NGG-150: a tab switch alone must not re-trigger a reload.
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
watch(selectedPath, () => { if (repository.activeTabId === viewOwnerTab) diffClosed.value = false })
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
// NGG-151: a repo reload within the same tab resets this view; a genuine
// tab switch parks it under the outgoing tab and restores the incoming one.
watch(
  () => [repository.activeTabId, repoPath.value] as const,
  (current, previous) => {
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
  return {
    worktreePath: repoPath.value ?? '', surface: tab.value, search: search.value, explorerQuery: explorerQuery.value,
    graphReveal: graphReveal.value, selectedSha: selectedSha.value,
    workingPath: selectedSha.value === null ? workingPath.value : selectedPath.value,
    workingRowKey: workingRowKey.value,
    workingComparison: diffTarget.value.kind === 'indexToHead' ? 'indexToHead' : 'workdirToIndex',
    inspection: inspectionPath.value === null ? null : { path: inspectionPath.value, comparison: inspectionComparison.value, selectedPath: inspectionSelectedPath.value },
    graphScrollTop: graphScrollTop.value, diffScrollTop: diffScrollTop.value, diffScrollLeft: diffScrollLeft.value,
    layout: { explorerWidth: leftWidth.value, inspectorWidth: rightWidth.value, diffHeight: diffHeight.value,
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
  let missing = false
  const scopedTab = repository.activeTabId
  inspection.close()
  graphReveal.value = null
  search.value = state.search
  explorerQuery.value = state.explorerQuery
  focused.value = false
  workingPath.value = null
  workingRowKey.value = null
  if (state.inspection !== null) {
    repository.selectUncommitted(scopedTab)
    const candidate = repository.worktreeRows.find(row => row.worktree.path === state.inspection?.path && row.state !== null && row.error === null)
    if (candidate === undefined) missing = true
    else {
      inspectionPath.value = state.inspection.path
      inspectionComparison.value = state.inspection.comparison
      await inspection.load()
      if (!current()) return null
      if (state.inspection.selectedPath !== null && inspectionFiles.value.some(entry => diffFilePath(entry) === state.inspection?.selectedPath)) inspectionSelectedPath.value = state.inspection.selectedPath
      else if (state.inspection.selectedPath !== null) { inspectionSelectedPath.value = null; missing = true }
    }
  } else if (state.selectedSha !== null && repository.commitGraph.some(commit => commit.sha === state.selectedSha)) {
    await repository.selectCommit(state.selectedSha, scopedTab)
    if (!current()) return null
    if (state.workingPath !== null && repository.commitDiffFiles.some(entry => diffFilePath(entry) === state.workingPath)) repository.selectPath(state.workingPath, scopedTab)
    else if (state.workingPath !== null) missing = true
  } else {
    if (state.selectedSha !== null) { missing = true; graphReveal.value = { kind: 'commit', sha: state.selectedSha } }
    repository.selectUncommitted(scopedTab)
    repository.setDiffTarget({ kind: state.workingComparison }, scopedTab)
    if (state.surface === 'changes' || state.workingPath !== null) {
      await repository.loadDiff(false, scopedTab)
      if (!current()) return null
      if (state.workingPath !== null && diffFiles.value.some(entry => diffFilePath(entry) === state.workingPath)) {
        workingPath.value = state.workingPath
        workingRowKey.value = statusRows.value.find(row => row.key === state.workingRowKey && row.entry.path === state.workingPath)?.key ?? null
      } else if (state.workingPath !== null) missing = true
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
  if (state.graphReveal !== null) {
    const reveal = state.graphReveal
    const exists = reveal.kind === 'commit' ? repository.commitGraph.some(commit => commit.sha === reveal.sha)
      : repository.worktreeRows.some(row => row.worktree.path === reveal.path)
    if (!exists) missing = true
    if (exists || reveal.kind === 'commit') graphReveal.value = reveal
  }
  await restoreScroll(state, current)
  return missing ? VIEW_STATE_COPY.missing : null
}
const viewPersistence = useWorktreeViewPersistence({
  key: computed(() => repoPath.value === null ? null : JSON.stringify([repository.activeTabId, repoPath.value, repository.loadGeneration])),
  path: repoPath,
  ready: computed(() => repository.loadState === 'ready' && ['ready', 'error'].includes(repository.worktreeLoadState)),
  capture: captureView,
  restore: restoreView,
})
const { restoring: restoringView, error: viewStateError, notice: viewStateNotice } = viewPersistence
watch([filePath, diffContextKey], () => {
  if (!restoringView.value) { diffScrollTop.value = 0; diffScrollLeft.value = 0 }
})
watch(tab, async value => {
  if (value !== 'history' || restoringView.value) return
  await nextTick()
  const graph = workspaceElement.value?.querySelector<HTMLElement>(VIEW_STATE_SELECTORS.graph)
  if (graph) { graph.scrollTop = graphScrollTop.value; graph.dispatchEvent(new Event('scroll')) }
})

</script>

<template>
  <div ref="workspaceElement" class="repo-workspace" data-ui="repo.workspace" @scroll.capture="captureScroll" @pointerdown.capture="viewPersistence.interact" @keydown.capture="viewPersistence.interact">
    <header class="repo-toolbar">
      <GcRepositorySwitchers @switched="sha => { surface = 'graph'; settingsOpen = false; if (sha !== null) selectRef(sha) }" />
      <div class="repo-tools">
        <button data-ui="repo.refresh" :disabled="repository.loadState === 'loading' || repoPath === null" @click="refresh">↻ {{ copy.refresh }}</button>
        <GcRepositoryCommands />
      </div>
      <button :title="copy.providerUnknown" class="remote-label" @click="settingsOpen = true"><GcIcon name="remote" size="branch" />{{ remoteNames.join(', ') || copy.noRemotes }}</button>
      <span v-if="repository.refreshState === 'loading'" role="status" class="refresh-note">{{ REFRESH_COPY.updating }}</span>
      <button v-if="repository.refreshError" role="alert" class="refresh-note text-red" :title="repository.refreshError.message" @click="refresh">{{ REFRESH_COPY.retry }}</button>
      <button data-ui="repo.settings.open" :aria-label="copy.settings" @click="settingsOpen = true"><GcIcon name="settings" size="control" /></button>
    </header>
    <p v-if="restoringView" class="view-state-note" role="status">{{ VIEW_STATE_COPY.restoring }}</p>
    <p v-if="viewStateError" class="view-state-note text-red" role="alert">{{ viewStateError }} <button data-ui="repo.view-state.retry" @click="viewPersistence.retry">{{ VIEW_STATE_COPY.retry }}</button></p>
    <p v-if="viewStateNotice" class="view-state-note" role="status">{{ viewStateNotice }}</p>
    <GcRepositorySettings v-if="settingsOpen" @back="settingsOpen = false" />
    <div v-show="!settingsOpen" class="repo-body">
      <nav :aria-label="REPOSITORY_SURFACE_COPY.navigation" class="repo-surfaces">
        <button v-for="destination in REPOSITORY_SURFACES" :key="destination.id" :data-repository-surface="destination.id"
          :aria-pressed="surface === destination.id" @click="shell.navigate({ view: 'repository', surface: destination.id })">{{ destination.id === 'graph' ? copy.history : destination.label }}</button>
      </nav>
      <div v-if="surface === 'graph'" class="repo-columns">
        <div class="explorer-column" :style="{ width: `${leftCollapsed ? REPO_LAYOUT.rail : leftWidth}px` }">
          <GcWorkspaceSidebar v-model:query="explorerQuery" :collapsed="leftCollapsed" :managing-worktrees="managingWorktrees"
            @toggle-collapsed="leftCollapsed = !leftCollapsed" @changes="showChanges" @settings="settingsOpen = true"
            @inspect-worktree="inspectWorktree($event, true)" @select-ref="selectRef" @manage-worktrees="managingWorktrees = !managingWorktrees">
            <template v-if="managingWorktrees" #worktrees><GcWorktreeManager /></template>
          </GcWorkspaceSidebar>
        </div>
        <GcResizeHandle v-if="!leftCollapsed" v-model="leftWidth" :min="REPO_LAYOUT.minExplorer" :max="REPO_LAYOUT.maxExplorer" :label="copy.resizeExplorer" />
        <section class="repo-center" :aria-label="copy.history">
          <div class="repo-viewbar">
            <button data-ui="repo.history" :aria-pressed="tab === 'history'" @click="showHistory">{{ copy.history }}</button>
            <button data-ui="repo.changes" :aria-pressed="tab === 'changes'" @click="showChanges">{{ copy.changes }} <small>{{ changeCount }}</small></button>
            <input v-model="search" type="search" :aria-label="copy.search" :placeholder="copy.search">
          </div>
          <GcCommitGraphPanel v-show="tab === 'history' && !(focused && showDiff)" :now="now" :query="search" :reveal-target="graphReveal" :selected-worktree="inspectionPath" @inspect-worktree="inspectWorktree" @select="graphReveal = null; inspection.close(); diffClosed = false" />
          <div v-show="tab === 'changes' && !(focused && showDiff)" class="working-changes">
            <GcRepositoryStatusPanel :selected-key="workingRowKey" @select="selectStatusFile" />
          </div>
          <GcDiscardConfirmation v-if="discardConfirmation && canStage" :confirmation="discardConfirmation" @cancel="repository.cancelDiscard()" @confirm="repository.confirmDiscard()" />
          <GcResizeHandle v-if="showDiff && !focused" v-model="diffHeight" axis="y" :direction="-1" :min="REPO_LAYOUT.minDiff" :max="REPO_LAYOUT.maxDiff" :label="copy.resizeDiff" />
          <div v-if="showDiff && file !== undefined && filePath !== null" class="repo-diff-slot" :class="{ focused }" :style="focused ? {} : { height: `${diffHeight}px` }">
            <GcRepositoryDiffPanel :repo-path="inspectionPath ?? repoPath" :file="file" :path="filePath" :comparison="comparisonLabel" :context-key="diffContextKey" :focused="focused" :selectable="canStage" :selection-disabled="diffLoadState !== 'ready' || Object.values(stagingPending).some(Boolean)" @close="closeDiff" @focus="focused = !focused">
              <template #actions="{ selection, selectedCount }">
                <div v-if="canStage && selection !== null" class="hunk-actions">
                  <GcButton :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', selection.id)]" @click="repository.mutateHunk(selection.id, diffTarget.kind === 'indexToHead' ? 'unstage' : 'stage', null, selection.lines)">{{ diffTarget.kind === 'indexToHead' ? (selectedCount ? LINE_SELECTION_COPY.unstage : STAGING_COPY.unstage) : (selectedCount ? LINE_SELECTION_COPY.stage : STAGING_COPY.stage) }}</GcButton>
                  <GcButton v-if="diffTarget.kind === 'workdirToIndex'" :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', selection.id)]" @click="repository.requestDiscard(selection.id, null, selection.lines)">{{ selectedCount ? LINE_SELECTION_COPY.discard : STAGING_COPY.discard }}</GcButton>
                </div>
              </template>
            </GcRepositoryDiffPanel>
          </div>
        </section>
        <GcResizeHandle v-if="!rightCollapsed" v-model="rightWidth" :direction="-1" :min="REPO_LAYOUT.minInspector" :max="REPO_LAYOUT.maxInspector" :label="copy.resizeInspector" />
        <aside class="repo-inspector" :class="{ collapsed: rightCollapsed }" :style="{ width: `${rightCollapsed ? REPO_LAYOUT.rail : rightWidth}px` }">
          <header><button data-ui="repo.inspector.toggle" :aria-expanded="!rightCollapsed" :aria-label="rightCollapsed ? copy.expandInspector : copy.collapseInspector" @click="rightCollapsed = !rightCollapsed">{{ rightCollapsed ? '«' : '»' }}</button><span v-if="!rightCollapsed">{{ inspectionPath ? copy.worktree : copy.inspector }}</span></header>
          <div v-show="!rightCollapsed" class="inspector-content">
            <template v-if="inspectionPath !== null">
              <div class="inspection-summary"><b>{{ inspectionRow?.worktree.branchName ?? copy.detached }}</b><p>{{ inspectionPath }}</p><button @click="navigation.openPath(inspectionPath)">{{ copy.openWorktree }} ↗</button><small>{{ copy.inspecting }}</small></div>
            </template>
            <GcCommitDetailPanel v-else-if="selectedSha !== null" :now="now" :inline-diff="false" @navigate="selectRef" />
            <template v-if="inspectionPath !== null || selectedSha === null">
              <div class="comparison-tabs">
                <button :aria-pressed="(inspectionPath ? inspectionComparison : diffTarget.kind) === 'workdirToIndex'" @click="selectWorkingComparison('workdirToIndex')">{{ copy.unstaged }}</button>
                <button :aria-pressed="(inspectionPath ? inspectionComparison : diffTarget.kind) === 'indexToHead'" @click="selectWorkingComparison('indexToHead')">{{ copy.staged }}</button>
              </div>
              <p v-if="inspectionLoading || diffLoadState === 'loading' && inspectionPath === null" role="status" class="inspection-note">{{ copy.loading }}</p>
              <p v-if="inspectionError || inspectionPath === null && diffError" role="alert" class="inspection-note text-red">{{ (inspectionError ?? diffError)?.message }}<button @click="inspectionPath ? inspection.load() : repository.loadDiff()">{{ copy.retry }}</button></p>
              <p v-if="stagingError && inspectionPath === null" role="alert" class="inspection-note text-red">{{ stagingError.message }}</p>
              <template v-if="inspectionPath !== null">
                <GcCommitFileRow v-for="entry in inspectedFiles" :key="entry.path" :file="entry.file" :path="entry.path" :selected="entry.path === inspectionSelectedPath" @select="selectInspectedFile" />
                <p v-if="!inspectionLoading && !inspectionError && !inspectedFiles.length" class="inspection-note">{{ copy.empty }}</p>
              </template>
              <template v-else>
                <template v-for="(entry, index) in diffFiles" :key="index">
                  <GcCommitFileRow v-if="diffFilePath(entry) !== null" :file="entry" :path="diffFilePath(entry)!" :selected="entry === workingFile" @select="selectWorkingFile" />
                </template>
                <p v-if="diffLoadState === 'idle'" class="inspection-note">{{ copy.chooseFile }}</p>
                <p v-else-if="diffLoadState === 'ready' && !diffFiles.length" class="inspection-note">{{ copy.empty }}</p>
              </template>
            </template>
          </div>
        </aside>
      </div>
      <div v-else-if="surface === 'rebase'" class="flex min-h-0 flex-1">
        <div class="min-w-0 flex-1 overflow-y-auto px-gc-22 py-gc-18"><GcRebasePanel /></div>
        <aside class="w-gc-392 shrink-0 overflow-y-auto border-l border-bd bg-panel"><GcRebasePreview /></aside>
      </div>
      <GcDiffViewer v-else-if="surface === 'compare'" />
      <GcConflictResolutionPanel v-else :repo-path="repoPath" :our-label="CONFLICT_COPY.sides.ours" :their-label="CONFLICT_COPY.sides.theirs" />
    </div>
  </div>
</template>

<style scoped>
.repo-workspace { height: 100%; min-height: 0; display: flex; flex-direction: column; background: var(--gc-bg); font-size: 12px; }
.view-state-note { flex: none; padding: var(--gc-size-4) var(--gc-size-12); font-size: var(--gc-size-11); color: var(--gc-tx2); }
.repo-toolbar { min-height: 42px; display: flex; align-items: center; gap: 12px; padding: 5px 12px; border-bottom: 1px solid var(--gc-bd); flex: none; }
.refresh-note { font-size: 11px; color: var(--gc-tx2); white-space: nowrap; }
.repo-tools { display: flex; margin: 0 auto; }
button { padding: 4px 8px; border-radius: 3px; }
button:hover:not(:disabled), button[aria-pressed=true] { background: var(--gc-acbg); color: var(--gc-ac2); }
button:disabled { opacity: .4; cursor: default; }
.remote-label { display: flex; gap: 6px; align-items: center; max-width: 210px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--gc-tx2); }
.repo-body { display: flex; flex: 1; min-height: 0; flex-direction: column; }
.repo-surfaces { min-height: 30px; display: flex; gap: 6px; padding: 2px 10px; border-bottom: 1px solid var(--gc-bd); color: var(--gc-tx2); flex: none; font-size: 11px; }
.repo-columns { display: flex; flex: 1; min-height: 0; overflow: auto; }
.explorer-column, .repo-inspector { flex: none; min-height: 0; overflow: hidden; }
.repo-center { display: flex; flex-direction: column; min-width: 280px; min-height: 0; flex: 1; overflow: hidden; }
.repo-viewbar { height: 36px; display: flex; align-items: center; gap: 5px; padding: 3px 8px; border-bottom: 1px solid var(--gc-bd); flex: none; }
.repo-viewbar input { margin-left: auto; background: var(--gc-elev); border: 1px solid var(--gc-bd); padding: 3px 8px; width: min(260px,45%); min-width: 90px; border-radius: 3px; font-size: 11px; }
.repo-viewbar small { padding: 0 4px; background: var(--gc-elev2); border-radius: 3px; }
.working-changes { min-height: 0; flex: 1; overflow: hidden; display: flex; }
.repo-diff-slot { flex: none; min-height: 140px; max-height: calc(100% - 75px); }
.repo-diff-slot.focused { flex: 1; max-height: none; }
.repo-inspector { display: flex; flex-direction: column; background: var(--gc-elev2); }
.repo-inspector>header { display: flex; align-items: center; gap: 10px; height: 36px; border-bottom: 1px solid var(--gc-bd); padding: 4px; color: var(--gc-tx2); flex: none; }
.inspector-content { flex: 1; min-height: 0; overflow: auto; }
.inspector-content :deep(aside) { width: 100%; border: 0; background: transparent; }
.inspection-summary { padding: 14px 12px; border-bottom: 1px solid var(--gc-bd); }
.inspection-summary p { overflow-wrap: anywhere; font-size: 11px; color: var(--gc-tx2); margin: 8px 0; }
.inspection-summary small { display: block; color: var(--gc-tx2); margin-top: 12px; }
.inspection-note { padding: 12px; font-size: 12px; }
.comparison-tabs { display: flex; gap: 6px; padding: 8px; border-bottom: 1px solid var(--gc-bd); }
.hunk-actions { padding: 4px 12px; }
.hunk-actions :deep(button) { height: 24px; font-size: 11px; border-radius: 3px; }
@media(max-width:1000px) { .repo-toolbar .repo-tools button:disabled { display: none; } .remote-label { max-width: 150px; } }
</style>
