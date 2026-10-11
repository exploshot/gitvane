<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, nextTick, ref, watch } from 'vue'

import GcExplorerAction from '@/components/atoms/GcExplorerAction.vue'
import GcExplorerIconButton from '@/components/atoms/GcExplorerIconButton.vue'
import GcExplorerWorktreeBadge from '@/components/atoms/GcExplorerWorktreeBadge.vue'
import { listAgentWorktreeOwners } from '@/api/agentRuns'
import GcButton from '@/components/atoms/GcButton.vue'
import GcContextMenu from '@/components/atoms/GcContextMenu.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcMenuButton from '@/components/atoms/GcMenuButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import { CONTEXT_MENU_COPY, conditionalItem, menuItem, menuSeparator } from '@/constants/contextMenu'
import type { ContextMenuAction } from '@/constants/contextMenu'
import GcAheadBehind from '@/components/molecules/GcAheadBehind.vue'
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import GcDestructiveConfirmation from '@/components/molecules/GcDestructiveConfirmation.vue'
import GcExplorerRefRow from '@/components/molecules/GcExplorerRefRow.vue'
import GcExplorerSectionHeader from '@/components/molecules/GcExplorerSectionHeader.vue'
import GcExplorerStashRow from '@/components/molecules/GcExplorerStashRow.vue'
import GcSaveStashForm from '@/components/molecules/GcSaveStashForm.vue'
import GcSubtreeDialogs from '@/components/molecules/GcSubtreeDialogs.vue'
import GcSavedPrViewPanel from '@/components/organisms/GcSavedPrViewPanel.vue'
import GcReleaseView from '@/components/organisms/GcReleaseView.vue'
import GcWorktreeConfirmation from '@/components/molecules/GcWorktreeConfirmation.vue'
import { explorerSectionKey, explorerStickySection, explorerTreeItemPositions, explorerTreeKeyTarget, EXPLORER_TREE_KEYS, isExpandableRow } from '@/composables/explorerTree'
import type { ExplorerNoteAction, ExplorerNoteTone, ExplorerTreeItemAttrs, ExplorerTreeRow } from '@/composables/explorerTree'
import { useExplorer } from '@/composables/useExplorer'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useExplorerTreeRows } from '@/composables/useExplorerTreeRows'
import { useRepositoryProviderAccount } from '@/composables/repositoryProviderLink'
import type { ExplorerWorktree } from '@/composables/useExplorer'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { classifyRemoteProvider, repositoryPathFromSanitizedRemoteUrl } from '@/composables/useRemoteProvider'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { useRepositoryCommands } from '@/composables/useRepositoryCommands'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useScrollOverflowCue } from '@/composables/useScrollOverflowCue'
import { useStashDropConfirmation } from '@/composables/useStashDropConfirmation'
import { useWorktreeActions } from '@/composables/useWorktreeActions'
import type { WorktreeRow } from '@/composables/useWorktrees'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import {
  EXPLORER_COPY, EXPLORER_FETCH_DOWNLOAD_TAGS, EXPLORER_FETCH_PRUNE, EXPLORER_LIST_OVERSCAN_ROWS,
  EXPLORER_PR_VIEWS_EXPANSION_KEY, EXPLORER_REF_ROW_HEIGHT_PX, EXPLORER_TREE_INDENT_PX, EXPLORER_TREE_INSET_PX,
} from '@/constants/explorer'
import type { ExplorerSectionId } from '@/constants/explorer'
import { REPOSITORY_SURFACE_COPY } from '@/constants/repositoryView'
import type { SubmoduleLoadState } from '@/composables/useSubmodules'
import { SUBMODULE_COPY, SUBMODULE_PRESENCE_LABELS } from '@/constants/submodules'
import { STASH_COPY } from '@/constants/stash'
import { WORKTREE_COPY, WORKTREE_UNAVAILABLE_REASON_COPY } from '@/constants/worktrees'
import { RELEASE_COPY } from '@/constants/releases'
import { AGENT_RUN_COPY } from '@/constants/agentRuns'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useSavedPrViewsStore } from '@/stores/savedPrViews'
import { BRANCH_DRAG_MARKER, BRANCH_DRAG_MIME } from '@/constants/branchIntegration'
import { useBranchIntegrationStore } from '@/stores/branchIntegration'
import type { StashLoadState } from '@/stores/stash'
import { useWorkspaceStore } from '@/stores/workspace'
import { useMessagesStore } from '@/stores/messages'
import type { AgentRunId, BranchRef, DiffFile, IpcError, StashEntry, SubmoduleEntry, SubmoduleIssue, SubmoduleTruncation, SubtreeEntry } from '@/types/generated/bindings'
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
  subtreeComplete?: boolean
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
  stashSaveDialogOpen?: boolean
  now: number
}>(), {
  collapsed: false, managingWorktrees: false, query: '',
  submodules: () => [], submoduleState: 'idle', submoduleError: null,
  submoduleIssues: () => [], submoduleTruncation: null, selectedSubmodule: null,
  subtrees: () => [], subtreeComplete: true, subtreeState: 'idle', subtreeError: null,
  isSubtreePullPending: () => false, subtreeActionError: null, isAddSubtreePending: false,
  stashes: () => [], stashState: 'idle', stashError: null,
  isStashActionPending: () => false, stashActionError: null, isSaveStashPending: false, stashSaveDialogOpen: false,
})
const { labels: menuLabels, unavailable: menuUnavailable } = CONTEXT_MENU_COPY
const releaseOpen = ref(false)

