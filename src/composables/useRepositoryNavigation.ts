import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { isWorktreeState, worktreeError } from '@/composables/useWorktrees'
import { canonicalRepositoryPath } from '@/composables/useRepositoryPath'
import { diffFilePath } from '@/composables/useDiffStats'
import { DEFAULT_REPOSITORY_SURFACE } from '@/constants/repositoryView'
import { INDEX_POLL_MS } from '@/composables/useIndexedHistory'
import { INDEX_COPY } from '@/constants/indexedHistory'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { SHELL_COPY } from '@/constants/copy'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { isCommitNodeArray, useRepositoryStore } from '@/stores/repository'
import { useRecentRepositories } from '@/stores/recentRepositories'
import type { RepositoryTabState } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import type { TabId } from '@/stores/workspace'
import { useWorkspaceStore } from '@/stores/workspace'
import { useToastStore } from '@/stores/toasts'
import { commands } from '@/api/ipcCommands'
import type { IpcError } from '@/types/generated/bindings'
import { isJobSuperseded, toIpcError } from '@/utils/ipcError'
import { watch } from 'vue'

export type OpenRepositoryPathResult =
  | { status: 'opened' }
  | { status: 'pending' }
  | { status: 'unavailable'; error: IpcError | null }

type SavedSelection = Pick<RepositoryTabState, 'selectedSha' | 'selectedPath' | 'workingDiffPath' | 'historySelection'>
type RetainedSelection = {
  repoPath: string
  selection: SavedSelection
  restoring: boolean
  loading: boolean
  applying: boolean
  stop: (() => void) | null
}

const COMMIT_LOOKUP_RANGE_SIZE = 1
const savedSelections = new WeakMap<object, Map<TabId, RetainedSelection>>()

function selectionsFor(store: object): Map<TabId, RetainedSelection> {
  const existing = savedSelections.get(store)
  if (existing !== undefined) return existing
  const created = new Map<TabId, RetainedSelection>()
  savedSelections.set(store, created)
  return created
}

function forgetSelection(store: object, tabId: TabId): void {
  const saved = selectionsFor(store)
  saved.get(tabId)?.stop?.()
  saved.delete(tabId)
}

