import { shallowRef } from 'vue'
import type { Ref } from 'vue'

import { toIpcError } from '@/utils/ipcError'
import { isRecord } from '@/composables/validation'
import { isIpcErrorCode } from '@/composables/useWorktrees'
import { DESTRUCTIVE_CONFIRMATION_COPY, MAINLINE_PICKER_MINIMUM } from '@/constants/destructiveConfirmation'
import type { DestructiveConfirmationFailure, DestructiveConfirmationState, MainlineCandidate } from '@/constants/destructiveConfirmation'
import { commands } from '@/api/ipcCommands'
import type { DestructiveOperation, IpcError } from '@/types/generated/bindings'

const NO_MAINLINE_CANDIDATES: readonly MainlineCandidate[] = []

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

function withMainline(operation: DestructiveOperation, index: number | null): DestructiveOperation {
  if (operation.kind !== 'revertCommit' || index === null) return operation
  return { ...operation, mainlineParentIndex: index }
}

export function useDestructiveConfirmation(repoPath: Ref<string>) {
  const state: Ref<DestructiveConfirmationState | null> = shallowRef<DestructiveConfirmationState | null>(null)
  let generation = 0
  let confirmHandler: ((operation: DestructiveOperation) => Promise<void>) | null = null

  async function runPreview(): Promise<void> {
    const opened = state.value
    if (opened === null) return
    const request = ++generation
    const operation = withMainline(opened.operation, opened.selectedMainlineIndex)
    state.value = { ...opened, consequence: null, error: null, pending: true }
    try {
      const result = await commands.previewDestructiveOperation(repoPath.value, operation)
      const live = state.value
      if (request !== generation || live === null) return
      state.value = result.status === 'error'
        ? { ...live, consequence: null, error: result.error, pending: false }
        : { ...live, consequence: result.data, error: null, pending: false }
    } catch (reason: unknown) {
      const live = state.value
      if (request !== generation || live === null) return
      state.value = { ...live, consequence: null, error: destructiveError(reason, DESTRUCTIVE_CONFIRMATION_COPY.previewFailed), pending: false }
    }
  }

  function request(operation: DestructiveOperation, mainlineCandidates: readonly MainlineCandidate[] = NO_MAINLINE_CANDIDATES): void {
    const first = mainlineCandidates[0]
    state.value = {
      operation,
      consequence: null,
      mainlineCandidates,
      selectedMainlineIndex: mainlineCandidates.length >= MAINLINE_PICKER_MINIMUM && first !== undefined ? first.index : null,
      error: null,
      pending: true,
    }
    void runPreview()
  }

  function selectMainline(index: number): void {
    const opened = state.value
    if (opened === null || opened.selectedMainlineIndex === index) return
    if (!opened.mainlineCandidates.some(candidate => candidate.index === index)) return
    state.value = { ...opened, selectedMainlineIndex: index }
    void runPreview()
  }

  function cancel(): void {
    generation += 1
    state.value = null
  }

  function onConfirmed(handler: (operation: DestructiveOperation) => Promise<void>): void {
    confirmHandler = handler
  }

  async function confirm(): Promise<void> {
    const opened = state.value
    const handler = confirmHandler
    if (opened === null || handler === null) return
    if (opened.pending || opened.consequence === null || opened.consequence.blockers.length > 0) return
    const operation = withMainline(opened.operation, opened.selectedMainlineIndex)
    const attempt = ++generation
    state.value = { ...opened, error: null, pending: true }
    try {
      await handler(operation)
      if (attempt !== generation) return
      state.value = null
    } catch (reason: unknown) {
      const live = state.value
      if (attempt !== generation || live === null) return
      state.value = { ...live, error: destructiveError(reason, DESTRUCTIVE_CONFIRMATION_COPY.failed), pending: false }
    }
  }

  return { state, request, selectMainline, cancel, confirm, onConfirmed }
}
