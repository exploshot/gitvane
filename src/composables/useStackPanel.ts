import { reportComponentFailure, schedulerFailureMessage } from '@/composables/componentFailureRouting';
import { useStackPanelPresentation } from '@/composables/useStackPanelPresentation';
import { useStackPanelOperations } from '@/composables/useStackPanelOperations';
import { computed, nextTick, ref, watch } from 'vue';
import { isRecord } from '@/composables/validation';
import { computeStackLaneLayout } from '@/composables/stackLaneLayout';
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask';
import { useBackgroundTasksStore } from '@/stores/backgroundTasks';
import { retryAlways } from '@/stores/backgroundTasks';
import { STACK_VIEW_COPY, STACK_ROW_COPY, STACK_STEP_LABELS, STACK_ACTION_LABELS, STACK_OUTCOME_COLORS, STACK_VERDICT_COLORS } from '@/constants/stackView';
import { STACK_OUTCOME_LABELS } from '@/constants/stackView';
import { isStackScopeExclusion, computeStackNextSteps, orderStackTreeNodes, stackNodeDepth, skippedStackBranches } from '@/composables/useStackPlan';
import { STACK_ABORTABLE_OPERATION_STATES, STACK_COPY, STACK_JOIN_GATE_LABELS, STACK_JOIN_GATE_TONES, STACK_OPERATION_STATE_TONES, STACK_OPERATION_HISTORY_LIMIT, STACK_RESTORE_POINT_CHECKOUT_STALE, STACK_RESTORE_POINT_REFUSAL_COPY, STACK_UNDOABLE_OPERATION_STATES } from '@/constants/stacks';
import { useRepositoryStore } from '@/stores/repository';
import { useProvidersStore } from '@/stores/providers';
import { openChangeRequestInBrowser } from '@/api/remoteBranchReview';
import { isStaleCheckoutRefusal, useStacksStore } from '@/stores/stacks';
import type { IpcError, StackProviderProjection, StackBranchSummary, StackNodeOutcome, StackOperation } from '@/types/generated/bindings';
import { isRepositoryScopeUnavailableCode } from '@/constants/repositoryUnavailable'


type StackPanelEmit = {
  (event: 'openHistory', oid: string): void
  (event: 'openDiff', oldOid: string, newOid: string): void
}
export function operationBranchNames(entry: StackOperation): string[] {
  return [...new Set(entry.steps.filter((step) => step.action.kind === 'refUpdate').map((step) => step.branchName))]
}


