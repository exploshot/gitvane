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
import { useShellStore } from '@/stores/shell'
import type { TabId } from '@/stores/workspace'
import { useWorkspaceStore } from '@/stores/workspace'
import { useToastStore } from '@/stores/toasts'
import { commands } from '@/types/generated/bindings'
import type { IpcError } from '@/types/generated/bindings'
import { toIpcError } from '@/utils/ipcError'

export type OpenRepositoryPathResult =
  | { status: 'opened' }
  | { status: 'pending' }
  | { status: 'unavailable'; error: IpcError | null }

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

  async function openPath(path: string, parent: TabId | null = null, options: { deferNavigation?: boolean; reloadGranted?: boolean } = {}): Promise<OpenRepositoryPathResult> {
    const repoPath = canonicalRepositoryPath(path)
    const origin = parent !== null && workspace.activeTabId === parent ? parent : null
    const tabId = workspace.openRepositoryTab(repoPath)
    if (origin !== null) workspace.linkParentTab(tabId, origin)
    const target = repository.resolveTab(tabId)
    if (target === null) return { status: 'unavailable', error: null }
    const pendingLoad = repository.pendingRepositoryLoad(tabId)
    const opened = target.state.repoPath === repoPath && target.state.loadState === 'ready' && pendingLoad === null
    const busy = target.state.loadState === 'loading' || target.state.branchCheckoutPending || pendingLoad !== null
    const renewing = options.reloadGranted === true && target.state.repoPath === repoPath && target.state.loadState === 'error'
    const resuming = opened || busy || renewing
    const selection = opened || renewing ? {
      loadGeneration: target.handles.loadGeneration,
      selectedSha: target.state.selectedSha,
      selectedPath: target.state.selectedPath,
      historySelection: target.state.historySelection,
    } : null
    if (!options.deferNavigation) shell.navigate({
      view: 'repository',
      surface: resuming ? shell.repositorySurface : DEFAULT_REPOSITORY_SURFACE,
    })
    if (opened && !options.reloadGranted) return { status: 'opened' }
    if (busy) return { status: 'pending' }
    if (!resuming) shell.managingWorktrees = false
    const loaded = await repository.loadRepository(repoPath, tabId)
    if (loaded.status === 'unavailable') return loaded
    const reloaded = repository.resolveTab(tabId)
    if (reloaded?.state.repoPath === repoPath && reloaded.state.loadState === 'ready') {
      if (selection !== null && reloaded.handles.loadGeneration === selection.loadGeneration + 1) {
        const restoredGeneration = reloaded.handles.loadGeneration
        const reloadedSha = reloaded.state.selectedSha
        const reloadedPath = reloaded.state.selectedPath
        let expectedHistory = reloaded.state.historySelection
        const reloadedDiffGeneration = reloaded.handles.commitDiffGeneration
        const history = selection.historySelection
        const stillCurrent = () => {
          const live = repository.resolveTab(tabId)
          return live !== null && live.state.repoPath === repoPath && live.state.loadState === 'ready'
            && live.handles.loadGeneration === restoredGeneration ? live : null
        }
        const restorableSelection = () => {
          const live = stillCurrent()
          return live !== null && live.state.selectedSha === reloadedSha && live.state.selectedPath === reloadedPath
            && live.state.historySelection === expectedHistory
            && live.handles.commitDiffGeneration === reloadedDiffGeneration ? live : null
        }
        let snapshot: ReturnType<typeof commands.getCommitIndexStatus> | null = null
        let lookupFailed = false
        const failLookup = (error: IpcError): null => {
          const live = restorableSelection()
          if (live !== null) live.state.commitIndexError = error
          lookupFailed = true
          return null
        }
        const renewedNode = async (sha: string) => {
          const live = restorableSelection()
          if (live === null) return null
          const graphNode = live.state.commitGraph.find(node => node.sha === sha)
          if (graphNode !== undefined) return graphNode
          if (lookupFailed) return null
          try {
            snapshot ??= commands.getCommitIndexStatus(repoPath, null, false)
            const status = await snapshot
            if (restorableSelection() === null) return null
            if (status.status === 'error') return failLookup(status.error)
            if (typeof status.data?.snapshot !== 'string' || typeof status.data.isComplete !== 'boolean') {
              return failLookup({ code: 'validation', message: INDEX_COPY.invalidStatus })
            }
            let index = { token: status.data.snapshot, complete: status.data.isComplete }
            while (restorableSelection() !== null) {
              const position = await commands.getCommitPosition(repoPath, index.token, sha)
              if (restorableSelection() === null) return null
              if (position.status === 'error') return failLookup(position.error)
              if (position.data !== null) {
                if (!Number.isSafeInteger(position.data) || position.data < 0) {
                  return failLookup({ code: 'validation', message: INDEX_COPY.invalidPosition })
                }
                const range = await commands.getCommitRange(repoPath, index.token, position.data, 1, null)
                if (restorableSelection() === null) return null
                if (range.status === 'error') return failLookup(range.error)
                if (range.data?.snapshot !== index.token || range.data.start !== position.data
                  || !isCommitNodeArray(range.data.nodes) || range.data.nodes.length !== 1) {
                  return failLookup({ code: 'validation', message: INDEX_COPY.invalidRange })
                }
                const node = range.data.nodes[0]
                return node?.sha === sha ? node : failLookup({ code: 'validation', message: INDEX_COPY.invalidRange })
              }
              if (index.complete) return null
              await new Promise<void>(resolve => setTimeout(resolve, INDEX_POLL_MS))
              if (restorableSelection() === null) return null
              const progress = await commands.getCommitIndexProgress(repoPath, index.token)
              if (restorableSelection() === null) return null
              if (progress.status === 'error') return failLookup(progress.error)
              if (progress.data?.snapshot !== index.token || typeof progress.data.isComplete !== 'boolean') {
                return failLookup({ code: 'validation', message: INDEX_COPY.invalidStatus })
              }
              index = { token: index.token, complete: progress.data.isComplete }
            }
          } catch (reason: unknown) {
            return failLookup(toIpcError(reason, SHELL_COPY.ipcFailed))
          }
          return null
        }
        const historyNode = history?.repoPath === repoPath ? await renewedNode(history.sha) : null
        const historyTab = restorableSelection()
        if (history !== null && historyNode !== null && historyTab !== null) {
          historyTab.state.historySelection = { ...history, loadGeneration: restoredGeneration, node: historyNode }
          expectedHistory = historyTab.state.historySelection
        }
        const selectedNode = selection.selectedSha === null ? null : await renewedNode(selection.selectedSha)
        const selectedTab = restorableSelection()
        if (selectedNode !== null && selectedTab !== null) {
          if (!selectedTab.state.commitGraph.some(node => node.sha === selectedNode.sha)) {
            repository.rememberIndexedCommit(selectedNode, tabId)
          }
          const fileSelectionGeneration = selectedTab.handles.pathSelectionGeneration
          await repository.selectCommit(selectedNode.sha, tabId)
          const selected = repository.resolveTab(tabId)
          if (selected !== null && selected.state.repoPath === repoPath && selected.state.loadState === 'ready'
            && selected.handles.loadGeneration === restoredGeneration
            && selected.handles.pathSelectionGeneration === fileSelectionGeneration
            && selected.state.selectedSha === selectedNode.sha && selection.selectedPath !== null
            && selected.state.commitDiffFileSummaries.some(file => diffFilePath(file) === selection.selectedPath)) {
            await repository.selectPath(selection.selectedPath, tabId)
          }
        }
      }
    }
    const settled = repository.resolveTab(tabId)
    if (settled?.state.repoPath === repoPath && settled.state.loadState === 'ready') return { status: 'opened' }
    return { status: 'unavailable', error: settled?.state.repoPath === repoPath ? settled.state.error : null }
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
