import { computed, onScopeDispose, ref, watch } from 'vue'

import { useDestructiveConfirmation } from '@/composables/useDestructiveConfirmation'
import { worktreeError } from '@/composables/useWorktrees'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { useRepositoryStore } from '@/stores/repository'
import { commands } from '@/types/generated/bindings'
import type { DestructiveOperation, IpcError, IpcErrorCode } from '@/types/generated/bindings'

class WorktreeActionFailure extends Error {
  readonly code: IpcErrorCode

  constructor(failure: IpcError) {
    super(failure.message)
    this.code = failure.code
  }
}

export interface PartialWorktreeRemoval {
  worktreePath: string
  branchName: string
  message: string
}

export function useWorktreeActions() {
  const repository = useRepositoryStore()
  const pending = ref(false)
  const actionError = ref<IpcError | null>(null)
  const notice = ref<string | null>(null)
  const partialRemoval = ref<PartialWorktreeRemoval | null>(null)
  let epoch = 0

  const confirmationPath = computed(() => repository.repoPath ?? '')
  const confirmation = useDestructiveConfirmation(confirmationPath)

  watch([() => repository.repoPath, () => repository.loadGeneration], () => {
    epoch += 1
    pending.value = false
    actionError.value = null
    notice.value = null
    partialRemoval.value = null
    confirmation.cancel()
  })
  onScopeDispose(() => { epoch += 1 })

  function dismissOutcome(): void {
    actionError.value = null
    notice.value = null
    partialRemoval.value = null
  }

  async function setLock(worktreePath: string, locked: boolean): Promise<void> {
    const path = repository.repoPath
    if (path === null) { actionError.value = { code: 'validation', message: WORKTREE_COPY.noRepository }; return }
    if (pending.value) return
    const attempt = ++epoch
    pending.value = true
    dismissOutcome()
    try {
      const result = await commands.setWorktreeLock(path, { worktreePath, locked, reason: null })
      if (attempt !== epoch) return
      if (result.status === 'error') { actionError.value = result.error; return }
      notice.value = locked ? WORKTREE_COPY.lockedNotice(worktreePath) : WORKTREE_COPY.unlockedNotice(worktreePath)
      await repository.loadWorktrees()
    } catch (reason: unknown) {
      if (attempt === epoch) actionError.value = worktreeError(reason)
    } finally {
      if (attempt === epoch) pending.value = false
    }
  }

  function requestRemovalWithBranch(worktreePath: string, branchName: string): void {
    dismissOutcome()
    confirmation.request({ kind: 'removeWorktreeWithBranch', worktree_path: worktreePath, branch_name: branchName })
  }

  async function removeWithBranch(worktreePath: string, branchName: string): Promise<void> {
    const path = repository.repoPath
    if (path === null) throw new WorktreeActionFailure({ code: 'validation', message: WORKTREE_COPY.noRepository })
    const result = await commands.removeWorktreeWithBranch(path, { worktreePath, branchName })
    if (result.status === 'ok') {
      notice.value = WORKTREE_COPY.removedWithBranch(worktreePath, branchName)
      await repository.loadWorktrees()
      return
    }
    if (result.error.code === 'worktree_removal_partially_succeeded') {
      partialRemoval.value = { worktreePath, branchName, message: result.error.message }
      await repository.loadWorktrees()
      return
    }
    throw new WorktreeActionFailure(result.error)
  }

  confirmation.onConfirmed(async (operation: DestructiveOperation): Promise<void> => {
    if (operation.kind !== 'removeWorktreeWithBranch') {
      throw new WorktreeActionFailure({ code: 'validation', message: WORKTREE_COPY.unsupportedOperation })
    }
    await removeWithBranch(operation.worktree_path, operation.branch_name)
  })

  return { pending, actionError, notice, partialRemoval, confirmation, setLock, requestRemovalWithBranch, dismissOutcome }
}
