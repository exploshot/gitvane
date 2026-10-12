import { schedulerFailureMessage } from '@/composables/componentFailureRouting';
import { useSidebarComparison } from '@/composables/useSidebarComparison';
import { useSidebarWorktreeOwners } from '@/composables/useSidebarWorktreeOwners';
import { useSidebarTreeNavigation } from '@/composables/useSidebarTreeNavigation';
import { storeToRefs } from 'pinia';
import { computed, ref, watch } from 'vue';
import { CONTEXT_MENU_COPY, conditionalItem, menuItem, menuSeparator } from '@/constants/contextMenu';
import type { ContextMenuAction } from '@/constants/contextMenu';

import GcSaveStashForm from '@/components/molecules/GcSaveStashForm.vue'
import GcSubtreeDialogs from '@/components/organisms/GcSubtreeDialogs.vue'
import type { ExplorerNoteAction, ExplorerNoteTone, ExplorerTreeItemAttrs } from '@/composables/explorerTree';
import { useExplorer } from '@/composables/useExplorer';
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask';
import { useExplorerTreeRows } from '@/composables/useExplorerTreeRows';
import { useRepositoryProviderAccount } from '@/composables/repositoryProviderLink';
import type { ExplorerWorktree } from '@/composables/useExplorer';
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents';
import { classifyRemoteProvider, repositoryPathFromSanitizedRemoteUrl } from '@/composables/useRemoteProvider';
import { useRepositoryCommands } from '@/composables/useRepositoryCommands';
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation';
import { useStashDropConfirmation } from '@/composables/useStashDropConfirmation';
import { useWorktreeActions } from '@/composables/useWorktreeActions';
import type { WorktreeRow } from '@/composables/useWorktrees';
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy';
import { EXPLORER_COPY, EXPLORER_FETCH_DOWNLOAD_TAGS, EXPLORER_FETCH_PRUNE, EXPLORER_PR_VIEWS_EXPANSION_KEY, EXPLORER_REF_ROW_HEIGHT_PX } from '@/constants/explorer';
import type { ExplorerSectionId } from '@/constants/explorer';
import { REPOSITORY_SURFACE_COPY } from '@/constants/repositoryView';
import type { SubmoduleLoadState } from '@/composables/useSubmodules';
import { SUBMODULE_COPY, SUBMODULE_PRESENCE_LABELS, SUBMODULE_TRUNCATION_LABELS } from '@/constants/submodules';
import { STASH_COPY } from '@/constants/stash';
import { WORKTREE_COPY } from '@/constants/worktrees';
import { AGENT_RUN_COPY } from '@/constants/agentRuns';
import { useRemoteConnectionsStore } from '@/stores/remoteConnections';
import { useRepositoryStore } from '@/stores/repository';
import { useShellStore } from '@/stores/shell';
import { useSavedPrViewsStore } from '@/stores/savedPrViews';
import { BRANCH_DRAG_MARKER, BRANCH_DRAG_MIME } from '@/constants/branchIntegration';
import { useBranchIntegrationStore } from '@/stores/branchIntegration';
import type { StashLoadState } from '@/stores/stash';
import { useWorkspaceStore } from '@/stores/workspace';
import { useMessagesStore } from '@/stores/messages';
import type { BranchRef, IpcError, StashEntry, SubmoduleEntry, SubmoduleIssue, SubmoduleTruncation, SubtreeEntry } from '@/types/generated/bindings';
import { diffFilePath } from '@/composables/useDiffStats';
import { visibleRepositoryText } from '@/utils/visibleRepositoryText';
import { DIFF_COPY } from '@/constants/diff';
export type WorkspaceSidebarProps = {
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
  isAddSubtreePending?: boolean
  stashes?: StashEntry[]
  stashState?: StashLoadState
  stashError?: IpcError | null
  isStashActionPending?: (index: number) => boolean
  stashActionError?: IpcError | null
  isSaveStashPending?: boolean
  stashSaveDialogOpen?: boolean
  now: number
}
export type WorkspaceSidebarEvents = {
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
}
type WorkspaceSidebarEmit = {
  (event: 'toggleCollapsed'): void
  (event: 'inspectWorktree', path: string): void
  (event: 'inspectSubmodule', path: string): void
  (event: 'reloadSubmodules'): void
  (event: 'pullSubtree', prefix: string, remoteUrl: string, gitRef: string, squash: boolean): void
  (event: 'addSubtree', prefix: string, remoteUrl: string, gitRef: string, squash: boolean): void
  (event: 'saveStash', message: string, includeUntracked: boolean): void
  (event: 'closeStashSave'): void
  (event: 'applyStash', index: number, oid: string): void
  (event: 'popStash', index: number, oid: string): void
  (event: 'dropStash', index: number, oid: string): void
  (event: 'selectStash', oid: string, parentOid: string, untrackedParentOid: string | null): void
  (event: 'settings'): void
  (event: 'selectRef', sha: string): void
  (event: 'createBranch', sha: string): void
  (event: 'checkoutBranch', target: string): void
  (event: 'createWorktree', branch: string): void
  (event: 'manageWorktrees'): void
  (event: 'update:query', value: string): void
}
export function remoteDetail(name: string, url: string | null): string {
  if (url === null) return name
  const { host } = classifyRemoteProvider(url)
  if (host === null) return url
  const path = repositoryPathFromSanitizedRemoteUrl(url)
  return path === null ? host : EXPLORER_COPY.remoteDetails(host, path)
}


