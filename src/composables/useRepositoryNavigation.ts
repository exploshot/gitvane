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
    return workspace.activateTab(tabId)
  }

  function closeTab(tabId: TabId): TabId | null {
    return workspace.closeTab(tabId)
  }

  return { openPath, activateTab, closeTab }
}
