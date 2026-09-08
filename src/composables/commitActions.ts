import { ref } from 'vue'
import type { Ref } from 'vue'

import { COMMIT_ACTION_COPY } from '@/constants/commitActions'
import { HISTORY_ACTION_COPY, historyEditSummary, MOVE_COMMIT_DOWN_DIRECTION, taggerSignature } from '@/constants/historyActions'
import { commands } from '@/types/generated/bindings'
import type { IpcError, ResetMode, Result, TagAnnotation } from '@/types/generated/bindings'

export function useCommitActions(repoPath: Ref<string | null>, refresh: () => Promise<void>) {
  const pending = ref(false)
  const error = ref<string | null>(null)
  const notice = ref<string | null>(null)
  let epoch = 0

  function reset(): void {
    epoch += 1
    pending.value = false
    error.value = null
    notice.value = null
  }

  function dismiss(): void {
    error.value = null
    notice.value = null
  }

  async function run<T>(operation: (repo: string) => Promise<Result<T, IpcError>>, succeeded: (value: T) => string): Promise<boolean> {
    const repo = repoPath.value
    if (repo === null) { error.value = HISTORY_ACTION_COPY.refusals.noRepository; return false }
    if (pending.value) { error.value = COMMIT_ACTION_COPY.refusals.busy; return false }
    const attempt = ++epoch
    pending.value = true
    error.value = null
    notice.value = null
    try {
      const result = await operation(repo)
      if (attempt !== epoch) return false
      if (result.status === 'error') { error.value = result.error.message; return false }
      notice.value = succeeded(result.data)
      await refresh()
      return true
    } catch (reason: unknown) {
      if (attempt !== epoch) return false
      error.value = reason instanceof Error ? reason.message : COMMIT_ACTION_COPY.failed
      return false
    } finally {
      if (attempt === epoch) pending.value = false
    }
  }

  async function resetBranchTo(branchName: string, targetOid: string, mode: ResetMode): Promise<boolean> {
    return run(repo => commands.resetBranch(repo, { branchName, targetOid, mode }), () => HISTORY_ACTION_COPY.outcomes.reset)
  }

  async function revertCommit(commitOid: string, mainlineParentIndex: number): Promise<boolean> {
    return run(repo => commands.revertCommit(repo, { commitOid, mainlineParentIndex }), () => HISTORY_ACTION_COPY.outcomes.reverted)
  }

  async function dropCommit(commitOid: string): Promise<boolean> {
    return run(repo => commands.applyHistoryEdit(repo, { kind: 'drop', commit_oid: commitOid }), historyEditSummary(HISTORY_ACTION_COPY.outcomes.dropped))
  }

  async function rewordCommit(commitOid: string, message: string): Promise<boolean> {
    return run(repo => commands.applyHistoryEdit(repo, { kind: 'reword', commit_oid: commitOid, message }), historyEditSummary(HISTORY_ACTION_COPY.outcomes.reworded))
  }

  async function moveCommitDown(commitOid: string): Promise<boolean> {
    return run(
      repo => commands.applyHistoryEdit(repo, { kind: 'move', commit_oid: commitOid, direction: MOVE_COMMIT_DOWN_DIRECTION }),
      historyEditSummary(HISTORY_ACTION_COPY.outcomes.moved),
    )
  }

  async function createBranchAt(branchName: string, startPoint: string): Promise<boolean> {
    return run(repo => commands.createBranch(repo, { branchName, startPoint }), () => COMMIT_ACTION_COPY.outcomes.branchCreated(branchName))
  }

  async function createTagAt(tagName: string, targetOid: string, annotation: TagAnnotation | null): Promise<boolean> {
    return run(repo => commands.createTag(repo, { tagName, targetOid, annotation }), outcome => HISTORY_ACTION_COPY.outcomes.tagCreated(outcome.tagName))
  }

  async function createAnnotatedTagAt(tagName: string, targetOid: string, message: string, now: number): Promise<boolean> {
    const repo = repoPath.value
    if (repo === null) { error.value = HISTORY_ACTION_COPY.refusals.noRepository; return false }
    const identity = await commands.getCommitIdentity(repo)
    if (identity.status === 'error') { error.value = identity.error.message; return false }
    if (identity.data === null) { error.value = HISTORY_ACTION_COPY.refusals.identityUnavailable; return false }
    return createTagAt(tagName, targetOid, { message, tagger: taggerSignature(identity.data, new Date(now)) })
  }

  return {
    pending, error, notice, reset, dismiss,
    resetBranchTo, revertCommit, dropCommit, rewordCommit, moveCommitDown,
    createBranchAt, createTagAt, createAnnotatedTagAt,
  }
}
