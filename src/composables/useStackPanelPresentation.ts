import { computed } from 'vue';
import { useBackgroundTasksStore } from '@/stores/backgroundTasks';
import { STACK_VIEW_COPY, STACK_STEP_LABELS, STACK_ACTIVITY_LABELS, STACK_ACTIVITY_STATE_LABELS } from '@/constants/stackView';
import { MILLISECONDS_PER_SECOND } from '@/constants/repositoryView';
import { shortOid } from '@/constants/oid';
import { relativeShort } from '@/composables/useRelativeTime';
import { declinedAnchorVerdict, mergeBaseCollapseForBranch, mergeBaseCollapseForOperation, resolutionDetailForBranch, resolutionTierForBranch, skippedStackBranches } from '@/composables/useStackPlan';
import { FOREIGN_STACK_TOOL_LABELS, STACK_ANCHOR_VERDICT_EXPLAINERS, STACK_COPY, STACK_OPERATION_STATE_LABELS } from '@/constants/stacks';
import { useRepositoryStore } from '@/stores/repository';
import { useMessagesStore } from '@/stores/messages';
import { upstreamMergeReparentOffered, useStacksStore } from '@/stores/stacks';
import type { IpcError, Stack, StackBranchSummary, StackMergeBaseCollapse, StackNavigationJoin, StackNodePreviewVerdict, StackOperation, StackResolutionDetail, StackResolutionTier } from '@/types/generated/bindings';
import type { ComputedRef, Ref } from 'vue';
import type { StackNode } from '@/types/generated/bindings';


type StackState = ReturnType<ReturnType<typeof useStacksStore>['stateFor']>
type StackProps = Readonly<{ repoPath: string | null }>
interface StackPanelPresentationContext {
  props: StackProps
  stacks: ReturnType<typeof useStacksStore>
  repository: ReturnType<typeof useRepositoryStore>
  state: ComputedRef<StackState>
  stack: ComputedRef<Stack | null>
  branchTips: ComputedRef<ReadonlyMap<string, string>>
  rowSummary: (branchName: string) => StackBranchSummary | null
  operationBranchNames: (entry: StackOperation) => string[]
  expandedOperations: Ref<Set<string>>
  selectedBranch: Ref<string | null>
  presentationMode: Ref<'native' | 'tree' | 'overview'>
  titleDraft: Ref<string>
  titleRequired: Ref<boolean>
  renameAttempted: Ref<boolean>
  editingTitle: Ref<boolean>
  importReview: Ref<boolean>
  orderedNodes: ComputedRef<StackNode[]>
  walkPosition: ComputedRef<number>
  operation: ComputedRef<StackOperation | null>
  selectedPause: ComputedRef<ReturnType<ReturnType<typeof useStacksStore>['pausesFor']>[number] | null>
  visibleReconciliationError: Ref<IpcError | null>
  skippedRows: ComputedRef<Set<string>>
}

