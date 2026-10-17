import { defineStore } from 'pinia'
import { commands } from '@/api/ipcCommands'
import { DESTRUCTIVE_CONFIRMATION_COPY, DESTRUCTIVE_CONFIRMATION_FAILURE_KEY, DESTRUCTIVE_CONFIRMATION_WARNING_KEY, destructiveConfirmationTitle } from '@/constants/destructiveConfirmation'
import type { ConfirmationOperation, DestructiveConfirmationFailure } from '@/constants/destructiveConfirmation'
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
    warn(repoPath: string | null, operation: ConfirmationOperation): void {
      const subject = JSON.stringify([repoPath, operation])
      useMessagesStore().add({ key: `${DESTRUCTIVE_CONFIRMATION_WARNING_KEY}:${subject}`,
        identity: { kind: 'message', subject }, severity: 'warning',
        source: destructiveConfirmationTitle(operation), text: DESTRUCTIVE_CONFIRMATION_COPY.warning }, { toast: false })
    },
    publishDestructiveFailure(operation: DestructiveOperation, failure: DestructiveConfirmationFailure): void {
      if (failure.alreadyPublished === true) return
      useMessagesStore().add({ key: `${DESTRUCTIVE_CONFIRMATION_FAILURE_KEY}:${operation.kind}:${failure.code}`,
        severity: 'error', source: destructiveConfirmationTitle(operation), text: failure.message })
    },
    async preview(repoPath: string, operation: DestructiveOperation, isCurrent: () => boolean): Promise<Result<OperationConsequence, IpcError> | null> {
      try {
        const result = await commands.previewDestructiveOperation(repoPath, operation)
        if (!isCurrent()) return null
        if (result.status === 'error') this.publishDestructiveFailure(operation, result.error)
        else this.warn(repoPath, operation)
        return result
      } catch (reason: unknown) {
        if (!isCurrent()) return null
        const failure = destructiveError(reason, DESTRUCTIVE_CONFIRMATION_COPY.previewFailed)
        this.publishDestructiveFailure(operation, failure)
        return { status: 'error', error: failure }
      }
    },
    async confirm(operation: DestructiveOperation, handler: (operation: DestructiveOperation) => Promise<void>,
      isCurrent: () => boolean): Promise<DestructiveConfirmationResult> {
      try {
        await handler(operation)
        return { kind: 'success' }
      } catch (reason: unknown) {
        if (!isCurrent()) return null
        const failure = destructiveError(reason, DESTRUCTIVE_CONFIRMATION_COPY.failed)
        this.publishDestructiveFailure(operation, failure)
        return { kind: 'failure', failure }
      }
    },
  },
})
