import { nextTick } from 'vue';
import { STACK_RESTORE_POINT_CHECKOUT_STALE } from '@/constants/stacks';
import { useStacksStore } from '@/stores/stacks';
import type { Stack, StackOperation } from '@/types/generated/bindings';
import type { ComputedRef, Ref } from 'vue';
type StackState = ReturnType<ReturnType<typeof useStacksStore>['stateFor']>
type StackProps = Readonly<{ repoPath: string | null }>
interface StackPanelOperationsContext {
  props: StackProps
  stacks: ReturnType<typeof useStacksStore>
  state: ComputedRef<StackState>
  stack: ComputedRef<Stack | null>
  operation: ComputedRef<StackOperation | null>
  mutationBusy: ComputedRef<boolean>
  canUndo: ComputedRef<boolean>
  importReview: Ref<boolean>
  previewDismissed: Ref<boolean>
  confirmingUndo: Ref<boolean>
  confirmingCheckoutRefresh: Ref<boolean>
  confirmingRestorePointId: Ref<string | null>
  confirmingRestorePointRefreshId: Ref<string | null>
  continueUpstreamMergeScan: () => Promise<void>
}

export function useStackPanelOperations(context: StackPanelOperationsContext) {
  const { props, stacks, state, stack, operation, mutationBusy, canUndo, importReview,
    previewDismissed, confirmingUndo, confirmingCheckoutRefresh, confirmingRestorePointId,
    confirmingRestorePointRefreshId, continueUpstreamMergeScan } = context
  function selectRecovery(entry: StackOperation): void {
    if (props.repoPath === null) return
    importReview.value = false
    stacks.selectRecovery(props.repoPath, entry)
  }

  function canRecoverSubmission(entry: StackOperation): boolean {
    return entry.kind === 'submit' && entry.state.kind === 'failed'
      && entry.steps.filter((step) => step.state === 'uncertain').length === 1
      && entry.steps.some((step) => step.state === 'uncertain' && step.action.kind === 'leasePush')
  }

  async function recoverSubmission(entry: StackOperation): Promise<void> {
    if (props.repoPath === null || mutationBusy.value || !canRecoverSubmission(entry)) return
    selectRecovery(entry)
    await stacks.recoverSubmission(props.repoPath, entry.id)
  }

  async function prepareTimelineUndo(entry: StackOperation): Promise<void> {
    if (props.repoPath === null || mutationBusy.value) return
    selectRecovery(entry)
    await nextTick()
    if (operation.value?.id === entry.id && canUndo.value) confirmingUndo.value = true
  }

  async function selectStack(stackId: string): Promise<void> {
    if (props.repoPath === null) return
    importReview.value = false
    stacks.selectStack(props.repoPath, stackId)
  }

  async function buildPreview(rootBranch: string | null = null): Promise<void> {
    if (props.repoPath === null || stack.value === null) return
    stacks.cancelSubmissionPreview(props.repoPath)
    previewDismissed.value = false
    await stacks.previewRestack(props.repoPath, stack.value, rootBranch)
  }

  async function applyRestack(): Promise<void> {
    if (props.repoPath === null || stack.value === null || state.value.preview === null) return
    await stacks.applyRestack(props.repoPath, stack.value, state.value.preview)
  }

  async function previewSubmission(rootBranch: string | null = null): Promise<void> {
    if (props.repoPath === null || stack.value === null) return
    previewDismissed.value = true
    await stacks.previewSubmission(props.repoPath, stack.value, rootBranch)
  }

  async function confirmSubmission(): Promise<void> {
    const preview = state.value.submissionPreview
    if (props.repoPath === null || preview === null) return
    await stacks.confirmSubmission(props.repoPath, preview)
  }

  function cancelSubmissionPreview(): void {
    if (props.repoPath === null) return
    const preview = state.value.submissionPreview
    stacks.cancelSubmissionPreview(props.repoPath, preview?.stackId, preview?.rootBranch)
  }

  async function continueNode(branchName: string): Promise<void> {
    if (props.repoPath === null || operation.value === null) return
    await stacks.continueNode(props.repoPath, operation.value.id, branchName)
  }

  async function skipNode(branchName: string): Promise<void> {
    if (props.repoPath === null || operation.value === null) return
    await stacks.skipNode(props.repoPath, operation.value.id, branchName)
  }

  async function abortOperation(): Promise<void> {
    if (props.repoPath === null || operation.value === null) return
    await stacks.abortOperation(props.repoPath, operation.value.id)
  }

  async function reparentPausedBranch(): Promise<void> {
    const repoPath = props.repoPath
    if (repoPath === null) return
    if (await stacks.reparentOntoMergedUpstream(repoPath)) await continueUpstreamMergeScan()
  }

  async function undoRestack(): Promise<void> {
    if (props.repoPath === null || operation.value === null) return
    if (await stacks.restoreBackup(props.repoPath, operation.value.id)) confirmingUndo.value = false
  }

  async function restorePoint(operationId: string): Promise<void> {
    if (props.repoPath === null) return
    const point = state.value.restorePoints.find((candidate) => candidate.operationId === operationId)
    if (point?.status.kind !== 'restorable') return
    await stacks.restoreBackup(props.repoPath, operationId)
    confirmingRestorePointId.value = null
  }

  async function refreshStaleCheckout(): Promise<void> {
    if (props.repoPath === null || state.value.restoreAttemptOperationId === null) return
    await stacks.refreshStaleCheckouts(props.repoPath, state.value.restoreAttemptOperationId)
    confirmingCheckoutRefresh.value = false
  }

  async function refreshRestorePointCheckout(operationId: string): Promise<void> {
    if (props.repoPath === null) return
    const point = state.value.restorePoints.find((candidate) => candidate.operationId === operationId)
    if (point?.status.kind !== 'refused' || point.status.reason !== STACK_RESTORE_POINT_CHECKOUT_STALE) return
    await stacks.refreshStaleCheckouts(props.repoPath, operationId)
    confirmingRestorePointRefreshId.value = null
  }
  return {
    selectRecovery, canRecoverSubmission, recoverSubmission, prepareTimelineUndo, selectStack,
    buildPreview, applyRestack, previewSubmission, confirmSubmission, cancelSubmissionPreview,
    continueNode, skipNode, abortOperation, reparentPausedBranch, undoRestack, restorePoint,
    refreshStaleCheckout, refreshRestorePointCheckout,
  }
}
