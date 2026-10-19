import { computed, onScopeDispose, ref, watch } from 'vue'
import type { ComputedRef, Ref } from 'vue'
import { defineStore, storeToRefs } from 'pinia'

import { errorMessage } from '@/utils/ipcError'
import { isRecord } from '@/composables/validation'
import { deleteRemoteBranch } from '@/api/remoteBranches'
import { localBranchNameOf } from '@/composables/useBranchTargets'
import { pushWarningMessages } from '@/composables/pushWarnings'
import { REMOTE_DELETE_COPY } from '@/constants/destructiveConfirmation'
import type { RemoteDeleteOperation } from '@/constants/destructiveConfirmation'
import { useDestructiveConfirmation } from '@/composables/useDestructiveConfirmation'
import { useDestructiveConfirmationStore } from '@/stores/destructiveConfirmation'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { BRANCH_ACTION_COPY as copy } from '@/constants/branchActions'
import { DEFAULT_STALE_AFTER_DAYS } from '@/constants/branchHealth'
import type { BranchActionPrompt, BranchActionPromptKind } from '@/constants/branchActions'
import { CONTEXT_MENU_COPY } from '@/constants/contextMenu'
import type { MainlineCandidate } from '@/constants/destructiveConfirmation'
import {
  CONFIRMED_RESET_MODE,
  FIRST_MAINLINE_PARENT_INDEX,
  HISTORY_ACTION_COPY as history,
  historyEditSummary,
  MOVE_COMMIT_DOWN_DIRECTION,
} from '@/constants/historyActions'
import type { DirectResetMode } from '@/constants/historyActions'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { isLiveTabOwner } from '@/stores/tabScope'
import { useToastStore } from '@/stores/toasts'
import { commands } from '@/api/ipcCommands'
import type {
  BranchRef, BranchRemovalRequest, ContextTargetState, DestructiveOperation, IpcError, IpcErrorCode, PatchApplyOutcome, Result,
  TagCreateOutcome,
} from '@/types/generated/bindings'

class BranchActionFailure extends Error {
  readonly code: IpcErrorCode

  constructor(failure: IpcError) {
    super(failure.message)
    this.code = failure.code
  }
}

function branchActionMessage(reason: unknown): string {
  if (isRecord(reason) && typeof reason.message === 'string' && typeof reason.code === 'string' && isIpcErrorCode(reason.code)) return reason.message
  return errorMessage(reason, copy.failed)
}

function emptyPrompt(kind: BranchActionPromptKind): BranchActionPrompt {
  return { kind, text: '', annotation: '' }
}

