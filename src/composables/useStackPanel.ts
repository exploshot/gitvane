import { computed, nextTick, ref, watch } from 'vue'
import { isRecord } from '@/composables/validation'
import { isSchedulerSaturated } from '@/utils/ipcError'
import { computeStackLaneLayout } from '@/composables/stackLaneLayout'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { STACK_VIEW_COPY, STACK_ROW_COPY, STACK_STEP_LABELS, STACK_ACTION_LABELS, STACK_OUTCOME_COLORS, STACK_VERDICT_COLORS, STACK_ACTIVITY_LABELS, STACK_ACTIVITY_STATE_LABELS } from '@/constants/stackView'
import { MILLISECONDS_PER_SECOND } from '@/constants/repositoryView'
import { STACK_OUTCOME_LABELS } from '@/constants/stackView'
import { relativeShort } from '@/composables/useRelativeTime'
import { isStackScopeExclusion, computeStackNextSteps, declinedAnchorVerdict, mergeBaseCollapseForBranch, mergeBaseCollapseForOperation, orderStackTreeNodes, stackNodeDepth, resolutionDetailForBranch, resolutionTierForBranch, skippedStackBranches } from '@/composables/useStackPlan'
import {
  FOREIGN_STACK_TOOL_LABELS,
  STACK_ABORTABLE_OPERATION_STATES,
  STACK_ANCHOR_VERDICT_EXPLAINERS,
  STACK_COPY,
  STACK_JOIN_GATE_LABELS,
  STACK_JOIN_GATE_TONES,
  STACK_OPERATION_STATE_LABELS,
  STACK_OPERATION_STATE_TONES,
  STACK_OPERATION_HISTORY_LIMIT,
  STACK_RESTORE_POINT_CHECKOUT_STALE,
  STACK_RESTORE_POINT_REFUSAL_COPY,
  STACK_SHORT_OID_LENGTH,
  STACK_UNDOABLE_OPERATION_STATES,
} from '@/constants/stacks'
import { useRepositoryStore } from '@/stores/repository'
import { useProvidersStore } from '@/stores/providers'
import { openChangeRequestInBrowser } from '@/api/remoteBranchReview'
import { isStaleCheckoutRefusal, upstreamMergeReparentOffered, useStacksStore } from '@/stores/stacks'
import type { IpcError, StackProviderProjection, Stack, StackBranchSummary, StackMergeBaseCollapse, StackNavigationJoin, StackNodePreviewVerdict, StackNodeOutcome, StackOperation, StackResolutionDetail, StackResolutionTier } from '@/types/generated/bindings'

type StackPanelEmit = {
  (event: 'openHistory', oid: string): void
  (event: 'openDiff', oldOid: string, newOid: string): void
}
export function operationBranchNames(entry: StackOperation): string[] {
  return [...new Set(entry.steps.filter((step) => step.action.kind === 'refUpdate').map((step) => step.branchName))]
}


