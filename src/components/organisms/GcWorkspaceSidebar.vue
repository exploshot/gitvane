<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, nextTick, ref, watch } from 'vue'

import GcExplorerAction from '@/components/atoms/GcExplorerAction.vue'
import GcExplorerWorktreeBadge from '@/components/atoms/GcExplorerWorktreeBadge.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import { CONTEXT_MENU_COPY, conditionalItem, menuItem, menuSeparator } from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import GcDestructiveConfirmation from '@/components/molecules/GcDestructiveConfirmation.vue'
import GcExplorerRefRow from '@/components/molecules/GcExplorerRefRow.vue'
import GcVirtualRefList from '@/components/molecules/GcVirtualRefList.vue'
import GcVirtualRemoteList from '@/components/molecules/GcVirtualRemoteList.vue'
import GcStashSidebarGroup from '@/components/molecules/GcStashSidebarGroup.vue'
import GcSavedPrViewPanel from '@/components/organisms/GcSavedPrViewPanel.vue'
import GcSubtreeSidebarGroup from '@/components/molecules/GcSubtreeSidebarGroup.vue'
import GcWorktreeConfirmation from '@/components/molecules/GcWorktreeConfirmation.vue'
import GcWorkspaceSection from '@/components/molecules/GcWorkspaceSection.vue'
import { useExplorer } from '@/composables/useExplorer'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useScrollOverflowCue } from '@/composables/useScrollOverflowCue'
import { useWorktreeActions } from '@/composables/useWorktreeActions'
import type { WorktreeRow } from '@/composables/useWorktrees'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { EXPLORER_COPY } from '@/constants/explorer'
import { REPOSITORY_STATUS_COPY } from '@/constants/repositoryStatus'
import { REPOSITORY_SURFACE_COPY } from '@/constants/repositoryView'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import { SUBMODULE_COPY, SUBMODULE_ISSUE_LABELS, SUBMODULE_PRESENCE_LABELS, SUBMODULE_TRUNCATION_LABELS } from '@/constants/submodules'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import { BRANCH_DRAG_MARKER, BRANCH_DRAG_MIME } from '@/constants/branchIntegration'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'
import type { StashLoadState } from '@/stores/stash'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'
import type { BranchRef, DiffFile, IpcError, StashEntry, SubmoduleEntry, SubmoduleIssue, SubmoduleTruncation, SubtreeEntry } from '@/types/generated/bindings'
import { diffFilePath } from '@/composables/useDiffStats'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'
import { DIFF_COPY } from '@/constants/diff'
import { validateDiffFiles } from '@/composables/useDiffValidation'

const props = withDefaults(defineProps<{
  collapsed?: boolean
  managingWorktrees?: boolean
  query?: string
  submodules?: SubmoduleEntry[]
  submoduleState?: SubmoduleLoadState
  submoduleError?: IpcError | null
  submoduleIssues?: SubmoduleIssue[]
  submoduleTruncation?: SubmoduleTruncation | null
  selectedSubmodule?: string | null
  subtrees?: SubtreeEntry[]
  subtreeState?: SubmoduleLoadState
  subtreeError?: IpcError | null
  isSubtreePullPending?: (prefix: string) => boolean
  subtreeActionError?: IpcError | null
  isAddSubtreePending?: boolean
  stashes?: StashEntry[]
  stashState?: StashLoadState
  stashError?: IpcError | null
  isStashActionPending?: (index: number) => boolean
  stashActionError?: IpcError | null
  isSaveStashPending?: boolean
  now: number
}>(), {
  collapsed: false, managingWorktrees: false, query: '',
  submodules: () => [], submoduleState: 'idle', submoduleError: null,
  submoduleIssues: () => [], submoduleTruncation: null, selectedSubmodule: null,
  subtrees: () => [], subtreeState: 'idle', subtreeError: null,
  isSubtreePullPending: () => false, subtreeActionError: null, isAddSubtreePending: false,
  stashes: () => [], stashState: 'idle', stashError: null,
  isStashActionPending: () => false, stashActionError: null, isSaveStashPending: false,
})
const { labels: menuLabels, unavailable: menuUnavailable } = CONTEXT_MENU_COPY

const emit = defineEmits<{
  toggleCollapsed: []
  inspectWorktree: [path: string]
  inspectSubmodule: [path: string]
  reloadSubmodules: []
  pullSubtree: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
  addSubtree: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
  saveStash: [message: string, includeUntracked: boolean]
  applyStash: [index: number, oid: string]
  popStash: [index: number, oid: string]
  dropStash: [index: number, oid: string]
  selectStash: [oid: string, parentOid: string, untrackedParentOid: string | null]
  changes: []
  settings: []
  selectRef: [sha: string]
  createBranch: [sha: string]
  checkoutBranch: [target: string]
  createWorktree: [branch: string]
  manageWorktrees: []
  'update:query': [value: string]
}>()

