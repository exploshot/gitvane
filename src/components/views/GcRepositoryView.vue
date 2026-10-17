<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import { computed } from 'vue'
import GcBranchHealthPanel from '@/components/organisms/GcBranchHealthPanel.vue'
import GcBranchIntegrationDialog from '@/components/organisms/GcBranchIntegrationDialog.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCommitComposer from '@/components/organisms/GcCommitComposer.vue'
import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcDiscardConfirmation from '@/components/molecules/GcDiscardConfirmation.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcFilePath from '@/components/molecules/GcFilePath.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcIssueIntake from '@/components/organisms/GcIssueIntake.vue'
import GcMenuButton from '@/components/molecules/GcMenuButton.vue'
import GcRebaseModeBar from '@/components/organisms/GcRebaseModeBar.vue'
import GcRebasePanel from '@/components/organisms/GcRebasePanel.vue'
import GcRebasePreview from '@/components/organisms/GcRebasePreview.vue'
import GcRemoteConnectionBanner from '@/components/organisms/GcRemoteConnectionBanner.vue'
import GcRepositoryCommands from '@/components/organisms/GcRepositoryCommands.vue'
import GcRecoveredIntegrationSessions from '@/components/organisms/GcRecoveredIntegrationSessions.vue'
import GcRepositoryDiffPanel from '@/components/organisms/GcRepositoryDiffPanel.vue'
import GcRepositoryInsights from '@/components/organisms/GcRepositoryInsights.vue'
import GcRepositoryOperationBanner from '@/components/molecules/GcRepositoryOperationBanner.vue'
import GcRepositoryPullRequestsPanel from '@/components/organisms/GcRepositoryPullRequestsPanel.vue'
import GcRepositorySettings from '@/components/organisms/GcRepositorySettings.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcRepositorySwitchers from '@/components/organisms/GcRepositorySwitchers.vue'
import GcRepositoryViewSwitcher from '@/components/molecules/GcRepositoryViewSwitcher.vue'
import GcResizeHandle from '@/components/atoms/GcResizeHandle.vue'
import GcStackPanel from '@/components/organisms/GcStackPanel.vue'
import GcSubmoduleInspector from '@/components/organisms/GcSubmoduleInspector.vue'
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcWorkingChangesLists from '@/components/organisms/GcWorkingChangesLists.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcWorktreeManager from '@/components/organisms/GcWorktreeManager.vue'
import { REPOSITORY_COPY, REPOSITORY_UNAVAILABLE_COPY } from '@/constants/copy'
import { BRANCH_INTEGRATION_COPY } from '@/constants/branchIntegration'
import { DIFF_COPY } from '@/constants/diff'
import { HISTORY_PURGE_COPY } from '@/constants/historyPurge'
import { HISTORY_SEARCH_COPY } from '@/constants/historySearch'
import { REPOSITORY_HEADER_COPY } from '@/constants/repositoryHeader'
import { REPOSITORY_INSPECTOR_COPY } from '@/constants/repositoryInspector'
import { REPO_LAYOUT, WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import { STASH_COPY } from '@/constants/stash'
import { SUBMODULE_COPY } from '@/constants/submodules'
import { WORKTREE_VIEW_SEARCH_MAX_LENGTH } from '@/constants/explorer'
import { REPOSITORY_TAB_KIND } from '@/constants/workspace'
import { hunkControlLabel, hunkDiscardText, hunkStageText, stagingKey } from '@/constants/staging'
import { canonicalRepositoryPath } from '@/composables/useRepositoryPath'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'
import { useRepositoryViewBase } from '@/composables/useRepositoryViewBase'
import { useRepositoryViewState } from '@/composables/useRepositoryViewState'

let controls!: Parameters<typeof useRepositoryViewBase>[0]
const base = useRepositoryViewBase({
  clearNotice: () => controls.clearNotice(),
  interact: event => controls.interact(event),
  restoreScroll: (state, current) => controls.restoreScroll(state, current),
})
const persisted = useRepositoryViewState(base, value => { controls = value })
const {
  repository, historyPurge, workspace, picker, sessionGrantRequired, remoteRepository, recentUnavailableReason, repositoryFailure,
  repositoryUnavailable, removeUnavailableRepository, reopenRepository, inspection, submodules, submoduleActionPending, isSubtreePullPending, isAddSubtreePending,
  inspectorContent, commitComposer, repositoryCommands, workspaceSidebar, worktreeInitialBranch, now, leftWidth, rightWidth,
  diffHeight, leftCollapsed, rightCollapsed, settingsOpen, stashSaveDialogOpen, tab, historySearchOpen, search,
  explorerQuery, workspaceElement, compactHeader, graphReveal, focused, diffClosed, columnsElement, availableDiffHeight,
  displayedDiffHeight, workingRowKey, workingCounts, file, filePath, paneLoading, paneError, hydrationStatus,
  showDiff, expandedDiff, canStage, canEditSource, saveWorkingFile, diffContextKey, comparisonLabel, comparisonTarget,
  inspectorHeading, inspectorEntries, fileQuery, workingComparison, onWorkspaceKeydown, changeCount, acceptSelection, focusCommit,
  showChanges, showHistory, createBranchAt, checkoutBranch, createWorktreeFromBranch, inspectWorktree, selectStatusFile, selectChangesFile,
  ignoreWorkingFile, mutateWorkingFile, mutateWorkingFiles, selectRef, openStackHistory, openStackDiff, inspectSubmodule, retrySubmodule,
  openSubmodule, openInspectedWorktree, initSubmodule, syncSubmoduleUrl, updateSubmodule, removeSubmodule, pullSubtree, addSubtree,
  parentTab, backToParent, closeDiff, retryInspection, retryDiff, refresh, repoPath, selectedSha,
  selectedPath, commitDiffLoadState, workingDiffPath, diffTarget, diffLoadState, diffError, stagingPending,
  discardConfirmation, surface, managingWorktrees, branchIntegration, integrationConflictPath, integrationConflictSourcePath, inspectRecoveredIntegration,
  inspectIntegrationConflicts, continueIntegrationRebase, abortIntegrationRebase, continueIntegrationMerge, abortIntegrationMerge, modes, operation,
  rebaseMode, selectedShas, rangeEnd, compareSha, clearComparison, toggleCommitSha, selectCommitRange, compareSelected,
  resolveOperation, continueOperation, abortOperation, selectView, inspectionPath, inspectionOperationPath, inspectionSelectedPath, inspectionRow,
  inspectionError, inspectionLoading, submoduleEntries, submoduleIssues, submoduleTruncation, submoduleListState, submoduleListError, submodulePath,
  submoduleEntry, submoduleInspection, submoduleInspectState, submoduleInspectError, submoduleOpenable, submoduleSubtrees, submoduleSubtreeComplete, submoduleSubtreeState,
  submoduleSubtreeError, submoduleActionError, stashEntries, stashListState, stashListError, stashMutationError, isSaveStashPending, isStashActionPending,
  saveStash, applyStash, popStash, dropStash, stashPreviewPart, activeStashPreview, showStashPart, selectStash,
  workingStats,
} = base
const { viewPersistence, captureScroll } = persisted
const recentReopenFailure = computed(() => {
  const active = workspace.activeTab
  return active?.kind === REPOSITORY_TAB_KIND && active.recentPath != null
    && active.repoPath === repoPath.value && repository.loadState === 'error'
})
const inspectorTabs = computed(() => [
  { id: 'history', label: REPOSITORY_INSPECTOR_COPY.commits, dataUi: 'repo.history' },
  { id: 'changes', label: REPOSITORY_INSPECTOR_COPY.workingChanges, count: changeCount.value ?? copy.unknownCount, dataUi: 'repo.changes' },
] as const)
const stashTabs = computed(() => [
  { id: 'tracked' as const, label: STASH_COPY.trackedChanges, attributes: { 'data-stash-preview': 'tracked' } },
  ...(activeStashPreview.value !== null && activeStashPreview.value.untrackedParentOid !== null
    ? [{ id: 'untracked' as const, label: STASH_COPY.untrackedChanges, attributes: { 'data-stash-preview': 'untracked' } }] : []),
])
</script>

<template>
  <template v-if="repository.ipcContractState === 'bindings-out-of-date'"></template>
  <div v-else-if="sessionGrantRequired && !repositoryUnavailable" data-ui="repo.session-grant" class="flex flex-1 flex-col items-center justify-center gap-gc-8 p-gc-22">
    <GcFilePath v-if="repoPath !== null" :path="repoPath" class="break-all" data-ui="repo.unavailable-path" />
    <GcEmptyState icon="warning" :line="REPOSITORY_UNAVAILABLE_COPY.repository_not_in_session" />
    <GcButton data-ui="repo.grant-action" :disabled="picker.opening.value" @click="reopenRepository">{{ REPOSITORY_COPY.sessionGrantAction }}</GcButton>
  </div>
  <div v-else-if="repositoryUnavailable" data-ui="repo.unavailable" class="flex flex-1 flex-col items-center justify-center gap-gc-8 p-gc-22">
    <GcFilePath v-if="repoPath !== null && !recentReopenFailure" :path="repoPath" class="break-all" data-ui="repo.unavailable-path" />
    <GcEmptyState v-if="!recentReopenFailure" icon="warning" :line="recentUnavailableReason ?? REPOSITORY_UNAVAILABLE_COPY[repositoryFailure?.code ?? ''] ?? REPOSITORY_COPY.unavailableDetail" />
    <GcRemoteConnectionBanner :repo-path="repoPath" :unavailable-reason="repositoryFailure?.code ?? null" />
    <div v-if="!recentReopenFailure" class="flex gap-gc-8">
      <GcButton v-if="!remoteRepository" data-ui="repo.reopen" :disabled="picker.opening.value" @click="reopenRepository">{{ REPOSITORY_COPY.reopenRepository }}</GcButton>
      <GcButton v-if="!remoteRepository" data-ui="repo.locate" :disabled="picker.opening.value" @click="picker.openRepository()">{{ REPOSITORY_COPY.locateRepository }}</GcButton>
      <GcButton data-ui="repo.remove-unavailable" @click="removeUnavailableRepository">{{ REPOSITORY_COPY.removeUnavailable }}</GcButton>
    </div>
  </div>
  <GcEmptyState v-else-if="repository.loadState === 'loading' || repository.loadState === 'idle'" icon="repository" :line="REPOSITORY_COPY.loading" />
  <div v-else ref="workspaceElement" class="repo-workspace" data-ui="repo.workspace" :data-load-generation="repository.loadGeneration" :data-refresh-state="repository.refreshState" :data-refresh-revision="repository.refreshRevision" :data-staging-state="Object.values(stagingPending).some(Boolean) ? 'pending' : 'idle'" @scroll.capture="captureScroll" @pointerdown.capture="viewPersistence.interact" @click.capture="viewPersistence.interact" @keydown.capture="onWorkspaceKeydown">
    <GcToolbar class="repo-toolbar" :label="REPOSITORY_HEADER_COPY.views" surface data-ui="workspace.toolbar">
      <template #start>
      <GcButton unstyled v-if="parentTab" data-ui="repo.back-to-parent" class="parent-link inline-flex items-center gap-gc-4" :aria-label="SUBMODULE_COPY.backToParent(parentTab.label)" :title="SUBMODULE_COPY.backToParent(parentTab.label)" @click="backToParent"><GcIcon name="chevronLeft" aria-hidden="true" /><span>{{ parentTab.label }}</span></GcButton>
      <div data-ui="repo.pickers" class="header-pickers" :class="{ 'mode-locked': rebaseMode }" :inert="rebaseMode || undefined">
        <GcRepositorySwitchers @switched="sha => { surface = 'graph'; settingsOpen = false; if (sha !== null) selectRef(sha) }" />
      </div>
      <span aria-hidden="true" class="header-divider" />
      </template>
      <template #center>
      <GcRebaseModeBar v-if="rebaseMode" />
      <GcRepositoryViewSwitcher v-else :surface="surface" :conflicts="operation !== null || surface === 'conflicts'"
        :conflict-count="operation?.conflicts ?? null" :compare="surface === 'compare'" @select="selectView" />
      </template>
      <template #end>
      <div class="repo-tools">
        <GcButton size="control" variant="repository" data-ui="repo.refresh" :aria-label="copy.refresh" :title="copy.refresh" :disabled="repoPath === null" @click="refresh">↻<template v-if="!compactHeader">&nbsp;{{ copy.refresh }}</template></GcButton>
        <GcRepositoryCommands ref="repositoryCommands" inline-commit :compact="compactHeader" :locked="rebaseMode" @focus-commit="focusCommit"
          @rebase-interactive="modes.openInteractiveRebase()" @compare-with-current="modes.compareWithCurrent()" />
      </div>
      <GcMenuButton v-if="repository.remoteEntriesLoaded && !repository.remoteEntriesError" :label="REPOSITORY_HEADER_COPY.remotesMenu" data-ui="repo.remotes" panel-class="min-w-gc-150" trigger-class="remote-label">
        <GcIcon name="remote" size="branch" /><span>{{ REPOSITORY_HEADER_COPY.remotes(repository.remoteEntries.length) }}</span><GcIcon name="chevronDown" size="tiny" />
        <template #panel><GcButton unstyled v-for="entry in repository.remoteEntries" :key="entry.name" type="button" role="menuitem" :title="entry.name" @click="settingsOpen = true">{{ entry.name }}</GcButton><GcButton unstyled v-if="repository.remoteEntries.length === 0" type="button" role="menuitem" @click="settingsOpen = true">{{ copy.noRemotes }}</GcButton></template>
      </GcMenuButton>
      <GcButton size="iconSmall" variant="repository" data-ui="repo.settings.open" :aria-label="copy.settings" @click="settingsOpen = true"><GcIcon name="settings" size="control" /></GcButton>
      </template>
    </GcToolbar>
    <GcRepositoryOperationBanner v-if="operation !== null" :operation="operation"
      :resolving="surface === 'conflicts' || operation.kind === 'interactiveRebase' && rebaseMode"
      @resolve="resolveOperation" @continue="continueOperation" @abort="abortOperation" />
    <GcRemoteConnectionBanner :repo-path="repoPath" />
    <GcBranchIntegrationDialog @inspect-conflicts="inspectIntegrationConflicts" />
    <GcRecoveredIntegrationSessions :sessions="branchIntegration.sessions" @inspect="inspectRecoveredIntegration" />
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
        <GcSurface variant="island" v-show="!expandedDiff" class="explorer-column" :style="{ width: `${leftCollapsed ? REPO_LAYOUT.rail : leftWidth}px` }">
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
        </GcSurface>
        <GcResizeHandle v-if="!leftCollapsed && !expandedDiff" v-model="leftWidth" :min="REPO_LAYOUT.minExplorer" :max="REPO_LAYOUT.maxExplorer" :label="copy.resizeExplorer" />
        <GcSurface variant="island" as="section" class="repo-center" :aria-label="copy.history">
          <GcToolbar class="repo-viewbar" :label="copy.history" density="compact" bordered>
            <template #start>
            <GcTabs :tabs="inspectorTabs" :model-value="tab" :label="copy.history" size="compact"
              @update:model-value="$event === 'history' ? showHistory() : showChanges()" />
            </template>
            <template #end>
            <GcIconButton v-if="tab === 'history'" icon="search" :label="HISTORY_SEARCH_COPY.open" data-ui="repo.history.code-search" :aria-pressed="historySearchOpen" @click="historySearchOpen = !historySearchOpen" />
            <GcMenuButton v-if="tab === 'history' && repoPath !== null" :label="copy.historyActions" data-ui="repo.history.actions" trigger-class="p-gc-4" panel-class="min-w-gc-210">
              <span aria-hidden="true">⋯</span>
              <template #panel><GcButton unstyled type="button" role="menuitem" data-ui="repo.history.purge" data-destructive @click="historyPurge.open(repoPath, selectedPath === null ? [] : [selectedPath])">{{ HISTORY_PURGE_COPY.action }}</GcButton></template>
            </GcMenuButton>
            <GcButton size="control" variant="repository" v-if="tab === 'history' && compareSha !== null && selectedSha !== null" data-ui="repo.history.compare" :title="rangeEnd === null ? REPOSITORY_HEADER_COPY.compareSelectedTitle : REPOSITORY_HEADER_COPY.compareRangeTitle" @click="compareSelected">{{ REPOSITORY_HEADER_COPY.compareSelected }}</GcButton>
            <GcSearchInput v-if="tab === 'history'" v-model="search" class="history-search" :maxlength="WORKTREE_VIEW_SEARCH_MAX_LENGTH" :label="copy.search" :placeholder="copy.search" :title="copy.searchScope" />
            </template>
          </GcToolbar>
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
                  <GcButton class="hunk-action-button" :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', selection.id)]" :data-staging-verb="diffTarget.kind === 'indexToHead' ? 'unstage' : 'stage'" :aria-label="hunkControlLabel(hunkStageText(diffTarget.kind === 'indexToHead', selectedCount), filePath ?? DIFF_COPY.heading, hunk)" @click="repository.mutateHunk(selection.id, diffTarget.kind === 'indexToHead' ? 'unstage' : 'stage', null, selection.lines)">{{ hunkStageText(diffTarget.kind === 'indexToHead', selectedCount) }}</GcButton>
                  <GcButton v-if="diffTarget.kind === 'workdirToIndex'" class="hunk-action-button" :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', selection.id)]" :aria-label="hunkControlLabel(hunkDiscardText(selectedCount), filePath ?? DIFF_COPY.heading, hunk)" @click="repository.requestDiscard(selection.id, null, selection.lines)">{{ hunkDiscardText(selectedCount) }}</GcButton>
                </div>
              </template>
            </GcRepositoryDiffPanel>
          </div>
        </GcSurface>
        <GcResizeHandle v-if="!rightCollapsed && !expandedDiff" v-model="rightWidth" :direction="-1" :min="REPO_LAYOUT.minInspector" :max="REPO_LAYOUT.maxInspector" :label="copy.resizeInspector" />
        <GcSurface variant="island" v-show="!expandedDiff" as="aside" class="repo-inspector" :class="{ collapsed: rightCollapsed }" :style="{ width: `${rightCollapsed ? REPO_LAYOUT.rail : rightWidth}px` }">
          <header><GcButton size="iconSmall" variant="repository" data-ui="repo.inspector.toggle" :aria-expanded="!rightCollapsed" :aria-label="rightCollapsed ? copy.expandInspector : copy.collapseInspector" @click="rightCollapsed = !rightCollapsed"><GcIcon :name="rightCollapsed ? 'chevronsLeft' : 'chevronsRight'" aria-hidden="true" /></GcButton><GcSectionHeader v-if="!rightCollapsed" variant="panel" :title="inspectorHeading" /></header>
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
              <div class="inspection-summary"><b>{{ inspectionRow?.worktree.branchName ?? copy.detached }}</b><p>{{ visibleRepositoryText(inspectionPath) }}</p><template v-if="repoPath === null || canonicalRepositoryPath(inspectionPath) !== canonicalRepositoryPath(repoPath)"><GcButton size="text" variant="accent" data-ui="inspection.open-worktree" class="inline-flex items-center gap-gc-3" @click="openInspectedWorktree()"><span>{{ copy.openWorktree }}</span><GcIcon name="externalLink" aria-hidden="true" size="utility" /></GcButton><small>{{ copy.inspecting }}</small></template></div>
            </template>
            <GcCommitDetailPanel v-else-if="selectedSha !== null" class="inspector-child" :now="now" :inline-diff="false" :scroll-container="inspectorContent" @select-file="acceptSelection(); diffClosed = false" @navigate="selectRef" />
            <template v-if="inspectionPath !== null || selectedSha === null">
              <GcButton size="sm" v-if="inspectionError || inspectionPath === null && diffError" class="inspection-note" @click="inspectionPath ? retryInspection() : repository.loadDiff(true)">{{ copy.retry }}</GcButton>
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
        </GcSurface>
      </div>
      <div v-else-if="surface === 'rebase'" class="flex min-h-0 flex-1">
        <div class="min-w-0 flex-1 overflow-y-auto px-gc-22 py-gc-18"><GcRebasePanel /></div>
        <aside class="w-gc-392 shrink-0 overflow-y-auto border-l border-bd bg-panel"><GcRebasePreview /></aside>
      </div>
      <div v-else-if="surface === 'compare'" class="flex min-h-0 min-w-0 flex-1 flex-col">
        <div v-if="activeStashPreview" class="flex items-center gap-gc-8 border-b border-bd p-gc-12">
          <span>{{ STASH_COPY.preview }}</span>
          <GcTabs :tabs="stashTabs" :model-value="stashPreviewPart" :label="STASH_COPY.preview" size="compact"
            @update:model-value="showStashPart" />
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
          <GcButton size="compact" type="button" data-integration-continue-merge
            :disabled="operation?.kind !== 'merge' || !operation.canContinue"
            @click="continueIntegrationMerge">{{ BRANCH_INTEGRATION_COPY.continueMerge }}</GcButton>
          <GcButton size="compact" type="button" data-integration-abort-merge :disabled="branchIntegration.pending"
            @click="abortIntegrationMerge">{{ BRANCH_INTEGRATION_COPY.abortMerge }}</GcButton>
        </div>
        <div v-else-if="branchIntegration.rebaseRequest !== null" class="flex shrink-0 items-center gap-gc-8 border-b border-bd bg-panel px-gc-12 py-gc-8">
          <span class="text-gc-12 text-tx2">{{ BRANCH_INTEGRATION_COPY.rebaseResolution }}</span>
          <GcButton variant="primary" data-integration-continue-rebase
            :disabled="operation?.kind !== 'rebase' || !operation.canContinue"
            @click="continueIntegrationRebase">{{ BRANCH_INTEGRATION_COPY.continueRebase }}</GcButton>
          <GcButton size="compact" type="button" data-integration-abort-rebase :disabled="branchIntegration.pending"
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
.repo-workspace > .repo-toolbar { white-space: nowrap; }
.header-divider { flex: none; width: var(--gc-size-1); height: var(--gc-size-18); background: var(--gc-bd); }
.header-pickers { display: flex; align-items: center; flex: none; min-width: 0; }
.mode-locked { opacity: .5; }
.parent-link { flex: none; max-width: var(--gc-size-210); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-size: var(--gc-size-11); color: var(--gc-tx2); }
.repo-tools { display: flex; flex: none; flex-wrap: nowrap; align-items: center; gap: var(--gc-size-4); margin-left: auto; }
button[aria-pressed], .parent-link { padding: var(--gc-size-4) var(--gc-size-8); border-radius: var(--gc-size-3); }
button[aria-pressed]:hover:not(:disabled), .parent-link:hover:not(:disabled), button[aria-pressed=true] { background: var(--gc-acbg); color: var(--gc-ac2); }
button[aria-pressed]:disabled { opacity: .4; cursor: default; }
.remote-label { display: flex; gap: var(--gc-size-6); align-items: center; flex: none; color: var(--gc-tx2); }
.repo-body { gap: var(--gc-island-gap); display: flex; flex: 1; min-height: 0; flex-direction: column; }
.repo-columns { display: flex; flex: 1; min-height: 0; overflow-x: auto; overflow-y: hidden; }
.explorer-column, .repo-inspector { flex: none; min-height: 0; overflow: hidden; }
.repo-center { display: flex; flex-direction: column; min-width: var(--gc-size-280); min-height: 0; flex: 1; overflow: hidden; }
.repo-viewbar .history-search { width: var(--gc-size-180); max-width: 100%; }
.working-changes { min-height: 0; flex: 1; overflow: hidden; display: flex; }
.repo-diff-slot { flex: none; min-height: var(--gc-size-140); max-height: calc(100% - var(--gc-size-75)); }
.repo-diff-slot.focused { flex: 1; max-height: none; }
.repo-inspector { display: flex; flex-direction: column; }
.repo-inspector>header { display: flex; align-items: center; gap: var(--gc-size-10); height: var(--gc-size-36); border-bottom: var(--gc-size-1) solid var(--gc-bd2); padding: var(--gc-size-4); color: var(--gc-tx2); flex: none; }
.inspector-content { flex: 1; min-height: 0; overflow: auto; }
.inspector-child { width: 100%; border: 0; background: transparent; }
.inspection-summary { padding: var(--gc-size-14) var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd2); }
.inspection-summary p { overflow-wrap: anywhere; font-size: var(--gc-size-11); color: var(--gc-tx2); margin: var(--gc-size-8) 0; }
.inspection-summary small { display: block; color: var(--gc-tx2); margin-top: var(--gc-size-12); }

.hunk-actions { padding: var(--gc-size-4) var(--gc-size-12); }
.hunk-action-button { height: var(--gc-size-24); font-size: var(--gc-size-11); border-radius: var(--gc-size-3); }
@media(max-width:1000px) { .remote-label { max-width: var(--gc-size-150); } }
</style>