const emit = defineEmits<{
  toggleCollapsed: []
  inspectWorktree: [path: string]
  inspectSubmodule: [path: string]
  reloadSubmodules: []
  pullSubtree: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
  addSubtree: [prefix: string, remoteUrl: string, gitRef: string, squash: boolean]
  saveStash: [message: string, includeUntracked: boolean]
  closeStashSave: []
  applyStash: [index: number, oid: string]
  popStash: [index: number, oid: string]
  dropStash: [index: number, oid: string]
  selectStash: [oid: string, parentOid: string, untrackedParentOid: string | null]
  settings: []
  selectRef: [sha: string]
  createBranch: [sha: string]
  checkoutBranch: [target: string]
  createWorktree: [branch: string]
  manageWorktrees: []
  'update:query': [value: string]
}>()

const SECTION_LABELS: Record<ExplorerSectionId, string> = {
  'remote-host': EXPLORER_COPY.remoteHostHeading,
  local: REPOSITORY_COPY.local,
  remotes: REPOSITORY_COPY.remotes,
  tags: REPOSITORY_COPY.tags,
  stashes: STASH_COPY.heading,
  worktrees: REPOSITORY_COPY.worktrees,
  submodules: SUBMODULE_COPY.heading,
  subtrees: SUBMODULE_COPY.subtreesHeading,
}
const SECTIONS_WITH_ACTIONS: readonly ExplorerSectionId[] = ['stashes', 'worktrees', 'submodules', 'subtrees']
const NOTE_ROLES: Record<ExplorerNoteTone, 'status' | 'alert' | undefined> = { muted: undefined, status: 'status', failure: 'status', alert: 'alert', warning: 'alert' }
const NOTE_TONES: Record<ExplorerNoteTone, string> = { muted: 'text-tx3', status: 'text-tx2', failure: 'text-red', alert: 'text-red', warning: 'text-amber' }
const STICKY_TREE_ITEM: ExplorerTreeItemAttrs = { tabindex: -1 }
const NOTE_ACTIONS: Record<ExplorerNoteAction, { ui: string; label: string }> = {
  'retry-branches': { ui: 'explorer-branches-retry', label: REPOSITORY_COPY.retry },
  'retry-remotes': { ui: 'explorer-remotes-retry', label: EXPLORER_COPY.retry },
  'dismiss-worktree-outcome': { ui: 'explorer-worktree-action.dismiss', label: WORKTREE_COPY.dismiss },
}

const store = useRepositoryStore()
const integration = useBranchIntegrationStore()
const workspace = useWorkspaceStore()
const remoteConnections = useRemoteConnectionsStore()
const navigation = useRepositoryNavigation()
const repositoryCommands = useRepositoryCommands()
const { pending: fetchPending, error: fetchError } = repositoryCommands
const { repoPath, displayRepositoryPath, repositoryName, localBranches, branchesLoaded, remoteEntries, remoteEntriesLoaded, branchLoadError, remoteEntriesError, loadState, tags, status, worktreeRows, worktreeLoadState, worktreeError, worktreeMutationPending, worktreeConfirmation } = storeToRefs(store)
useBackgroundStatusTask({ kind: 'component-progress', active: () => props.stashState === 'loading',
  repoPath: () => repoPath.value, subject: () => STASH_COPY.loading,
  failure: () => props.stashError?.message ?? null })
useBackgroundStatusTask({ kind: 'component-progress', active: () => worktreeLoadState.value === 'loading' && !props.managingWorktrees,
  repoPath: () => repoPath.value, subject: () => WORKTREE_COPY.loading,
  failure: () => worktreeError.value?.message ?? null })