const store = useRepositoryStore()
const integration = useBranchIntegrationStore()
const workspace = useWorkspaceStore()
const remoteConnections = useRemoteConnectionsStore()
const navigation = useRepositoryNavigation()
const scrollElement = ref<HTMLElement | null>(null)
const scrollBody = ref<HTMLElement | null>(null)
const overflowCue = useScrollOverflowCue(scrollElement, scrollBody)
let pendingScroll: { owner: string; offset: number } | null = null
const { repoPath, displayRepositoryPath, repositoryName, localBranches, remoteBranches, branchesLoaded, remoteEntriesLoaded, branchLoadError, remoteEntriesError, tags, status, worktreeLoadState, worktreeError, worktreeMutationPending, worktreeConfirmation } = storeToRefs(store)
const comparisonPath = ref<string | null>(null)
const comparisonTarget = ref('')
const comparisonFiles = ref<DiffFile[]>([])
const comparisonSelectedPath = ref<string | null>(null)
const comparisonLoading = ref(false)
const comparisonLoaded = ref(false)
const comparisonError = ref<string | null>(null)
let comparisonGeneration = 0
const comparisonRefs = computed(() => [...localBranches.value, ...remoteBranches.value, ...tags.value])
const comparisonSelectedFile = computed(() => comparisonFiles.value.find(file => diffFilePath(file) === comparisonSelectedPath.value) ?? null)

function closeComparison(): void {
  comparisonGeneration += 1
  comparisonPath.value = null
  comparisonFiles.value = []
  comparisonSelectedPath.value = null
  comparisonError.value = null
  comparisonLoading.value = false
  comparisonLoaded.value = false
}

async function loadComparison(): Promise<void> {
  const path = comparisonPath.value
  const target = comparisonTarget.value.trim()
  if (path === null || target.length === 0) return
  const generation = ++comparisonGeneration
  comparisonLoading.value = true
  comparisonLoaded.value = false
  comparisonError.value = null
  comparisonFiles.value = []
  comparisonSelectedPath.value = null
  try {
    const result = await commands.getWorktreeWipDiff(path, target)
    if (generation !== comparisonGeneration || comparisonPath.value !== path) return
    if (result.status === 'error') comparisonError.value = result.error.message
    else if (!await validateDiffFiles(result.data, () => generation === comparisonGeneration && comparisonPath.value === path)) {
      if (generation === comparisonGeneration) comparisonError.value = SHELL_COPY.invalidDto
    } else if (generation === comparisonGeneration && comparisonPath.value === path) {
      comparisonFiles.value = result.data
      const first = result.data[0]
      comparisonSelectedPath.value = first === undefined ? null : diffFilePath(first)
      comparisonLoaded.value = true
    }
  } catch {
    if (generation === comparisonGeneration) comparisonError.value = WORKTREE_COPY.failed
  } finally {
    if (generation === comparisonGeneration) comparisonLoading.value = false
  }
}

watch(repoPath, closeComparison)
watch(comparisonTarget, () => {
  comparisonGeneration += 1
  comparisonFiles.value = []
  comparisonSelectedPath.value = null
  comparisonError.value = null
  comparisonLoaded.value = false
  comparisonLoading.value = false
}, { flush: 'sync' })
const actions = useWorktreeActions()
const { pending: actionPending, actionError, notice: actionNotice, partialRemoval } = actions
const {
  state: confirmationState, cancel: cancelConfirmation, confirm: confirmRemoval, selectMainline,
} = actions.confirmation
const preparingRemoval = ref(false)
const worktreeOpenFailure = ref<string | null>(null)
const worktreeBusy = computed(() => preparingRemoval.value || worktreeLoadState.value === 'loading' || worktreeMutationPending.value
  || actionPending.value || confirmationState.value !== null)
const { query: explorerQuery, pinned, branches, filteredTags, remotes, workingChanges, trees, treesForBranch } = useExplorer()
function worktreeBranch(name: string | null): BranchRef | null {
  return name === null ? null : localBranches.value.find(branch => branch.name === name) ?? null
}
function worktreeValid(name: string | null): boolean {
  const branch = worktreeBranch(name)
  return branch !== null && integration.validTarget(branch.fullName)
}
function worktreeReason(name: string | null): string | null {
  const branch = worktreeBranch(name)
  return branch === null ? null : integration.targetReason(branch.fullName)
}
function startWorktreeDrag(event: DragEvent, name: string | null): void {
  const branch = worktreeBranch(name)
  if (branch === null) { event.preventDefault(); return }
  event.stopPropagation()
  event.dataTransfer?.setData(BRANCH_DRAG_MIME, BRANCH_DRAG_MARKER)
  if (event.dataTransfer) event.dataTransfer.effectAllowed = 'move'
  void integration.start(branch)
}
function overWorktree(event: DragEvent, name: string | null): void {
  const branch = worktreeBranch(name)
  if (branch === null || integration.candidate(branch.fullName) === null) return
  event.preventDefault()
  event.stopPropagation()
}
function dropWorktree(event: DragEvent, name: string | null): void {
  const branch = worktreeBranch(name)
  if (branch === null || integration.candidate(branch.fullName) === null) return
  event.preventDefault()
  event.stopPropagation()
  void integration.drop(branch.fullName)
}
watch(() => props.query, value => { if (value !== explorerQuery.value) explorerQuery.value = value }, { immediate: true })
watch(explorerQuery, value => emit('update:query', value))
const treesOpen = ref(true)
const issuesOpen = ref(false)

