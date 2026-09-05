import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'

export function useRepositoryNavigation() {
  const repository = useRepositoryStore()
  const shell = useShellStore()

  async function openPath(path: string): Promise<void> {
    if (repository.loadState === 'loading' || repository.branchCheckoutPending) return
    shell.setActiveView('repository')
    if (repository.repoPath === path && repository.loadState === 'ready') return
    shell.repositorySurface = 'graph'
    shell.managingWorktrees = false
    await repository.loadRepository(path)
  }

  return { openPath }
}