export function useWorkspaceSidebar(props: Readonly<Required<WorkspaceSidebarProps>>, emit: WorkspaceSidebarEmit) {
  const { labels: menuLabels, unavailable: menuUnavailable } = CONTEXT_MENU_COPY
  const releaseOpen = ref(false)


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
  const NOTE_ROLES: Record<ExplorerNoteTone, 'status' | undefined> = { muted: undefined, status: 'status', failure: undefined, alert: undefined, warning: undefined }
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
  const { repoPath, displayRepositoryPath, repositoryName, localBranches, branchesLoaded, remoteEntries, remoteEntriesLoaded, branchLoadError, remoteEntriesError, loadState, tags, status, worktreeLoadState, worktreeError, worktreeMutationPending, worktreeConfirmation } = storeToRefs(store)
  useBackgroundStatusTask({ kind: 'component-progress', active: () => props.stashState === 'loading',
    repoPath: () => repoPath.value, subject: () => STASH_COPY.loading,
    failure: () => schedulerFailureMessage(props.stashError) })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => worktreeLoadState.value === 'loading' && !props.managingWorktrees,
    repoPath: () => repoPath.value, subject: () => WORKTREE_COPY.loading,
    failure: () => schedulerFailureMessage(worktreeError.value) })
  const shell = useShellStore()
  const { agentRunOwners, openOwnerRun } = useSidebarWorktreeOwners(store, shell)
  const { accountId: prViewAccountId } = useRepositoryProviderAccount(() => repoPath.value)
  const { entries: prViewEntries, loadState: prViewLoadState } = storeToRefs(useSavedPrViewsStore())
  const { query: explorerQuery, head, branches, divergence, filteredTags, remotes, workingChanges, trees, treesForBranch } = useExplorer()
  const subtreeDialogs = ref<InstanceType<typeof GcSubtreeDialogs> | null>(null)
  const stashSaveForm = ref<InstanceType<typeof GcSaveStashForm> | null>(null)
  const sessionExpansion = ref<Record<string, boolean>>({})

  const { comparisonPath, comparisonTarget, comparisonFiles, comparisonSelectedPath,
    comparisonLoading, comparisonLoaded, comparisonError, comparisonRefs,
    comparisonSelectedFile, closeComparison, loadComparison } = useSidebarComparison(store)
  const actions = useWorktreeActions()
  const { pending: actionPending, actionError, notice: actionNotice, partialRemoval } = actions
  const { state: confirmationState, cancel: cancelConfirmation, confirm: confirmRemoval, selectMainline } = actions.confirmation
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
  })
  const messageStore = useMessagesStore()
  watch(comparisonError, failure => {
    if (failure) messageStore.add({ key: `${repoPath.value}:${comparisonPath.value}:${failure}`, severity: 'error', source: WORKTREE_COPY.heading, text: failure })
  })
  const transientMessages = computed(() => [
    ...messages.value.filter(entry => entry.tone === 'alert' || entry.tone === 'warning'),
    ...(props.submoduleTruncation === null || props.submoduleTruncation === undefined ? [] : [{
      key: 'explorer-submodules-truncated', tone: 'warning' as const,
      text: SUBMODULE_TRUNCATION_LABELS[props.submoduleTruncation], detail: null, action: null,
    }]),
  ])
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
  }, { immediate: true, flush: 'sync' })
  const { scrollBody, scrollElement, visibleRows, range, totalHeightPx, overflowCue, sticky,
    treeItem, trackTreeFocus, rowIndent, onTreeScroll, toggleRow, toggleStickySection,
    navigateTree, filterInput, cancelScrollRestore, openSection } = useSidebarTreeNavigation({
    rows, workspace, props, setExpanded, worktreeLoadState: () => worktreeLoadState.value,
    toggleCollapsed: () => emit('toggleCollapsed'),
  })
  const headTarget = computed(() => head.value?.targetSha ?? (status.value?.detached === true ? status.value.headSha : null))
  const headLabel = computed(() => loadState.value === 'error' || branchLoadError.value !== null ? null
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

  return {
    releaseOpen,
    SECTION_LABELS,
    SECTIONS_WITH_ACTIONS,
    NOTE_ROLES,
    NOTE_TONES,
    STICKY_TREE_ITEM,
    NOTE_ACTIONS,
    store,
    integration,
    shell,
    agentRunOwners,
    openOwnerRun,
    scrollBody,
    subtreeDialogs,
    stashSaveForm,
    comparisonPath,
    comparisonTarget,
    comparisonFiles,
    comparisonSelectedPath,
    comparisonLoading,
    comparisonLoaded,
    comparisonError,
    comparisonRefs,
    comparisonSelectedFile,
    closeComparison,
    loadComparison,
    worktreeBusy,
    worktreeBranch,
    worktreeValid,
    startWorktreeDrag,
    overWorktree,
    dropWorktree,
    remoteNames,
    stashDrop,
    prViewsOpen,
    displayRepositoryName,
    overflowCue,
    sticky,
    treeItem,
    trackTreeFocus,
    rowIndent,
    onTreeScroll,
    toggleRow,
    toggleStickySection,
    navigateTree,
    filterInput,
    cancelScrollRestore,
    openSection,
    headTarget,
    headLabel,
    headStatus,
    revealHead,
    createBranchAtHead,
    fetchRemotes,
    providerLabel,
    remoteDetail,
    runNoteAction,
    selectStash,
    applyStash,
    popStash,
    confirmStashDrop,
    closeStashSave,
    submitStashSave,
    subtreeDetail,
    worktreeContextActions,
    openWorktreeInNewTab,
    chooseWorktreeAction,
    fetchPending,
    repoPath,
    displayRepositoryPath,
    tags,
    worktreeConfirmation,
    prViewAccountId,
    explorerQuery,
    head,
    divergence,
    workingChanges,
    treesForBranch,
    confirmationState,
    cancelConfirmation,
    confirmRemoval,
    selectMainline,
    messages,
    scrollElement,
    visibleRows,
    range,
    totalHeightPx,
    REPOSITORY_COPY,
    EXPLORER_COPY,
    EXPLORER_REF_ROW_HEIGHT_PX,
    REPOSITORY_SURFACE_COPY,
    SUBMODULE_COPY,
    SUBMODULE_PRESENCE_LABELS,
    STASH_COPY,
    WORKTREE_COPY,
    AGENT_RUN_COPY,
    diffFilePath,
    visibleRepositoryText,
    DIFF_COPY,
  }
}
