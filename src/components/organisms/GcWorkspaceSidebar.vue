<script setup lang="ts">
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcExplorerAction from '@/components/atoms/GcExplorerAction.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcExplorerRefRow from '@/components/organisms/GcExplorerRefRow.vue'
import GcExplorerStashRow from '@/components/molecules/GcExplorerStashRow.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcExplorerWorktreeControl from '@/components/molecules/GcExplorerWorktreeControl.vue'
import GcSavedPrViewPanel from '@/components/organisms/GcSavedPrViewPanel.vue'
import GcWorktreeConfirmation from '@/components/molecules/GcWorktreeConfirmation.vue'
import GcDestructiveConfirmation from '@/components/organisms/GcDestructiveConfirmation.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcSaveStashForm from '@/components/molecules/GcSaveStashForm.vue'
import GcReleaseView from '@/components/organisms/GcReleaseView.vue'
import GcSubtreeDialogs from '@/components/organisms/GcSubtreeDialogs.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import GcWorkspaceSidebarHeader from '@/components/organisms/GcWorkspaceSidebarHeader.vue'
import { useWorkspaceSidebar } from '@/composables/useWorkspaceSidebar'
import type { WorkspaceSidebarProps, WorkspaceSidebarEvents } from '@/composables/useWorkspaceSidebar'

const props = withDefaults(defineProps<WorkspaceSidebarProps>(), {
  collapsed: false, managingWorktrees: false, query: '',
  submodules: () => [], submoduleState: 'idle', submoduleError: null,
  submoduleIssues: () => [], submoduleTruncation: null, selectedSubmodule: null,
  subtrees: () => [], subtreeComplete: true, subtreeState: 'idle', subtreeError: null,
  isSubtreePullPending: () => false, isAddSubtreePending: false,
  stashes: () => [], stashState: 'idle', stashError: null,
  isStashActionPending: () => false, stashActionError: null, isSaveStashPending: false, stashSaveDialogOpen: false,
})
const emit = defineEmits<WorkspaceSidebarEvents>()
const {
  releaseOpen, SECTION_LABELS, SECTIONS_WITH_ACTIONS, NOTE_ROLES, NOTE_TONES, STICKY_TREE_ITEM, NOTE_ACTIONS,
  store, integration, shell, agentRunOwners, openOwnerRun, scrollBody, subtreeDialogs,
  stashSaveForm, comparisonPath, comparisonTarget, comparisonFiles, comparisonSelectedPath, comparisonLoading, comparisonLoaded,
  comparisonError, comparisonRefs, comparisonSelectedFile, closeComparison, loadComparison, worktreeBusy, worktreeBranch,
  worktreeValid, startWorktreeDrag, overWorktree, dropWorktree, remoteNames, stashDrop, prViewsOpen,
  displayRepositoryName, overflowCue, sticky, treeItem, trackTreeFocus, rowIndent, onTreeScroll,
  toggleRow, toggleStickySection, navigateTree, filterInput, cancelScrollRestore, openSection, headTarget,
  headLabel, headStatus, revealHead, createBranchAtHead, fetchRemotes, providerLabel, remoteDetail,
  runNoteAction, selectStash, applyStash, popStash, confirmStashDrop, closeStashSave, submitStashSave,
  subtreeDetail, worktreeContextActions, openWorktreeInNewTab, chooseWorktreeAction, fetchPending, repoPath, displayRepositoryPath,
  tags, worktreeConfirmation, prViewAccountId, explorerQuery, head, divergence, workingChanges,
  treesForBranch, confirmationState, cancelConfirmation, confirmRemoval, selectMainline, messages, scrollElement,
  visibleRows, range, totalHeightPx, REPOSITORY_COPY, EXPLORER_COPY, EXPLORER_REF_ROW_HEIGHT_PX, REPOSITORY_SURFACE_COPY,
  SUBMODULE_COPY, SUBMODULE_PRESENCE_LABELS, STASH_COPY, WORKTREE_COPY, AGENT_RUN_COPY, diffFilePath, visibleRepositoryText,
  DIFF_COPY
} = useWorkspaceSidebar(props, emit)
</script>