const shell = useShellStore()
const agentRunOwners = ref<Record<string, AgentRunId>>({})
let ownerGeneration = 0
watch(() => [repoPath.value, worktreeLoadState.value, JSON.stringify(worktreeRows.value.map(row => row.worktree.path))] as const, async ([path, state]) => {
  const generation = ++ownerGeneration
  agentRunOwners.value = {}
  if (path === null || (state !== 'ready' && state !== 'error')) return
  try {
    const snapshot = await listAgentWorktreeOwners(path)
    if (generation !== ownerGeneration || snapshot.state !== 'available') return
    const owners: Record<string, AgentRunId> = {}
    for (const row of snapshot.value.rows) {
      if (row.availability === 'available' && row.owner?.worktreePath === row.worktree.path) {
        owners[row.worktree.path] = row.owner.runId
      }
    }
    agentRunOwners.value = owners
  } catch {
    if (generation === ownerGeneration) agentRunOwners.value = {}
  }
}, { immediate: true })
async function openOwnerRun(worktreePath: string, expectedRunId: AgentRunId | undefined): Promise<void> {
  const path = repoPath.value
  if (path === null || expectedRunId === undefined) return
  try {
    const snapshot = await listAgentWorktreeOwners(path)
    if (repoPath.value !== path) return
    if (snapshot.state !== 'available') {
      agentRunOwners.value = {}
      return
    }
    const row = snapshot.value.rows.find(candidate => candidate.worktree.path === worktreePath)
    if (row === undefined || row.availability !== 'available' || row.owner === null || row.owner.worktreePath !== worktreePath || row.owner.runId !== expectedRunId) {
      agentRunOwners.value = Object.fromEntries(Object.entries(agentRunOwners.value).filter(([candidate]) => candidate !== worktreePath))
      return
    }
    agentRunOwners.value = { ...agentRunOwners.value, [worktreePath]: row.owner.runId }
    shell.openAgentRun(row.owner.runId)
  } catch {
    agentRunOwners.value = {}
  }
}
const { entries: prViewEntries, loadState: prViewLoadState } = storeToRefs(useSavedPrViewsStore())
const { accountId: prViewAccountId, failure: prViewAccountFailure } = useRepositoryProviderAccount(() => repoPath.value)
const { query: explorerQuery, head, branches, divergence, filteredTags, remotes, workingChanges, trees, treesForBranch } = useExplorer()
const scrollBody = ref<HTMLElement | null>(null)
const treeScrollTop = ref(0)
const subtreeDialogs = ref<InstanceType<typeof GcSubtreeDialogs> | null>(null)
const stashSaveForm = ref<InstanceType<typeof GcSaveStashForm> | null>(null)
const pendingSectionReveal = ref<string | null>(null)
const sessionExpansion = ref<Record<string, boolean>>({})
let pendingScroll: { owner: string; offset: number } | null = null

const comparisonPath = ref<string | null>(null)
const comparisonTarget = ref('')
const comparisonFiles = ref<DiffFile[]>([])
const comparisonSelectedPath = ref<string | null>(null)
const comparisonLoading = ref(false)
const comparisonLoaded = ref(false)
const comparisonError = ref<string | null>(null)
useBackgroundStatusTask({ kind: 'component-progress', active: () => comparisonLoading.value,
  repoPath: () => repoPath.value, subject: () => WORKTREE_COPY.compareLoading,
  identityKey: () => comparisonPath.value, failure: () => comparisonError.value })
let comparisonGeneration = 0
const comparisonRefs = computed(() => [...localBranches.value, ...store.remoteBranches, ...tags.value])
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
    const result = await store.getWorktreeWipDiff(path, target)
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

const remoteNames = computed(() => remoteEntries.value.map(entry => entry.name))
const stashDrop = useStashDropConfirmation(() => props.stashes, () => props.stashState)

const expansionOwner = computed(() => {
  const owner = workspace.activeTabId
  return owner !== null && workspace.tabFor(owner) !== null ? owner : null
})
const expansion = computed(() => expansionOwner.value === null ? sessionExpansion.value : workspace.explorerExpansionFor(expansionOwner.value))
function setExpanded(key: string, expanded: boolean): void {
  const owner = expansionOwner.value
  if (owner === null) sessionExpansion.value = { ...sessionExpansion.value, [key]: expanded }
  else workspace.setExplorerExpansion(owner, key, expanded)
}
const prViewsOpen = computed({
  get: () => expansion.value[EXPLORER_PR_VIEWS_EXPANSION_KEY] ?? (prViewLoadState.value === 'ready' && prViewEntries.value.length > 0),
  set: (open: boolean) => setExpanded(EXPLORER_PR_VIEWS_EXPANSION_KEY, open),
})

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
useBackgroundStatusTask({ kind: 'component-progress', active: () => remoteHostSpecsState.value?.status === 'loading',
  repoPath: () => repoPath.value, subject: () => EXPLORER_COPY.hostSpecsLoading,
  identityKey: () => remoteHostRecord.value?.endpoint ?? null,
  failure: () => {
    const state = remoteHostSpecsState.value
    return state?.status === 'failed' ? state.message : null
  } })
watch(remoteHostRecord, (record) => {
  if (record !== null) void remoteConnections.loadHostSpecs(record.endpoint)
}, { immediate: true })