export function useStackPanelPresentation(context: StackPanelPresentationContext) {
  const { props, stacks, repository, state, stack, branchTips, rowSummary, operationBranchNames, expandedOperations,
    selectedBranch, presentationMode, titleDraft, titleRequired, renameAttempted, editingTitle,
    importReview, orderedNodes, walkPosition, operation, selectedPause, visibleReconciliationError,
    skippedRows } = context
  const modeOptions = [
    { value: 'native', label: STACK_VIEW_COPY.native },
    { value: 'tree', label: STACK_VIEW_COPY.tree },
    { value: 'overview', label: STACK_VIEW_COPY.overview },
  ] as const
  function chooseMode(mode: typeof modeOptions[number]['value']): void {
    presentationMode.value = mode
  }

  function stackTitle(candidate: Stack): string {
    return candidate.displayName ?? STACK_VIEW_COPY.unnamedStack
  }

  function beginRename(): void {
    if (stack.value === null) return
    titleDraft.value = stack.value.displayName ?? ''
    titleRequired.value = false
    renameAttempted.value = false
    editingTitle.value = true
  }

  async function saveStackName(): Promise<void> {
    if (props.repoPath === null || stack.value === null) return
    const displayName = titleDraft.value.trim()
    titleRequired.value = displayName.length === 0
    if (titleRequired.value) {
      useMessagesStore().add({ key: `stack-name:${props.repoPath}:${stack.value.id}`, severity: 'error',
        source: STACK_VIEW_COPY.renameStack, text: STACK_VIEW_COPY.nameRequired })
      return
    }
    renameAttempted.value = true
    if (await stacks.renameStack(props.repoPath, stack.value, displayName)) editingTitle.value = false
  }

  function stackFork(candidate: Stack): string {
    const root = candidate.edges.find((edge) => edge.primary && edge.parentBranch === candidate.trunkBranch)
    return (root === undefined ? undefined : shortOid(root.forkOid, 'compact')) ?? ''
  }

  function stackHealth(candidate: Stack): 'healthy' | 'attention' | 'unavailable' {
    const outcomes = state.value.reconciliationByStack[candidate.id] ?? []
    if (state.value.loadState !== 'ready' || repository.repoPath !== props.repoPath || repository.loadState !== 'ready' ||
      !repository.branchesLoaded || repository.branchLoadError !== null ||
      !branchTips.value.has(candidate.trunkBranch) || outcomes.length !== candidate.nodes.length ||
      state.value.reconciliationErrors[candidate.id]) return 'unavailable'
    return outcomes.some((entry) => entry.outcome.kind !== 'inSync') ? 'attention' : 'healthy'
  }

  function branchParent(branchName: string): { name: string; fork: string } | null {
    const edge = stack.value?.edges.find((candidate) => candidate.primary && candidate.childBranch === branchName)
    return edge === undefined ? null : { name: edge.parentBranch, fork: shortOid(edge.forkOid, 'compact') }
  }

  function pullRequestStatus(branchName: string): { label: string; tone: 'success' | 'neutral'; unavailable: boolean } {
    const binding = stack.value?.nodes.find((node) => node.branchName === branchName)?.providerBinding
    if (binding === null || binding === undefined) return { label: STACK_VIEW_COPY.noPullRequest, tone: 'neutral', unavailable: false }
    const row = state.value.branchSummaryState === 'ready' ? rowSummary(branchName) : null
    const summary = row !== null && row.unavailable === null ? row.pullRequest : null
    if (summary === null || summary === undefined || summary.stale) return { label: '', tone: 'neutral', unavailable: true }
    const ciPassed = summary.ciStatus === 'passed'
    return {
      label: STACK_VIEW_COPY.pullRequestChip(binding.changeRequestNumber, summary.state, ciPassed ? STACK_VIEW_COPY.ciShort : null),
      tone: summary.state === 'open' && ciPassed ? 'success' : 'neutral', unavailable: false,
    }
  }

  function pullRequestDetail(branchName: string): { label: string; tone: 'success' | 'neutral' } {
    const binding = stack.value?.nodes.find((node) => node.branchName === branchName)?.providerBinding
    if (binding === null || binding === undefined) return { label: STACK_VIEW_COPY.noPullRequest, tone: 'neutral' }
    const status = pullRequestStatus(branchName)
    if (status.unavailable) return status
    const summary = rowSummary(branchName)?.pullRequest
    if (summary === null || summary === undefined) return { label: '', tone: 'neutral' }
    return { label: STACK_VIEW_COPY.pullRequestDetail(binding.changeRequestNumber, summary.state, summary.ciStatus === 'passed'), tone: status.tone }
  }


  function timelineLabel(entry: StackOperation): string {
    return entry.kind === 'restack' && entry.state.kind === 'completed'
      ? STACK_VIEW_COPY.completeOperation(STACK_ACTIVITY_LABELS.restack, operationBranchNames(entry).length)
      : operationLabel(entry)
  }

  function toggleOperation(entryId: string): void {
    const next = new Set(expandedOperations.value)
    if (next.has(entryId)) next.delete(entryId)
    else {
      next.add(entryId)
      if (props.repoPath !== null && stack.value !== null) {
        const entry = state.value.operationsByStack[stack.value.id]?.find(candidate => candidate.id === entryId)
        if (entry !== undefined && state.value.operation?.id !== entry.id) stacks.selectRecovery(props.repoPath, entry)
      }
    }
    expandedOperations.value = next
  }

  function relativeTimestamp(milliseconds: number): string {
    if (dateTime(milliseconds) === undefined) return ''
    return relativeShort(Math.floor(milliseconds / MILLISECONDS_PER_SECOND), Date.now())
  }

  function dateTime(milliseconds: number): string | undefined {
    const date = new Date(milliseconds)
    return Number.isFinite(date.getTime()) ? date.toISOString() : undefined
  }

  async function openImport(): Promise<void> {
    if (props.repoPath === null) return
    await stacks.detectImportable(props.repoPath)
    if (state.value.importDetection.kind === 'importable') importReview.value = true
    else if (state.value.importDetectionError === null) useBackgroundTasksStore().warn({
      kind: 'component-progress', repoPath: props.repoPath, subject: STACK_VIEW_COPY.importUnavailable,
    }, STACK_VIEW_COPY.importUnavailable)
  }


  function walkBranch(offset: number): void {
    const node = orderedNodes.value[walkPosition.value + offset]
    if (node !== undefined) selectedBranch.value = node.branchName
  }

  function shapeLabel(candidate: Stack): string {
    const parents = new Set<string>()
    for (const edge of candidate.edges.filter((edge) => edge.primary)) {
      if (parents.has(edge.parentBranch)) return STACK_VIEW_COPY.tree
      parents.add(edge.parentBranch)
    }
    return candidate.edges.some((edge) => !edge.primary) ? STACK_VIEW_COPY.tree : STACK_VIEW_COPY.linear
  }

  function provenanceLabel(candidate: Stack): string {
    if (candidate.provenance.kind === 'imported') {
      return STACK_COPY.provenanceImported(FOREIGN_STACK_TOOL_LABELS[candidate.provenance.record.snapshot.tool])
    }
    if (candidate.provenance.kind === 'discoveredFromProvider') {
      return STACK_COPY.provenanceDiscovered(candidate.provenance.provider)
    }
    return STACK_COPY.provenanceNative
  }

  function nodeVerdict(branchName: string): StackNodePreviewVerdict | null {
    return state.value.preview?.nodes.find((node) => node.branchName === branchName)?.verdict ?? null
  }

  function nodeMergeBaseCollapse(branchName: string): StackMergeBaseCollapse | null {
    if (state.value.preview !== null) {
      return mergeBaseCollapseForBranch(state.value.preview, branchName)
    }
    return operation.value === null ? null : mergeBaseCollapseForOperation(operation.value, branchName)
  }

  // see NGG-427
  const pausedAnchorCollapse = computed<StackMergeBaseCollapse | null>(() =>
    selectedPause.value === null ? null : nodeMergeBaseCollapse(selectedPause.value.branchName))
  const pausedAnchorDecline = computed(() => declinedAnchorVerdict(pausedAnchorCollapse.value))
  const pausedAnchorExplanation = computed(() => {
    const collapse = pausedAnchorCollapse.value
    const verdict = pausedAnchorDecline.value
    return collapse === null || verdict === null ? null : STACK_ANCHOR_VERDICT_EXPLAINERS[verdict](collapse)
  })
  const pausedAnchorReparentLabel = computed(() => {
    const banner = state.value.upstreamMergeBanner
    const pause = selectedPause.value
    if (pause === null || banner === null || pausedAnchorDecline.value === null) return null
    if (!upstreamMergeReparentOffered(banner) || banner.edge.childBranch !== pause.branchName) return null
    return STACK_COPY.upstreamMergeReparentAction(banner.edge.childBranch, banner.newBaseBranch)
  })
  const pausedAnchorNextStep = computed(() => {
    if (pausedAnchorDecline.value === null) return null
    return pausedAnchorReparentLabel.value === null
      ? STACK_COPY.anchorDeclineNoReparent
      : STACK_COPY.anchorDeclineReparentNextStep
  })

  function nodeResolutionTier(branchName: string): StackResolutionTier | null {
    return operation.value === null || skippedRows.value.has(branchName) ? null : resolutionTierForBranch(operation.value, branchName)
  }

  function nodeResolutionDetail(branchName: string): StackResolutionDetail | null {
    return operation.value === null ? null : resolutionDetailForBranch(operation.value, branchName)
  }

  function nodeJoin(branchName: string): StackNavigationJoin | null {
    if (visibleReconciliationError.value !== null) return null
    return state.value.joinNavigation[branchName]?.join ?? null
  }

  function operationLabel(candidate: StackOperation): string {
    if (candidate.kind !== 'restack') {
      const label = candidate.steps.some((step) => step.state === 'uncertain')
        ? STACK_STEP_LABELS.uncertain : STACK_ACTIVITY_STATE_LABELS[candidate.state.kind]
      return `${STACK_ACTIVITY_LABELS[candidate.kind]} · ${label}`
    }
    if (candidate.state.kind === 'paused') {
      const branchName = candidate.state.pauses[0]?.branchName ?? ''
      return branchName === '' ? STACK_OPERATION_STATE_LABELS.paused : STACK_COPY.operationPaused(branchName)
    }
    const skipped = skippedStackBranches(candidate, state.value.stacks.find((entry) => entry.id === candidate.stackId) ?? null)
    if (candidate.state.kind === 'completed' && skipped.roots.length > 0) {
      return STACK_COPY.completedWithSkipped(skipped.roots.join(', '), skipped.branches.size - skipped.roots.length)
    }
    return STACK_OPERATION_STATE_LABELS[candidate.state.kind]
  }

  return {
    modeOptions, chooseMode, stackTitle, beginRename, saveStackName, stackFork, stackHealth,
    branchParent, pullRequestStatus, pullRequestDetail, timelineLabel, toggleOperation,
    relativeTimestamp, dateTime, openImport, walkBranch, shapeLabel, provenanceLabel,
    nodeVerdict, nodeMergeBaseCollapse, pausedAnchorDecline, pausedAnchorExplanation,
    pausedAnchorReparentLabel, pausedAnchorNextStep, nodeResolutionTier, nodeResolutionDetail,
    nodeJoin, operationLabel,
  }
}
