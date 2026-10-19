import { defineStore } from 'pinia'
import { commands } from '@/api/ipcCommands'
import { consequenceBlockerSentence, DESTRUCTIVE_CONFIRMATION_COPY, DESTRUCTIVE_CONFIRMATION_FAILURE_KEY, DESTRUCTIVE_CONFIRMATION_WARNING_KEY, destructiveConfirmationTitle, LOCAL_DELETE_COPY } from '@/constants/destructiveConfirmation'
import type { ConfirmationOperation, DestructiveConfirmationFailure } from '@/constants/destructiveConfirmation'
import { isRecord } from '@/composables/validation'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { useMessagesStore } from '@/stores/messages'
import { isNonFailureOperation, isTransientBusy, toIpcError } from '@/utils/ipcError'
import type { DestructiveOperation, IpcError, OperationConsequence, Result } from '@/types/generated/bindings'

export class ReportedDestructiveFailure extends Error {
  readonly code: IpcError['code']

  constructor(failure: IpcError) {
    super(failure.message)
    this.code = failure.code
  }
}

function destructiveError(reason: unknown, fallback: string): DestructiveConfirmationFailure {
  if (isRecord(reason) && typeof reason.code === 'string' && typeof reason.message === 'string') {
    return { code: isIpcErrorCode(reason.code) ? reason.code : 'ipc', message: reason.message,
      ...(reason instanceof ReportedDestructiveFailure ? { alreadyPublished: true as const } : {}) }
  }
  return toIpcError(reason, fallback)
}

type DestructiveConfirmationResult = { kind: 'success' } | { kind: 'failure'; failure: DestructiveConfirmationFailure } | null

export const useDestructiveConfirmationStore = defineStore('destructiveConfirmation', {
  actions: {
    warn(repoPath: string | null, operation: ConfirmationOperation, consequence: OperationConsequence | null = null): void {
      const subjectOperation = operation.kind === 'revertCommit'
        ? { kind: operation.kind, commitOid: operation.commitOid }
        : operation
      const messages = useMessagesStore()
      const warnings = [
        DESTRUCTIVE_CONFIRMATION_COPY.warning,
        ...(operation.kind === 'deleteLocalBranch' && !operation.merged
          ? [LOCAL_DELETE_COPY.unmerged(operation.branchName, operation.checkedRef)] : []),
        ...(consequence?.truncated ? [DESTRUCTIVE_CONFIRMATION_COPY.truncated] : []),
        ...(consequence?.blockers.map(consequenceBlockerSentence) ?? []),
      ]
      for (const warning of warnings) {
        const warningSubject = warning === DESTRUCTIVE_CONFIRMATION_COPY.warning
          ? JSON.stringify([repoPath, subjectOperation])
          : JSON.stringify([repoPath, subjectOperation, warning])
        const key = `${DESTRUCTIVE_CONFIRMATION_WARNING_KEY}:${warningSubject}`
        if (messages.items.some(item => item.key === key && item.text === warning)) continue
        messages.add({ key, identity: { kind: 'message', subject: warningSubject }, severity: 'warning',
          source: destructiveConfirmationTitle(operation), text: warning }, { toast: false })
      }
    },
    publishDestructiveFailure(repoPath: string, stage: 'preview' | 'confirm', operation: DestructiveOperation,
      failure: DestructiveConfirmationFailure): void {
      if (failure.alreadyPublished === true || isNonFailureOperation(failure) || isTransientBusy(failure)) return
      useMessagesStore().add({ key: `${DESTRUCTIVE_CONFIRMATION_FAILURE_KEY}:${JSON.stringify([repoPath, stage, operation])}`,
        failure: { kind: 'destructive-confirmation', code: failure.code, repository: repoPath },
        severity: 'error', source: destructiveConfirmationTitle(operation), text: failure.message })
    },
    async preview(repoPath: string, operation: DestructiveOperation, isCurrent: () => boolean): Promise<Result<OperationConsequence, IpcError> | null> {
      try {
        const result = await commands.previewDestructiveOperation(repoPath, operation)
        if (!isCurrent()) return null
        if (result.status === 'error') this.publishDestructiveFailure(repoPath, 'preview', operation, result.error)
        else {
          useMessagesStore().dismissKey(`${DESTRUCTIVE_CONFIRMATION_FAILURE_KEY}:${JSON.stringify([repoPath, 'preview', operation])}`)
          this.warn(repoPath, operation, result.data)
        }
        return result
      } catch (reason: unknown) {
        if (!isCurrent()) return null
        const failure = destructiveError(reason, DESTRUCTIVE_CONFIRMATION_COPY.previewFailed)
        this.publishDestructiveFailure(repoPath, 'preview', operation, failure)
        return { status: 'error', error: failure }
      }
    },
    async confirm(repoPath: string, operation: DestructiveOperation, handler: (operation: DestructiveOperation) => Promise<void>,
      isCurrent: () => boolean): Promise<DestructiveConfirmationResult> {
      try {
        await handler(operation)
        useMessagesStore().dismissKey(`${DESTRUCTIVE_CONFIRMATION_FAILURE_KEY}:${JSON.stringify([repoPath, 'confirm', operation])}`)
        return { kind: 'success' }
      } catch (reason: unknown) {
        if (!isCurrent()) return null
        const failure = destructiveError(reason, DESTRUCTIVE_CONFIRMATION_COPY.failed)
        this.publishDestructiveFailure(repoPath, 'confirm', operation, failure)
        return { kind: 'failure', failure }
      }
    },
  },
})
