<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import { isRecord } from '@/composables/validation'
import { toIpcError } from '@/utils/ipcError'
import GcButton from '@/components/atoms/GcButton.vue'
import { computeStackLaneLayout } from '@/composables/stackLaneLayout'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import { STACK_VIEW_COPY, STACK_ROW_COPY, STACK_BRANCH_UNAVAILABLE_COPY, STACK_VERDICT_EXPLAINERS, STACK_STEP_LABELS, STACK_ACTION_LABELS, STACK_OUTCOME_COLORS, STACK_VERDICT_COLORS, STACK_ACTIVITY_LABELS, STACK_ACTIVITY_STATE_LABELS } from '@/constants/stackView'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcStackImportOffer from '@/components/molecules/GcStackImportOffer.vue'
import GcStackNodeRow from '@/components/molecules/GcStackNodeRow.vue'
import GcStackConflictAgentHook from '@/components/molecules/GcStackConflictAgentHook.vue'
import GcStackRecoveryBanner from '@/components/molecules/GcStackRecoveryBanner.vue'
import GcStackRestackPreview from '@/components/molecules/GcStackRestackPreview.vue'
import GcStackSubmissionPreview from '@/components/molecules/GcStackSubmissionPreview.vue'
import GcStackUpstreamMergeBanner from '@/components/molecules/GcStackUpstreamMergeBanner.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import { UI_LOCALE } from '@/constants/locale'
import { isStackScopeExclusion, computeStackNextSteps, declinedAnchorVerdict, mergeBaseCollapseForBranch, mergeBaseCollapseForOperation, orderStackTreeNodes, stackRootLabel, stackNodeDepth, resolutionDetailForBranch, resolutionTierForBranch, skippedStackBranches, stackRestoreMovedRefCount } from '@/composables/useStackPlan'
import {
  FOREIGN_STACK_TOOL_LABELS,
  STACK_ABORTABLE_OPERATION_STATES,
  STACK_ANCHOR_VERDICT_EXPLAINERS,
  STACK_COPY,
  STACK_LIST_LABEL,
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
import { isStaleCheckoutRefusal, stackRefusalMessage, upstreamMergeReparentOffered, useStacksStore } from '@/stores/stacks'
import type { IpcError, StackProviderProjection, Stack, StackBranchSummary, StackMergeBaseCollapse, StackNavigationJoin, StackNodePreviewVerdict, StackNodeOutcome, StackOperation, StackResolutionDetail, StackResolutionTier } from '@/types/generated/bindings'

const props = defineProps<{ repoPath: string | null }>()
const emit = defineEmits<{ openHistory: [oid: string]; openDiff: [oldOid: string, newOid: string] }>()

const stacks = useStacksStore()
const repository = useRepositoryStore()
const providers = useProvidersStore()
const state = computed(() => stacks.stateFor(props.repoPath))
const stack = computed(() => stacks.selectedStack(props.repoPath))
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
  failure: () => state.value.loadError?.message ?? null })
useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.adoptionBusy,
  repoPath: () => props.repoPath, subject: () => STACK_COPY.discoveryAdopt,
  failure: () => state.value.adoptionError?.message ?? null })
useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.branchSummaryState === 'loading',
  repoPath: () => props.repoPath, subject: () => STACK_ROW_COPY.branchDetailsLoading,
  identityKey: () => stack.value?.id ?? null, failure: () => state.value.branchSummaryError?.message ?? null })
useBackgroundStatusTask({ kind: 'component-progress', active: () => state.value.restorePointLoadState === 'loading',
  repoPath: () => props.repoPath, subject: () => STACK_COPY.restorePointsLoading })
const branchSummaries = computed(() => new Map(state.value.branchSummaries.map((row) => [row.branchName, row])))
const expandedCommits = ref<string[]>([])
const rowErrors = ref<Record<string, string>>({})
const rowNotices = ref<Record<string, string>>({})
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
  failure: () => stack.value === null ? null : state.value.reconciliationErrors[stack.value.id]?.message ?? null })
const branchSummaryPartial = computed(() => state.value.branchSummaries.some((row) => row.unavailable !== null ||
  (stack.value?.nodes.find((node) => node.branchName === row.branchName)?.providerBinding != null && row.pullRequest === null)))
watch([() => props.repoPath, () => stack.value?.id, () => props.repoPath === null ? null : stacks.revisions[props.repoPath]], ([repoPath]) => {
  expandedCommits.value = []
  rowErrors.value = {}
  rowNotices.value = {}
  if (repoPath !== null && stack.value !== null) void stacks.readBranchSummaries(repoPath, stack.value)
}, { immediate: true })

function rowSummary(branchName: string): StackBranchSummary | null {
  return branchSummaries.value.get(branchName) ?? null
}

function rowOutcome(branchName: string): StackNodeOutcome['kind'] | null {
  return stack.value === null ? null : state.value.reconciliationByStack[stack.value.id]?.find((entry) => entry.branchName === branchName)?.outcome.kind ?? null
}

function stateExplanation(branchName: string): string | null {
  if (showRestackPreview.value) {
    const verdict = nodeVerdict(branchName)
    if (verdict !== null && nodeOutcome(branchName) === null) return STACK_VERDICT_EXPLAINERS[verdict]
  }
  const outcome = rowOutcome(branchName)
  if (outcome === null) return null
  if ((outcome === 'tipMovedExternally' || outcome === 'parentMovedAndTipMovedExternally') && rowSummary(branchName)?.canAdoptTip === false) {
    return STACK_ROW_COPY.tipRewritten
  }
  return STACK_ROW_COPY[outcome]
}

function toggleCommits(branchName: string): void {
  expandedCommits.value = expandedCommits.value.includes(branchName)
    ? expandedCommits.value.filter((name) => name !== branchName)
    : [...expandedCommits.value, branchName]
}