export const useBranchActionsStore = defineStore('branchActions', {
  actions: {
    createSession(branch: Ref<BranchRef>) {
      const repository = useRepositoryStore()
      const { repoPath, commitGraph, loadGeneration } = storeToRefs(repository)
      const pending = ref(false)
      const error = ref<string | null>(null)
      const notice = ref<string | null>(null)
      const warnings = ref<string[]>([])
      const failureOperation = ref('precondition')
      let active = true
      const messages = useMessagesStore()
      function messageIdentity(kind: 'branch-action' | 'branch-action-warning' | 'branch-action-notice', path: string | null, name: string, operation: string, detail?: string) {
        return { kind: 'message' as const, subject: JSON.stringify(detail === undefined ? [kind, path, name, operation] : [kind, path, name, operation, detail]) }
      }
      function dismissOutcome(path: string | null, name: string, operation: string): void {
        messages.dismissIdentity(messageIdentity('branch-action', path, name, operation))
        messages.dismissIdentity(messageIdentity('branch-action-notice', path, name, operation))
        const warningPrefix = JSON.stringify(['branch-action-warning', path, name, operation]).slice(0, -1) + ','
        for (const item of messages.items) {
          if (item.identity.kind === 'message' && item.identity.subject.startsWith(warningPrefix)) messages.dismiss(item.id)
        }
      }
      watch(error, failure => {
        if (active && failure !== null) messages.add({ key: `branch-action:${branch.value.fullName}:error`, severity: 'error',
          identity: messageIdentity('branch-action', repoPath.value, branch.value.fullName, failureOperation.value),
          source: copy.outcomeTitle, text: failure })
      }, { flush: 'sync' })
      watch(notice, text => {
        if (active && text !== null) messages.add({ key: `branch-action:${branch.value.fullName}:notice`, severity: 'info',
          identity: messageIdentity('branch-action-notice', repoPath.value, branch.value.fullName, failureOperation.value),
          source: copy.outcomeTitle, text })
      }, { flush: 'sync' })
      watch(warnings, values => {
        if (!active) return
        for (const text of values) messages.add({ key: `branch-action:${branch.value.fullName}:warning:${text}`,
          identity: messageIdentity('branch-action-warning', repoPath.value, branch.value.fullName, failureOperation.value, text),
          severity: 'warning', source: copy.outcomeTitle, text })
      }, { flush: 'sync' })
      const prompt = ref<BranchActionPrompt | null>(null)
      const remoteDelete = ref<RemoteDeleteOperation | null>(null)
      const localDelete = ref<{
        branchName: string; targetOid: string; merged: boolean; checkedRef: string; path: string
        tabId: string | null; tabEpoch: number; loadGeneration: number
      } | null>(null)
      const branchRemoval = ref<{ baseRef: string; request: BranchRemovalRequest; worktreePath: string } | null>(null)
      let epoch = 0
      let confirmedOwner: {
        tabId: string | null
        tabEpoch: number
        loadGeneration: number
        path: string
        epoch: number
      } | null = null

      const confirmationPath = computed(() => repoPath.value ?? '')
      const confirmation = useDestructiveConfirmation(confirmationPath)

      const currentBranchName = computed(() => repository.currentBranch?.name ?? null)
      const mainlineCandidates: ComputedRef<MainlineCandidate[]> = computed(() => {
        const node = commitGraph.value.find(entry => entry.sha === branch.value.targetSha)
        if (node === undefined) return []
        return node.parents.map((oid, position) => ({
          index: position + FIRST_MAINLINE_PARENT_INDEX,
          oid,
          summary: commitGraph.value.find(entry => entry.sha === oid)?.summary ?? null,
        }))
      })

      const busy = computed(() => pending.value || repoPath.value === null || confirmation.state.value !== null || remoteDelete.value !== null || localDelete.value !== null)
      const busyReason = computed(() => repoPath.value === null ? history.refusals.noRepository : copy.unavailable.busy)
      const resetReason = computed(() => busy.value ? busyReason.value
        : currentBranchName.value === null ? history.refusals.detachedHead : null)
      const revertReason = computed(() => {
        if (busy.value) return busyReason.value
        if (commitGraph.value.every(entry => entry.sha !== branch.value.targetSha)) return history.refusals.commitNotLoaded
        return mainlineCandidates.value.length === 0 ? CONTEXT_MENU_COPY.unavailable.revertRootCommit : null
      })
      const upstreamTargets = computed(() => repository.branches.filter(item => item.kind === 'remoteBranch'
        && !item.fullName.endsWith('/HEAD')).sort((left, right) => left.fullName.localeCompare(right.fullName)))
      const upstreamReason = computed(() => branch.value.kind !== 'localBranch' ? copy.unavailable.localBranchOnly
        : busy.value ? busyReason.value : upstreamTargets.value.length === 0 ? copy.unavailable.noRemoteBranches : null)

      const remoteDeleteReason = computed(() => repoPath.value === null || branch.value.kind !== 'remoteBranch'
        || localBranchNameOf(branch.value) === null || !branch.value.targetSha
        ? CONTEXT_MENU_COPY.unavailable.remoteDelete : busy.value ? busyReason.value : null)

      const mutationReason = computed(() => busy.value ? busyReason.value : null)

      watch([repoPath, loadGeneration, () => branch.value.fullName], () => {
        epoch += 1
        pending.value = false
        error.value = null
        notice.value = null
        warnings.value = []
        prompt.value = null
        confirmation.cancel()
        remoteDelete.value = null
        localDelete.value = null
        branchRemoval.value = null
      })
      onScopeDispose(() => { active = false; epoch += 1 })

      function captureConfirmedOwner(): void {
        const path = repoPath.value
        if (path === null) { confirmedOwner = null; return }
        confirmedOwner = {
          tabId: repository.activeTabId,
          tabEpoch: repository.activeTabEpoch,
          loadGeneration: loadGeneration.value,
          path,
          epoch,
        }
      }

      function isCurrentOwner(owner: NonNullable<typeof confirmedOwner>): boolean {
        return owner.epoch === epoch && owner.tabEpoch === repository.activeTabEpoch
          && owner.tabId === repository.activeTabId && owner.path === repoPath.value
          && owner.loadGeneration === loadGeneration.value
      }

      function ownerTabIsLive(owner: NonNullable<typeof confirmedOwner>): boolean {
        return isLiveTabOwner(owner, tabId => repository.resolveTab(tabId))
      }

      async function run<T>(
        operationName: string,
        action: (path: string) => Promise<Result<T, IpcError>>,
        describe: (data: T) => string,
        warningMessages?: (data: T) => string[] | null,
      ): Promise<void> {
        const path = repoPath.value
        failureOperation.value = operationName
        if (path === null) { error.value = history.refusals.noRepository; return }
        if (pending.value) return
        const attempt = ++epoch
        pending.value = true
        error.value = null
        notice.value = null
        warnings.value = []
        try {
          const result = await action(path)
          if (attempt !== epoch) return
          if (result.status === 'error') { error.value = result.error.message; return }
          const warningList = warningMessages?.(result.data)
          if (warningList === null) error.value = copy.failed
          else {
            dismissOutcome(path, branch.value.fullName, operationName)
            notice.value = describe(result.data)
            if (warningList !== undefined) warnings.value = warningList
          }
          const refreshed = await repository.refreshRepository()
          if (attempt === epoch && !refreshed) {
            failureOperation.value = 'refresh'
            error.value = copy.refreshFailed
          }
          else if (attempt === epoch) messages.dismissIdentity(messageIdentity('branch-action', path, branch.value.fullName, 'refresh'))
        } catch (reason: unknown) {
          if (attempt === epoch) error.value = branchActionMessage(reason)
        } finally {
          if (attempt === epoch) pending.value = false
        }
      }

      async function runConfirmed<T>(
        operationName: string,
        action: (path: string) => Promise<Result<T, IpcError>>,
        describe: (data: T) => string,
      ): Promise<void> {
        const owner = confirmedOwner
        if (owner === null) throw new BranchActionFailure({ code: 'validation', message: history.refusals.noRepository })
        failureOperation.value = operationName
        let result: Result<T, IpcError>
        try {
          result = await action(owner.path)
        } catch (reason: unknown) {
          if (!isCurrentOwner(owner)) return
          throw reason
        }
        if (result.status === 'error') {
          if (!isCurrentOwner(owner)) return
          throw new BranchActionFailure(result.error)
        }
        const current = isCurrentOwner(owner)
        if (current) {
          dismissOutcome(owner.path, branch.value.fullName, operationName)
          notice.value = describe(result.data)
          error.value = null
        }
        if (!ownerTabIsLive(owner)) return
        const refreshed = await repository.refreshRepository(owner.tabId)
        if (isCurrentOwner(owner) && !refreshed) {
          failureOperation.value = 'refresh'
          error.value = copy.refreshFailed
        } else if (isCurrentOwner(owner)) messages.dismissIdentity(messageIdentity('branch-action', owner.path, branch.value.fullName, 'refresh'))
      }

      confirmation.onConfirmed(async (operation: DestructiveOperation): Promise<void> => {
        switch (operation.kind) {
          case 'resetHard':
            return runConfirmed(
              operation.kind,
              path => commands.resetBranch(path, { branchName: operation.branchName, targetOid: operation.targetOid, targetExpression: null, mode: CONFIRMED_RESET_MODE }),
              () => history.outcomes.reset,
            )
          case 'dropCommit':
            return runConfirmed(
              operation.kind,
              path => commands.applyHistoryEdit(path, { kind: 'drop', commitOid: operation.commitOid }),
              historyEditSummary(history.outcomes.dropped),
            )
          case 'revertCommit':
            return runConfirmed(
              operation.kind,
              path => commands.revertCommit(path, { commitOid: operation.commitOid, mainlineParentIndex: operation.mainlineParentIndex }),
              () => history.outcomes.reverted,
            )
          case 'removeWorktreeWithBranch':
            throw new BranchActionFailure({ code: 'validation', message: copy.unsupportedOperation })
        }
      })

      function requestRemoteDelete(): void {
        failureOperation.value = 'prepare-delete-remote'
        if (remoteDeleteReason.value !== null) { error.value = remoteDeleteReason.value; return }
        const branchName = localBranchNameOf(branch.value)
        const remoteName = branch.value.remoteName
        if (branchName === null || remoteName === null) { error.value = CONTEXT_MENU_COPY.unavailable.remoteDelete; return }
        error.value = null
        notice.value = null
        dismissOutcome(repoPath.value, branch.value.fullName, 'prepare-delete-remote')
        remoteDelete.value = { kind: 'deleteRemoteBranch', remoteName, branchName, expectedRemoteOid: branch.value.targetSha }
        useDestructiveConfirmationStore().warn(repoPath.value, remoteDelete.value)
      }

      function cancelRemoteDelete(): void {
        if (!pending.value) remoteDelete.value = null
      }

      async function confirmRemoteDelete(): Promise<void> {
        const opened = remoteDelete.value
        if (opened === null || pending.value) return
        await run('delete-remote', path => deleteRemoteBranch(path, {
          remoteName: opened.remoteName, branchName: opened.branchName, expectedRemoteOid: opened.expectedRemoteOid,
        }), () => REMOTE_DELETE_COPY.deleted(opened.remoteName, opened.branchName), pushWarningMessages)
        if (remoteDelete.value === opened) remoteDelete.value = null
      }

      function requestLocalDelete(target: ContextTargetState | null): void {
        failureOperation.value = 'prepare-delete-local'
        const path = repoPath.value
        if (path === null || branch.value.kind !== 'localBranch' || branch.value.isHead
          || target === null || typeof target.branchMerged !== 'boolean'
          || typeof target.branchMergeTarget !== 'string'
          || target.branchCheckedOut !== false || pending.value) {
          error.value = copy.deleteLocalBranchChanged
          return
        }
        error.value = null
        notice.value = null
        dismissOutcome(path, branch.value.fullName, 'prepare-delete-local')
        localDelete.value = {
          branchName: branch.value.name, targetOid: branch.value.targetSha, merged: target.branchMerged,
          checkedRef: target.branchMergeTarget,
          path, tabId: repository.activeTabId, tabEpoch: repository.activeTabEpoch, loadGeneration: loadGeneration.value,
        }
        useDestructiveConfirmationStore().warn(path, { kind: 'deleteLocalBranch', branchName: localDelete.value.branchName,
          merged: localDelete.value.merged, checkedRef: localDelete.value.checkedRef })
      }

      function cancelLocalDelete(): void { if (!pending.value) localDelete.value = null }

      async function confirmLocalDelete(): Promise<void> {
        const opened = localDelete.value
        if (opened === null || pending.value) return
        if (opened.path !== repoPath.value || opened.tabId !== repository.activeTabId
          || opened.tabEpoch !== repository.activeTabEpoch || opened.loadGeneration !== loadGeneration.value) {
          localDelete.value = null
          failureOperation.value = 'delete-local'
          error.value = copy.deleteLocalBranchChanged
          return
        }
        await run('delete-local', async path => {
          const checked = await commands.inspectContextTarget(path, opened.targetOid, opened.branchName)
          if (opened.path !== repoPath.value || opened.tabId !== repository.activeTabId
            || opened.tabEpoch !== repository.activeTabEpoch || opened.loadGeneration !== loadGeneration.value) {
            if (localDelete.value === opened) localDelete.value = null
            epoch += 1
            pending.value = false
            throw new BranchActionFailure({ code: 'validation', message: copy.deleteLocalBranchChanged })
          }
          if (checked.status === 'error') return checked
          if (checked.data.branchMerged !== opened.merged
            || checked.data.branchMergeTarget !== opened.checkedRef
            || checked.data.branchCheckedOut !== false) {
            throw new BranchActionFailure({ code: 'validation', message: copy.deleteLocalBranchChanged })
          }
          return commands.deleteBranch(path, {
            branchName: opened.branchName, force: !opened.merged, expectedTipOid: opened.targetOid,
          })
        }, () => copy.deleteLocalBranchSucceeded(opened.branchName))
        if (localDelete.value === opened && error.value === null) localDelete.value = null
      }

      async function prepareBranchRemoval(worktreePath: string): Promise<void> {
        failureOperation.value = 'prepare-branch-removal'
        const path = repoPath.value
        const baseRef = repository.currentBranch?.fullName
        if (path === null || baseRef === undefined || branch.value.kind !== 'localBranch' || branch.value.isHead) {
          error.value = copy.removeLinkedBranchUnavailable
          return
        }
        const attempt = ++epoch
        pending.value = true
        error.value = null
        try {
          const result = await commands.classifyBranchHygiene(path, baseRef, DEFAULT_STALE_AFTER_DAYS)
          if (attempt !== epoch) return
          if (result.status === 'error') { error.value = result.error.message; return }
          const entry = result.data.entries.find(candidate => candidate.branchName === branch.value.name)
          if (entry === undefined || entry.tipOid === null || entry.tipOid !== branch.value.targetSha
            || !entry.worktrees.some(tree => tree.path === worktreePath && !tree.isCurrent && !tree.locked
              && ['clean', 'ignored'].includes(tree.cleanliness))
            || !['fresh', 'landed', 'superseded', 'gone'].includes(entry.verdict.kind)) {
            error.value = copy.removeLinkedBranchUnavailable
            return
          }
          branchRemoval.value = { baseRef, worktreePath, request: {
            branchName: branch.value.name, observedTipOid: entry.tipOid, observedVerdict: entry.verdict,
          } }
          dismissOutcome(path, branch.value.fullName, 'prepare-branch-removal')
        } catch (reason: unknown) {
          if (attempt === epoch) error.value = branchActionMessage(reason)
        } finally {
          if (attempt === epoch) pending.value = false
        }
      }

      function cancelBranchRemoval(): void { if (!pending.value) branchRemoval.value = null }

      async function confirmBranchRemoval(): Promise<void> {
        failureOperation.value = 'remove-branch-worktree'
        const opened = branchRemoval.value
        const path = repoPath.value
        if (opened === null || path === null || pending.value) return
        const attempt = ++epoch
        pending.value = true
        error.value = null
        try {
          const result = await commands.removeBranchAndWorktree(path, opened.baseRef, opened.request)
          if (attempt !== epoch) return
          if (result.status === 'error') { error.value = result.error.message; return }
          branchRemoval.value = null
          dismissOutcome(path, branch.value.fullName, 'remove-branch-worktree')
          const branchName = result.data.branchName
          useToastStore().show({ key: `branch-removal:${path}:${branchName}`, kind: 'success',
            message: copy.removeLinkedBranchSucceeded(branchName),
            action: { label: copy.restoreBranch, run: async () => {
              const undone = await commands.undoBranchRemoval(path, branchName)
              if (undone.status === 'error') throw new BranchActionFailure(undone.error)
              useToastStore().show({ key: `branch-removal:${path}:${branchName}`, kind: 'success', message: copy.restoreBranchSucceeded(branchName) })
              await repository.refreshRepository()
            } },
          })
          if (!await repository.refreshRepository()) {
            failureOperation.value = 'refresh'
            error.value = copy.refreshFailed
          } else messages.dismissIdentity(messageIdentity('branch-action', path, branch.value.fullName, 'refresh'))
        } catch (reason: unknown) {
          if (attempt === epoch) error.value = branchActionMessage(reason)
        } finally {
          if (attempt === epoch) pending.value = false
        }
      }

      async function resetTo(mode: DirectResetMode): Promise<void> {
        failureOperation.value = `reset-${mode}`
        const branchName = currentBranchName.value
        if (branchName === null) { error.value = history.refusals.detachedHead; return }
        await run(
          `reset-${mode}`,
          path => commands.resetBranch(path, { branchName, targetOid: branch.value.targetSha, targetExpression: null, mode }),
          () => history.outcomes.reset,
        )
      }

      function requestResetHard(): void {
        failureOperation.value = 'prepare-reset-hard'
        const branchName = currentBranchName.value
        if (branchName === null) { error.value = history.refusals.detachedHead; return }
        captureConfirmedOwner()
        confirmation.request({ kind: 'resetHard', branchName, targetOid: branch.value.targetSha })
        dismissOutcome(repoPath.value, branch.value.fullName, 'prepare-reset-hard')
      }

      function requestDropCommit(): void {
        captureConfirmedOwner()
        confirmation.request({ kind: 'dropCommit', commitOid: branch.value.targetSha })
      }

      function requestRevertCommit(): void {
        failureOperation.value = 'prepare-revert-commit'
        const candidates = mainlineCandidates.value
        const first = candidates[0]
        if (first === undefined) { error.value = CONTEXT_MENU_COPY.unavailable.revertRootCommit; return }
        captureConfirmedOwner()
        confirmation.request({ kind: 'revertCommit', commitOid: branch.value.targetSha, mainlineParentIndex: first.index }, candidates)
        dismissOutcome(repoPath.value, branch.value.fullName, 'prepare-revert-commit')
      }

      function moveCommitDown(): void {
        void run(
          'move-commit-down',
          path => commands.applyHistoryEdit(path, { kind: 'move', commitOid: branch.value.targetSha, direction: MOVE_COMMIT_DOWN_DIRECTION }),
          historyEditSummary(history.outcomes.moved),
        )
      }

      async function createAnnotatedTag(path: string, tagName: string, message: string): Promise<Result<TagCreateOutcome, IpcError>> {
        return commands.createTag(path, { tagName, targetOid: branch.value.targetSha, annotation: { message } })
      }

      function patchSummary(outcome: PatchApplyOutcome): string {
        return [
          copy.patchApplied(outcome.appliedPaths.length),
          copy.patchConflicted(outcome.conflictedPaths.length),
          copy.patchSkipped(outcome.skippedPaths.length),
        ].join(copy.summarySeparator)
      }

      function openPrompt(kind: BranchActionPromptKind): void {
        failureOperation.value = `open-${kind}`
        if (kind === 'upstream' && upstreamReason.value !== null) { error.value = upstreamReason.value; return }
        error.value = null
        notice.value = null
        dismissOutcome(repoPath.value, branch.value.fullName, `open-${kind}`)
        prompt.value = emptyPrompt(kind)
      }

      function cancelPrompt(): void {
        prompt.value = null
      }

      async function submitPrompt(): Promise<void> {
        const opened = prompt.value
        if (opened === null) return
        failureOperation.value = `submit-${opened.kind}`
        const value = opened.text.trim()
        const annotation = opened.annotation.trim()
        if (value.length === 0 || (opened.kind === 'annotatedTag' && annotation.length === 0)) {
          error.value = history.refusals.incompleteInput
          return
        }
        dismissOutcome(repoPath.value, branch.value.fullName, `submit-${opened.kind}`)
        prompt.value = null
        const targetOid = branch.value.targetSha
        switch (opened.kind) {
          case 'upstream': {
            if (upstreamReason.value !== null || !upstreamTargets.value.some(target => target.fullName === value)) {
              error.value = copy.invalidUpstream
              return
            }
            const branchName = branch.value.name
            return run('set-upstream', path => commands.setBranchUpstream(path, { branchName, upstreamRef: value }),
              () => copy.upstreamSet(branchName, value))
          }
          case 'rename':
            return run('rename', path => commands.renameBranch(path, { currentName: branch.value.name, newName: value }), () => copy.renamed(value))
          case 'reword':
            return run('reword', path => commands.applyHistoryEdit(path, { kind: 'reword', commitOid: targetOid, message: value }), historyEditSummary(history.outcomes.reworded))
          case 'tag':
            return run('tag', path => commands.createTag(path, { tagName: value, targetOid, annotation: null }), outcome => history.outcomes.tagCreated(outcome.tagName))
          case 'annotatedTag':
            return run('annotated-tag', path => createAnnotatedTag(path, value, annotation), outcome => history.outcomes.tagCreated(outcome.tagName))
          case 'patch':
            return run('patch', path => commands.applyPatch(path, { patchText: opened.text }), patchSummary)
        }
      }

      return {
        pending, error, notice, warnings, prompt, remoteDelete, remoteDeleteReason, localDelete, branchRemoval,
        requestRemoteDelete, cancelRemoteDelete, confirmRemoteDelete,
        requestLocalDelete, cancelLocalDelete, confirmLocalDelete,
        prepareBranchRemoval, cancelBranchRemoval, confirmBranchRemoval,
        confirmation,
        resetReason, revertReason, mutationReason, upstreamTargets, upstreamReason,
        resetTo, requestResetHard, requestDropCommit, requestRevertCommit, moveCommitDown,
        openPrompt, submitPrompt, cancelPrompt,
      }
    },
  },
})