export function useRepositoryNavigation() {
  const repository = useRepositoryStore()
  const shell = useShellStore()
  const workspace = useWorkspaceStore()
  const connections = useRemoteConnectionsStore()

  // see NGG-298: a linked worktree earns its own admission only as a
  // side effect of a WorktreeState read of its already-admitted parent.
  // Remote parent resolves the exact target endpoint from the session catalog.
  async function openWorktree(parentRepoPath: string, worktreePath: string, parent: TabId | null = null): Promise<IpcError | null> {
    if (isRemoteRepository(parentRepoPath)) {
      const endpoint = connections.resolveSessionCatalog(parentRepoPath, worktreePath)
      if (endpoint === null) {
        return { code: 'worktree', message: WORKTREE_COPY.remoteMissing }
      }
      await openPath(endpoint, parent)
      return null
    }
    let grant: Awaited<ReturnType<typeof commands.getWorktreeState>>
    try {
      grant = await commands.getWorktreeState(parentRepoPath, worktreePath)
    } catch (reason: unknown) {
      return worktreeError(reason)
    }
    if (grant.status === 'error') return grant.error
    if (!isWorktreeState(grant.data)) return { code: 'validation', message: WORKTREE_COPY.invalid }
    await openPath(worktreePath, parent)
    return null
  }

  // see NGG-298: guarded submodule navigation resolving remote parents to
  // exact session catalog endpoints while preserving local submodule openPath.
  async function openSubmodule(parentRepoPath: string, workdirPath: string, parent: TabId | null = null): Promise<IpcError | null> {
    if (isRemoteRepository(parentRepoPath)) {
      const endpoint = connections.resolveSessionCatalog(parentRepoPath, workdirPath)
      if (endpoint === null) {
        return { code: 'worktree', message: WORKTREE_COPY.remoteMissing }
      }
      await openPath(endpoint, parent)
      return null
    }
    await openPath(workdirPath, parent)
    return null
  }

  async function openPath(path: string, parent: TabId | null = null,
    options: { deferNavigation?: boolean; reloadGranted?: boolean; grantConfirmed?: boolean;
      publishFailure?: boolean; replaceRecentPath?: string; recentPath?: string } = {}): Promise<OpenRepositoryPathResult> {
    const repoPath = canonicalRepositoryPath(path)
    const origin = parent !== null && workspace.activeTabId === parent ? parent : null
    const tabId = workspace.openRepositoryTab(repoPath)
    if (options.recentPath !== undefined) workspace.setRepositoryTabRecentPath(tabId, options.recentPath)
    if (origin !== null) workspace.linkParentTab(tabId, origin)
    const target = repository.resolveTab(tabId)
    if (target === null) return { status: 'unavailable', error: null }
    const pendingLoad = repository.pendingRepositoryLoad(tabId)
    const opened = target.state.repoPath === repoPath && target.state.loadState === 'ready' && pendingLoad === null
    const renewing = options.reloadGranted === true && target.state.repoPath === repoPath && target.state.loadState === 'error'
    const busy = target.state.branchCheckoutPending
      || (!options.grantConfirmed && (target.state.loadState === 'loading' || pendingLoad !== null && !renewing))
    const saved = selectionsFor(repository)
    const retained = saved.get(tabId)
    if (retained !== undefined && retained.repoPath !== repoPath) forgetSelection(repository, tabId)
    const selection = retained?.repoPath === repoPath ? retained.selection : opened || renewing ? {
      selectedSha: target.state.selectedSha,
      selectedPath: target.state.selectedPath,
      workingDiffPath: target.state.workingDiffPath,
      historySelection: target.state.historySelection,
    } : null
    const resuming = opened || busy || renewing || selection !== null
    if (!options.deferNavigation) shell.navigate({
      view: 'repository',
      surface: resuming ? shell.repositorySurface : DEFAULT_REPOSITORY_SURFACE,
    })
    if (retained?.repoPath === repoPath && retained.restoring && target.state.loadState === 'ready' && !options.reloadGranted) {
      if (opened && options.replaceRecentPath !== undefined) {
        useRecentRepositories().replaceLegacyRemoteRepository(options.replaceRecentPath, repoPath)
      }
      return opened ? { status: 'opened' } : { status: 'pending' }
    }
    if (opened && !options.reloadGranted) {
      if (options.replaceRecentPath !== undefined) useRecentRepositories().replaceLegacyRemoteRepository(options.replaceRecentPath, repoPath)
      return { status: 'opened' }
    }
    if (busy) return { status: 'pending' }
    if (!resuming) shell.managingWorktrees = false
    const saving: RetainedSelection | null = selection === null ? null : {
      repoPath, selection, restoring: true, loading: true, applying: false, stop: null,
    }
    if (saving !== null) {
      if (retained?.repoPath === repoPath) retained.stop?.()
      saved.set(tabId, saving)
      saving.stop = watch(() => {
        const live = repository.resolveTab(tabId)
        return [live?.state.selectedSha, live?.state.selectedPath,
          live?.state.workingDiffPath, live?.state.historySelection,
          live?.handles.pathSelectionGeneration]
      }, (current, previous) => {
        if (saving.loading || saving.applying || saved.get(tabId) !== saving) return
        const live = repository.resolveTab(tabId)
        const firstCommitPath = live?.state.commitDiffFileSummaries[0]
        const firstWorkingPath = live?.state.diffFileSummaries[0]
        const automaticCommitPath = live?.state.commitDiffLoadState === 'loading'
          && current[0] === saving.selection.selectedSha
          && firstCommitPath !== undefined && current[1] === diffFilePath(firstCommitPath)
        const automaticWorkingPath = live?.state.diffLoadState === 'loading'
          && (current[2] === saving.selection.workingDiffPath
            || firstWorkingPath !== undefined && current[2] === diffFilePath(firstWorkingPath))
        if (current[0] !== previous[0] || current[3] !== previous[3]
          || current[4] !== previous[4]
          || (current[1] !== previous[1] && !automaticCommitPath)
          || (current[2] !== previous[2] && !automaticWorkingPath)) forgetSelection(repository, tabId)
      }, { flush: 'sync' })
    }
    const applySelection = <T>(change: () => T): T => {
      if (saving === null) return change()
      saving.applying = true
      try { return change() }
      finally { saving.applying = false }
    }
    const loadGeneration = target.handles.loadGeneration
    const selectionGeneration = target.handles.pathSelectionGeneration
    let workingPending = false
    let selectedPending = false
    let historyPending = false
    const settleSelection = () => {
      if (saving === null || saved.get(tabId) !== saving || workingPending || selectedPending || historyPending) return
      saving.restoring = false
    }
    try {
      const loaded = options.replaceRecentPath !== undefined
        ? await repository.loadRepository(repoPath, tabId, options.reloadGranted === true,
          options.publishFailure !== false, options.replaceRecentPath)
        : options.publishFailure === false
          ? await repository.loadRepository(repoPath, tabId, options.reloadGranted === true, false)
        : options.reloadGranted === true
          ? await repository.loadRepository(repoPath, tabId, true)
          : await repository.loadRepository(repoPath, tabId)
      if (saving !== null) {
        saving.loading = false
        if (saved.get(tabId) === saving
          && repository.resolveTab(tabId)?.handles.pathSelectionGeneration !== selectionGeneration) forgetSelection(repository, tabId)
      }
      if (loaded.status === 'unavailable') {
        return loaded
      }
      const reloaded = repository.resolveTab(tabId)
      if (reloaded?.state.repoPath === repoPath && reloaded.state.loadState === 'ready') {
        if (selection !== null && reloaded.handles.loadGeneration === loadGeneration + 1) {
          const restoredGeneration = reloaded.handles.loadGeneration
          const reloadedSha = reloaded.state.selectedSha
          const reloadedPath = reloaded.state.selectedPath
          const reloadedHistory = reloaded.state.historySelection
          const reloadedDiffGeneration = reloaded.handles.commitDiffGeneration
          const history = selection.historySelection
          const stillCurrent = () => {
            const live = repository.resolveTab(tabId)
            return (saving === null || saved.get(tabId) === saving)
              && live !== null && live.state.repoPath === repoPath && live.state.loadState === 'ready'
              && live.handles.loadGeneration === restoredGeneration ? live : null
          }
          const restorableSelection = () => {
            const live = stillCurrent()
            return live !== null && live.state.selectedSha === reloadedSha && live.state.selectedPath === reloadedPath
              && live.state.historySelection === reloadedHistory
              && live.handles.pathSelectionGeneration === selectionGeneration
              && live.handles.commitDiffGeneration === reloadedDiffGeneration ? live : null
          }
          let snapshot: ReturnType<typeof commands.getCommitIndexStatus> | null = null
          let lookupFailed = false
          const failLookup = (error: IpcError, current: typeof restorableSelection): null => {
            const live = current()
            if (live !== null) {
              live.state.commitIndexError = error
            }
            lookupFailed = true
            return null
          }
          const renewedNode = async (sha: string, current: typeof restorableSelection) => {
            const live = current()
            if (live === null) return null
            const graphNode = live.state.commitGraph.find(node => node.sha === sha)
            if (graphNode !== undefined) return graphNode
            if (lookupFailed) return null
            try {
              snapshot ??= commands.getCommitIndexStatus(repoPath, null, false)
              const status = await snapshot
              if (current() === null) return null
              if (status.status === 'error') return failLookup(status.error, current)
              if (typeof status.data?.snapshot !== 'string' || typeof status.data.isComplete !== 'boolean') {
                return failLookup({ code: 'validation', message: INDEX_COPY.invalidStatus }, current)
              }
              let index = { token: status.data.snapshot, complete: status.data.isComplete }
              while (current() !== null) {
                const position = await commands.getCommitPosition(repoPath, index.token, sha)
                if (current() === null) return null
                if (position.status === 'error') return failLookup(position.error, current)
                if (position.data !== null) {
                  if (!Number.isSafeInteger(position.data) || position.data < 0) {
                    return failLookup({ code: 'validation', message: INDEX_COPY.invalidPosition }, current)
                  }
                  const range = await commands.getCommitRange(repoPath, { snapshot: index.token, start: position.data, count: COMMIT_LOOKUP_RANGE_SIZE, pinnedSha: null })
                  if (current() === null) return null
                  if (range.status === 'error') return failLookup(range.error, current)
                  if (range.data?.snapshot !== index.token || range.data.start !== position.data
                    || !isCommitNodeArray(range.data.nodes) || range.data.nodes.length !== COMMIT_LOOKUP_RANGE_SIZE) {
                    return failLookup({ code: 'validation', message: INDEX_COPY.invalidRange }, current)
                  }
                  const node = range.data.nodes[0]
                  return node?.sha === sha ? node : failLookup({ code: 'validation', message: INDEX_COPY.invalidRange }, current)
                }
                if (index.complete) return null
                await new Promise<void>(resolve => setTimeout(resolve, INDEX_POLL_MS))
                if (current() === null) return null
                const progress = await commands.getCommitIndexProgress(repoPath, index.token)
                if (current() === null) return null
                if (progress.status === 'error') return failLookup(progress.error, current)
                if (progress.data?.snapshot !== index.token || typeof progress.data.isComplete !== 'boolean') {
                  return failLookup({ code: 'validation', message: INDEX_COPY.invalidStatus }, current)
                }
                index = { token: index.token, complete: progress.data.isComplete }
              }
            } catch (reason: unknown) {
              if (isJobSuperseded(reason)) return null
              return failLookup(toIpcError(reason, SHELL_COPY.ipcFailed), current)
            }
            return null
          }
          if (selection.workingDiffPath !== null && stillCurrent() !== null) {
            workingPending = true
            const workingPath = selection.workingDiffPath
            const workingLoad = applySelection(() => repository.loadDiff(false, tabId, workingPath))
            void workingLoad.catch(reason => {
              const live = stillCurrent()
              if (live !== null && !isJobSuperseded(reason)) {
                live.state.diffLoadState = 'error'
                live.state.diffError = toIpcError(reason, SHELL_COPY.ipcFailed)
              }
            }).finally(() => {
              workingPending = false
              settleSelection()
            })
          }
          const restoreSelected = async () => {
            const selectedNode = selection.selectedSha === null ? null : await renewedNode(selection.selectedSha, restorableSelection)
            const selectedTab = restorableSelection()
            let restoreHistoryAllowed = selectedTab !== null
            if (selectedNode !== null && selectedTab !== null) {
              if (!selectedTab.state.commitGraph.some(node => node.sha === selectedNode.sha)) {
                repository.rememberIndexedCommit(selectedNode, tabId)
              }
              const fileSelectionGeneration = selectedTab.handles.pathSelectionGeneration
              const commitLoad = applySelection(() => repository.selectCommit(selectedNode.sha, tabId))
              await commitLoad
              const selected = repository.resolveTab(tabId)
              if (selected === null || selected.state.selectedSha !== selectedNode.sha
                || selected.handles.pathSelectionGeneration !== fileSelectionGeneration) restoreHistoryAllowed = false
              if (selected !== null && selected.state.repoPath === repoPath && selected.state.loadState === 'ready'
                && selected.handles.loadGeneration === restoredGeneration
                && selected.handles.pathSelectionGeneration === fileSelectionGeneration
                && selected.state.selectedSha === selectedNode.sha && selection.selectedPath !== null) {
                if (selected.state.commitDiffLoadState === 'error' && selected.state.commitDiffFileSummaries.length === 0) {
                  repository.retainCommitPathForRetry(selection.selectedPath, tabId)
                } else if (selected.state.commitDiffFileSummaries.some(file => diffFilePath(file) === selection.selectedPath)) {
                  const selectedPath = selection.selectedPath
                  const pathLoad = applySelection(() => repository.selectPath(selectedPath, tabId))
                  await pathLoad
                  if (repository.resolveTab(tabId)?.state.selectedPath !== selection.selectedPath) restoreHistoryAllowed = false
                }
              }
            }
            const historyTab = stillCurrent()
            if (history?.repoPath === repoPath && historyTab !== null && restoreHistoryAllowed) {
              const selectedSha = historyTab.state.selectedSha
              const selectedPath = historyTab.state.selectedPath
              const expectedHistory = historyTab.state.historySelection
              const diffGeneration = historyTab.handles.commitDiffGeneration
              const historyCurrent = () => {
                const live = stillCurrent()
                return live !== null && live.state.selectedSha === selectedSha && live.state.selectedPath === selectedPath
                  && live.state.historySelection === expectedHistory
                  && live.handles.commitDiffGeneration === diffGeneration ? live : null
              }
              const restoreHistory = async () => {
                const node = await renewedNode(history.sha, historyCurrent)
                const live = historyCurrent()
                if (node !== null && live !== null) {
                  applySelection(() => { live.state.historySelection = { ...history, loadGeneration: restoredGeneration, node } })
                }
              }
              if (historyTab.state.commitGraph.some(node => node.sha === history.sha)) await restoreHistory()
              else {
                historyPending = true
                void restoreHistory().catch(reason => {
                  const live = historyCurrent()
                  if (live !== null && !isJobSuperseded(reason)) live.state.commitIndexError = toIpcError(reason, SHELL_COPY.ipcFailed)
                }).finally(() => {
                  historyPending = false
                  settleSelection()
                })
              }
            }
          }
          if (selection.selectedSha !== null && !reloaded.state.commitGraph.some(node => node.sha === selection.selectedSha)) {
            selectedPending = true
            void restoreSelected().catch(reason => {
              const live = stillCurrent()
              if (live !== null && !isJobSuperseded(reason)) live.state.commitDiffError = toIpcError(reason, SHELL_COPY.ipcFailed)
            }).finally(() => {
              selectedPending = false
              settleSelection()
            })
          } else await restoreSelected()
        }
      }
      const settled = repository.resolveTab(tabId)
      if (settled?.state.repoPath === repoPath && settled.state.loadState === 'ready') return { status: 'opened' }
      return { status: 'unavailable', error: settled?.state.repoPath === repoPath ? settled.state.error : null }
    } finally {
      settleSelection()
    }
  }

  function hydrateRestoredTab(tabId: TabId): void {
    const tab = workspace.tabFor(tabId)
    if (tab?.kind !== 'repository') return
    const target = repository.resolveTab(tabId)
    if (target === null || target.state.loadState !== 'idle' || target.state.branchCheckoutPending) return
    void repository.loadRepository(tab.repoPath, tabId)
  }

  function activateTab(tabId: TabId): boolean {
    if (!workspace.activateTab(tabId)) return false
    shell.navigate({ view: workspace.tabFor(tabId)?.kind === 'review' ? 'review' : 'repository', surface: shell.repositorySurface })
    hydrateRestoredTab(tabId)
    return true
  }

  function closeTab(tabId: TabId): TabId | null {
    forgetSelection(repository, tabId)
    const closingActiveTab = workspace.activeTabId === tabId
    const closingPath = workspace.tabFor(tabId)?.repoPath
    const successor = workspace.closeTab(tabId)
    if (closingPath !== undefined && closingPath !== null) {
      const toasts = useToastStore()
      toasts.remove(`worktree-open:${closingPath}`)
      toasts.remove(`submodule-open:${closingPath}`)
      toasts.remove(`history-pages:${closingPath}`)
      toasts.remove(`history-index:${closingPath}`)
    }
    if (successor === null) shell.navigate({ view: 'home', surface: shell.repositorySurface })
    else if (workspace.activeTabId === successor && (shell.activeView === 'repository' || shell.activeView === 'review')) {
      shell.navigate({ view: workspace.tabFor(successor)?.kind === 'review' ? 'review' : 'repository', surface: shell.repositorySurface })
      if (closingActiveTab) hydrateRestoredTab(successor)
    }
    return successor
  }

  return { openPath, openWorktree, openSubmodule, activateTab, closeTab }
}