async function checkoutStackBranch(branchName: string): Promise<void> {
  if (mutationBusy.value) return
  delete rowErrors.value[branchName]
  if (!await repository.checkoutBranch(branchName)) {
    rowErrors.value[branchName] = STACK_ROW_COPY.checkoutFailed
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
  if (tip === null || tip === undefined) { rowErrors.value[branchName] = STACK_ROW_COPY.historyUnavailable; return }
  emit('openHistory', tip)
}

function openDiff(branchName: string): void {
  const row = rowSummary(branchName)
  if (row === null || row.tipOid === null || row.baseOid === null) {
    rowErrors.value[branchName] = STACK_ROW_COPY.diffUnavailable
    return
  }
  emit('openDiff', row.baseOid, row.tipOid)
}

async function openPullRequest(branchName: string): Promise<void> {
  const binding = stack.value?.nodes.find((node) => node.branchName === branchName)?.providerBinding
  if (binding === null || binding === undefined) return
  const account = providers.accounts.find((candidate) => candidate.kind === binding.provider && candidate.providerAccountId === binding.accountId)
  if (account === undefined) { rowErrors.value[branchName] = STACK_ROW_COPY.prOpenFailed; return }
  try {
    await openChangeRequestInBrowser(account.connectionId, binding.remoteRepositoryId, binding.changeRequestNumber)
  } catch {
    rowErrors.value[branchName] = STACK_ROW_COPY.prOpenFailed
  }
}

async function copyBranchName(branchName: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(branchName)
    delete rowErrors.value[branchName]
    rowNotices.value[branchName] = STACK_ROW_COPY.copied
  } catch {
    delete rowNotices.value[branchName]
    rowErrors.value[branchName] = STACK_ROW_COPY.copyFailed
  }
}
const nativeChildByBranch = ref<StackProviderProjection['nativeChildByBranch']>({})
const projectionError = ref<IpcError | null>(null)
watch([() => props.repoPath, stack], async ([repoPath, candidate], _, onCleanup) => {
  let current = true
  onCleanup(() => { current = false })
  nativeChildByBranch.value = {}
  projectionError.value = null
  if (repoPath === null || candidate === null) return
  try {
    const result = await stacks.getStackProviderProjection(repoPath, candidate)
    if (!current) return
    if (result.status === 'error') throw result.error
    if (result.data.stackId !== candidate.id || !isRecord(result.data.nativeChildByBranch) ||
      !Object.values(result.data.nativeChildByBranch).every((child) => typeof child === 'string')) {
      throw new Error(STACK_COPY.ipcFailed)
    }
    nativeChildByBranch.value = result.data.nativeChildByBranch
  } catch (reason: unknown) {
    if (current) projectionError.value = toIpcError(reason, STACK_COPY.ipcFailed)
  }
}, { immediate: true, deep: true })
const showRecoveries = ref(false)
const confirmingUndo = ref(false)
const confirmingCheckoutRefresh = ref(false)
const confirmingRestorePointId = ref<string | null>(null)
const confirmingRestorePointRefreshId = ref<string | null>(null)

const selectedBranch = ref<string | null>(null)
const importReview = ref(false)
watch(() => state.value.discoveryState, (discoveryState) => {
  if (discoveryState === 'available') return
  importReview.value = false
  showRecoveries.value = false
})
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
const modeLabel = computed(() => state.value.submissionPreview !== null ? STACK_VIEW_COPY.submission
  : showRestackPreview.value ? STACK_VIEW_COPY.restack
    : pauses.value.length > 0 ? STACK_VIEW_COPY.paused
      : state.value.upstreamMergeBanner?.stackId === stack.value?.id ? STACK_VIEW_COPY.merged : STACK_VIEW_COPY.overview)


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
  previewDismissed.value = false
  resolverOpen.value = false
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
const mutationBusy = computed(() => state.value.adoptionBusy || state.value.applyBusy || state.value.operationBusy || state.value.restoreBusy || state.value.checkoutRefreshBusy || state.value.submissionBusy || state.value.branchActionBusy !== null)
const restoredNotice = computed(() => {
  const restore = state.value.restore
  if (restore === null) return null
  const movedRefCount = stackRestoreMovedRefCount(restore)
  return movedRefCount === 0 ? STACK_COPY.undoRestoredNone : STACK_COPY.undoRestored(movedRefCount)
})
const staleCheckoutRefused = computed(() => isStaleCheckoutRefusal(state.value.restoreError))
const checkoutRefreshedNotice = computed(() => {
  const refresh = state.value.checkoutRefresh
  return refresh === null ? null : STACK_COPY.refreshCheckoutDone(refresh.refreshedCheckouts.length)
})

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

// see NGG-427: a declined synthetic anchor pauses on an upstream rewrite, so
// the pause must not be read as a tier-1 content conflict.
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

