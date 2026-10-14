import { computed, onScopeDispose, ref, watch } from 'vue'

import { ReportedDestructiveFailure, useDestructiveConfirmation } from '@/composables/useDestructiveConfirmation'
import { worktreeError } from '@/composables/useWorktrees'
import { WORKTREE_COPY } from '@/constants/worktrees'
import { useRepositoryStore } from '@/stores/repository'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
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
  const navigation = useRepositoryNavigation()
  const pending = ref(false)
  const actionError = ref<IpcError | null>(null)
  const notice = ref<string | null>(null)
  const partialRemoval = ref<PartialWorktreeRemoval | null>(null)
  let epoch = 0
  let removalOwner: {
    tabId: string | null
    tabEpoch: number
    loadGeneration: number
    path: string
    epoch: number
  } | null = null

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

  function isCurrentRemovalOwner(owner: NonNullable<typeof removalOwner>): boolean {
    return owner.epoch === epoch && owner.tabEpoch === repository.activeTabEpoch
      && owner.tabId === repository.activeTabId && owner.path === repository.repoPath
      && owner.loadGeneration === repository.loadGeneration
  }

  function removalOwnerTabIsLive(owner: NonNullable<typeof removalOwner>): boolean {
    const tab = repository.resolveTab(owner.tabId)
    return tab !== null && tab.state.repoPath === owner.path
      && tab.handles.loadGeneration === owner.loadGeneration
  }

  function dismissOutcome(): void {
    actionError.value = null
    notice.value = null
    partialRemoval.value = null
  }

  function reportFailure(error: IpcError, repoPath: string | null, identityKey: string): void {
    actionError.value = error
    repository.recordWorktreeActionFailure(error, repoPath, identityKey)
  }

  async function openWorktree(worktreePath: string): Promise<void> {
    const path = repository.repoPath
    if (path === null) return
    const tabId = repository.activeTabId
    const failure = await repository.openWorktreeWithNavigation(path, worktreePath,
      () => navigation.openWorktree(path, worktreePath))
    if (failure !== null && repository.activeTabId === tabId && repository.repoPath === path) {
      actionError.value = failure
    }
  }

  async function setLock(worktreePath: string, locked: boolean): Promise<void> {
    const path = repository.repoPath
    if (path === null) { reportFailure({ code: 'validation', message: WORKTREE_COPY.noRepository }, null, worktreePath); return }
    if (pending.value) return
    const attempt = ++epoch
    pending.value = true
    dismissOutcome()
    try {
      const result = await repository.setWorktreeLock(path, worktreePath, locked)
      if (attempt !== epoch) return
      if (result.status === 'error') { actionError.value = result.error; return }
      notice.value = locked ? WORKTREE_COPY.lockedNotice(worktreePath) : WORKTREE_COPY.unlockedNotice(worktreePath)
      repository.publishWorktreeActionNotice(path, notice.value)
      await repository.loadWorktrees()
    } catch (reason: unknown) {
      if (attempt === epoch) reportFailure(worktreeError(reason), path, worktreePath)
    } finally {
      if (attempt === epoch) pending.value = false
    }
  }

  function requestRemovalWithBranch(worktreePath: string, branchName: string): void {
    dismissOutcome()
    const path = repository.repoPath
    removalOwner = path === null ? null : {
      tabId: repository.activeTabId,
      tabEpoch: repository.activeTabEpoch,
      loadGeneration: repository.loadGeneration,
      path,
      epoch,
    }
    confirmation.request({ kind: 'removeWorktreeWithBranch', worktreePath: worktreePath, branchName: branchName })
  }

  async function removeWithBranch(worktreePath: string, branchName: string): Promise<void> {
    const owner = removalOwner
    if (owner === null) throw new WorktreeActionFailure({ code: 'validation', message: WORKTREE_COPY.noRepository })
    const result = await repository.removeWorktreeWithBranch(owner.path, worktreePath, branchName)
    const current = isCurrentRemovalOwner(owner)
    if (result.status === 'ok') {
      if (current) {
        notice.value = WORKTREE_COPY.removedWithBranch(worktreePath, branchName)
        repository.publishWorktreeActionNotice(owner.path, notice.value)
      }
      if (removalOwnerTabIsLive(owner)) await repository.loadWorktrees(owner.tabId)
      return
    }
    if (result.error.code === 'worktree_removal_partially_succeeded') {
      if (current) {
        partialRemoval.value = { worktreePath, branchName, message: result.error.message }
      }
      if (removalOwnerTabIsLive(owner)) await repository.loadWorktrees(owner.tabId)
      return
    }
    if (!current) return
    throw new ReportedDestructiveFailure(result.error)
  }

  confirmation.onConfirmed(async (operation: DestructiveOperation): Promise<void> => {
    if (operation.kind !== 'removeWorktreeWithBranch') {
      throw new WorktreeActionFailure({ code: 'validation', message: WORKTREE_COPY.unsupportedOperation })
    }
    await removeWithBranch(operation.worktreePath, operation.branchName)
  })

  return { pending, actionError, notice, partialRemoval, confirmation, openWorktree, setLock, requestRemovalWithBranch, dismissOutcome }
}