<template>
  <aside
    data-ui="repository-explorer"
    :data-collapsed="collapsed"
    :aria-label="EXPLORER_COPY.heading"
    class="flex h-full w-full min-w-0 flex-col overflow-hidden border-r border-bd bg-panel"
  >
    <GcWorkspaceSidebarHeader
      :collapsed="collapsed" :display-repository-path="displayRepositoryPath"
      :display-repository-name="displayRepositoryName" :head-target="headTarget"
      :repo-path="repoPath" :fetch-pending="fetchPending" :remote-names="remoteNames"
      :tag-count="tags.length" :managing-worktrees="managingWorktrees"
      :submodule-state="submoduleState"
      @toggle-collapsed="emit('toggleCollapsed')" @create-branch="createBranchAtHead"
      @fetch-remotes="void fetchRemotes(remoteNames)" @settings="emit('settings')"
      @open-release="releaseOpen = true" @manage-worktrees="emit('manageWorktrees')"
      @reload-submodules="emit('reloadSubmodules')"
    />

    <nav v-if="collapsed" :aria-label="EXPLORER_COPY.heading" data-ui="explorer-rail" class="flex shrink-0 flex-col gap-gc-2 p-gc-5">
      <GcExplorerAction :label="EXPLORER_COPY.revealHead" icon="branch" icon-only :disabled="headTarget === null" data-ui="explorer-rail-head" @click="revealHead" />
      <GcExplorerAction :label="STASH_COPY.heading" icon="stash" icon-only :disabled="repoPath === null" data-ui="explorer-rail-stashes" @click="openSection('stashes')" />
      <GcExplorerAction :label="REPOSITORY_COPY.worktrees" icon="worktree" icon-only :disabled="repoPath === null" data-ui="explorer-rail-worktrees" @click="openSection('worktrees')" />
    </nav>

    <div v-show="!collapsed" class="flex shrink-0 flex-col gap-gc-8 border-b border-bd p-gc-8">
      <GcButton unstyled
        v-if="repoPath !== null && headLabel !== null"
        type="button"
        data-ui="explorer-head"
        :disabled="headTarget === null"
        :aria-label="EXPLORER_COPY.headChip(headLabel, headStatus)"
        :title="EXPLORER_COPY.headChip(headLabel, headStatus)"
        class="explorer-head flex h-gc-28 w-full min-w-0 items-center gap-gc-8 rounded-gc-6 border border-bd2 px-gc-8 font-mono text-gc-11 focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed"
        @click="revealHead"
      >
        <span class="inline-flex min-w-0 items-center gap-gc-5 text-teal">
          <GcIcon name="branch" size="branch" class="shrink-0" />
          <span class="truncate">{{ headLabel }}</span>
        </span>
        <GcAheadBehind v-if="head !== null && head.upstream !== null" :ahead="head.ahead" :behind="head.behind" />
        <span data-ui="explorer-head.status" class="ml-auto inline-flex shrink-0 items-center gap-gc-4" :class="workingChanges === null ? 'text-tx3' : workingChanges === 0 ? 'text-green' : 'text-amber'">
          <GcIcon v-if="workingChanges === 0" name="check" size="branch" />
          {{ headStatus }}
        </span>
      </GcButton>
      <GcToolbar :label="EXPLORER_COPY.filter" density="compact"><template #start><GcSearchInput
        v-model="explorerQuery"
        :label="EXPLORER_COPY.filter"
        :placeholder="EXPLORER_COPY.filterPlaceholder"
        :disabled="repoPath === null"
        data-ui="explorer-filter"
        class="w-full"
        @input="filterInput" /></template></GcToolbar>
    </div>

    <div v-if="messages.some(entry => entry.tone === 'status')" v-show="!collapsed" data-ui="explorer-messages" class="flex shrink-0 flex-col gap-gc-4 border-b border-bd px-gc-12 py-gc-6 text-gc-11">
      <div v-for="entry in messages.filter(entry => entry.tone === 'status')" :key="entry.key" :data-ui="entry.ui" :role="NOTE_ROLES[entry.tone]" class="flex min-w-0 items-start gap-gc-6 break-words" :class="NOTE_TONES[entry.tone]">
        <p class="min-w-0 flex-1">{{ entry.text }}<template v-if="entry.detail !== null"> <span class="font-mono">{{ entry.detail }}</span></template></p>
        <GcButton size="text" variant="link" v-if="entry.action !== null" type="button" :data-ui="NOTE_ACTIONS[entry.action].ui" class="shrink-0" @click="runNoteAction(entry.action)">{{ NOTE_ACTIONS[entry.action].label }}</GcButton>
      </div>
    </div>
    <div ref="scrollElement" v-show="!collapsed" data-ui="explorer-content" class="min-h-0 flex-1 overflow-y-auto pb-gc-24"
      @scroll.passive="onTreeScroll" @wheel.passive="cancelScrollRestore" @pointerdown="cancelScrollRestore" @keydown="cancelScrollRestore">
      <div ref="scrollBody">
        <div class="sticky top-0 z-10 h-0">
          <div v-if="sticky !== null" data-ui="explorer-sticky-section" :data-section="sticky.row.section" aria-hidden="true" class="absolute inset-x-0 top-0 h-gc-28 border-b border-bd"
            :style="{ transform: `translateY(${sticky.offsetPx}px)` }">
            <GcSectionHeader variant="eyebrow" collapsible data-ui="explorer-section" class="h-full bg-panel pr-gc-4 pl-gc-8" :title="SECTION_LABELS[sticky.row.section]" :count="sticky.row.count ?? EXPLORER_COPY.countUnknown" :expanded="sticky.row.expanded" :toggle-attrs="STICKY_TREE_ITEM" tree-focus count-ui="explorer-section.count"
              toggle-ui="explorer-sticky-section.toggle" @toggle="void toggleStickySection(sticky.row.key)" />
          </div>
        </div>
        <div role="tree" :aria-label="EXPLORER_COPY.references" data-ui="explorer-tree" class="relative" :style="{ height: `${totalHeightPx}px` }"
          @keydown="void navigateTree($event)" @focusin="trackTreeFocus">
          <div
            v-for="(row, offset) in visibleRows"
            :key="row.key"
            :data-tree-key="row.key"
            :data-tree-kind="row.kind"
            role="none"
            tabindex="-1"
            class="absolute inset-x-0"
            :style="{ top: `${(range.first + offset) * EXPLORER_REF_ROW_HEIGHT_PX}px`, height: `${EXPLORER_REF_ROW_HEIGHT_PX}px`, paddingLeft: rowIndent(row) }"
          >
            <GcSectionHeader variant="eyebrow" collapsible data-ui="explorer-section" class="h-full bg-panel pr-gc-4 pl-gc-8" v-if="row.kind === 'section'" :title="SECTION_LABELS[row.section]" :count="row.count ?? EXPLORER_COPY.countUnknown" :expanded="row.expanded"
              :toggle-ui="`explorer-${row.section}.toggle`" :toggle-attrs="treeItem(row)" tree-focus count-ui="explorer-section.count" @toggle="toggleRow(row.key)">
              <template v-if="SECTIONS_WITH_ACTIONS.includes(row.section)" #actions>
                <GcIconButton v-if="row.section === 'stashes'" :label="STASH_COPY.stashChanges" icon="plus" :disabled="repoPath === null || isSaveStashPending" data-ui="explorer-stashes.save" @click="shell.openStashSave()" />
                <GcIconButton v-else-if="row.section === 'worktrees'" :label="managingWorktrees ? REPOSITORY_SURFACE_COPY.hideWorktrees : REPOSITORY_SURFACE_COPY.manageWorktrees"
                  icon="settings" :disabled="repoPath === null" :aria-expanded="managingWorktrees" data-manage-worktrees data-ui="explorer-manage-worktrees" @click="emit('manageWorktrees')" />
                <GcIconButton v-else-if="row.section === 'submodules'" :label="SUBMODULE_COPY.refresh" icon="clone" :disabled="repoPath === null || submoduleState === 'loading'" data-ui="explorer-submodules-refresh" @click="emit('reloadSubmodules')" />
                <GcIconButton v-else :label="SUBMODULE_COPY.addSubtreeHeading" icon="plus" :disabled="repoPath === null" data-ui="explorer-subtrees.add" @click="subtreeDialogs?.openAdd()" />
              </template>
            </GcSectionHeader>

            <div v-else-if="row.kind === 'folder'" class="h-full px-gc-4">
              <GcButton unstyled type="button" v-bind="treeItem(row) ?? {}" data-ui="explorer-folder" :data-folder="row.path" :aria-expanded="row.expanded" :title="row.path" data-tree-focus
                class="explorer-tree-button" @click="toggleRow(row.key)">
                <GcIcon name="chevron" size="branch" :class="row.expanded ? '' : '-rotate-90'" class="shrink-0" />
                <GcIcon name="folder" size="nav" class="shrink-0" />
                <span class="min-w-0 truncate">{{ row.label }}</span>
                <span class="ml-auto shrink-0 text-gc-10 text-tx3">{{ row.count }}</span>
              </GcButton>
            </div>

            <GcExplorerRefRow v-else-if="row.kind === 'ref'" class="h-full" :branch="row.branch" :label="row.label" :tree-item="treeItem(row)"
              :worktrees="row.branch.kind === 'localBranch' ? treesForBranch(row.branch.name) : []"
              :divergence="row.branch.kind === 'remoteBranch' ? divergence.get(row.branch.name) ?? null : null"
              @select="emit('selectRef', $event)" @inspect-worktree="emit('inspectWorktree', $event)" @create-branch="emit('createBranch', $event)"
              @checkout-branch="emit('checkoutBranch', $event)" @create-worktree="emit('createWorktree', $event)" />

            <div v-else-if="row.kind === 'remote'" data-ui="explorer-remote-group" :data-remote="row.name" class="flex h-full min-w-0 items-center gap-gc-4 px-gc-4">
              <GcButton unstyled type="button" v-bind="treeItem(row) ?? {}" data-ui="explorer-remote-toggle" :aria-expanded="row.expanded" :title="remoteDetail(row.name, row.url)" data-tree-focus
                class="explorer-tree-button" @click="toggleRow(row.key)">
                <GcIcon name="chevron" size="branch" :class="row.expanded ? '' : '-rotate-90'" class="shrink-0" />
                <GcIcon name="remote" size="nav" class="shrink-0" />
                <span class="shrink-0 text-tx">{{ row.name }}</span>
                <GcStatusPill tone="info" :label="providerLabel(row.url)" class="min-w-0" />
              </GcButton>
              <GcButton size="row" type="button" data-ui="explorer-remote-fetch" :aria-label="EXPLORER_COPY.fetchRemote(row.name)" :title="EXPLORER_COPY.fetchRemote(row.name)"
                :disabled="fetchPending || !remoteNames.includes(row.name)"
               
                @click="void fetchRemotes([row.name])">
                <GcIcon name="remote" size="tiny" />{{ EXPLORER_COPY.fetch }}
              </GcButton>
            </div>

            <GcExplorerStashRow v-else-if="row.kind === 'stash'" :tree-item="treeItem(row)" :entry="row.entry" :now="now" :pending="isStashActionPending(row.entry.index)" :confirming="stashDrop.isConfirming(row.entry)"
              @select="selectStash(row.entry)" @apply="applyStash(row.entry)" @pop="popStash(row.entry)"
              @request-drop="stashDrop.request(row.entry)" @confirm-drop="confirmStashDrop(row.entry)" @cancel-drop="stashDrop.cancel()" />

            <GcContextMenu v-else-if="row.kind === 'worktree'" class="h-full" :label="row.tree.row.worktree.path" :actions="worktreeContextActions(row.tree)" @select="chooseWorktreeAction($event, row.tree.row)">
              <div data-ui="explorer-worktree" class="flex h-full min-w-0 items-center gap-gc-2 px-gc-4"
                :draggable="row.tree.row.worktree.unavailableReason == null && worktreeBranch(row.tree.row.worktree.branchName) !== null"
                :data-valid-drop="worktreeValid(row.tree.row.worktree.branchName)"
                :class="worktreeValid(row.tree.row.worktree.branchName) ? 'ring-2 ring-teal' : ''"
                @dragstart="startWorktreeDrag($event, row.tree.row.worktree.branchName)" @dragend="integration.end()"
                @dragover="overWorktree($event, row.tree.row.worktree.branchName)" @drop="dropWorktree($event, row.tree.row.worktree.branchName)">
                <GcExplorerAction v-if="row.tree.row.worktree.unavailableReason == null"
                  v-bind="treeItem(row) ?? {}"
                  :label="row.tree.row.worktree.branchName ?? WORKTREE_COPY.detached"
                  :title="visibleRepositoryText(row.tree.row.worktree.path)"
                  :active="row.tree.row.state?.isCurrent === true"
                  :aria-current="row.tree.row.state?.isCurrent ? 'true' : undefined"
                  icon="worktree"
                  fill
                  class="explorer-worktree-action"
                  data-ui="explorer-inspect-worktree"
                  data-tree-focus
                  @click="emit('inspectWorktree', row.tree.row.worktree.path)"
                />
                <span v-else class="min-w-0 truncate" />
                <span data-ui="explorer-worktree-path" :title="visibleRepositoryText(row.tree.row.worktree.path)" class="explorer-worktree-path text-gc-10 text-tx3">{{ visibleRepositoryText(row.tree.row.worktree.path) }}</span>
                <GcExplorerWorktreeControl v-if="row.tree.row.worktree.unavailableReason == null" :path="row.tree.row.worktree.path" :dirty-count="row.tree.dirtyCount" :missing="row.tree.missing"
                  :unloaded="row.tree.row.state === null && row.tree.row.error === null" @inspect="emit('inspectWorktree', $event)" />
                <GcButton v-if="agentRunOwners[row.tree.row.worktree.path]" size="row"
                  :data-ui="`explorer-agent-run.${agentRunOwners[row.tree.row.worktree.path]}`"
                  @click.stop="openOwnerRun(row.tree.row.worktree.path, agentRunOwners[row.tree.row.worktree.path])">{{ AGENT_RUN_COPY.openRun }}</GcButton>
              </div>
            </GcContextMenu>

            <div v-else-if="row.kind === 'submodule'" data-ui="explorer-submodule" class="h-full px-gc-4">
              <GcExplorerAction
                v-bind="treeItem(row) ?? {}"
                :label="row.entry.path"
                :title="SUBMODULE_COPY.select(row.entry.path)"
                :active="row.entry.path === selectedSubmodule"
                :aria-current="row.entry.path === selectedSubmodule ? 'true' : undefined"
                icon="repository"
                fill
                data-ui="explorer-inspect-submodule"
                data-tree-focus
                @click="emit('inspectSubmodule', row.entry.path)"
              >
                <span class="truncate">{{ row.entry.presence.kind === 'refused' ? '' : SUBMODULE_PRESENCE_LABELS[row.entry.presence.kind] }}</span>
              </GcExplorerAction>
            </div>

            <div v-else-if="row.kind === 'subtree'" data-ui="explorer-subtrees.row" :title="subtreeDetail(row.entry)" class="flex h-full min-w-0 items-center gap-gc-4 px-gc-4">
              <span v-bind="treeItem(row) ?? {}" data-ui="explorer-subtrees.row.prefix" data-tree-focus class="flex h-full min-w-0 flex-1 items-center gap-gc-6 rounded-gc-4 px-gc-8 text-gc-12 text-tx2 focus-visible:outline focus-visible:outline-ac">
                <GcIcon name="layers" size="nav" class="shrink-0" />
                <span class="min-w-0 truncate">{{ row.entry.prefix }}</span>
              </span>
              <GcButton size="row" variant="ghost" data-ui="explorer-subtrees.row.pull" :disabled="isSubtreePullPending(row.entry.prefix) || repoPath === null"
                @click="subtreeDialogs?.requestPull(row.entry)">{{ SUBMODULE_COPY.subtreePull }}</GcButton>
            </div>

            <div v-else-if="row.kind === 'host-sibling'" class="h-full px-gc-4">
              <GcExplorerAction v-bind="treeItem(row) ?? {}" :label="EXPLORER_COPY.switchToRepository(row.label)" icon="repository" fill data-ui="explorer-remote-switch" data-tree-focus
                @click="void openWorktreeInNewTab(row.endpoint)" />
            </div>

            <div v-else-if="row.tone === 'muted' || row.tone === 'status'" :data-ui="row.ui ?? undefined" :role="NOTE_ROLES[row.tone]" :title="row.text"
              class="flex h-full min-w-0 items-center px-gc-12 text-gc-11" :class="NOTE_TONES[row.tone]">
              <span class="min-w-0 truncate">{{ row.text }}</span>
            </div>
          </div>
        </div>
        <GcSavedPrViewPanel v-model:open="prViewsOpen" :account-id="prViewAccountId" />
      </div>
    </div>
    <div v-if="!collapsed && overflowCue.moreBelow.value" aria-hidden="true" data-ui="explorer-overflow-cue" class="pointer-events-none relative h-0 shrink-0">
      <div class="explorer-overflow-cue absolute inset-x-0 bottom-0" />
    </div>
    <div v-if="$slots.worktrees !== undefined && !collapsed" data-ui="explorer-worktree-manager" class="explorer-manager shrink-0 overflow-y-auto border-t border-bd">
      <slot name="worktrees" />
    </div>

    <GcWorktreeConfirmation
      v-if="worktreeConfirmation && !managingWorktrees"
      :confirmation="worktreeConfirmation"
      :busy="worktreeBusy"
      @cancel="store.cancelWorktreeConfirmation()"
      @confirm="store.confirmWorktreeMutation()"
    />
    <GcDestructiveConfirmation
      v-if="confirmationState !== null"
      :operation="confirmationState.operation"
      :consequence="confirmationState.consequence"
      :mainline-candidates="confirmationState.mainlineCandidates"
      :selected-mainline-index="confirmationState.selectedMainlineIndex"
      :error="confirmationState.error"
      :pending="confirmationState.pending"
      @cancel="cancelConfirmation()"
      @update:selected-mainline-index="selectMainline($event)"
      @confirm="confirmRemoval()"
    />
    <GcModal :open="stashSaveDialogOpen" :title="STASH_COPY.stashChanges" role="dialog" @close="closeStashSave">
      <GcSaveStashForm ref="stashSaveForm" namespace="explorer-stashes.save-form" :pending="isSaveStashPending" @submit="submitStashSave" />
    </GcModal>
    <GcReleaseView :open="releaseOpen" :repo-path="repoPath" :tags="tags.map(tag => tag.name)" @close="releaseOpen = false" />
    <GcSubtreeDialogs ref="subtreeDialogs" :repo-path="repoPath" :subtrees="subtrees" :subtree-state="subtreeState"
      :is-pull-pending="isSubtreePullPending" :is-add-pending="isAddSubtreePending"
      @pull="(prefix, remoteUrl, gitRef, squash) => emit('pullSubtree', prefix, remoteUrl, gitRef, squash)"
      @add="(prefix, remoteUrl, gitRef, squash) => emit('addSubtree', prefix, remoteUrl, gitRef, squash)" />
    <Teleport to="body">
      <div v-if="comparisonPath !== null" data-ui="worktree-wip-comparison" class="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-gc-16">
        <GcIsland as="section" :aria-label="WORKTREE_COPY.compareHeading" class="flex h-full max-h-full w-full max-w-5xl flex-col overflow-hidden text-tx">
          <header class="flex items-center gap-gc-8 border-b border-bd p-gc-12">
            <GcSectionHeader variant="panel" :title="WORKTREE_COPY.compareHeading" />
            <span class="min-w-0 flex-1 truncate font-mono text-gc-11 text-tx3" :title="comparisonPath">{{ comparisonPath }}</span>
            <GcButton size="sm" type="button" :aria-label="WORKTREE_COPY.compareClose" @click="closeComparison">{{ WORKTREE_COPY.compareClose }}</GcButton>
          </header>
          <form class="flex items-end gap-gc-8 border-b border-bd p-gc-12" @submit.prevent="loadComparison">
            <label class="flex min-w-0 flex-1 flex-col gap-gc-4 text-gc-12">
              {{ WORKTREE_COPY.compareTarget }}
              <GcTextInput v-model="comparisonTarget" required list="worktree-wip-refs" surface="raised" class="p-gc-6 font-mono text-tx" />
            </label>
            <datalist id="worktree-wip-refs">
              <option v-for="branch in comparisonRefs" :key="`${branch.kind}:${branch.name}`" :value="branch.name" />
            </datalist>
            <GcButton size="sm" type="submit" :disabled="comparisonLoading">{{ WORKTREE_COPY.compareLoad }}</GcButton>
          </form>
          <GcEmptyState v-if="comparisonLoaded && !comparisonLoading && !comparisonError && comparisonFiles.length === 0" icon="fileDiff" :line="WORKTREE_COPY.compareEmpty" />
          <template v-if="comparisonFiles.length > 0">
            <label class="flex items-center gap-gc-8 border-b border-bd p-gc-12 text-gc-12">
              {{ WORKTREE_COPY.compareFile }}
              <GcSelect v-model="comparisonSelectedPath" surface="raised" class="min-w-0 flex-1 p-gc-6 font-mono text-tx">
                <option v-for="file in comparisonFiles" :key="diffFilePath(file) ?? ''" :value="diffFilePath(file)">{{ diffFilePath(file) }}</option>
              </GcSelect>
            </label>
            <article v-if="comparisonSelectedFile" class="min-h-0 flex-1 overflow-y-auto">
              <GcDiffFileHeader :file="comparisonSelectedFile" />
              <p v-if="comparisonSelectedFile.binary" class="p-gc-12 text-gc-12">{{ DIFF_COPY.binary }}</p>
              <GcEmptyState v-else-if="comparisonSelectedFile.hunks.length === 0" icon="fileDiff" :line="DIFF_COPY.noHunks" />
              <GcVirtualDiff v-else :hunks="comparisonSelectedFile.hunks" :context-key="`${comparisonPath}:${comparisonTarget}:${comparisonSelectedPath}`" bounded />
            </article>
          </template>
        </GcIsland>
      </div>
    </Teleport>
  </aside>
</template>

<style scoped>
.explorer-overflow-cue { height: var(--gc-size-24); background: linear-gradient(to top, var(--gc-panel), transparent); }
.explorer-head { background: color-mix(in srgb, var(--gc-teal) 4%, var(--gc-panel)); }
.explorer-tree-button { display: flex; height: 100%; min-width: 0; flex: 1; align-items: center; gap: var(--gc-size-6); border-radius: var(--gc-size-4); padding: 0 var(--gc-size-8); text-align: left; font-size: var(--gc-size-12); color: var(--gc-tx2); }
.explorer-tree-button:hover { background: var(--gc-elev2); }
.explorer-tree-button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(-1 * var(--gc-size-2)); }
.explorer-worktree-action { flex: 0 1 auto; width: auto; min-width: 0; max-width: 65%; }
.explorer-worktree-path { flex: 1 1 0; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.explorer-manager { max-height: 50%; }
</style>