function errorMessage(error: IpcError | null): string | null {
  return error === null ? null : stackRefusalMessage(error)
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
</script>

<template>
  <section :aria-label="STACK_COPY.heading" class="sp-shell">
    <aside class="sp-rail">
      <h2>{{ STACK_COPY.heading }}</h2>
            <nav :aria-label="STACK_LIST_LABEL" data-ui="stacks.list" class="flex flex-col gap-gc-4">
              <button
                v-for="candidate in state.stacks" :key="candidate.id" type="button"
                :data-stack-id="candidate.id" :aria-pressed="candidate.id === stack?.id"
                class="flex flex-col items-start gap-gc-4 rounded-gc-6 border px-gc-10 py-gc-6 text-left text-gc-12_5"
                :class="candidate.id === stack?.id ? 'border-ac bg-acbg text-tx' : 'border-bd text-tx2'"
                @click="selectStack(candidate.id)"
              >
                <span class="truncate font-mono">
                  {{ stackRootLabel(candidate) }}
                  <span data-stack-trunk class="block text-gc-11_5 text-tx3">{{ STACK_COPY.trunkBranch(candidate.trunkBranch) }}</span>
                </span>
                <span class="shrink-0 text-tx3">{{ shapeLabel(candidate) }} · {{ STACK_COPY.nodeCount(candidate.nodes.length) }}</span>
                <GcStatusPill v-for="latest in (state.discoveryState === 'available' ? state.operationsByStack[candidate.id] ?? [] : []).slice(0, 1)" :key="latest.id" :tone="STACK_OPERATION_STATE_TONES[latest.state.kind]" :label="operationLabel(latest)" />
              </button>
            </nav>

      <GcStackRecoveryBanner v-if="state.discoveryState === 'available'" :repo-path="repoPath" @review="showRecoveries = true" />
            <div v-if="showRecoveries && state.discoveryState === 'available'" data-ui="stacks.recoveries" class="flex flex-col gap-gc-8 border-t border-bd pt-gc-12">
              <GcSectionLabel :label="STACK_COPY.recoveryBannerHeading" />
              <p v-if="state.recoveryLoadState === 'error'" role="alert" data-stack-recovery-load-error class="text-gc-12 text-red">
                {{ errorMessage(state.recoveryError) ?? STACK_COPY.recoveryLoadFailed }}
              </p>
              <div v-for="group in recoveries" :key="group.heading" class="flex flex-col gap-gc-4">
                <h3 class="text-gc-11_5 font-semibold uppercase text-tx3">{{ group.heading }}</h3>
                <button
                  v-for="entry in group.operations" :key="entry.id"
                  type="button" :data-stack-recovery-operation="entry.id"
                  class="text-left text-gc-12 text-tx2 hover:text-tx"
                  :disabled="mutationBusy || !state.stacks.some((candidate) => candidate.id === entry.stackId)"
                  @click="selectRecovery(entry)"
                >
                  {{ entry.stackId }} — {{ operationLabel(entry) }}
                </button>
              </div>
            </div>
    </aside>
    <main class="sp-main">
      <div id="stack-import-review" />
      <div v-show="!importReview">
      <p v-if="repoPath === null">{{ STACK_COPY.idle }}</p>
          <p v-if="state.loadState === 'error'" role="alert" data-stack-load-error class="text-gc-13 text-red">
            {{ errorMessage(state.loadError) ?? STACK_COPY.loadFailed }}
          </p>
          <p v-if="state.loadState === 'error' && restoredNotice !== null" role="status" data-stack-undo-restored class="text-gc-12 text-tx2">
            {{ restoredNotice }}
          </p>
          <div v-if="state.loadState === 'ready' && state.discoveryState === 'available' && state.discoveryRejected.length > 0" role="status" data-stack-discovery-rejected>
            <p>{{ STACK_COPY.discoveryRejected }}</p>
            <ul><li v-for="(candidate, index) in state.discoveryRejected" :key="index">
              {{ candidate.branchNames.join(', ') }}: {{ candidate.reason }}
            </li></ul>
          </div>
          <p v-if="state.loadState === 'ready' && state.discoveryState === 'repositoryUnavailable'" role="status" data-stack-discovery-unavailable>
            {{ STACK_COPY.discoveryRepositoryUnavailable }}
          </p>
          <section v-if="state.loadState === 'ready' && state.discoveryState === 'available' && state.discoveryCandidates.length > 0" data-stack-candidates>
            <h3>{{ STACK_COPY.discoveryCandidates }}</h3>
            <div v-for="candidate in state.discoveryCandidates" :key="candidate.stack.id" :data-stack-candidate="candidate.stack.id">
              <span>{{ candidate.stack.nodes.map((node) => node.branchName).join(', ') }}</span>
              <span v-if="candidate.overlappingStackIds.length > 0">{{ STACK_COPY.discoveryOverlap(candidate.overlappingStackIds.join(', ')) }}</span>
              <GcButton
                v-if="candidate.overlappingStackIds.length <= 1"
                :data-stack-adopt-candidate="candidate.stack.id"
                :disabled="mutationBusy"
                @click="adoptCandidate(candidate.stack.id, candidate.overlappingStackIds[0] ?? null)"
              >{{ candidate.overlappingStackIds.length === 0 ? STACK_COPY.discoveryAdopt : STACK_COPY.discoveryAdoptInto }}</GcButton>
            </div>
          </section>
          <GcEmptyState
            v-else-if="state.loadState === 'ready' && state.discoveryState === 'available' && state.stacks.length === 0 && state.discoveryCandidates.length === 0" icon="branch"
            :line="state.importDetection.kind === 'importable' ? STACK_COPY.emptyWithImportOffer : STACK_COPY.empty"
            data-stack-empty
          />

      <template v-if="stack !== null && state.discoveryState === 'available'">
        <header class="sp-title"><h2>{{ stackRootLabel(stack) }}</h2><div class="sp-tools">
          <GcStatusPill data-stack-provenance-badge tone="neutral" :label="provenanceLabel(stack)" />
          <GcStatusPill tone="neutral" :label="shapeLabel(stack)" /><GcStatusPill tone="neutral" :label="modeLabel" />
        </div>
        <p class="sp-summary" role="status" data-stack-summary>
          <strong>{{ STACK_ROW_COPY.summary }}</strong>
          <template v-if="summaryCounts.complete">
            <span>{{ STACK_ROW_COPY.inSyncCount(summaryCounts.inSync) }}</span>
            <span>{{ STACK_ROW_COPY.restackCount(summaryCounts.restack) }}</span>
            <span>{{ STACK_ROW_COPY.driftCount(summaryCounts.drifted) }}</span>
          </template>
          <span>{{ STACK_COPY.trunkBranch(stack.trunkBranch) }}</span>
          <time v-if="state.lastRefreshedAt !== null" :datetime="new Date(state.lastRefreshedAt).toISOString()">{{ STACK_ROW_COPY.lastRefresh(new Date(state.lastRefreshedAt).toLocaleTimeString(UI_LOCALE)) }}</time>
          <span v-else>{{ STACK_ROW_COPY.neverRefreshed }}</span>
        </p><div class="sp-tools">
              <GcButton
                data-stack-build-preview :disabled="previewBusy || mutationBusy"
                @click="buildPreview()"
              >
                {{ state.previewState === 'loading' ? STACK_COPY.buildingPreview : skippedRows.size > 0 ? STACK_COPY.retrySkipped : STACK_COPY.buildPreview }}
              </GcButton>
              <GcButton
                data-stack-submission-preview-open
                :disabled="previewBusy || mutationBusy"
                @click="previewSubmission()"
              >
                {{ state.submissionPreviewState === 'loading' ? STACK_COPY.submissionPreviewLoading : STACK_COPY.submissionPreview }}
              </GcButton>
          <GcButton :disabled="mutationBusy" @click="continueUpstreamMergeScan">{{ STACK_VIEW_COPY.checkMerges }}</GcButton>
        </div></header>
        <div v-if="state.branchSummaryState === 'error'" role="alert" data-stack-row-load-error class="sp-summary-error">
          {{ STACK_ROW_COPY.branchDetailsError }} <GcButton @click="repoPath !== null && stacks.readBranchSummaries(repoPath, stack)">{{ STACK_ROW_COPY.retry }}</GcButton>
        </div>
        <p v-if="branchSummaryPartial" role="status" data-stack-row-partial>{{ STACK_ROW_COPY.partial }}</p>
        <p v-if="showRestackPreview && state.preview?.rootBranch" data-stack-preview-scope>{{ STACK_VIEW_COPY.subtreeScope(state.preview.rootBranch) }}</p>
        <p v-if="state.submissionPreview?.rootBranch" data-stack-submission-scope>{{ STACK_VIEW_COPY.subtreeScope(state.submissionPreview.rootBranch) }}</p>
        <GcStackUpstreamMergeBanner v-if="state.submissionPreview === null && (state.upstreamMergeBanner === null || state.upstreamMergeBanner.stackId === stack.id)" :repo-path="repoPath" @continue-scan="continueUpstreamMergeScan" />

          <p v-if="projectionError !== null" role="alert">{{ errorMessage(projectionError) }}</p>
          <GcStackLaneGraph :stack="stack" :canonical-step-order="canonicalStepOrder" :native-child-by-branch="nativeChildByBranch" :selected-branch="selectedBranch" :node-colors="nodeColors" :expanded-branches="expandedCommits" :details-header="STACK_ROW_COPY.detailsHeader" rich-rows @select="selectedBranch = $event">
            <template #state="{ row }">
              <GcStackNodeRow v-if="row.node !== null" compact :branch-name="row.branchName" :verdict="!showRestackPreview || nodeOutcome(row.branchName) !== null ? null : nodeVerdict(row.branchName)"
                :outcome="nodeOutcome(row.branchName)" :state-label="state.submissionPreview?.layersBottomToTop.some((layer) => layer.branchName === row.branchName) ? STACK_VIEW_COPY.layer(stackNodeDepth(stack, row.branchName) + 1) : undefined" :depth="stackNodeDepth(stack, row.branchName)"
                :parent-branches="stack.edges.filter((edge) => edge.childBranch === row.branchName).map((edge) => edge.parentBranch).join(', ')"
                :paused="pausedBranches.has(row.branchName)" :skipped="skippedRows.has(row.branchName)"
                :frozen="stack.frozenBranches?.includes(row.branchName) === true"
                :merge-base-collapse="nodeMergeBaseCollapse(row.branchName)" :join="nodeJoin(row.branchName)" />
            </template>
            <template #details="{ row }">
              <div v-if="row.node !== null" class="sp-row-details" :data-stack-row-details="row.branchName">
                <div class="sp-row-meta">
                  <span :title="rowSummary(row.branchName)?.tipOid ?? undefined">{{ STACK_VIEW_COPY.tip }} {{ rowSummary(row.branchName)?.tipOid?.slice(0, STACK_SHORT_OID_LENGTH) ?? STACK_ROW_COPY.unavailable }}</span>
                  <GcStatusPill v-if="rowSummary(row.branchName)?.checkedOut" tone="passed" :label="STACK_ROW_COPY.checkedOut" />
                  <span v-if="rowSummary(row.branchName) && rowSummary(row.branchName)?.unavailable === null" data-stack-ahead-behind>{{ STACK_ROW_COPY.aheadBehind(rowSummary(row.branchName)!.ahead, rowSummary(row.branchName)!.behind) }}</span>
                  <span v-if="rowSummary(row.branchName) && rowSummary(row.branchName)?.unavailable === null" data-stack-change-size>{{ STACK_ROW_COPY.changeSize(rowSummary(row.branchName)!.filesChanged, rowSummary(row.branchName)!.additions, rowSummary(row.branchName)!.deletions) }}</span>
                  <span v-if="row.node.providerBinding" data-stack-pr-state>{{ row.node.providerBinding.provider }} #{{ row.node.providerBinding.changeRequestNumber }} · {{ rowSummary(row.branchName)?.pullRequest?.state ?? row.node.providerBinding.state }}</span>
                  <span v-if="rowSummary(row.branchName)?.pullRequest?.ciStatus" data-stack-pr-ci>{{ STACK_ROW_COPY.ci(rowSummary(row.branchName)!.pullRequest!.ciStatus!) }}</span>
                  <span v-if="rowSummary(row.branchName)?.pullRequest?.reviewDecision" data-stack-pr-review>{{ STACK_ROW_COPY.review(rowSummary(row.branchName)!.pullRequest!.reviewDecision!) }}</span>
                  <span v-if="rowSummary(row.branchName)?.pullRequest?.stale" data-stack-pr-stale>{{ STACK_ROW_COPY.prStale }}</span>
                  <span v-if="row.node.providerBinding && rowSummary(row.branchName)?.pullRequest === null" data-stack-pr-unavailable>{{ STACK_ROW_COPY.prUnavailable }}</span>
                </div>
                <p v-if="stateExplanation(row.branchName)" class="sp-row-explanation" :data-stack-state-explanation="row.branchName">{{ stateExplanation(row.branchName) }}</p>
                <div class="sp-row-actions">
                  <GcButton :data-stack-checkout="row.branchName" size="row" variant="ghost" :disabled="mutationBusy || rowSummary(row.branchName)?.checkedOut" @click.stop="checkoutStackBranch(row.branchName)">{{ STACK_ROW_COPY.checkout }}</GcButton>
                  <GcButton :data-stack-restack="row.branchName" size="row" variant="ghost" :disabled="mutationBusy || previewBusy" @click.stop="buildPreview(row.branchName)">{{ STACK_ROW_COPY.restack }}</GcButton>
                  <GcButton v-if="nodeOutcome(row.branchName) === 'conflicted'" :data-stack-resolve="row.branchName" size="row" variant="ghost" @click.stop="resolveRowConflict(row.branchName)">{{ STACK_ROW_COPY.resolveConflict }}</GcButton>
                  <GcButton v-if="nodeOutcome(row.branchName) === 'parentMerged'" :data-stack-review-merge="row.branchName" size="row" variant="ghost" @click.stop="continueUpstreamMergeScan">{{ STACK_ROW_COPY.reviewMerge }}</GcButton>
                  <GcButton v-if="rowSummary(row.branchName)?.canAdoptTip && (rowOutcome(row.branchName) === 'tipMovedExternally' || rowOutcome(row.branchName) === 'parentMovedAndTipMovedExternally')" :data-stack-adopt="row.branchName" size="row" variant="ghost" :disabled="mutationBusy || state.branchActionBusy !== null" @click.stop="adoptTip(row.branchName)">{{ STACK_ROW_COPY.adoptTip }}</GcButton>
                  <GcButton :data-stack-history="row.branchName" size="row" variant="ghost" :disabled="rowSummary(row.branchName)?.tipOid == null || rowSummary(row.branchName)?.unavailable !== null" @click.stop="openHistory(row.branchName)">{{ STACK_ROW_COPY.openHistory }}</GcButton>
                  <GcButton :data-stack-diff="row.branchName" size="row" variant="ghost" :disabled="rowSummary(row.branchName)?.tipOid == null || rowSummary(row.branchName)?.baseOid == null || rowSummary(row.branchName)?.unavailable !== null" @click.stop="openDiff(row.branchName)">{{ STACK_ROW_COPY.openDiff }}</GcButton>
                  <GcButton v-if="row.node.providerBinding" :data-stack-open-pr="row.branchName" size="row" variant="ghost" @click.stop="openPullRequest(row.branchName)">{{ STACK_ROW_COPY.openPullRequest }}</GcButton>
                  <GcButton :data-stack-copy="row.branchName" size="row" variant="ghost" @click.stop="copyBranchName(row.branchName)">{{ STACK_ROW_COPY.copyName }}</GcButton>
                  <GcButton :data-stack-toggle-commits="row.branchName" size="row" variant="ghost" :aria-expanded="expandedCommits.includes(row.branchName)" :disabled="!rowSummary(row.branchName) || rowSummary(row.branchName)?.unavailable !== null" @click.stop="toggleCommits(row.branchName)">{{ expandedCommits.includes(row.branchName) ? STACK_ROW_COPY.hideCommits : STACK_ROW_COPY.showCommits }} · {{ rowSummary(row.branchName)?.unavailable === null ? STACK_ROW_COPY.commits(rowSummary(row.branchName)!.ahead) : STACK_ROW_COPY.unavailable }}</GcButton>
                </div>
                <div v-if="expandedCommits.includes(row.branchName)" class="sp-row-commits" :data-stack-commits="row.branchName">
                  <ol><li v-for="commit in rowSummary(row.branchName)?.commits ?? []" :key="commit.oid"><button type="button" @click.stop="emit('openHistory', commit.oid)"><code>{{ commit.oid.slice(0, STACK_SHORT_OID_LENGTH) }}</code> {{ commit.subject }}</button></li></ol>
                  <p v-if="rowSummary(row.branchName)?.commitsTruncated">{{ STACK_ROW_COPY.moreCommits }}</p>
                </div>
                <p v-if="rowSummary(row.branchName)?.unavailable || state.branchActionErrors[row.branchName] || rowErrors[row.branchName] || visibleReconciliationError" role="alert" :data-stack-row-error="row.branchName">{{ rowSummary(row.branchName)?.unavailable ? STACK_BRANCH_UNAVAILABLE_COPY[rowSummary(row.branchName)!.unavailable!] : errorMessage(state.branchActionErrors[row.branchName] ?? visibleReconciliationError) ?? rowErrors[row.branchName] }}</p>
                <p v-if="rowNotices[row.branchName]" role="status" :data-stack-row-notice="row.branchName">{{ rowNotices[row.branchName] }}</p>
              </div>
              <span v-else>{{ STACK_COPY.trunkBranch(stack.trunkBranch) }}</span>
            </template>
          </GcStackLaneGraph>
              <p v-if="state.joinNavigationError" role="alert" data-stack-join-error class="text-gc-12 text-red">
                {{ STACK_COPY.joinNavigationFailed }} {{ errorMessage(state.joinNavigationError) }}
              </p>

              <p v-if="state.previewError" role="alert" data-stack-preview-error class="text-gc-12 text-red">
                {{ errorMessage(state.previewError) }}
              </p>

              <GcStackRestackPreview
                v-if="state.preview !== null && showRestackPreview" :stack="stack" :preview="state.preview"
                :next-steps="nextSteps" :applying="state.applyBusy" :blocked="mutationBusy" :branch-tips="branchTips"
                @apply="applyRestack" @cancel="previewDismissed = true"
              />
              <p v-if="state.applyError" role="alert" data-stack-apply-error class="text-gc-12 text-red">
                {{ STACK_COPY.applyFailed }} {{ errorMessage(state.applyError) }}
              </p>

              <p v-if="state.submissionPreviewError" role="alert" data-stack-submission-preview-error class="text-gc-12 text-red">
                {{ STACK_COPY.submissionPreviewFailed }} {{ errorMessage(state.submissionPreviewError) }}
              </p>
              <p v-if="state.submissionError" role="alert" data-stack-submission-error class="text-gc-12 text-red">
                {{ errorMessage(state.submissionError) }}
              </p>
              <GcStackSubmissionPreview
                v-if="state.submissionPreview !== null || state.submissionReceipt !== null"
                :preview="state.submissionPreview" :receipt="state.submissionReceipt" :busy="state.submissionBusy"
                @confirm="confirmSubmission" @cancel="cancelSubmissionPreview"
              />
      </template>
            <div v-if="operation !== null && restoredOperationId !== operation.id && !showRestackPreview && state.submissionPreview === null" data-ui="stacks.operation" class="flex flex-col gap-gc-8 border-t border-bd pt-gc-12">
              <details v-if="stack !== null && operation.stackId === stack.id" data-stack-operation-history>
                <summary class="text-gc-12 text-tx2">{{ STACK_COPY.operationHistory }}</summary>
                <ol>
                  <GcStackNodeRow
                    v-for="node in orderedNodes" :key="node.branchName"
                    :branch-name="node.branchName" :verdict="null" historical
                    :resolution-tier="nodeResolutionTier(node.branchName)"
                    :resolution-detail="nodeResolutionDetail(node.branchName)"
                  />
                </ol>
              </details>
              <table v-if="operation.steps.length > 0" data-stack-step-table class="sp-table">
                <caption>{{ STACK_VIEW_COPY.steps }}</caption>
                <thead><tr><th>{{ STACK_VIEW_COPY.step }}</th><th>{{ STACK_VIEW_COPY.branch }}</th><th>{{ STACK_VIEW_COPY.action }}</th><th>{{ STACK_VIEW_COPY.state }}</th></tr></thead>
                <tbody><tr v-for="step in operation.steps" :key="step.ordinal"><td>{{ step.ordinal + 1 }}</td><td>{{ step.branchName }}</td><td>{{ STACK_ACTION_LABELS[step.action.kind] }}</td><td>{{ isStackScopeExclusion(operation, step) ? STACK_VIEW_COPY.outsideSubtree : STACK_STEP_LABELS[step.state] }}</td></tr></tbody>
              </table>
              <GcStatusPill
                :data-stack-operation-state="operation.state.kind"
                :tone="operation.state.kind === 'completed' && skipped.roots.length > 0 ? 'running' : STACK_OPERATION_STATE_TONES[operation.state.kind]"
                :label="operationLabel(operation)"
              />
              <template v-if="operation.state.kind === 'paused' && selectedPause !== null">
                <nav v-if="pauses.length > 1" class="flex flex-wrap gap-gc-4">
                  <button
                    v-for="pause in pauses" :key="pause.branchName" type="button"
                    :data-stack-select-pause="pause.branchName"
                    class="rounded-gc-6 border px-gc-8 py-gc-4 text-gc-11_5"
                    :class="pause.branchName === selectedPause.branchName ? 'border-ac text-tx' : 'border-bd text-tx2'"
                    @click="repoPath !== null && stacks.selectPause(repoPath, pause.branchName)"
                  >{{ pause.branchName }}</button>
                </nav>
                <section
                  v-if="pausedAnchorDecline !== null && pausedAnchorExplanation !== null"
                  :data-stack-pause-anchor-decline="pausedAnchorDecline"
                  class="flex flex-col gap-gc-4 rounded-gc-6 border border-amber p-gc-8"
                >
                  <h4 class="text-gc-12 text-tx">{{ STACK_COPY.anchorDeclineHeading }}</h4>
                  <p class="text-gc-11_5 text-tx2">{{ pausedAnchorExplanation }}</p>
                  <p data-stack-pause-anchor-next-step class="text-gc-11_5 text-tx2">{{ pausedAnchorNextStep }}</p>
                  <GcButton
                    v-if="pausedAnchorReparentLabel !== null" data-stack-pause-reparent-upstream-merge
                    :disabled="state.upstreamMergeReparentBusy || mutationBusy" @click="reparentPausedBranch"
                  >{{ state.upstreamMergeReparentBusy ? STACK_COPY.upstreamMergeReparenting : pausedAnchorReparentLabel }}</GcButton>
                </section>
                <section v-if="selectedPause.divergedPaths.length > 0" data-stack-diverged class="rounded-gc-6 border border-amber p-gc-8">
                  <h4 class="text-gc-12 text-tx">{{ STACK_COPY.divergedHeading }}</h4>
                  <p class="text-gc-11_5 text-tx2">{{ STACK_COPY.divergedExplainer }}</p>
                  <ul class="mt-gc-4 flex flex-col gap-gc-2">
                    <li v-for="path in selectedPause.divergedPaths" :key="path" class="font-mono text-gc-11_5 text-tx2">{{ path }}</li>
                  </ul>
                </section>
                <div data-stack-pause-details class="sp-pause">
                  <strong>{{ selectedPause.branchName }}</strong>
                  <p>{{ STACK_VIEW_COPY.worktree }}: <code>{{ selectedPause.worktreePath }}</code></p>
                  <h4>{{ STACK_VIEW_COPY.conflicts }}</h4>
                  <ul><li v-for="path in selectedPause.conflictedPaths" :key="path">{{ path }}</li></ul>
                  <h4>{{ STACK_VIEW_COPY.blocked }}</h4>
                  <ul><li v-for="branch in selectedPause.blockedDescendants" :key="branch">{{ branch }}</li></ul>
                  <GcButton data-stack-open-resolver :aria-expanded="resolverOpen" @click="resolverOpen = !resolverOpen">{{ STACK_VIEW_COPY.resolver }}</GcButton>
                </div>
                <GcConflictResolutionPanel v-if="resolverOpen" :repo-path="selectedPause.worktreePath">
                  <template v-if="selectedPause.reason === 'conflict' && repoPath !== null" #agent>
                    <GcStackConflictAgentHook
                      :repo-path="repoPath" :operation-id="operation.id" :branch-name="selectedPause.branchName"
                      @applied="resolverOpen = false"
                    />
                  </template>
                </GcConflictResolutionPanel>
                <div class="flex gap-gc-8">
                  <GcButton data-stack-continue :disabled="state.operationBusy" variant="primary" @click="continueNode(selectedPause.branchName)">{{ STACK_COPY.continue }}</GcButton>
                  <GcButton data-stack-skip :disabled="state.operationBusy" @click="skipNode(selectedPause.branchName)">{{ STACK_COPY.skip }}</GcButton>
                </div>
              </template>
              <GcButton v-if="canAbort" data-stack-abort :disabled="state.operationBusy" @click="abortOperation">
                {{ state.operationBusy ? STACK_COPY.aborting : STACK_COPY.abort }}
              </GcButton>
              <GcButton v-if="canCleanUp" data-stack-cleanup :disabled="state.operationBusy" @click="abortOperation">
                {{ state.operationBusy ? STACK_COPY.cleaningUp : STACK_COPY.cleanUp }}
              </GcButton>
              <p v-if="operation?.kind === 'restack' && state.operationError" role="alert" data-stack-operation-error class="text-gc-12 text-red">
                {{ errorMessage(state.operationError) }}
              </p>

              <template v-if="canUndo">
                <GcButton
                  v-if="!confirmingUndo" data-stack-undo :disabled="mutationBusy"
                  @click="confirmingUndo = true"
                >{{ STACK_COPY.undo }}</GcButton>
                <div v-else data-ui="stacks.undo-confirm" class="flex flex-col gap-gc-6">
                  <p class="text-gc-12 text-tx2">{{ STACK_COPY.undoConfirmQuestion }}</p>
                  <div class="flex gap-gc-8">
                    <GcButton data-stack-undo-confirm variant="primary" :disabled="mutationBusy" @click="undoRestack">
                      {{ state.restoreBusy ? STACK_COPY.undoing : STACK_COPY.undoConfirm }}
                    </GcButton>
                    <GcButton data-stack-undo-cancel :disabled="mutationBusy" @click="confirmingUndo = false">
                      {{ STACK_COPY.undoCancel }}
                    </GcButton>
                  </div>
                </div>
              </template>
            </div>

      </div>
    </main>
    <aside class="sp-inspector">

        <section class="sp-detail" data-stack-selected-detail>
          <h3>{{ STACK_VIEW_COPY.details }}</h3>
          <template v-if="selectedNode !== null">
            <strong class="font-mono">{{ selectedNode.branchName }}</strong>
            <GcStatusPill v-if="selectedGate !== null" :tone="STACK_JOIN_GATE_TONES[selectedGate]" :label="STACK_JOIN_GATE_LABELS[selectedGate]" />
            <dl>
              <template v-for="edge in selectedEdges" :key="edge.parentBranch"><dt>{{ STACK_VIEW_COPY.parent }}</dt><dd>{{ edge.parentBranch }}</dd><dt>{{ STACK_VIEW_COPY.fork }}</dt><dd :title="edge.forkOid">{{ edge.forkOid.slice(0, STACK_SHORT_OID_LENGTH) }}</dd></template>
              <dt>{{ STACK_VIEW_COPY.tip }}</dt><dd :title="selectedNode.tipOid">{{ selectedNode.tipOid.slice(0, STACK_SHORT_OID_LENGTH) }}</dd>
              <dt>{{ STACK_VIEW_COPY.children }}</dt><dd>{{ selectedChildren.join(', ') }}</dd>
              <dt>{{ STACK_VIEW_COPY.subtree }}</dt><dd>{{ selectedSubtreeSize }}</dd>
              <template v-if="selectedNode.providerBinding"><dt>{{ STACK_VIEW_COPY.pullRequest }}</dt><dd>{{ selectedNode.providerBinding.provider }} #{{ selectedNode.providerBinding.changeRequestNumber }} · {{ selectedNode.providerBinding.state }}</dd><dt>{{ STACK_VIEW_COPY.base }}</dt><dd>{{ selectedNode.providerBinding.targetBranch }}</dd></template>
            </dl>
            <div class="sp-tools">
              <GcButton data-stack-restack-subtree :disabled="previewBusy || mutationBusy" @click="buildPreview(selectedNode.branchName)">{{ STACK_VIEW_COPY.restackSubtree }}</GcButton>
              <GcButton data-stack-submit-subtree :disabled="previewBusy || mutationBusy" @click="previewSubmission(selectedNode.branchName)">{{ STACK_VIEW_COPY.submitSubtree }}</GcButton>
            </div>
            <p>{{ STACK_VIEW_COPY.walk(walkPosition + 1, orderedNodes.length) }}</p>
            <div class="sp-tools"><GcButton data-stack-walk-prev :disabled="walkPosition <= 0" @click="walkBranch(-1)">{{ STACK_VIEW_COPY.previous }}</GcButton><GcButton data-stack-walk-next :disabled="walkPosition >= orderedNodes.length - 1" @click="walkBranch(1)">{{ STACK_VIEW_COPY.next }}</GcButton></div>
          </template>
          <p v-else>{{ STACK_VIEW_COPY.noSelection }}</p>
        </section>
        <section class="sp-detail" data-stack-timeline>
          <h3>{{ STACK_VIEW_COPY.timeline }}</h3>
          <ol class="sp-timeline">
            <li v-for="entry in timeline" :key="entry.id" :data-stack-timeline-operation="entry.id">
              <button type="button" :disabled="mutationBusy || !state.stacks.some((candidate) => candidate.id === entry.stackId)" @click="selectRecovery(entry)">{{ operationLabel(entry) }}</button>
              <p>{{ entry.stackId }}</p>
              <p v-if="entry.kind === 'submit' && entry.steps.some((step) => step.state === 'uncertain')">{{ STACK_VIEW_COPY.uncertainSubmissionGuidance }}</p>
              <GcButton v-if="canRecoverSubmission(entry)" :data-stack-recover="entry.id" :disabled="mutationBusy" @click="recoverSubmission(entry)">{{ state.operationBusy && operation?.id === entry.id ? STACK_VIEW_COPY.recoveringSubmission : STACK_VIEW_COPY.recoverSubmission }}</GcButton>
              <GcButton v-if="entry.kind === 'restack' && entry.state.kind === 'completed' && state.restoresByStack[entry.stackId]?.operationId !== entry.id" :disabled="mutationBusy" @click="prepareTimelineUndo(entry)">{{ STACK_COPY.undo }}</GcButton>
              <time>{{ new Date(entry.updatedAtUnixMs).toLocaleString(UI_LOCALE) }}</time>
            </li>
          </ol>
        </section>
          <p v-if="restoredNotice !== null" role="status" data-stack-undo-restored class="text-gc-12 text-tx2">
            {{ restoredNotice }}
          </p>
          <p v-if="state.restoreError" role="alert" data-stack-undo-error class="text-gc-12 text-red">
            {{ STACK_COPY.undoFailed }} {{ errorMessage(state.restoreError) }}
          </p>
          <template v-if="staleCheckoutRefused">
            <GcButton
              v-if="!confirmingCheckoutRefresh" data-stack-refresh-checkout :disabled="mutationBusy"
              @click="confirmingCheckoutRefresh = true"
            >{{ STACK_COPY.refreshCheckout }}</GcButton>
            <div v-else data-ui="stacks.refresh-checkout-confirm" class="flex flex-col gap-gc-6">
              <p class="text-gc-12 text-tx2">{{ STACK_COPY.refreshCheckoutConfirmQuestion }}</p>
              <div class="flex gap-gc-8">
                <GcButton data-stack-refresh-checkout-confirm variant="primary" :disabled="mutationBusy" @click="refreshStaleCheckout">
                  {{ state.checkoutRefreshBusy ? STACK_COPY.refreshingCheckout : STACK_COPY.refreshCheckoutConfirm }}
                </GcButton>
                <GcButton data-stack-refresh-checkout-cancel :disabled="mutationBusy" @click="confirmingCheckoutRefresh = false">
                  {{ STACK_COPY.refreshCheckoutCancel }}
                </GcButton>
              </div>
            </div>
          </template>
          <p v-if="checkoutRefreshedNotice !== null" role="status" data-stack-refresh-checkout-done class="text-gc-12 text-tx2">
            {{ checkoutRefreshedNotice }}
          </p>
          <p v-if="state.checkoutRefreshError" role="alert" data-stack-refresh-checkout-error class="whitespace-pre-line text-gc-12 text-red">
            {{ STACK_COPY.refreshCheckoutFailed }} {{ errorMessage(state.checkoutRefreshError) }}
          </p>
          <div data-stack-restore-points class="flex flex-col gap-gc-8 border-t border-bd pt-gc-12">
            <GcSectionLabel :label="STACK_COPY.restorePointsHeading" />
            <p v-if="state.restorePointLoadState === 'error'" role="alert" data-stack-restore-points-error class="text-gc-12 text-red">
              {{ errorMessage(state.restorePointError) ?? STACK_COPY.restorePointsLoadFailed }}
            </p>
            <p v-else-if="state.restorePointLoadState === 'ready' && state.restorePoints.length === 0" data-stack-restore-points-empty class="text-gc-12 text-tx2">
              {{ STACK_COPY.restorePointsEmpty }}
            </p>
            <details v-for="point in restorePoints" :key="point.operationId" :data-stack-restore-point="point.operationId" class="flex flex-col gap-gc-4 rounded-gc-6 border border-bd p-gc-10">
              <summary data-stack-restore-title :title="`${point.stackId ?? STACK_COPY.restorePointUnknownStack} — ${point.operationId}`" class="text-gc-12 font-semibold text-tx">
                {{ STACK_COPY.restorePointTitle(point.branches.map((branch) => branch.branchName).join(', ') || STACK_COPY.restorePointUnknownStack, point.branches.length) }}
                <span v-if="point.status.kind === 'refused'" class="block font-normal text-tx2">{{ STACK_RESTORE_POINT_REFUSAL_COPY[point.status.reason] }}</span>
                <span v-if="state.restorePointOperationErrors[point.operationId]" role="alert" data-stack-restore-operation-error class="block font-normal text-red">{{ errorMessage(state.restorePointOperationErrors[point.operationId] ?? null) }}</span>
              </summary>
              <p v-if="point.writtenAtUnixMs !== null" class="text-gc-12 text-tx2">
                {{ STACK_COPY.restorePointWritten(new Date(point.writtenAtUnixMs).toLocaleString(UI_LOCALE)) }}
              </p>
              <p v-for="branch in point.branches" :key="branch.branchName" class="text-gc-12 font-mono text-tx2">
                {{ STACK_COPY.restorePointBranch(branch.branchName, branch.targetOid.slice(0, STACK_SHORT_OID_LENGTH)) }}
              </p>
              <p v-if="point.status.kind === 'refused'" data-stack-restore-refused class="text-gc-12 text-tx2">
                {{ STACK_RESTORE_POINT_REFUSAL_COPY[point.status.reason] }}
              </p>
              <GcButton v-else-if="!state.restorePointOperationErrors[point.operationId] && confirmingRestorePointId !== point.operationId" data-stack-restore-action :disabled="mutationBusy" @click="confirmingRestorePointId = point.operationId">
                {{ STACK_COPY.undo }}
              </GcButton>
              <div v-else-if="!state.restorePointOperationErrors[point.operationId]" data-stack-restore-confirm class="flex flex-col gap-gc-6">
                <p class="text-gc-12 text-tx2">{{ STACK_COPY.undoConfirmQuestion }}</p>
                <div class="flex gap-gc-8">
                  <GcButton data-stack-restore-confirm-action variant="primary" :disabled="mutationBusy" @click="restorePoint(point.operationId)">{{ STACK_COPY.undoConfirm }}</GcButton>
                  <GcButton data-stack-restore-cancel :disabled="mutationBusy" @click="confirmingRestorePointId = null">{{ STACK_COPY.undoCancel }}</GcButton>
                </div>
              </div>
              <template v-if="point.status.kind === 'refused' && point.status.reason === STACK_RESTORE_POINT_CHECKOUT_STALE">
                <GcButton
                  v-if="confirmingRestorePointRefreshId !== point.operationId" data-stack-restore-point-refresh :disabled="mutationBusy"
                  @click="confirmingRestorePointRefreshId = point.operationId"
                >{{ STACK_COPY.refreshCheckout }}</GcButton>
                <div v-else data-stack-restore-point-refresh-confirm class="flex flex-col gap-gc-6">
                  <p class="text-gc-12 text-tx2">{{ STACK_COPY.refreshCheckoutConfirmQuestion }}</p>
                  <div class="flex gap-gc-8">
                    <GcButton data-stack-restore-point-refresh-confirm-action variant="primary" :disabled="mutationBusy" @click="refreshRestorePointCheckout(point.operationId)">
                      {{ state.checkoutRefreshBusy ? STACK_COPY.refreshingCheckout : STACK_COPY.refreshCheckoutConfirm }}
                    </GcButton>
                    <GcButton data-stack-restore-point-refresh-cancel :disabled="mutationBusy" @click="confirmingRestorePointRefreshId = null">
                      {{ STACK_COPY.refreshCheckoutCancel }}
                    </GcButton>
                  </div>
                </div>
              </template>
            </details>
          </div>
    </aside>
    <div class="sp-import"><GcStackImportOffer :repo-path="repoPath" review-target="#stack-import-review" :review-open="importReview" @review="importReview = $event" /></div>
  </section>
</template>

<style scoped>
.sp-shell { display: grid; grid-template-columns: 210px minmax(0, 1fr) 280px; grid-template-rows: minmax(0, 1fr) auto; flex: 1; min-height: 0; min-width: 0; font-size: 12px; }
.sp-rail, .sp-main, .sp-inspector { min-width: 0; overflow: auto; padding: 14px; }
.sp-rail { grid-column: 1; grid-row: 1; border-right: 1px solid var(--gc-bd); }
.sp-main { grid-column: 2; grid-row: 1 / span 2; }
.sp-inspector { grid-column: 3; grid-row: 1 / span 2; border-left: 1px solid var(--gc-bd); }
.sp-import { grid-column: 1; grid-row: 2; max-height: 260px; overflow: auto; background: var(--gc-panel); }
.sp-title { padding-bottom: 12px; }
.sp-summary { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); color: var(--gc-tx2); margin-top: var(--gc-size-8); }
.sp-summary strong { color: var(--gc-tx); }
.sp-summary-loading, .sp-summary-error { padding: var(--gc-size-8); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-6); }
.sp-skeleton { display: flex; gap: var(--gc-size-8); margin-top: var(--gc-size-6); }
.sp-skeleton span { height: var(--gc-size-12); flex: 1; border-radius: var(--gc-size-4); background: var(--gc-elev2); }
.sp-row-details { display: flex; flex-direction: column; gap: var(--gc-size-4); min-width: 0; color: var(--gc-tx2); }
.sp-row-meta, .sp-row-actions { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-6); }
.sp-row-meta { color: var(--gc-tx3); }
.sp-row-explanation { color: var(--gc-tx2); }
.sp-row-commits { overflow: auto; max-height: var(--gc-size-180); border-top: 1px solid var(--gc-bd); padding-top: var(--gc-size-6); }
.sp-row-commits li { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sp-row-commits button { color: var(--gc-tx2); text-align: left; }
.sp-row-commits button:hover, .sp-row-commits button:focus-visible { color: var(--gc-ac2); }
.sp-title h2 { font-size: 16px; font-weight: 600; }
.sp-tools { display: flex; flex-wrap: wrap; gap: 6px; margin-top: 8px; }
.sp-detail { border-bottom: 1px solid var(--gc-bd); padding-bottom: 14px; margin-bottom: 14px; }
.sp-detail h3, .sp-rail h2 { font-size: 11px; text-transform: uppercase; letter-spacing: .06em; margin-bottom: 12px; }
.sp-detail dl { display: grid; grid-template-columns: 80px minmax(0, 1fr); gap: 6px; margin: 12px 0; }
.sp-detail dd, .sp-binding { overflow-wrap: anywhere; }
.sp-detail dt, .sp-timeline time { color: var(--gc-tx3); }
.sp-timeline li { border-left: 1px solid var(--gc-bd); padding: 0 0 14px 12px; }
.sp-timeline button { text-align: left; color: var(--gc-ac2); }
.sp-table { width: 100%; text-align: left; border-collapse: collapse; }
.sp-table th, .sp-table td { padding: 8px 6px; border-bottom: 1px solid var(--gc-bd); }
.sp-pause { padding: 12px; border: 1px solid var(--gc-amber); border-radius: 8px; background: var(--gc-review-primary-bg); overflow-wrap: anywhere; }
.sp-pause h4 { margin-top: 8px; }
@media (max-width: 1050px) { .sp-shell { grid-template-columns: 180px minmax(0, 1fr); } .sp-main { grid-row: 1; } .sp-inspector { grid-column: 2; grid-row: 2; max-height: 250px; } }
</style>
