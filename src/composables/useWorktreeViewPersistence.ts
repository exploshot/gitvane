import { useWorktreeViewPersistenceStore } from '@/stores/worktreeViewPersistence'
import type { WorktreeViewAdapter } from '@/stores/worktreeViewPersistence'

export { isWorktreeViewState, normalizeWorktreeViewState } from '@/stores/worktreeViewPersistence'
export type { NormalizedWorktreeViewState } from '@/stores/worktreeViewPersistence'

export function useWorktreeViewPersistence(adapter: WorktreeViewAdapter) {
  return useWorktreeViewPersistenceStore().createSession(adapter)
}