const { rows, messages } = useExplorerTreeRows({
  query: () => explorerQuery.value,
  expansion: () => expansion.value,
  repoPath: () => repoPath.value,
  repositoryUnavailable: () => loadState.value === 'error',
  remoteHost: () => remoteHostRecord.value === null || remoteHostSpecsState.value === null ? null : {
    daemonVersion: remoteHostRecord.value.daemonVersion, siblings: remoteHostSiblings.value, specs: remoteHostSpecsState.value,
  },
  branches: () => branches.value,
  branchesLoaded: () => branchesLoaded.value,
  branchLoadError: () => branchLoadError.value,
  remotes: () => remotes.value,
  remoteEntriesLoaded: () => remoteEntriesLoaded.value,
  remoteEntriesError: () => remoteEntriesError.value,
  fetchError: () => fetchError.value,
  tags: () => tags.value,
  filteredTags: () => filteredTags.value,
  stashes: () => props.stashes,
  stashState: () => props.stashState,
  stashError: () => props.stashError,
  stashActionError: () => props.stashActionError,
  trees: () => trees.value,
  worktreeLoadState: () => worktreeLoadState.value,
  worktreeError: () => worktreeError.value,
  worktreeOpenFailure: () => worktreeOpenFailure.value,
  worktreeActionError: () => actionError.value,
  worktreePartialRemoval: () => partialRemoval.value,
  worktreeNotice: () => actionNotice.value,
  submodules: () => props.submodules,
  submoduleState: () => props.submoduleState,
  submoduleError: () => props.submoduleError,
  submoduleIssues: () => props.submoduleIssues,
  submoduleTruncation: () => props.submoduleTruncation,
  subtrees: () => props.subtrees,
  subtreeComplete: () => props.subtreeComplete,
  subtreeState: () => props.subtreeState,
  subtreeError: () => props.subtreeError,
  subtreeActionError: () => props.subtreeActionError,
})
const messageStore = useMessagesStore()
watch(comparisonError, failure => {
  if (failure) messageStore.add({ key: `${repoPath.value}:${comparisonPath.value}:${failure}`, severity: 'error', source: WORKTREE_COPY.heading, text: failure })
})
const transientMessages = computed(() => messages.value.filter(entry => entry.tone === 'alert' || entry.tone === 'warning'))
let seenMessages = new Set<string>()
watch(() => JSON.stringify(transientMessages.value.map(entry => [entry.key, entry.text, entry.detail, repoPath.value])), () => {
  const current = new Set<string>()
  for (const entry of transientMessages.value) {
    const signature = JSON.stringify([repoPath.value, entry.key, entry.text, entry.detail])
    current.add(signature)
    if (seenMessages.has(signature) || repoPath.value === null) continue
    messageStore.add({
      key: `${repoPath.value}:${entry.detail ?? entry.text}`,
      severity: entry.tone === 'warning' ? 'warning' : 'error',
      source: EXPLORER_COPY.references,
      text: entry.text,
      ...(entry.detail === null ? {} : { detail: entry.detail }),
      ...(entry.action === null ? {} : { action: { label: NOTE_ACTIONS[entry.action].label,
        run: async () => { if (entry.action !== null) runNoteAction(entry.action) } } }),
    })
  }
  seenMessages = current
}, { immediate: true })
const headerIndices = computed(() => rows.value.flatMap((row, index) => row.kind === 'section' ? [index] : []))
const virtualizer = useFixedRowVirtualizer(rows, EXPLORER_REF_ROW_HEIGHT_PX, EXPLORER_LIST_OVERSCAN_ROWS, { clampScroll: false })
const { containerRef: scrollElement, visibleItems: visibleRows, range, totalHeightPx } = virtualizer
const overflowCue = useScrollOverflowCue(scrollElement, scrollBody)
const sticky = computed(() => explorerStickySection(rows.value, headerIndices.value, treeScrollTop.value, EXPLORER_REF_ROW_HEIGHT_PX))
const positions = computed(() => explorerTreeItemPositions(rows.value))
const activeTreeKey = ref<string | null>(null)
const tabStopKey = computed(() => {
  const focusable = visibleRows.value.filter(row => row.kind !== 'note')
  return focusable.some(row => row.key === activeTreeKey.value) ? activeTreeKey.value : focusable[0]?.key ?? null
})
function treeItem(row: ExplorerTreeRow): ExplorerTreeItemAttrs | null {
  const position = positions.value.get(row.key)
  if (position === undefined) return null
  return {
    role: 'treeitem', 'aria-level': position.level, 'aria-setsize': position.setSize, 'aria-posinset': position.posInSet,
    tabindex: row.key === tabStopKey.value ? 0 : -1, ...(isExpandableRow(row) ? { 'aria-expanded': row.expanded } : {}),
  }
}
function trackTreeFocus(event: FocusEvent): void {
  const origin = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-tree-key]') : null
  if (origin?.dataset.treeKey !== undefined) activeTreeKey.value = origin.dataset.treeKey
}