function rememberScroll(): void {
  if (pendingScroll !== null || workspace.activeTabId === null || scrollElement.value === null) return
  workspace.rememberExplorerScroll(workspace.activeTabId, scrollElement.value.scrollTop)
}
function cancelScrollRestore(): void {
  pendingScroll = null
  rememberScroll()
}
async function restoreExplorerScroll(): Promise<void> {
  const pending = pendingScroll
  if (pending === null) return
  await nextTick()
  if (pendingScroll !== pending || workspace.activeTabId !== pending.owner || props.collapsed) return
  if (!['ready', 'error'].includes(props.submoduleState) || !['ready', 'error'].includes(worktreeLoadState.value)) return
  if (scrollElement.value === null) return
  scrollElement.value.scrollTop = pending.offset
  pendingScroll = null
}
watch(() => workspace.activeTabId, owner => {
  pendingScroll = owner === null ? null : { owner, offset: workspace.explorerScrollFor(owner) }
  void restoreExplorerScroll()
}, { immediate: true, flush: 'sync' })
watch(() => [props.submoduleState, worktreeLoadState.value, props.collapsed], () => {
  void restoreExplorerScroll()
}, { flush: 'post' })

function toggleTrees(): void {
  treesOpen.value = props.collapsed || !treesOpen.value
  if (props.collapsed) emit('toggleCollapsed')
}

function toggleIssues(): void {
  issuesOpen.value = props.collapsed || !issuesOpen.value
  if (props.collapsed) emit('toggleCollapsed')
}

function worktreeContextActions(tree: typeof trees.value[number]): ContextMenuAction[] {
  const busy = worktreeBusy.value
  const locked = tree.row.worktree.locked
  const removable = tree.row.state?.isCurrent !== true && !locked
  const branchName = tree.row.worktree.branchName
  return [
    menuItem('inspect', menuLabels.openThisWorktree),
    menuItem('open-new-tab', menuLabels.openWorktreeInNewTab),
    menuItem('compare-wip', WORKTREE_COPY.compareWip),
    menuSeparator('separator-remove'),
    conditionalItem(!busy && removable, 'remove', WORKTREE_COPY.remove,
      busy ? menuUnavailable.worktreeBusy : menuUnavailable.worktreeRemoval, true),
    conditionalItem(!busy && removable && branchName !== null, 'remove-branch', menuLabels.removeWorktreeAndBranch,
      busy ? menuUnavailable.worktreeBusy : branchName === null ? WORKTREE_COPY.noBranch : menuUnavailable.worktreeRemoval, true),
    menuSeparator('separator-lock'),
    conditionalItem(!busy, locked ? 'unlock' : 'lock',
      locked ? WORKTREE_COPY.unlock : menuLabels.lockWorktree, menuUnavailable.worktreeBusy),
  ]
}

async function openWorktreeInNewTab(path: string): Promise<void> {
  worktreeOpenFailure.value = null
  if (repoPath.value === null) return
  const failure = await navigation.openWorktree(repoPath.value, path)
  if (failure !== null) worktreeOpenFailure.value = failure.message
}

async function openSiblingWorktree(endpoint: string): Promise<void> {
  worktreeOpenFailure.value = null
  if (repoPath.value === null) return
  const failure = await navigation.openWorktree(repoPath.value, endpoint)
  if (failure !== null) worktreeOpenFailure.value = failure.message
}

async function chooseWorktreeAction(action: string, row: WorktreeRow): Promise<void> {
  const path = row.worktree.path
  const branchName = row.worktree.branchName
  if (action === 'inspect') emit('inspectWorktree', path)
  else if (action === 'open-new-tab') await openWorktreeInNewTab(path)
  else if (action === 'compare-wip') {
    closeComparison()
    comparisonPath.value = path
    comparisonTarget.value = ''
  }
  else if (action === 'remove') {
    if (worktreeBusy.value) return
    preparingRemoval.value = true
    try { await store.prepareWorktreeRemoval(path) }
    finally { preparingRemoval.value = false }
  }
  else if (action === 'lock') await actions.setLock(path, true)
  else if (action === 'unlock') await actions.setLock(path, false)
  else if (action === 'remove-branch' && branchName !== null) actions.requestRemovalWithBranch(path, branchName)
}

watch(repoPath, (path) => {
  issuesOpen.value = false
  const owner = store.activeTabId
  const epoch = store.activeTabEpoch
  const loadGeneration = store.loadGeneration
  const loading = store.loadWorktrees(owner, true)
  const worktreeGeneration = store.resolveTab(owner)?.handles.worktreeGeneration
  void loading.then(() => {
    const live = store.resolveTab(owner)
    if (store.activeTabId !== owner || store.activeTabEpoch !== epoch || live === null
      || live.state.repoPath !== path || live.handles.loadGeneration !== loadGeneration
      || live.handles.worktreeGeneration !== worktreeGeneration) return
    return store.loadLazyWorktreeStatuses(owner)
  })
}, { immediate: true })