export function useStackPanel(props: Readonly<{ repoPath: string | null }>, emit: StackPanelEmit) {

  const stacks = useStacksStore()
  const backgroundTasks = useBackgroundTasksStore()
  const repository = useRepositoryStore()
  const providers = useProvidersStore()
  const state = computed(() => stacks.stateFor(props.repoPath))
  const repositoryReady = computed(() => props.repoPath !== null && repository.repoPath === props.repoPath && repository.loadState === 'ready'
    && state.value.repositoryUnavailableError === null)
  const loadFailed = computed(() => state.value.loadState === 'error' || state.value.repositoryUnavailableError !== null
    || repository.repoPath === props.repoPath && repository.loadState === 'error')
  const pathUnavailable = computed(() => {
    if (props.repoPath === null) return true
    const repositoryError = repository.repoPath === props.repoPath ? repository.error : null
    return repositoryError !== null && isRepositoryScopeUnavailableCode(repositoryError.code)
      || state.value.loadError !== null && isRepositoryScopeUnavailableCode(state.value.loadError.code)
      || state.value.repositoryUnavailableError !== null
        && isRepositoryScopeUnavailableCode(state.value.repositoryUnavailableError.code)
  })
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
    failure: () => schedulerFailureMessage(state.value.loadError),
    failureCode: () => state.value.loadError?.code ?? null,
    retry: () => retryAlways(() => { void retryStackLoad() }) })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.adoptionBusy,
    repoPath: () => props.repoPath, subject: () => STACK_COPY.discoveryAdopt,
    failure: () => schedulerFailureMessage(state.value.adoptionError) })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.branchSummaryState === 'loading',
    repoPath: () => props.repoPath, subject: () => STACK_ROW_COPY.branchDetailsLoading,
    identityKey: () => stack.value?.id ?? null, failure: () => schedulerFailureMessage(state.value.branchSummaryError) })
  useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.restorePointLoadState === 'loading',
    repoPath: () => props.repoPath, subject: () => STACK_COPY.restorePointsLoading,
    failure: () => state.value.restorePointError?.message ?? null,
    failureCode: () => state.value.restorePointError?.code ?? null })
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
    failure: () => stack.value === null ? null : schedulerFailureMessage(state.value.reconciliationErrors[stack.value.id]) })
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
      reportComponentFailure(backgroundTasks, { repoPath: props.repoPath, subject: STACK_ROW_COPY.checkout, identityKey: branchName }, STACK_ROW_COPY.checkoutFailed)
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
      reportComponentFailure(backgroundTasks, { repoPath: props.repoPath, subject: STACK_ROW_COPY.openHistory, identityKey: branchName }, STACK_ROW_COPY.historyUnavailable)
      return
    }
    emit('openHistory', tip)
  }

  function openDiff(branchName: string): void {
    const row = rowSummary(branchName)
    if (row === null || row.tipOid === null || row.baseOid === null) {
      reportComponentFailure(backgroundTasks, { repoPath: props.repoPath, subject: STACK_ROW_COPY.openDiff, identityKey: branchName }, STACK_ROW_COPY.diffUnavailable)
      return
    }
    emit('openDiff', row.baseOid, row.tipOid)
  }

  async function openPullRequest(branchName: string): Promise<void> {
    const binding = stack.value?.nodes.find((node) => node.branchName === branchName)?.providerBinding
    if (binding === null || binding === undefined) return
    const account = providers.accounts.find((candidate) => candidate.kind === binding.provider && candidate.providerAccountId === binding.accountId)
    if (account === undefined) {
      reportComponentFailure(backgroundTasks, { repoPath: props.repoPath, subject: STACK_ROW_COPY.openPullRequest, identityKey: branchName }, STACK_ROW_COPY.prOpenFailed)
      return
    }
    try {
      await openChangeRequestInBrowser(account.connectionId, binding.remoteRepositoryId, binding.changeRequestNumber)
    } catch {
      reportComponentFailure(backgroundTasks, { repoPath: props.repoPath, subject: STACK_ROW_COPY.openPullRequest, identityKey: branchName }, STACK_ROW_COPY.prOpenFailed)
    }
  }

  async function copyBranchName(branchName: string): Promise<void> {
    try {
      await navigator.clipboard.writeText(branchName)
    } catch {
      reportComponentFailure(backgroundTasks, { repoPath: props.repoPath, subject: STACK_ROW_COPY.copyName, identityKey: branchName }, STACK_ROW_COPY.copyFailed)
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
    failure: () => schedulerFailureMessage(state.value.createError) })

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
      reportComponentFailure(backgroundTasks, { repoPath: props.repoPath, subject: STACK_VIEW_COPY.createStackProgress, identityKey: 'name' }, STACK_VIEW_COPY.createStackNameRequired)
      return
    }
    if (!createStackBranches.value.includes(createStackTrunk.value) ||
      !createStackInitialBranches.value.includes(createStackBranch.value)) {
      reportComponentFailure(backgroundTasks, { repoPath: props.repoPath, subject: STACK_VIEW_COPY.createStackProgress, identityKey: 'branch' }, STACK_VIEW_COPY.createStackBranchRequired)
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

  async function retryStackLoad(): Promise<void> {
    if (props.repoPath === null) return
    if (repository.loadState === 'error') await repository.loadRepository(props.repoPath)
    await stacks.reload(props.repoPath)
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

  const { modeOptions, chooseMode, stackTitle, beginRename, saveStackName, stackFork, stackHealth,
    branchParent, pullRequestStatus, pullRequestDetail, timelineLabel, toggleOperation,
    relativeTimestamp, dateTime, openImport, walkBranch, shapeLabel, provenanceLabel,
    nodeVerdict, nodeMergeBaseCollapse, pausedAnchorDecline, pausedAnchorExplanation,
    pausedAnchorReparentLabel, pausedAnchorNextStep, nodeResolutionTier, nodeResolutionDetail,
    nodeJoin, operationLabel } = useStackPanelPresentation({
    props, stacks, repository, state, stack, branchTips, rowSummary, operationBranchNames, expandedOperations,
    selectedBranch, presentationMode, titleDraft, titleRequired, renameAttempted, editingTitle,
    importReview, orderedNodes, walkPosition, operation, selectedPause, visibleReconciliationError,
    skippedRows,
  })
  const { selectRecovery, canRecoverSubmission, recoverSubmission, prepareTimelineUndo, selectStack,
    buildPreview, applyRestack, previewSubmission, confirmSubmission, cancelSubmissionPreview,
    continueNode, skipNode, abortOperation, reparentPausedBranch, undoRestack, restorePoint,
    refreshStaleCheckout, refreshRestorePointCheckout } = useStackPanelOperations({
    props, stacks, state, stack, operation, mutationBusy, canUndo, importReview, previewDismissed,
    confirmingUndo, confirmingCheckoutRefresh, confirmingRestorePointId,
    confirmingRestorePointRefreshId, continueUpstreamMergeScan,
  })

  return {
    stacks,
    state,
    repositoryReady,
    loadFailed,
    pathUnavailable,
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
  }
}
