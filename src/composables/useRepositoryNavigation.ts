import { canonicalRepositoryPath } from '@/composables/useRepositoryPath'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import type { TabId } from '@/stores/workspace'
import { useWorkspaceStore } from '@/stores/workspace'

export function useRepositoryNavigation() {
  const repository = useRepositoryStore()
  const shell = useShellStore()
  const workspace = useWorkspaceStore()

  async function openPath(path: string): Promise<void> {
    const repoPath = canonicalRepositoryPath(path)
    const tabId = workspace.openRepositoryTab(repoPath)
    const target = repository.resolveTab(tabId)
    if (target === null) return
    shell.setActiveView('repository')
    if (target.state.repoPath === repoPath && target.state.loadState === 'ready') return
    if (target.state.loadState === 'loading' || target.state.branchCheckoutPending) return
    shell.repositorySurface = 'graph'
    shell.managingWorktrees = false
    await repository.loadRepository(repoPath, tabId)
  }

  function activateTab(tabId: TabId): boolean {
    if (!workspace.activateTab(tabId)) return false
    shell.setActiveView('repository')
    return true
  }

  function closeTab(tabId: TabId): TabId | null {
    const successor = workspace.closeTab(tabId)
    if (successor === null) shell.setActiveView('home')
    return successor
  }

  return { openPath, activateTab, closeTab }
}
