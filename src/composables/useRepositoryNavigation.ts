import { isWorktreeState, worktreeError } from '@/composables/useWorktrees'
import { canonicalRepositoryPath } from '@/composables/useRepositoryPath'
import { DEFAULT_REPOSITORY_SURFACE } from '@/constants/repositoryView'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import type { TabId } from '@/stores/workspace'
import { useWorkspaceStore } from '@/stores/workspace'
import { commands } from '@/types/generated/bindings'
import type { IpcError } from '@/types/generated/bindings'

export function useRepositoryNavigation() {
  const repository = useRepositoryStore()
  const shell = useShellStore()
  const workspace = useWorkspaceStore()

  // see NGG-298: a linked worktree earns its own admission only as a
  // side effect of a WorktreeState read of its already-admitted parent.
  async function openWorktree(parentRepoPath: string, worktreePath: string, parent: TabId | null = null): Promise<IpcError | null> {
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

  async function openPath(path: string, parent: TabId | null = null): Promise<void> {
    const repoPath = canonicalRepositoryPath(path)
    const origin = parent !== null && workspace.activeTabId === parent ? parent : null
    const tabId = workspace.openRepositoryTab(repoPath)
    if (origin !== null) workspace.linkParentTab(tabId, origin)
    const target = repository.resolveTab(tabId)
    if (target === null) return
    const opened = target.state.repoPath === repoPath && target.state.loadState === 'ready'
    const busy = target.state.loadState === 'loading' || target.state.branchCheckoutPending
    const resuming = opened || busy
    shell.navigate({
      view: 'repository',
      surface: resuming ? shell.repositorySurface : DEFAULT_REPOSITORY_SURFACE,
    })
    if (resuming) return
    shell.managingWorktrees = false
    await repository.loadRepository(repoPath, tabId)
  }

  function activateTab(tabId: TabId): boolean {
    if (!workspace.activateTab(tabId)) return false
    shell.navigate({ view: workspace.tabFor(tabId)?.kind === 'review' ? 'review' : 'repository', surface: shell.repositorySurface })
    return true
  }

  function closeTab(tabId: TabId): TabId | null {
    const successor = workspace.closeTab(tabId)
    if (successor === null) shell.navigate({ view: 'home', surface: shell.repositorySurface })
    else if (workspace.activeTabId === successor && (shell.activeView === 'repository' || shell.activeView === 'review')) {
      shell.navigate({ view: workspace.tabFor(successor)?.kind === 'review' ? 'review' : 'repository', surface: shell.repositorySurface })
    }
    return successor
  }

  return { openPath, openWorktree, activateTab, closeTab }
}