function rowIndent(row: ExplorerTreeRow): string | undefined {
  return row.kind === 'section' ? undefined : `${EXPLORER_TREE_INSET_PX + row.depth * EXPLORER_TREE_INDENT_PX}px`
}
function onTreeScroll(event: Event): void {
  virtualizer.onScroll(event)
  if (event.target instanceof HTMLElement) treeScrollTop.value = event.target.scrollTop
  rememberScroll()
  overflowCue.update()
}
function scrollTreeTo(topPx: number): void {
  const element = scrollElement.value
  if (element === null) return
  element.scrollTop = Math.max(0, topPx)
  element.dispatchEvent(new Event('scroll'))
}
function rowIndex(key: string): number {
  return rows.value.findIndex(row => row.key === key)
}
function revealRow(key: string): void {
  const element = scrollElement.value
  const index = rowIndex(key)
  if (element === null || index < 0) return
  const top = index * EXPLORER_REF_ROW_HEIGHT_PX
  const covered = rows.value[index]?.kind === 'section' ? 0 : EXPLORER_REF_ROW_HEIGHT_PX
  if (top - covered < element.scrollTop) scrollTreeTo(top - covered)
  else if (top + EXPLORER_REF_ROW_HEIGHT_PX > element.scrollTop + element.clientHeight) {
    scrollTreeTo(top + EXPLORER_REF_ROW_HEIGHT_PX - element.clientHeight)
  }
}
function focusRow(key: string): void {
  const mounted = [...(scrollElement.value?.querySelectorAll<HTMLElement>('[data-tree-key]') ?? [])].find(row => row.dataset.treeKey === key)
  if (mounted === undefined) return
  const target = mounted.querySelector<HTMLElement>('[data-tree-focus]:not(:disabled)') ?? mounted
  target.focus()
}
function toggleRow(key: string): void {
  const row = rows.value[rowIndex(key)]
  if (row !== undefined && isExpandableRow(row)) setExpanded(key, !row.expanded)
}
async function toggleStickySection(key: string): Promise<void> {
  toggleRow(key)
  await nextTick()
  scrollTreeTo(rowIndex(key) * EXPLORER_REF_ROW_HEIGHT_PX)
}
async function navigateTree(event: KeyboardEvent): Promise<void> {
  if (!(EXPLORER_TREE_KEYS as readonly string[]).includes(event.key)) return
  const origin = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-tree-key]') : null
  const originKey = origin?.dataset.treeKey
  if (originKey === undefined) return
  const target = explorerTreeKeyTarget(rows.value, originKey, event.key)
  if (target === null) return
  event.preventDefault()
  if (target.kind === 'toggle') toggleRow(target.key)
  else revealRow(target.key)
  await nextTick()
  focusRow(target.key)
}
function filterInput(): void {
  scrollTreeTo(0)
}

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
  treeScrollTop.value = scrollElement.value.scrollTop
  pendingScroll = null
}
watch(() => workspace.activeTabId, owner => {
  pendingScroll = owner === null ? null : { owner, offset: workspace.explorerScrollFor(owner) }
  void restoreExplorerScroll()
}, { immediate: true, flush: 'sync' })
watch(() => [props.submoduleState, worktreeLoadState.value, props.collapsed], () => {
  void restoreExplorerScroll()
}, { flush: 'post' })

function openSection(id: ExplorerSectionId): void {
  const key = explorerSectionKey(id)
  setExpanded(key, true)
  pendingScroll = null
  pendingSectionReveal.value = key
  if (props.collapsed) emit('toggleCollapsed')
}
watch(() => [props.collapsed, pendingSectionReveal.value] as const, async ([collapsed, key]) => {
  if (collapsed || key === null) return
  pendingSectionReveal.value = null
  await nextTick()
  scrollTreeTo(rowIndex(key) * EXPLORER_REF_ROW_HEIGHT_PX)
}, { flush: 'post' })

const headTarget = computed(() => head.value?.targetSha ?? (status.value?.detached === true ? status.value.headSha : null))
const headLabel = computed(() => loadState.value === 'error' || branchLoadError.value !== null ? EXPLORER_COPY.repositoryUnavailable
  : head.value?.name ?? (status.value?.detached === true ? REPOSITORY_COPY.detachedHead : null))
const headStatus = computed(() => workingChanges.value === null ? EXPLORER_COPY.countUnknown
  : workingChanges.value === 0 ? SHELL_COPY.clean : SHELL_COPY.changes(workingChanges.value))
function revealHead(): void {
  if (headTarget.value !== null) emit('selectRef', headTarget.value)
}
function createBranchAtHead(): void {
  if (headTarget.value !== null) emit('createBranch', headTarget.value)
}

async function fetchRemotes(names: readonly string[]): Promise<void> {
  if (repositoryCommands.remotes.value.length === 0) await repositoryCommands.loadRemotes()
  for (const name of names) {
    if (!await repositoryCommands.fetch(name, EXPLORER_FETCH_PRUNE, EXPLORER_FETCH_DOWNLOAD_TAGS)) return
  }
}
function providerLabel(url: string | null): string {
  return classifyRemoteProvider(url).kind === 'github' ? EXPLORER_COPY.providerGitHub : EXPLORER_COPY.providerUnknown
}
function remoteDetail(name: string, url: string | null): string {
  if (url === null) return name
  const { host } = classifyRemoteProvider(url)
  if (host === null) return url
  const path = repositoryPathFromSanitizedRemoteUrl(url)
  return path === null ? host : EXPLORER_COPY.remoteDetails(host, path)
}

function runNoteAction(action: ExplorerNoteAction): void {
  if (action === 'retry-branches' && repoPath.value !== null) void store.loadRepository(repoPath.value)
  else if (action === 'retry-remotes') void store.loadRemoteEntries()
  else if (action === 'dismiss-worktree-outcome') actions.dismissOutcome()
}