const remoteHostRecord = computed(() => (
  repoPath.value !== null && isRemoteRepository(repoPath.value)
    ? remoteConnections.recordFor(repoPath.value)
    : null
))
const displayRepositoryName = computed(() => (
  remoteHostRecord.value?.label ?? repositoryName.value ?? REPOSITORY_COPY.noRepositoryOpen
))
const remoteHostSiblings = computed(() => (
  remoteHostRecord.value === null ? [] : remoteConnections.sessionSiblings(remoteHostRecord.value.endpoint)
))
const remoteHostSpecsState = computed(() => (
  remoteHostRecord.value === null ? null : remoteConnections.hostSpecsFor(remoteHostRecord.value.endpoint)
))
watch(remoteHostRecord, (record) => {
  if (record !== null) void remoteConnections.loadHostSpecs(record.endpoint)
}, { immediate: true })
watch(() => props.managingWorktrees, (managing) => { if (managing) treesOpen.value = true })
</script>

<template>
  <aside
    data-ui="repository-explorer"
    :data-collapsed="collapsed"
    :aria-label="EXPLORER_COPY.heading"
    class="flex h-full w-full min-w-0 flex-col overflow-hidden border-r border-bd bg-panel"
  >
    <header class="flex h-gc-36 shrink-0 items-center gap-gc-4 border-b border-bd px-gc-5">
      <GcExplorerAction
        :label="collapsed ? EXPLORER_COPY.expand : EXPLORER_COPY.collapse"
        icon="chevron"
        icon-only
        :aria-expanded="!collapsed"
        data-ui="explorer-toggle-collapse"
        :class="collapsed ? '-rotate-90' : 'rotate-90'"
        @click="emit('toggleCollapsed')"
      />
      <span v-if="!collapsed" class="min-w-0 truncate text-gc-12 font-semibold" :title="displayRepositoryPath ?? undefined">
        {{ displayRepositoryName }}
      </span>
    </header>

    <nav :aria-label="EXPLORER_COPY.heading" class="flex shrink-0 flex-col gap-gc-2 border-b border-bd p-gc-5">
      <GcExplorerAction
        :label="REPOSITORY_STATUS_COPY.heading"
        icon="file"
        :icon-only="collapsed"
        :disabled="repoPath === null"
        data-ui="explorer-changes"
        @click="emit('changes')"
      >
        <span :title="workingChanges === null ? EXPLORER_COPY.statusUnknown : EXPLORER_COPY.changed(workingChanges)">{{ workingChanges === null ? '—' : workingChanges }}</span>
      </GcExplorerAction>
      <GcExplorerAction
        :label="EXPLORER_COPY.issues"
        icon="warning"
        :icon-only="collapsed"
        :disabled="repoPath === null"
        :aria-expanded="issuesOpen && !collapsed"
        data-ui="explorer-issues"
        @click="toggleIssues"
      />
      <GcExplorerAction
        :label="REPOSITORY_COPY.worktrees"
        icon="worktree"
        :icon-only="collapsed"
        :disabled="repoPath === null"
        :aria-expanded="treesOpen && !collapsed"
        data-ui="explorer-worktrees-toggle"
        @click="toggleTrees"
      >
        <span>{{ worktreeLoadState === 'ready' ? trees.length : '—' }}</span>
      </GcExplorerAction>
    </nav>

    <div ref="scrollElement" v-show="!collapsed" data-ui="explorer-content" class="min-h-0 flex-1 overflow-y-auto pb-gc-12"
      @scroll.passive="rememberScroll(); overflowCue.update()" @wheel.passive="cancelScrollRestore" @pointerdown="cancelScrollRestore" @keydown="cancelScrollRestore">
      <div ref="scrollBody">
        <section v-if="issuesOpen" data-ui="explorer-issues-panel" class="border-b border-bd p-gc-8 text-gc-11 text-tx3">
          <p class="font-semibold text-tx2">{{ EXPLORER_COPY.issuesUnavailable }}</p>
          <p class="py-gc-4">{{ EXPLORER_COPY.issuesDetail }}</p>
          <GcExplorerAction :label="EXPLORER_COPY.configure" icon="settings" data-ui="explorer-issues-configure" @click="emit('settings')" />
        </section>

        <div class="px-gc-8 pt-gc-8">
          <input
            v-model="explorerQuery"
            :aria-label="EXPLORER_COPY.filter"
            :placeholder="EXPLORER_COPY.filter"
            :disabled="repoPath === null"
            data-ui="explorer-filter"
            type="search"
            class="h-gc-28 w-full min-w-0 rounded-gc-4 border border-bd bg-bg px-gc-6 text-gc-11 text-tx placeholder:text-tx3 focus-visible:outline focus-visible:outline-ac"
          >
        </div>

        <GcWorkspaceSection :label="EXPLORER_COPY.pinned" class="current-branch-section">
          <div v-if="pinned" data-ui="explorer-pinned-ref">
            <GcExplorerRefRow
              :branch="pinned"
              :worktrees="treesForBranch(pinned.name)"
              @select="emit('selectRef', $event)"
              @inspect-worktree="emit('inspectWorktree', $event)"
              @create-branch="emit('createBranch', $event)"
              @checkout-branch="emit('checkoutBranch', $event)"
              @create-worktree="emit('createWorktree', $event)"
            />
          </div>
          <p v-else-if="repoPath !== null && branchLoadError === null && !branchesLoaded" role="status" class="px-gc-12 py-gc-4 text-gc-11 text-tx2">{{ EXPLORER_COPY.branchesLoading }}</p>
          <p v-else-if="branchLoadError === null" class="px-gc-12 py-gc-4 text-gc-11 text-tx3">
            {{ status?.detached ? REPOSITORY_COPY.detachedHead : REPOSITORY_COPY.noBranches }}
          </p>
        </GcWorkspaceSection>
        <GcWorkspaceSection :label="REPOSITORY_COPY.local" :meta="branchLoadError === null && branchesLoaded ? REPOSITORY_COPY.countMeta(branches.length) : undefined">
          <div v-if="branchLoadError" role="alert" data-ui="explorer-branches-error" class="break-words px-gc-12 py-gc-4 text-gc-11 text-red">
            <p>{{ REPOSITORY_COPY.branchErrorHeading }}</p>
            <p>{{ branchLoadError.message }}</p>
            <button v-if="repoPath !== null" class="mt-gc-4 underline" data-ui="explorer-branches-retry" @click="store.loadRepository(repoPath)">{{ REPOSITORY_COPY.retry }}</button>
          </div>
          <p v-else-if="repoPath !== null && !branchesLoaded" role="status" class="px-gc-12 py-gc-4 text-gc-11 text-tx2">{{ EXPLORER_COPY.branchesLoading }}</p>
          <template v-else>
            <GcVirtualRefList
              :branches="branches"
              :trees-for-branch="treesForBranch"
              @select="emit('selectRef', $event)"
              @inspect-worktree="emit('inspectWorktree', $event)"
              @create-branch="emit('createBranch', $event)"
              @checkout-branch="emit('checkoutBranch', $event)"
              @create-worktree="emit('createWorktree', $event)"
            />
            <p v-if="branches.length === 0" class="px-gc-12 py-gc-4 text-gc-11 text-tx3">
              {{ query.trim() ? EXPLORER_COPY.noMatches : localBranches.length === 0 ? REPOSITORY_COPY.noBranches : '' }}
            </p>
          </template>
        </GcWorkspaceSection>

        <GcWorkspaceSection :label="REPOSITORY_COPY.remotes">
          <GcVirtualRemoteList v-if="branchesLoaded && remoteEntriesLoaded || remoteEntriesError !== null" :remotes="remotes" :error="remoteEntriesError" @retry="store.loadRemoteEntries()" @select="emit('selectRef', $event)" @create-branch="emit('createBranch', $event)" @checkout-branch="emit('checkoutBranch', $event)" @create-worktree="emit('createWorktree', $event)" />
          <p v-else-if="repoPath !== null && branchLoadError === null" role="status" class="px-gc-12 py-gc-4 text-gc-11 text-tx2">{{ EXPLORER_COPY.remotesLoading }}</p>
          <p v-if="(repoPath === null || branchesLoaded && remoteEntriesLoaded) && branchLoadError === null && remoteEntriesError === null && remotes.length === 0" class="px-gc-12 py-gc-4 text-gc-11 text-tx3">
            {{ query.trim() ? EXPLORER_COPY.noMatches : REPOSITORY_COPY.noRemotes }}
          </p>
        </GcWorkspaceSection>

        <section class="mt-gc-10" data-ui="explorer-worktrees-section">
          <button
            type="button"
            :aria-expanded="treesOpen"
            data-ui="explorer-worktrees-heading"
            class="flex w-full items-center gap-gc-6 px-gc-12 py-gc-6 text-left"
            @click="toggleTrees"
          >
            <GcSectionLabel :label="REPOSITORY_COPY.worktrees" />
            <span class="text-gc-10 text-tx3">{{ worktreeLoadState === 'ready' ? trees.length : '—' }}</span>
            <GcIcon name="chevron" size="branch" :class="treesOpen ? '' : '-rotate-90'" class="ml-auto text-tx3" />
          </button>
          <div v-show="treesOpen" data-ui="explorer-worktrees-list">
            <GcExplorerAction
              :label="managingWorktrees ? REPOSITORY_SURFACE_COPY.hideWorktrees : REPOSITORY_SURFACE_COPY.manageWorktrees"
              icon="settings"
              :disabled="repoPath === null"
              :aria-expanded="managingWorktrees"
              data-manage-worktrees
              data-ui="explorer-manage-worktrees"
              @click="emit('manageWorktrees')"
            />
            <slot name="worktrees">
              <p v-if="worktreeLoadState === 'loading'" role="status" class="px-gc-12 py-gc-6 text-gc-11 text-tx3">{{ WORKTREE_COPY.loading }}</p>
              <p v-else-if="worktreeError" role="alert" class="break-words px-gc-12 py-gc-6 text-gc-11 text-red">{{ worktreeError.message }}</p>
              <p v-else-if="trees.length === 0" class="px-gc-12 py-gc-6 text-gc-11 text-tx3">{{ REPOSITORY_COPY.noWorktrees }}</p>
              <GcContextMenu v-for="tree in trees" :key="tree.row.worktree.path" :actions="worktreeContextActions(tree)" @select="chooseWorktreeAction($event, tree.row)">
                <div data-ui="explorer-worktree" class="border-b border-bd px-gc-4 py-gc-5"
                  :title="worktreeReason(tree.row.worktree.branchName) ?? undefined"
                  :draggable="worktreeBranch(tree.row.worktree.branchName) !== null"
                  :data-valid-drop="worktreeValid(tree.row.worktree.branchName)"
                  :class="worktreeValid(tree.row.worktree.branchName) ? 'ring-2 ring-teal' : ''"
                  @dragstart="startWorktreeDrag($event, tree.row.worktree.branchName)" @dragend="integration.end()"
                  @dragover="overWorktree($event, tree.row.worktree.branchName)" @drop="dropWorktree($event, tree.row.worktree.branchName)">
                  <GcExplorerAction
                    :label="tree.row.worktree.branchName ?? WORKTREE_COPY.detached"
                    :title="visibleRepositoryText(tree.row.worktree.path)"
                    :active="tree.row.state?.isCurrent === true"
                    :aria-current="tree.row.state?.isCurrent ? 'true' : undefined"
                    icon="worktree"
                    data-ui="explorer-inspect-worktree"
                    @click="emit('inspectWorktree', tree.row.worktree.path)"
                  >
                    <GcIcon v-if="tree.row.state?.isCurrent" name="check" size="branch" />
                  </GcExplorerAction>
                  <p :title="visibleRepositoryText(tree.row.worktree.path)" class="truncate pl-gc-22 pr-gc-4 text-gc-10 text-tx3">{{ visibleRepositoryText(tree.row.worktree.path) }}</p>
                  <GcExplorerWorktreeBadge :path="tree.row.worktree.path" :dirty-count="tree.dirtyCount" :missing="tree.missing" class="ml-gc-22" @inspect="emit('inspectWorktree', $event)" />
                  <p v-if="tree.row.error" role="status" class="break-words px-gc-8 text-gc-10 text-red">{{ tree.row.error.message }}</p>
                </div>
              </GcContextMenu>
            </slot>
            <p v-if="worktreeOpenFailure" role="alert" data-ui="explorer-worktree-open-error" class="break-words px-gc-12 py-gc-6 text-gc-11 text-red">{{ worktreeOpenFailure }}</p>
            <div v-if="actionError" role="alert" data-ui="explorer-worktree-action.error" class="break-words px-gc-12 py-gc-6 text-gc-11 text-red">
              <p>{{ actionError.message }}</p>
              <p class="font-mono">{{ actionError.code }}</p>
            </div>
            <div v-if="partialRemoval" role="alert" data-ui="explorer-worktree-action.partial" class="break-words px-gc-12 py-gc-6 text-gc-11 text-amber">
              <p>{{ WORKTREE_COPY.branchSurvives(partialRemoval.worktreePath, partialRemoval.branchName) }}</p>
              <p>{{ partialRemoval.message }}</p>
              <GcExplorerAction :label="WORKTREE_COPY.dismiss" icon="close" data-ui="explorer-worktree-action.dismiss" @click="actions.dismissOutcome()" />
            </div>
            <p v-if="actionNotice" role="status" data-ui="explorer-worktree-action.notice" class="break-words px-gc-12 py-gc-6 text-gc-11 text-tx2">{{ actionNotice }}</p>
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
          </div>
        </section>

        <GcWorkspaceSection
          :label="SUBMODULE_COPY.heading"
          :meta="submoduleState === 'ready' ? SUBMODULE_COPY.countMeta(submodules.length) : '—'"
        >
          <div data-ui="explorer-submodules-list">
            <GcExplorerAction
              :label="SUBMODULE_COPY.refresh"
              icon="clone"
              :disabled="repoPath === null || submoduleState === 'loading'"
              data-ui="explorer-submodules-refresh"
              @click="emit('reloadSubmodules')"
            />
            <p v-if="repoPath === null || submoduleState === 'idle'" data-ui="explorer-submodules-idle" class="px-gc-12 py-gc-6 text-gc-11 text-tx3">{{ SUBMODULE_COPY.idle }}</p>
            <p v-else-if="submoduleState === 'loading'" role="status" class="px-gc-12 py-gc-6 text-gc-11 text-tx3">{{ SUBMODULE_COPY.loading }}</p>
            <p v-else-if="submoduleError" role="alert" data-ui="explorer-submodules-error" class="break-words px-gc-12 py-gc-6 text-gc-11 text-red">{{ submoduleError.message }}</p>
            <template v-else>
              <p v-if="submodules.length === 0 && submoduleIssues.length === 0" data-ui="explorer-submodules-empty" class="px-gc-12 py-gc-6 text-gc-11 text-tx3">{{ SUBMODULE_COPY.empty }}</p>
              <section v-if="submoduleIssues.length > 0" data-ui="explorer-submodules-issues" :aria-label="SUBMODULE_COPY.repositoryIssues" class="px-gc-12 py-gc-6">
                <p class="text-gc-10 text-tx3">{{ SUBMODULE_COPY.repositoryIssues }}</p>
                <p v-for="issue in submoduleIssues" :key="`${issue.path}:${issue.reason}`" data-ui="explorer-submodules-issue" class="break-words py-gc-2 text-gc-11 text-tx2"><span v-if="issue.path !== null">{{ issue.path }} · </span>{{ SUBMODULE_ISSUE_LABELS[issue.reason] }}</p>
              </section>
            </template>
            <div v-for="submodule in submodules" :key="submodule.path" data-ui="explorer-submodule" class="px-gc-4">
              <GcExplorerAction
                :label="submodule.path"
                :title="SUBMODULE_COPY.select(submodule.path)"
                :active="submodule.path === selectedSubmodule"
                :aria-current="submodule.path === selectedSubmodule ? 'true' : undefined"
                icon="repository"
                data-ui="explorer-inspect-submodule"
                @click="emit('inspectSubmodule', submodule.path)"
              >
                <span class="truncate">{{ SUBMODULE_PRESENCE_LABELS[submodule.presence.kind] }}</span>
              </GcExplorerAction>
            </div>
            <p v-if="submoduleTruncation" role="status" data-ui="explorer-submodules-truncated" class="px-gc-12 py-gc-6 text-gc-10 text-tx3">
              {{ SUBMODULE_TRUNCATION_LABELS[submoduleTruncation] }}
            </p>
          </div>
        </GcWorkspaceSection>

        <GcSubtreeSidebarGroup :repo-path="repoPath"
          :subtrees="subtrees" :subtree-state="subtreeState" :subtree-error="subtreeError"
          :is-pull-pending="isSubtreePullPending" :action-error="subtreeActionError" :is-add-pending="isAddSubtreePending"
          @pull="(prefix, remoteUrl, gitRef, squash) => emit('pullSubtree', prefix, remoteUrl, gitRef, squash)"
          @add="(prefix, remoteUrl, gitRef, squash) => emit('addSubtree', prefix, remoteUrl, gitRef, squash)"
        />

        <GcWorkspaceSection :label="REPOSITORY_COPY.tags" :meta="branchesLoaded ? REPOSITORY_COPY.countMeta(filteredTags.length) : undefined">
          <p v-if="repoPath !== null && !branchesLoaded && branchLoadError === null" role="status" class="px-gc-12 py-gc-4 text-gc-11 text-tx2">{{ EXPLORER_COPY.branchesLoading }}</p>
          <GcVirtualRefList v-else :branches="filteredTags" @select="emit('selectRef', $event)" />
          <p v-if="(repoPath === null || branchesLoaded) && branchLoadError === null && filteredTags.length === 0" class="px-gc-12 py-gc-4 text-gc-11 text-tx3">{{ tags.length === 0 ? REPOSITORY_COPY.noTags : EXPLORER_COPY.noMatches }}</p>
        </GcWorkspaceSection>
        <GcStashSidebarGroup
          :stashes="stashes" :stash-state="stashState" :stash-error="stashError"
          :is-action-pending="isStashActionPending" :action-error="stashActionError" :is-save-pending="isSaveStashPending" :now="now"
          @save="(message, includeUntracked) => emit('saveStash', message, includeUntracked)"
          @apply="(index, oid) => emit('applyStash', index, oid)"
          @pop="(index, oid) => emit('popStash', index, oid)"
          @drop="(index, oid) => emit('dropStash', index, oid)"
          @select="(oid, parentOid, untrackedParentOid) => emit('selectStash', oid, parentOid, untrackedParentOid)"
        />
        <GcSavedPrViewPanel />
      </div>
    </div>
    <div v-if="!collapsed && overflowCue.moreBelow.value" aria-hidden="true" data-ui="explorer-overflow-cue" class="pointer-events-none relative h-0 shrink-0">
      <div class="explorer-overflow-cue absolute inset-x-0 bottom-0" />
    </div>

    <footer class="mt-auto shrink-0 border-t border-bd p-gc-5">
      <div v-if="remoteHostRecord && !collapsed" data-ui="explorer-remote-host" class="mb-gc-6 border-b border-bd pb-gc-6 text-gc-10 text-tx3">
        <p class="font-semibold text-tx2">{{ EXPLORER_COPY.remoteHostHeading }}</p>
        <p>{{ EXPLORER_COPY.daemonVersion(remoteHostRecord.daemonVersion) }}</p>
        <p>{{ EXPLORER_COPY.activeRepositories(remoteHostSiblings.length + 1) }}</p>
        <p v-if="remoteHostSpecsState?.status === 'loaded'" data-ui="explorer-remote-host-specs">
          {{ EXPLORER_COPY.hostSpecsSummary(remoteHostSpecsState.specs) }}
        </p>
        <p v-else-if="remoteHostSpecsState?.status === 'loading'" role="status" data-ui="explorer-remote-host-specs">
          {{ EXPLORER_COPY.hostSpecsLoading }}
        </p>
        <p v-else-if="remoteHostSpecsState?.status === 'failed'" role="alert" data-ui="explorer-remote-host-specs">
          {{ EXPLORER_COPY.hostSpecsFailed(remoteHostSpecsState.message) }}
        </p>
        <p v-else data-ui="explorer-remote-host-specs">{{ EXPLORER_COPY.hostSpecsUnknown }}</p>
        <ul v-if="remoteHostSiblings.length > 0" data-ui="explorer-remote-siblings" class="mt-gc-4 flex flex-col gap-gc-2">
          <li v-for="sibling in remoteHostSiblings" :key="sibling.endpoint">
            <GcExplorerAction
              :label="EXPLORER_COPY.switchToRepository(sibling.label)"
              icon="repository"
              data-ui="explorer-remote-switch"
              @click="openSiblingWorktree(sibling.endpoint)"
            />
          </li>
        </ul>
      </div>
      <GcExplorerAction
        :label="EXPLORER_COPY.settings"
        icon="settings"
        :icon-only="collapsed"
        :disabled="repoPath === null"
        data-ui="explorer-settings"
        @click="emit('settings')"
      />
    </footer>
    <GcWorktreeConfirmation
      v-if="worktreeConfirmation && !managingWorktrees"
      :confirmation="worktreeConfirmation"
      :busy="worktreeBusy"
      @cancel="store.cancelWorktreeConfirmation()"
      @confirm="store.confirmWorktreeMutation()"
    />
    <Teleport to="body">
      <div v-if="comparisonPath !== null" data-ui="worktree-wip-comparison" class="fixed inset-0 z-50 flex items-center justify-center bg-black/70 p-gc-16">
        <section :aria-label="WORKTREE_COPY.compareHeading" class="flex h-full max-h-full w-full max-w-5xl flex-col overflow-hidden rounded-gc-8 border border-bd bg-panel text-tx">
          <header class="flex items-center gap-gc-8 border-b border-bd p-gc-12">
            <h2 class="text-gc-14 font-semibold">{{ WORKTREE_COPY.compareHeading }}</h2>
            <span class="min-w-0 flex-1 truncate font-mono text-gc-11 text-tx3" :title="comparisonPath">{{ comparisonPath }}</span>
            <button type="button" :aria-label="WORKTREE_COPY.compareClose" class="text-gc-12" @click="closeComparison">{{ WORKTREE_COPY.compareClose }}</button>
          </header>
          <form class="flex items-end gap-gc-8 border-b border-bd p-gc-12" @submit.prevent="loadComparison">
            <label class="flex min-w-0 flex-1 flex-col gap-gc-4 text-gc-12">
              {{ WORKTREE_COPY.compareTarget }}
              <input v-model="comparisonTarget" required list="worktree-wip-refs" class="rounded-gc-6 border border-bd bg-elev p-gc-6 font-mono text-tx">
            </label>
            <datalist id="worktree-wip-refs">
              <option v-for="branch in comparisonRefs" :key="`${branch.kind}:${branch.name}`" :value="branch.name" />
            </datalist>
            <button type="submit" :disabled="comparisonLoading" class="rounded-gc-6 border border-bd bg-elev p-gc-6 text-gc-12">{{ WORKTREE_COPY.compareLoad }}</button>
          </form>
          <p v-if="comparisonLoading" role="status" class="p-gc-12 text-gc-12">{{ WORKTREE_COPY.compareLoading }}</p>
          <p v-if="comparisonError" role="alert" class="p-gc-12 text-gc-12 text-red">{{ comparisonError }}</p>
          <p v-if="comparisonLoaded && !comparisonLoading && !comparisonError && comparisonFiles.length === 0" class="p-gc-12 text-gc-12 text-tx3">{{ WORKTREE_COPY.compareEmpty }}</p>
          <template v-if="comparisonFiles.length > 0">
            <label class="flex items-center gap-gc-8 border-b border-bd p-gc-12 text-gc-12">
              {{ WORKTREE_COPY.compareFile }}
              <select v-model="comparisonSelectedPath" class="min-w-0 flex-1 rounded-gc-6 border border-bd bg-elev p-gc-6 font-mono text-tx">
                <option v-for="file in comparisonFiles" :key="diffFilePath(file) ?? ''" :value="diffFilePath(file)">{{ diffFilePath(file) }}</option>
              </select>
            </label>
            <article v-if="comparisonSelectedFile" class="min-h-0 flex-1 overflow-y-auto">
              <GcDiffFileHeader :file="comparisonSelectedFile" />
              <p v-if="comparisonSelectedFile.binary" class="p-gc-12 text-gc-12">{{ DIFF_COPY.binary }}</p>
              <p v-else-if="comparisonSelectedFile.hunks.length === 0" class="p-gc-12 text-gc-12">{{ DIFF_COPY.noHunks }}</p>
              <GcVirtualDiff v-else :hunks="comparisonSelectedFile.hunks" :context-key="`${comparisonPath}:${comparisonTarget}:${comparisonSelectedPath}`" bounded />
            </article>
          </template>
        </section>
      </div>
    </Teleport>
  </aside>
</template>

<style scoped>
.explorer-overflow-cue { height: var(--gc-size-24); background: linear-gradient(to top, var(--gc-panel), transparent); }
.current-branch-section { margin: var(--gc-size-12) var(--gc-size-4) var(--gc-size-8); padding-bottom: var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd2); border-radius: var(--gc-size-6); background: color-mix(in srgb, var(--gc-teal) 4%, var(--gc-panel)); }
</style>
