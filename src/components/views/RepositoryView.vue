<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcResizeHandle from '@/components/atoms/GcResizeHandle.vue'
import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import GcRebasePreview from '@/components/molecules/GcRebasePreview.vue'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRebasePanel from '@/components/organisms/GcRebasePanel.vue'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'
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
import type { TabId } from '@/stores/workspace'

const repository = useRepositoryStore()
const { repoPath, selectedSha, selectedPath, selectedDiffFile, remoteNames, status,
  diffFiles, diffTarget, diffLoadState, diffError, stagingError, stagingPending } = storeToRefs(repository)
const shell = useShellStore()
const { repositorySurface: surface, managingWorktrees } = storeToRefs(shell)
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
watch(selectedPath, () => { diffClosed.value = false })
watch(repoPath, () => { graphReveal.value = null; settingsOpen.value = false; tab.value = 'history'; focused.value = false; workingPath.value = null; workingRowKey.value = null; diffClosed.value = false })
</script>

<template>
  <div class="repo-workspace" data-ui="repo.workspace">
    <header class="repo-toolbar">
      <GcRepositorySwitchers @switched="sha => { surface = 'graph'; settingsOpen = false; if (sha !== null) selectRef(sha) }" />
      <div class="repo-tools">
        <button data-ui="repo.refresh" :disabled="repository.loadState === 'loading' || repoPath === null" @click="refresh">↻ {{ copy.refresh }}</button>
        <button v-for="action in ['fetch', 'pull', 'push'] as const" :key="action" disabled :title="copy.transportUnavailable">{{ copy[action] }}</button>
      </div>
      <button :title="copy.providerUnknown" class="remote-label" @click="settingsOpen = true"><GcIcon name="remote" size="branch" />{{ remoteNames.join(', ') || copy.noRemotes }}</button>
      <span v-if="repository.refreshState === 'loading'" role="status" class="refresh-note">{{ REFRESH_COPY.updating }}</span>
      <button v-if="repository.refreshError" role="alert" class="refresh-note text-red" :title="repository.refreshError.message" @click="refresh">{{ REFRESH_COPY.retry }}</button>
      <button data-ui="repo.settings.open" :aria-label="copy.settings" @click="settingsOpen = true"><GcIcon name="settings" size="control" /></button>
    </header>
    <GcRepositorySettings v-if="settingsOpen" @back="settingsOpen = false" />
    <div v-show="!settingsOpen" class="repo-body">
      <nav :aria-label="REPOSITORY_SURFACE_COPY.navigation" class="repo-surfaces">
        <button v-for="destination in REPOSITORY_SURFACES" :key="destination.id" :data-repository-surface="destination.id"
          :aria-pressed="surface === destination.id" @click="shell.navigate({ view: 'repository', surface: destination.id })">{{ destination.id === 'graph' ? copy.history : destination.label }}</button>
      </nav>
      <div v-if="surface === 'graph'" class="repo-columns">
        <div class="explorer-column" :style="{ width: `${leftCollapsed ? REPO_LAYOUT.rail : leftWidth}px` }">
          <GcWorkspaceSidebar :collapsed="leftCollapsed" :managing-worktrees="managingWorktrees"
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
          <GcResizeHandle v-if="showDiff && !focused" v-model="diffHeight" axis="y" :direction="-1" :min="REPO_LAYOUT.minDiff" :max="REPO_LAYOUT.maxDiff" :label="copy.resizeDiff" />
          <div v-if="showDiff && file !== undefined && filePath !== null" class="repo-diff-slot" :class="{ focused }" :style="focused ? {} : { height: `${diffHeight}px` }">
            <GcRepositoryDiffPanel :repo-path="inspectionPath ?? repoPath" :file="file" :path="filePath" :comparison="comparisonLabel" :context-key="diffContextKey" :focused="focused" @close="closeDiff" @focus="focused = !focused">
              <template #actions="{ hunk }">
                <div v-if="canStage && hunk.selection !== null" class="hunk-actions">
                  <GcButton :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', hunk.selection.id)]" @click="repository.mutateHunk(hunk.selection.id, diffTarget.kind === 'indexToHead' ? 'unstage' : 'stage')">{{ diffTarget.kind === 'indexToHead' ? STAGING_COPY.unstage : STAGING_COPY.stage }}</GcButton>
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
.repo-workspace { height: 100%; min-height: 0; display: flex; flex-direction: column; background: #11151d; font-size: 12px; }
.repo-toolbar { min-height: 42px; display: flex; align-items: center; gap: 12px; padding: 5px 12px; border-bottom: 1px solid #2b303d; flex: none; }
.refresh-note { font-size: 11px; color: #a6afbf; white-space: nowrap; }
.repo-tools { display: flex; margin: 0 auto; }
button { padding: 4px 8px; border-radius: 3px; }
button:hover:not(:disabled), button[aria-pressed=true] { background: #302b48; color: #d2c6ff; }
button:disabled { opacity: .4; cursor: default; }
.remote-label { display: flex; gap: 6px; align-items: center; max-width: 210px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: #a6afbf; }
.repo-body { display: flex; flex: 1; min-height: 0; flex-direction: column; }
.repo-surfaces { min-height: 30px; display: flex; gap: 6px; padding: 2px 10px; border-bottom: 1px solid #2b303d; color: #a9b1c0; flex: none; font-size: 11px; }
.repo-columns { display: flex; flex: 1; min-height: 0; overflow: auto; }
.explorer-column, .repo-inspector { flex: none; min-height: 0; overflow: hidden; }
.repo-center { display: flex; flex-direction: column; min-width: 280px; min-height: 0; flex: 1; overflow: hidden; }
.repo-viewbar { height: 36px; display: flex; align-items: center; gap: 5px; padding: 3px 8px; border-bottom: 1px solid #2b303d; flex: none; }
.repo-viewbar input { margin-left: auto; background: #141924; border: 1px solid #333a48; padding: 3px 8px; width: min(260px,45%); min-width: 90px; border-radius: 3px; font-size: 11px; }
.repo-viewbar small { padding: 0 4px; background: #313142; border-radius: 3px; }
.working-changes { min-height: 0; flex: 1; overflow: hidden; display: flex; }
.repo-diff-slot { flex: none; min-height: 140px; max-height: calc(100% - 75px); }
.repo-diff-slot.focused { flex: 1; max-height: none; }
.repo-inspector { display: flex; flex-direction: column; background: #1a1f2a; }
.repo-inspector>header { display: flex; align-items: center; gap: 10px; height: 36px; border-bottom: 1px solid #2b303d; padding: 4px; color: #a9b1c0; flex: none; }
.inspector-content { flex: 1; min-height: 0; overflow: auto; }
.inspector-content :deep(aside) { width: 100%; border: 0; background: transparent; }
.inspection-summary { padding: 14px 12px; border-bottom: 1px solid #2b303d; }
.inspection-summary p { overflow-wrap: anywhere; font-size: 11px; color: #a7b1c2; margin: 8px 0; }
.inspection-summary small { display: block; color: #a7b1c2; margin-top: 12px; }
.inspection-note { padding: 12px; font-size: 12px; }
.comparison-tabs { display: flex; gap: 6px; padding: 8px; border-bottom: 1px solid #2b303d; }
.hunk-actions { padding: 4px 12px; }
.hunk-actions :deep(button) { height: 24px; font-size: 11px; border-radius: 3px; }
@media(max-width:1000px) { .repo-toolbar .repo-tools button:disabled { display: none; } .remote-label { max-width: 150px; } }
</style>