export function useStackPanel(props: Readonly<{ repoPath: string | null }>, emit: StackPanelEmit) {

  const stacks = useStacksStore()
  const repository = useRepositoryStore()
  const providers = useProvidersStore()
  const state = computed(() => stacks.stateFor(props.repoPath))
  const repositoryReady = computed(() => props.repoPath !== null && repository.repoPath === props.repoPath && repository.loadState === 'ready'
    && state.value.repositoryUnavailableError === null)
  const stack = computed(() => repositoryReady.value ? stacks.selectedStack(props.repoPath) : null)
  const visibleStacks = computed(() => repositoryReady.value && state.value.loadState === 'ready'
    ? state.value.stacks.filter((candidate) => candidate.nodes.length > 0) : [])
  const visibleReconciliationError = ref<IpcError | null>(null)
  watch(() => [props.repoPath, stack.value?.id ?? null,
    stack.value === null ? null : state.value.reconciliationErrors[stack.value.id] ?? null,
    stack.value !== null && state.value.reconciliationPending[stack.value.id] === true] as const,
  ([repoPath, stackId, error, pending], previous) => {
    if (repoPath !== previous?.[0] || stackId !== previous?.[1]) visibleReconciliationError.value = null
    if (error !== null) visibleReconciliationError.value = error
    else if (!pending) visibleReconciliationError.value = null
  }, { immediate: true, flush: 'sync' })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.loadState === 'loading',
    repoPath: () => props.repoPath, subject: () => STACK_COPY.loading,
    failure: () => isSchedulerSaturated(state.value.loadError) ? null : state.value.loadError?.message ?? null })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.adoptionBusy,
    repoPath: () => props.repoPath, subject: () => STACK_COPY.discoveryAdopt,
    failure: () => isSchedulerSaturated(state.value.adoptionError) ? null : state.value.adoptionError?.message ?? null })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.branchSummaryState === 'loading',
    repoPath: () => props.repoPath, subject: () => STACK_ROW_COPY.branchDetailsLoading,
    identityKey: () => stack.value?.id ?? null, failure: () => isSchedulerSaturated(state.value.branchSummaryError) ? null : state.value.branchSummaryError?.message ?? null })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.restorePointLoadState === 'loading',
    repoPath: () => props.repoPath, subject: () => STACK_COPY.restorePointsLoading })
  const branchSummaries = computed(() => new Map(state.value.branchSummaries.map((row) => [row.branchName, row])))
  const expandedCommits = ref<string[]>([])
  const summaryCounts = computed(() => {
    const outcomes = stack.value === null ? [] : state.value.reconciliationByStack[stack.value.id] ?? []
    return {
      complete: stack.value !== null && outcomes.length === stack.value.nodes.length,
      inSync: outcomes.filter((row) => row.outcome.kind === 'inSync').length,
      restack: outcomes.filter((row) => row.outcome.kind === 'parentMoved' || row.outcome.kind === 'parentMovedAndTipMovedExternally').length,
      drifted: outcomes.filter((row) => row.outcome.kind === 'tipMovedExternally' || row.outcome.kind === 'parentMovedAndTipMovedExternally').length,
    }
  })
  useBackgroundStatusTask({ kind: 'component-progress',
    active: () => state.value.loadState === 'ready' && stack.value !== null
      && state.value.reconciliationPending[stack.value.id] === true,
    repoPath: () => props.repoPath, subject: () => STACK_ROW_COPY.checkingStates,
    identityKey: () => stack.value?.id ?? null,
    failure: () => stack.value === null || isSchedulerSaturated(state.value.reconciliationErrors[stack.value.id]) ? null : state.value.reconciliationErrors[stack.value.id]?.message ?? null })
  watch([() => props.repoPath, () => stack.value?.id, () => props.repoPath === null ? null : stacks.revisions[props.repoPath],
    () => state.value.repositoryLoadGeneration], ([repoPath]) => {
    expandedCommits.value = []
    if (repoPath !== null && state.value.loadState === 'ready' && stack.value !== null) {
      void stacks.readBranchSummaries(repoPath, stack.value)
    }
  }, { immediate: true })

  function rowSummary(branchName: string): StackBranchSummary | null {
    return branchSummaries.value.get(branchName) ?? null
  }

  function rowOutcome(branchName: string): StackNodeOutcome['kind'] | null {
    return stack.value === null ? null : state.value.reconciliationByStack[stack.value.id]?.find((entry) => entry.branchName === branchName)?.outcome.kind ?? null
  }

  function toggleCommits(branchName: string): void {
    expandedCommits.value = expandedCommits.value.includes(branchName)
      ? expandedCommits.value.filter((name) => name !== branchName)
      : [...expandedCommits.value, branchName]
  }

  async function checkoutStackBranch(branchName: string): Promise<void> {
    if (mutationBusy.value) return
    if (!await repository.checkoutBranch(branchName)) {
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: props.repoPath,
        subject: STACK_ROW_COPY.checkout, identityKey: branchName }, STACK_ROW_COPY.checkoutFailed, null)
      return
    }
    if (props.repoPath !== null && stack.value !== null) await stacks.readBranchSummaries(props.repoPath, stack.value)
  }

  async function adoptTip(branchName: string): Promise<void> {
    if (props.repoPath === null || stack.value === null || mutationBusy.value) return
    await stacks.adoptBranchTip(props.repoPath, stack.value, branchName)
  }

  async function adoptCandidate(candidateId: string, intoStackId: string | null): Promise<void> {
    if (props.repoPath === null) return
    await stacks.adoptCandidate(props.repoPath, candidateId, intoStackId)
  }

  async function resolveRowConflict(branchName: string): Promise<void> {
    if (props.repoPath === null || !pauses.value.some((pause) => pause.branchName === branchName)) return
    selectedBranch.value = branchName
    stacks.selectPause(props.repoPath, branchName)
    await nextTick()
    if (selectedPause.value?.branchName === branchName) resolverOpen.value = true
  }

  function openHistory(branchName: string): void {
    const tip = rowSummary(branchName)?.tipOid
    if (tip === null || tip === undefined) {
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: props.repoPath,
        subject: STACK_ROW_COPY.openHistory, identityKey: branchName }, STACK_ROW_COPY.historyUnavailable, null)
      return
    }
    emit('openHistory', tip)
  }

  function openDiff(branchName: string): void {
    const row = rowSummary(branchName)
    if (row === null || row.tipOid === null || row.baseOid === null) {
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: props.repoPath,
        subject: STACK_ROW_COPY.openDiff, identityKey: branchName }, STACK_ROW_COPY.diffUnavailable, null)
      return
    }
    emit('openDiff', row.baseOid, row.tipOid)
  }

  async function openPullRequest(branchName: string): Promise<void> {
    const binding = stack.value?.nodes.find((node) => node.branchName === branchName)?.providerBinding
    if (binding === null || binding === undefined) return
    const account = providers.accounts.find((candidate) => candidate.kind === binding.provider && candidate.providerAccountId === binding.accountId)
    if (account === undefined) {
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: props.repoPath,
        subject: STACK_ROW_COPY.openPullRequest, identityKey: branchName }, STACK_ROW_COPY.prOpenFailed, null)
      return
    }
    try {
      await openChangeRequestInBrowser(account.connectionId, binding.remoteRepositoryId, binding.changeRequestNumber)
    } catch {
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: props.repoPath,
        subject: STACK_ROW_COPY.openPullRequest, identityKey: branchName }, STACK_ROW_COPY.prOpenFailed, null)
    }
  }

  async function copyBranchName(branchName: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(branchName)
    } catch {
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: props.repoPath,
        subject: STACK_ROW_COPY.copyName, identityKey: branchName }, STACK_ROW_COPY.copyFailed, null)
    }
  }
  const nativeChildByBranch = ref<StackProviderProjection['nativeChildByBranch']>({})
  watch([() => props.repoPath, stack, () => state.value.repositoryLoadGeneration], async ([repoPath, candidate], _, onCleanup) => {
    let current = true
    onCleanup(() => { current = false })
    nativeChildByBranch.value = {}
    if (repoPath === null || candidate === null || state.value.loadState !== 'ready') return
    const repositoryLoadGeneration = stacks.stateFor(repoPath).repositoryLoadGeneration
    try {
      const result = await stacks.getStackProviderProjection(repoPath, candidate)
      if (!current || stacks.stateFor(repoPath).repositoryLoadGeneration !== repositoryLoadGeneration) return
      if (result.status === 'error') throw result.error
      if (result.data.stackId !== candidate.id || !isRecord(result.data.nativeChildByBranch) ||
        !Object.values(result.data.nativeChildByBranch).every((child) => typeof child === 'string')) {
        stacks.recordRepositoryFailure(repoPath,
          { code: 'validation', message: STACK_COPY.ipcFailed }, repositoryLoadGeneration)
        return
      }
      nativeChildByBranch.value = result.data.nativeChildByBranch
    } catch (reason: unknown) {
      if (current && stacks.stateFor(repoPath).repositoryLoadGeneration === repositoryLoadGeneration) {
        stacks.recordRepositoryFailure(repoPath, reason, repositoryLoadGeneration)
      }
    }
  }, { immediate: true, deep: true })
  const showRecoveries = ref(false)
  const expandedOperations = ref<Set<string>>(new Set())
  const confirmingUndo = ref(false)
  const confirmingCheckoutRefresh = ref(false)
  const confirmingRestorePointId = ref<string | null>(null)
  const confirmingRestorePointRefreshId = ref<string | null>(null)

  const selectedBranch = ref<string | null>(null)
  const presentationMode = ref<'native' | 'tree' | 'overview'>('tree')
  const editingTitle = ref(false)
  const titleDraft = ref('')
  const titleRequired = ref(false)
  const renameAttempted = ref(false)
  const importReview = ref(false)
  watch(() => state.value.discoveryState, (discoveryState) => {
    if (discoveryState === 'available') return
    importReview.value = false
    showRecoveries.value = false
  })
  const createStackOpen = ref(false)
  const createStackName = ref('')
  const createStackTrunk = ref('')
  const createStackBranch = ref('')
  const createStackBranches = computed(() => repositoryReady.value && repository.branchesLoaded && repository.branchLoadError === null
    ? repository.localBranches.map((branch) => branch.name) : [])
  const createStackInitialBranches = computed(() => createStackBranches.value.filter((branch) =>
    branch !== createStackTrunk.value && !state.value.stacks.some((candidate) => candidate.nodes.some((node) => node.branchName === branch))))
  watch(createStackTrunk, () => {
    if (!createStackInitialBranches.value.includes(createStackBranch.value)) {
      createStackBranch.value = createStackInitialBranches.value[0] ?? ''
    }
  })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.createBusy,
    repoPath: () => props.repoPath, subject: () => STACK_VIEW_COPY.createStackProgress,
    failure: () => isSchedulerSaturated(state.value.createError) ? null : state.value.createError?.message ?? null })

  function openCreateStack(): void {
    createStackOpen.value = true
    createStackName.value = ''
    createStackTrunk.value = stack.value?.trunkBranch ?? createStackBranches.value[0] ?? ''
    createStackBranch.value = createStackInitialBranches.value[0] ?? ''
  }

  async function submitCreateStack(): Promise<void> {
    if (props.repoPath === null || !repositoryReady.value) return
    const name = createStackName.value.trim()
    if (name.length === 0) {
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: props.repoPath,
        subject: STACK_VIEW_COPY.createStackProgress, identityKey: 'name' }, STACK_VIEW_COPY.createStackNameRequired, null)
      return
    }
    if (!createStackBranches.value.includes(createStackTrunk.value) ||
      !createStackInitialBranches.value.includes(createStackBranch.value)) {
      useBackgroundTasksStore().recordFailure({ kind: 'component-progress', repoPath: props.repoPath,
        subject: STACK_VIEW_COPY.createStackProgress, identityKey: 'branch' }, STACK_VIEW_COPY.createStackBranchRequired, null)
      return
    }
    if (await stacks.createStack(props.repoPath, name, createStackTrunk.value, createStackBranch.value)) {
      createStackOpen.value = false
    }
  }
  const previewDismissed = ref(false)
  const resolverOpen = ref(false)
  const showRestackPreview = computed(() => state.value.preview !== null && !previewDismissed.value && state.value.submissionPreview === null && state.value.submissionPreviewState !== 'loading')
  const previewBusy = computed(() => state.value.previewState === 'loading' || state.value.submissionPreviewState === 'loading')
  const selectedNode = computed(() => stack.value?.nodes.find((node) => node.branchName === selectedBranch.value) ?? null)
  const selectedEdges = computed(() => stack.value?.edges.filter((edge) => edge.childBranch === selectedBranch.value) ?? [])
  const selectedSubtreeSize = computed(() => stack.value === null ? null : computeStackLaneLayout(stack.value).rows.find((row) => row.branchName === selectedBranch.value)?.descendantCount ?? null)
  const selectedJoin = computed(() => selectedBranch.value === null ? null : nodeJoin(selectedBranch.value))
  const selectedGate = computed(() => selectedJoin.value === null ? null : selectedJoin.value.gateOpen ? 'open' : 'blocked')
  const selectedChildren = computed(() => stack.value?.edges.filter((edge) => edge.primary && edge.parentBranch === selectedBranch.value).map((edge) => edge.childBranch) ?? [])
  const walkPosition = computed(() => orderedNodes.value.findIndex((node) => node.branchName === selectedBranch.value))
  const restorePoints = computed(() => [...state.value.restorePoints].sort((a, b) => {
    if (a.writtenAtUnixMs === null) return b.writtenAtUnixMs === null ? 0 : 1
    if (b.writtenAtUnixMs === null) return -1
    return b.writtenAtUnixMs - a.writtenAtUnixMs
  }))
  const timeline = computed(() => Object.values(state.value.operationsByStack).flat()
    .sort((a, b) => b.updatedAtUnixMs - a.updatedAtUnixMs)
    .slice(0, STACK_OPERATION_HISTORY_LIMIT))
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
    if (titleRequired.value) return
    renameAttempted.value = true
    if (await stacks.renameStack(props.repoPath, stack.value, displayName)) editingTitle.value = false
  }

  function stackFork(candidate: Stack): string {
    const root = candidate.edges.find((edge) => edge.primary && edge.parentBranch === candidate.trunkBranch)
    return root?.forkOid.slice(0, STACK_SHORT_OID_LENGTH) ?? ''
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
    return edge === undefined ? null : { name: edge.parentBranch, fork: edge.forkOid.slice(0, STACK_SHORT_OID_LENGTH) }
  }

  function pullRequestStatus(branchName: string): { label: string; tone: 'passed' | 'neutral' | 'draft'; unavailable: boolean } {
    const binding = stack.value?.nodes.find((node) => node.branchName === branchName)?.providerBinding
    if (binding === null || binding === undefined) return { label: STACK_VIEW_COPY.noPullRequest, tone: 'draft', unavailable: false }
    const row = state.value.branchSummaryState === 'ready' ? rowSummary(branchName) : null
    const summary = row !== null && row.unavailable === null ? row.pullRequest : null
    if (summary === null || summary === undefined || summary.stale) return { label: '', tone: 'neutral', unavailable: true }
    const ciPassed = summary.ciStatus === 'passed'
    return {
      label: STACK_VIEW_COPY.pullRequestChip(binding.changeRequestNumber, summary.state, ciPassed ? STACK_VIEW_COPY.ciShort : null),
      tone: summary.state === 'open' && ciPassed ? 'passed' : 'neutral', unavailable: false,
    }
  }

  function pullRequestDetail(branchName: string): { label: string; tone: 'passed' | 'neutral' | 'draft' } {
    const binding = stack.value?.nodes.find((node) => node.branchName === branchName)?.providerBinding
    if (binding === null || binding === undefined) return { label: STACK_VIEW_COPY.noPullRequest, tone: 'draft' }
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
    else next.add(entryId)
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

  const canonicalStepOrder = computed(() => stack.value === null ? []
    : state.value.reconciliationByStack[stack.value.id]?.map((entry) => entry.branchName) ?? [])

  function nodeOutcome(branchName: string): StackNodeOutcome['kind'] | null {
    if (showRestackPreview.value && nodeVerdict(branchName) !== null) return null
    if (pauses.value.some((pause) => pause.branchName === branchName && pause.reason === 'conflict')) return 'conflicted'
    const merged = state.value.upstreamMergeBanner
    if (merged !== null && merged.stackId === stack.value?.id && merged.edge.childBranch === branchName && merged.detection.kind === 'merged') return 'parentMerged'
    const reconciled = stack.value === null ? null : state.value.reconciliationByStack[stack.value.id]?.find((entry) => entry.branchName === branchName)?.outcome.kind
    return reconciled ?? (nodeJoin(branchName)?.gateOpen === false ? 'joinBlocked' : null)
  }

  const nodeColors = computed(() => Object.fromEntries(orderedNodes.value.flatMap<[string, string]>((node) => {
    const outcome = nodeOutcome(node.branchName)
    if (outcome !== null) return [[node.branchName, STACK_OUTCOME_COLORS[outcome]]]
    const verdict = showRestackPreview.value ? nodeVerdict(node.branchName) : null
    return verdict === null ? [] : [[node.branchName, STACK_VERDICT_COLORS[verdict]]]
  })))

  const branchTips = computed<ReadonlyMap<string, string>>(() =>
    new Map(repository.localBranches.map((branch) => [branch.name, branch.targetSha])))
  const trunkAvailable = computed(() => stack.value !== null && repository.repoPath === props.repoPath
    && repository.loadState === 'ready' && repository.branchesLoaded && repository.branchLoadError === null
    && branchTips.value.has(stack.value.trunkBranch))
  watch([trunkAvailable, stack, () => state.value.loadState], ([available, candidate, loadState]) => {
    if (props.repoPath === null || candidate === null || candidate.nodes.length > 0 || available || loadState !== 'ready') return
    useBackgroundTasksStore().warn({ kind: 'component-progress', repoPath: props.repoPath,
      subject: STACK_VIEW_COPY.stackOverview, identityKey: candidate.id }, STACK_VIEW_COPY.trunkUnavailable)
  })

  watch(branchTips, () => {
    if (props.repoPath !== null && stack.value !== null) void stacks.readBranchSummaries(props.repoPath, stack.value)
  })

  async function continueUpstreamMergeScan(): Promise<void> {
    if (props.repoPath !== null) await stacks.checkUpstreamMerges(props.repoPath, branchTips.value)
  }

  watch(() => props.repoPath, async (repoPath, _, onCleanup) => {
    let current = true
    onCleanup(() => { current = false })
    importReview.value = false
    createStackOpen.value = false
    if (repoPath === null) {
      showRecoveries.value = false
      return
    }
    const repositoryBranchTips = new Map(branchTips.value)
    await stacks.reload(repoPath)
    if (!current) return
    if (state.value.discoveryState !== 'available') return
    await stacks.loadRecoveries(repoPath)
    if (!current) return
    await stacks.loadRestorePoints(repoPath)
    if (!current) return
    await stacks.detectImportable(repoPath)
    if (!current) return
    await stacks.checkUpstreamMerges(repoPath, repositoryBranchTips)
  }, { immediate: true })

  watch([stack, branchTips], async () => {
    if (props.repoPath === null || stack.value === null || state.value.discoveryState !== 'available') return
    await stacks.loadJoinNavigation(props.repoPath, stack.value)
  }, { immediate: true, deep: true })

  watch([stack, () => state.value.operation?.updatedAtUnixMs], async () => {
    if (props.repoPath !== null && stack.value !== null && state.value.discoveryState === 'available'
      && !stacks.reloading[props.repoPath]) await stacks.reconcile(props.repoPath, stack.value)
  }, { immediate: true, deep: true })

  const orderedNodes = computed(() => stack.value === null ? [] : orderStackTreeNodes(stack.value))
  watch(() => stack.value?.id, () => {
    selectedBranch.value = orderedNodes.value[0]?.branchName ?? null
    editingTitle.value = false
    titleRequired.value = false
    renameAttempted.value = false
    previewDismissed.value = false
    resolverOpen.value = false
    createStackOpen.value = false
  }, { immediate: true, flush: 'post' })
  watch(() => state.value.preview, () => { previewDismissed.value = false })

  const nextSteps = computed(() => stack.value === null || state.value.preview === null
    ? { pushBranches: [], retargetBranches: [] }
    : computeStackNextSteps(stack.value, state.value.preview))

  const operation = computed(() => state.value.operation)
  const pauses = computed(() => stacks.pausesFor(operation.value))
  const selectedPause = computed(() => state.value.selectedPauseBranch === null
    ? pauses.value[0] ?? null
    : pauses.value.find((pause) => pause.branchName === state.value.selectedPauseBranch) ?? null)
  watch(() => selectedPause.value?.branchName, () => { resolverOpen.value = false })
  const pausedBranches = computed(() => new Set(pauses.value.map((pause) => pause.branchName)))
  const canAbort = computed(() => operation.value?.kind === 'restack' && STACK_ABORTABLE_OPERATION_STATES.includes(operation.value.state.kind))
  const canCleanUp = computed(() => {
    const active = operation.value
    return active?.kind === 'restack' && active.state.kind === 'aborted'
      && state.value.recoverableOperations.some((entry) => entry.id === active.id)
  })
  const restoredOperationId = computed(() => state.value.restore?.operationId ?? null)
  const skipped = computed(() => operation.value === null
    ? { roots: [], branches: new Set<string>() }
    : skippedStackBranches(operation.value, state.value.stacks.find((entry) => entry.id === operation.value?.stackId) ?? null))
  const skippedRows = computed(() => operation.value?.stackId === stack.value?.id
    && restoredOperationId.value !== operation.value?.id && operation.value?.state.kind !== 'aborted'
    ? skipped.value.branches : new Set<string>())
  const canUndo = computed(() => operation.value?.kind === 'restack'
    && STACK_UNDOABLE_OPERATION_STATES.includes(operation.value.state.kind)
    && restoredOperationId.value !== operation.value.id)
  const mutationBusy = computed(() => state.value.adoptionBusy || state.value.applyBusy || state.value.operationBusy || state.value.restoreBusy || state.value.checkoutRefreshBusy || state.value.submissionBusy || state.value.renameBusy || state.value.branchActionBusy !== null)
  const staleCheckoutRefused = computed(() => isStaleCheckoutRefusal(state.value.restoreError))
  watch(() => operation.value?.id ?? null, () => {
    confirmingUndo.value = false
    confirmingCheckoutRefresh.value = false
  })
  const recoveries = computed(() => [
    { heading: STACK_COPY.recoveryIncompleteHeading, operations: state.value.incompleteOperations },
    { heading: STACK_COPY.recoveryRecoverableHeading, operations: state.value.recoverableOperations },
  ].filter((group) => group.operations.length > 0))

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
    stacks.cancelSubmissionPreview(props.repoPath)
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
    stacks,
    state,
    repositoryReady,
    stack,
    visibleStacks,
    visibleReconciliationError,
    expandedCommits,
    summaryCounts,
    rowSummary,
    rowOutcome,
    toggleCommits,
    checkoutStackBranch,
    adoptTip,
    adoptCandidate,
    resolveRowConflict,
    openHistory,
    openDiff,
    openPullRequest,
    copyBranchName,
    nativeChildByBranch,
    showRecoveries,
    expandedOperations,
    confirmingUndo,
    confirmingCheckoutRefresh,
    confirmingRestorePointId,
    confirmingRestorePointRefreshId,
    selectedBranch,
    presentationMode,
    editingTitle,
    titleDraft,
    importReview,
    createStackOpen,
    createStackName,
    createStackTrunk,
    createStackBranch,
    createStackBranches,
    createStackInitialBranches,
    openCreateStack,
    submitCreateStack,
    previewDismissed,
    resolverOpen,
    showRestackPreview,
    previewBusy,
    selectedNode,
    selectedEdges,
    selectedSubtreeSize,
    selectedGate,
    selectedChildren,
    walkPosition,
    restorePoints,
    timeline,
    modeOptions,
    chooseMode,
    stackTitle,
    beginRename,
    saveStackName,
    stackFork,
    stackHealth,
    branchParent,
    pullRequestStatus,
    pullRequestDetail,
    operationBranchNames,
    timelineLabel,
    toggleOperation,
    relativeTimestamp,
    dateTime,
    openImport,
    walkBranch,
    shapeLabel,
    canonicalStepOrder,
    nodeOutcome,
    nodeColors,
    branchTips,
    trunkAvailable,
    continueUpstreamMergeScan,
    orderedNodes,
    nextSteps,
    operation,
    pauses,
    selectedPause,
    pausedBranches,
    canAbort,
    canCleanUp,
    restoredOperationId,
    skipped,
    skippedRows,
    canUndo,
    mutationBusy,
    staleCheckoutRefused,
    recoveries,
    provenanceLabel,
    nodeVerdict,
    nodeMergeBaseCollapse,
    pausedAnchorDecline,
    pausedAnchorExplanation,
    pausedAnchorReparentLabel,
    pausedAnchorNextStep,
    nodeResolutionTier,
    nodeResolutionDetail,
    nodeJoin,
    operationLabel,
    selectRecovery,
    canRecoverSubmission,
    recoverSubmission,
    prepareTimelineUndo,
    selectStack,
    buildPreview,
    applyRestack,
    previewSubmission,
    confirmSubmission,
    cancelSubmissionPreview,
    continueNode,
    skipNode,
    abortOperation,
    reparentPausedBranch,
    undoRestack,
    restorePoint,
    refreshStaleCheckout,
    refreshRestorePointCheckout,
    STACK_VIEW_COPY,
    STACK_ROW_COPY,
    STACK_STEP_LABELS,
    STACK_ACTION_LABELS,
    STACK_OUTCOME_LABELS,
    isStackScopeExclusion,
    stackNodeDepth,
    STACK_COPY,
    STACK_JOIN_GATE_LABELS,
    STACK_JOIN_GATE_TONES,
    STACK_OPERATION_STATE_TONES,
    STACK_RESTORE_POINT_CHECKOUT_STALE,
    STACK_RESTORE_POINT_REFUSAL_COPY,
    STACK_SHORT_OID_LENGTH,
  }
}
