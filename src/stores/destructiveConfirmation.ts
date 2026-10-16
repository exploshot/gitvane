import { defineStore } from 'pinia'
import { commands } from '@/api/ipcCommands'
import { DESTRUCTIVE_CONFIRMATION_COPY, DESTRUCTIVE_CONFIRMATION_FAILURE_KEY, destructiveConfirmationTitle } from '@/constants/destructiveConfirmation'
import type { DestructiveConfirmationFailure } from '@/constants/destructiveConfirmation'
import { isRecord } from '@/composables/validation'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { useMessagesStore } from '@/stores/messages'
import { toIpcError } from '@/utils/ipcError'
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
    publishDestructiveFailure(repoPath: string, stage: 'preview' | 'confirm', operation: DestructiveOperation,
      failure: DestructiveConfirmationFailure): void {
      if (failure.alreadyPublished === true) return
      useMessagesStore().add({ key: `${DESTRUCTIVE_CONFIRMATION_FAILURE_KEY}:${JSON.stringify([repoPath, stage, operation])}`,
        failure: { kind: 'destructive-confirmation', code: failure.code, repository: repoPath },
        severity: 'error', source: destructiveConfirmationTitle(operation), text: failure.message })
    },
    async preview(repoPath: string, operation: DestructiveOperation, isCurrent: () => boolean): Promise<Result<OperationConsequence, IpcError> | null> {
      try {
        const result = await commands.previewDestructiveOperation(repoPath, operation)
        if (!isCurrent()) return null
        if (result.status === 'error') this.publishDestructiveFailure(repoPath, 'preview', operation, result.error)
        else useMessagesStore().dismissKey(`${DESTRUCTIVE_CONFIRMATION_FAILURE_KEY}:${JSON.stringify([repoPath, 'preview', operation])}`)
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