function selectStash(entry: StashEntry): void {
  if (props.stashState === 'ready') emit('selectStash', entry.oid, entry.parentOid, entry.untrackedParentOid)
}
function applyStash(entry: StashEntry): void {
  if (props.stashState === 'ready') emit('applyStash', entry.index, entry.oid)
}
function popStash(entry: StashEntry): void {
  if (props.stashState === 'ready') emit('popStash', entry.index, entry.oid)
}
function confirmStashDrop(entry: StashEntry): void {
  if (stashDrop.confirm(entry)) emit('dropStash', entry.index, entry.oid)
}
function closeStashSave(): void {
  emit('closeStashSave')
  stashSaveForm.value?.reset()
}
function submitStashSave(message: string, includeUntracked: boolean): void {
  emit('saveStash', message, includeUntracked)
  closeStashSave()
}
function subtreeDetail(entry: SubtreeEntry): string {
  return `${SUBMODULE_COPY.subtreeSplit}: ${entry.splitCommit ?? SUBMODULE_COPY.subtreeNone} · ${SUBMODULE_COPY.subtreeLastSync}: ${entry.lastSyncCommit}`
}

function worktreeContextActions(tree: ExplorerWorktree): ContextMenuAction[] {
  const busy = worktreeBusy.value
  const locked = tree.row.worktree.locked
  if (tree.row.worktree.unavailableReason != null) return []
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
      locked ? WORKTREE_COPY.unlock : menuLabels.lockWorktree,
      menuUnavailable.worktreeBusy),
  ]
}

async function openWorktreeInNewTab(path: string): Promise<void> {
  worktreeOpenFailure.value = null
  if (repoPath.value === null) return
  const failure = await navigation.openWorktree(repoPath.value, path)
  if (failure !== null) worktreeOpenFailure.value = failure.message
}

