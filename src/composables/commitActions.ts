import { ref } from 'vue'
import type { Ref } from 'vue'

import { COMMIT_ACTION_COPY } from '@/constants/commitActions'
import { HISTORY_ACTION_COPY, historyEditSummary, MOVE_COMMIT_DOWN_DIRECTION } from '@/constants/historyActions'
import { commands } from '@/api/ipcCommands'
import { useCommitOperationsStore } from '@/stores/commitOperations'
import type { IpcError, ResetMode, Result, TagAnnotation } from '@/types/generated/bindings'

export function useCommitActions(repoPath: Ref<string | null>, refresh: () => Promise<void>) {
  const pending = ref(false)
  const error = ref<string | null>(null)
  const operations = useCommitOperationsStore()
  let epoch = 0

  function fail(message: string | null): void {
    error.value = message
    if (message !== null) operations.publishFailure(repoPath.value, message)
  }

  function reset(): void {
    epoch += 1
    pending.value = false
    error.value = null
  }

  function dismiss(): void {
    error.value = null
  }

  async function run<T>(operationName: string, subject: string | null,
    operation: (repo: string) => Promise<Result<T, IpcError>>, succeeded: (value: T) => string,
    refreshAfterError = false): Promise<boolean> {
    const repo = repoPath.value
    if (repo === null) { fail(HISTORY_ACTION_COPY.refusals.noRepository); return false }
    if (pending.value) { fail(COMMIT_ACTION_COPY.refusals.busy); return false }
    const attempt = ++epoch
    pending.value = true
    error.value = null
    try {
      const result = await operations.run(repo, operationName, subject, operation, succeeded, refresh,
        () => attempt === epoch, refreshAfterError)
      if (attempt !== epoch || result.status === 'stale') return false
      if (result.status === 'error') { error.value = result.error; return false }
      return true
    } finally {
      if (attempt === epoch) pending.value = false
    }
  }

  async function resetBranchTo(branchName: string, targetOid: string, mode: ResetMode): Promise<boolean> {
    return run('reset-branch', branchName, repo => commands.resetBranch(repo, { branchName, targetOid, targetExpression: null, mode }), () => HISTORY_ACTION_COPY.outcomes.reset)
  }

  async function revertCommit(commitOid: string, mainlineParentIndex: number): Promise<boolean> {
    return run('revert-commit', commitOid, repo => commands.revertCommit(repo, { commitOid, mainlineParentIndex }), () => HISTORY_ACTION_COPY.outcomes.reverted)
  }

  async function dropCommit(commitOid: string): Promise<boolean> {
    return run('drop-commit', commitOid, repo => commands.applyHistoryEdit(repo, { kind: 'drop', commitOid }), historyEditSummary(HISTORY_ACTION_COPY.outcomes.dropped))
  }

  async function rewordCommit(commitOid: string, message: string): Promise<boolean> {
    return run('reword-commit', commitOid, repo => commands.applyHistoryEdit(repo, { kind: 'reword', commitOid, message }), historyEditSummary(HISTORY_ACTION_COPY.outcomes.reworded))
  }

  async function moveCommitDown(commitOid: string): Promise<boolean> {
    return run('move-commit', commitOid,
      repo => commands.applyHistoryEdit(repo, { kind: 'move', commitOid, direction: MOVE_COMMIT_DOWN_DIRECTION }),
      historyEditSummary(HISTORY_ACTION_COPY.outcomes.moved),
    )
  }

  async function createBranchAt(branchName: string, startPoint: string): Promise<boolean> {
    return run('create-branch', branchName, repo => commands.createBranch(repo, { branchName, startPoint }), () => COMMIT_ACTION_COPY.outcomes.branchCreated(branchName))
  }

  async function checkoutCommit(commitOid: string): Promise<boolean> {
    return run('checkout-commit', commitOid, repo => commands.checkoutCommit(repo, commitOid), () => COMMIT_ACTION_COPY.outcomes.detachedCheckout, true)
  }

  async function createWorktreeAt(name: string, path: string, commitOid: string): Promise<boolean> {
    return run('create-worktree', path, repo => commands.addDetachedWorktree(repo, name, path, commitOid), () => COMMIT_ACTION_COPY.outcomes.worktreeCreated(name), true)
  }

  async function applyPatch(patchText: string): Promise<boolean> {
    return run('apply-patch', null, repo => commands.applyPatch(repo, { patchText }), () => COMMIT_ACTION_COPY.outcomes.patchApplied)
  }

  async function copyPatch(commitOid: string): Promise<boolean> {
    const repo = repoPath.value
    if (repo === null) { fail(HISTORY_ACTION_COPY.refusals.noRepository); return false }
    if (pending.value) { fail(COMMIT_ACTION_COPY.refusals.busy); return false }
    const attempt = ++epoch
    pending.value = true
    error.value = null
    try {
      const result = await operations.copyPatch(repo, commitOid, () => attempt === epoch)
      if (attempt !== epoch || result.status === 'stale') return false
      if (result.status === 'error') { error.value = result.error; return false }
      return true
    } finally {
      if (attempt === epoch) pending.value = false
    }
  }

  async function createTagAt(tagName: string, targetOid: string, annotation: TagAnnotation | null): Promise<boolean> {
    return run('create-tag', tagName, repo => commands.createTag(repo, { tagName, targetOid, annotation }), outcome => HISTORY_ACTION_COPY.outcomes.tagCreated(outcome.tagName))
  }

  async function createAnnotatedTagAt(tagName: string, targetOid: string, message: string): Promise<boolean> {
    return createTagAt(tagName, targetOid, { message })
  }

  return {
    pending, error, reset, dismiss, fail,
    resetBranchTo, revertCommit, dropCommit, rewordCommit, moveCommitDown,
    createBranchAt, checkoutCommit, createWorktreeAt, applyPatch, copyPatch,
    createTagAt, createAnnotatedTagAt,
  }
}
