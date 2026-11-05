import { shallowRef } from 'vue'
import type { Ref } from 'vue'

import { MAINLINE_PICKER_MINIMUM } from '@/constants/destructiveConfirmation'
import { isMergeCleanupError } from '@/composables/useWorktrees'
import type { DestructiveConfirmationState, MainlineCandidate } from '@/constants/destructiveConfirmation'
import { useDestructiveConfirmationStore } from '@/stores/destructiveConfirmation'
import type { DestructiveOperation } from '@/types/generated/bindings'

const NO_MAINLINE_CANDIDATES: readonly MainlineCandidate[] = []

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
    const result = await useDestructiveConfirmationStore().preview(repoPath.value, operation,
      () => request === generation && state.value !== null)
    const live = state.value
    if (result === null || request !== generation || live === null) return
    state.value = result.status === 'error'
      ? { ...live, consequence: null, error: result.error, pending: false }
      : { ...live, consequence: result.data, error: null, pending: false }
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
    const result = await useDestructiveConfirmationStore().confirm(repoPath.value, operation, handler,
      () => attempt === generation && state.value !== null)
    const live = state.value
    if (result === null || attempt !== generation || live === null) return
    state.value = result.kind === 'success' ? null : { ...live,
      error: result.failure.alreadyPublished === true && isMergeCleanupError(result.failure) ? null : result.failure,
      pending: false }
  }

  return { state, request, selectMainline, cancel, confirm, onConfirmed }
}