async function chooseWorktreeAction(action: string, row: WorktreeRow): Promise<void> {
  if (row.worktree.unavailableReason != null) return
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

watch([repoPath, () => store.loadGeneration, () => store.branchCheckoutPending, loadState], ([path, , checkoutPending, state], previous) => {
  if (path === null || state !== 'ready' || checkoutPending
    || store.checkoutWorktreeListGeneration === store.loadGeneration
    || (previous?.[2] && store.worktreeLoadState !== 'idle')) return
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
      <template v-if="!collapsed">
        <span class="min-w-0 flex-1 truncate text-gc-12 font-semibold" :title="displayRepositoryPath ?? undefined">
          {{ displayRepositoryName }}
        </span>
        <div class="flex shrink-0 items-center gap-gc-2">
          <GcExplorerIconButton :label="EXPLORER_COPY.newBranch" icon="plus" :disabled="headTarget === null" data-ui="explorer-new-branch" @click="createBranchAtHead" />
          <GcExplorerIconButton :label="EXPLORER_COPY.fetchAll" icon="remote" :disabled="repoPath === null || fetchPending || remoteNames.length === 0" data-ui="explorer-fetch-all" @click="void fetchRemotes(remoteNames)" />
          <GcMenuButton :label="EXPLORER_COPY.moreActions" :disabled="repoPath === null" data-ui="explorer-more" trigger-class="h-gc-24 w-gc-24 rounded-gc-4 text-tx2 hover:bg-elev2" panel-class="min-w-gc-210">
            <GcIcon name="moreHorizontal" size="branch" />
            <template #panel>
              <button type="button" role="menuitem" data-ui="explorer-settings" @click="emit('settings')">{{ EXPLORER_COPY.settings }}</button>
              <button type="button" role="menuitem" data-ui="explorer-release" :disabled="tags.length < 2" @click="releaseOpen = true">{{ RELEASE_COPY.open }}</button>
              <button type="button" role="menuitem" data-ui="explorer-more.manage-worktrees" @click="emit('manageWorktrees')">
                {{ managingWorktrees ? REPOSITORY_SURFACE_COPY.hideWorktrees : REPOSITORY_SURFACE_COPY.manageWorktrees }}
              </button>
              <button type="button" role="menuitem" data-ui="explorer-more.refresh-submodules" :disabled="submoduleState === 'loading'" @click="emit('reloadSubmodules')">{{ SUBMODULE_COPY.refresh }}</button>
            </template>
          </GcMenuButton>
        </div>
      </template>
    </header>

    <nav v-if="collapsed" :aria-label="EXPLORER_COPY.heading" data-ui="explorer-rail" class="flex shrink-0 flex-col gap-gc-2 p-gc-5">
      <GcExplorerAction :label="EXPLORER_COPY.revealHead" icon="branch" icon-only :disabled="headTarget === null" data-ui="explorer-rail-head" @click="revealHead" />
      <GcExplorerAction :label="STASH_COPY.heading" icon="stash" icon-only :disabled="repoPath === null" data-ui="explorer-rail-stashes" @click="openSection('stashes')" />
      <GcExplorerAction :label="REPOSITORY_COPY.worktrees" icon="worktree" icon-only :disabled="repoPath === null" data-ui="explorer-rail-worktrees" @click="openSection('worktrees')" />
    </nav>

    <div v-show="!collapsed" class="flex shrink-0 flex-col gap-gc-8 border-b border-bd p-gc-8">
      <button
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
      </button>
      <input
        v-model="explorerQuery"
        :aria-label="EXPLORER_COPY.filter"
        :placeholder="EXPLORER_COPY.filterPlaceholder"
        :disabled="repoPath === null"
        data-ui="explorer-filter"
        type="search"
        class="h-gc-28 w-full min-w-0 rounded-gc-4 border border-bd bg-bg px-gc-6 text-gc-11 text-tx placeholder:text-tx3 focus-visible:outline focus-visible:outline-ac"
        @input="filterInput"
      >
    </div>

    <div v-if="messages.some(entry => entry.tone === 'status')" v-show="!collapsed" data-ui="explorer-messages" class="flex shrink-0 flex-col gap-gc-4 border-b border-bd px-gc-12 py-gc-6 text-gc-11">
      <div v-for="entry in messages.filter(entry => entry.tone === 'status')" :key="entry.key" :data-ui="entry.ui" :role="NOTE_ROLES[entry.tone]" class="flex min-w-0 items-start gap-gc-6 break-words" :class="NOTE_TONES[entry.tone]">
        <p class="min-w-0 flex-1">{{ entry.text }}<template v-if="entry.detail !== null"> <span class="font-mono">{{ entry.detail }}</span></template></p>
        <button v-if="entry.action !== null" type="button" :data-ui="NOTE_ACTIONS[entry.action].ui" class="shrink-0 underline" @click="runNoteAction(entry.action)">{{ NOTE_ACTIONS[entry.action].label }}</button>
      </div>
    </div>
    <div ref="scrollElement" v-show="!collapsed" data-ui="explorer-content" class="min-h-0 flex-1 overflow-y-auto pb-gc-12"
      @scroll.passive="onTreeScroll" @wheel.passive="cancelScrollRestore" @pointerdown="cancelScrollRestore" @keydown="cancelScrollRestore">
      <div ref="scrollBody">
        <div class="sticky top-0 z-10 h-0">
          <div v-if="sticky !== null" data-ui="explorer-sticky-section" :data-section="sticky.row.section" aria-hidden="true" class="absolute inset-x-0 top-0 h-gc-28 border-b border-bd"
            :style="{ transform: `translateY(${sticky.offsetPx}px)` }">
            <GcExplorerSectionHeader :label="SECTION_LABELS[sticky.row.section]" :count="sticky.row.count" :expanded="sticky.row.expanded" :tree-item="STICKY_TREE_ITEM"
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
            <GcExplorerSectionHeader v-if="row.kind === 'section'" :label="SECTION_LABELS[row.section]" :count="row.count" :expanded="row.expanded"
              :toggle-ui="`explorer-${row.section}.toggle`" :tree-item="treeItem(row)" @toggle="toggleRow(row.key)">
              <template v-if="SECTIONS_WITH_ACTIONS.includes(row.section)" #actions>
                <GcExplorerIconButton v-if="row.section === 'stashes'" :label="STASH_COPY.stashChanges" icon="plus" :disabled="repoPath === null || isSaveStashPending" data-ui="explorer-stashes.save" @click="shell.openStashSave()" />
                <GcExplorerIconButton v-else-if="row.section === 'worktrees'" :label="managingWorktrees ? REPOSITORY_SURFACE_COPY.hideWorktrees : REPOSITORY_SURFACE_COPY.manageWorktrees"
                  icon="settings" :disabled="repoPath === null" :aria-expanded="managingWorktrees" data-manage-worktrees data-ui="explorer-manage-worktrees" @click="emit('manageWorktrees')" />
                <GcExplorerIconButton v-else-if="row.section === 'submodules'" :label="SUBMODULE_COPY.refresh" icon="clone" :disabled="repoPath === null || submoduleState === 'loading'" data-ui="explorer-submodules-refresh" @click="emit('reloadSubmodules')" />
                <GcExplorerIconButton v-else :label="SUBMODULE_COPY.addSubtreeHeading" icon="plus" :disabled="repoPath === null" data-ui="explorer-subtrees.add" @click="subtreeDialogs?.openAdd()" />
              </template>
            </GcExplorerSectionHeader>

            <div v-else-if="row.kind === 'folder'" class="h-full px-gc-4">
              <button type="button" v-bind="treeItem(row) ?? {}" data-ui="explorer-folder" :data-folder="row.path" :aria-expanded="row.expanded" :title="row.path" data-tree-focus
                class="explorer-tree-button" @click="toggleRow(row.key)">
                <GcIcon name="chevron" size="branch" :class="row.expanded ? '' : '-rotate-90'" class="shrink-0" />
                <GcIcon name="folder" size="nav" class="shrink-0" />
                <span class="min-w-0 truncate">{{ row.label }}</span>
                <span class="ml-auto shrink-0 text-gc-10 text-tx3">{{ row.count }}</span>
              </button>
            </div>

            <GcExplorerRefRow v-else-if="row.kind === 'ref'" class="h-full" :branch="row.branch" :label="row.label" :tree-item="treeItem(row)"
              :worktrees="row.branch.kind === 'localBranch' ? treesForBranch(row.branch.name) : []"
              :divergence="row.branch.kind === 'remoteBranch' ? divergence.get(row.branch.name) ?? null : null"
              @select="emit('selectRef', $event)" @inspect-worktree="emit('inspectWorktree', $event)" @create-branch="emit('createBranch', $event)"
              @checkout-branch="emit('checkoutBranch', $event)" @create-worktree="emit('createWorktree', $event)" />

            <div v-else-if="row.kind === 'remote'" data-ui="explorer-remote-group" :data-remote="row.name" class="flex h-full min-w-0 items-center gap-gc-4 px-gc-4">
              <button type="button" v-bind="treeItem(row) ?? {}" data-ui="explorer-remote-toggle" :aria-expanded="row.expanded" :title="remoteDetail(row.name, row.url)" data-tree-focus
                class="explorer-tree-button" @click="toggleRow(row.key)">
                <GcIcon name="chevron" size="branch" :class="row.expanded ? '' : '-rotate-90'" class="shrink-0" />
                <GcIcon name="remote" size="nav" class="shrink-0" />
                <span class="shrink-0 text-tx">{{ row.name }}</span>
                <span class="min-w-0 truncate text-gc-10 text-tx3">{{ providerLabel(row.url) }}</span>
              </button>
              <button type="button" data-ui="explorer-remote-fetch" :aria-label="EXPLORER_COPY.fetchRemote(row.name)" :title="EXPLORER_COPY.fetchRemote(row.name)"
                :disabled="fetchPending || !remoteNames.includes(row.name)"
                class="inline-flex h-gc-20 shrink-0 items-center gap-gc-3 rounded-gc-4 border border-bd bg-elev px-gc-6 text-gc-10 text-tx2 hover:bg-elev2 focus-visible:outline focus-visible:outline-ac disabled:cursor-not-allowed disabled:opacity-dimmed"
                @click="void fetchRemotes([row.name])">
                <GcIcon name="remote" size="tiny" />{{ EXPLORER_COPY.fetch }}
              </button>
            </div>

            <GcExplorerStashRow v-else-if="row.kind === 'stash'" :tree-item="treeItem(row)" :entry="row.entry" :now="now" :pending="isStashActionPending(row.entry.index)" :confirming="stashDrop.isConfirming(row.entry)"
              @select="selectStash(row.entry)" @apply="applyStash(row.entry)" @pop="popStash(row.entry)"
              @request-drop="stashDrop.request(row.entry)" @confirm-drop="confirmStashDrop(row.entry)" @cancel-drop="stashDrop.cancel()" />

            <GcContextMenu v-else-if="row.kind === 'worktree'" class="h-full" :label="row.tree.row.worktree.path" :actions="worktreeContextActions(row.tree)" @select="chooseWorktreeAction($event, row.tree.row)">
              <div data-ui="explorer-worktree" class="flex h-full min-w-0 items-center gap-gc-2 px-gc-4"
                :title="row.tree.row.worktree.unavailableReason != null ? WORKTREE_UNAVAILABLE_REASON_COPY[row.tree.row.worktree.unavailableReason] : worktreeReason(row.tree.row.worktree.branchName) ?? undefined"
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
                <span v-else class="min-w-0 truncate text-red">{{ WORKTREE_COPY.unavailable }}</span>
                <span data-ui="explorer-worktree-path" :title="visibleRepositoryText(row.tree.row.worktree.path)" class="explorer-worktree-path text-gc-10 text-tx3">{{ visibleRepositoryText(row.tree.row.worktree.path) }}</span>
                <GcExplorerWorktreeBadge v-if="row.tree.row.worktree.unavailableReason == null" :path="row.tree.row.worktree.path" :dirty-count="row.tree.dirtyCount" :missing="row.tree.missing"
                  :error="row.tree.row.error?.message"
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
                <span class="truncate">{{ SUBMODULE_PRESENCE_LABELS[row.entry.presence.kind] }}</span>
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

            <div v-else :data-ui="row.ui ?? undefined" :role="NOTE_ROLES[row.tone]" :title="row.text"
              class="flex h-full min-w-0 items-center px-gc-12 text-gc-11" :class="NOTE_TONES[row.tone]">
              <span class="min-w-0 truncate">{{ row.text }}</span>
            </div>
          </div>
        </div>
        <GcSavedPrViewPanel v-model:open="prViewsOpen" :account-id="prViewAccountId" :account-failure="prViewAccountFailure" />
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
      :is-pull-pending="isSubtreePullPending" :action-error="subtreeActionError" :is-add-pending="isAddSubtreePending"
      @pull="(prefix, remoteUrl, gitRef, squash) => emit('pullSubtree', prefix, remoteUrl, gitRef, squash)"
      @add="(prefix, remoteUrl, gitRef, squash) => emit('addSubtree', prefix, remoteUrl, gitRef, squash)" />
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
.explorer-head { background: color-mix(in srgb, var(--gc-teal) 4%, var(--gc-panel)); }
.explorer-tree-button { display: flex; height: 100%; min-width: 0; flex: 1; align-items: center; gap: var(--gc-size-6); border-radius: var(--gc-size-4); padding: 0 var(--gc-size-8); text-align: left; font-size: var(--gc-size-12); color: var(--gc-tx2); }
.explorer-tree-button:hover { background: var(--gc-elev2); }
.explorer-tree-button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(-1 * var(--gc-size-2)); }
.explorer-worktree-action { flex: 0 1 auto; width: auto; min-width: 0; max-width: 65%; }
.explorer-worktree-path { flex: 1 1 0; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.explorer-manager { max-height: 50%; }
</style>
