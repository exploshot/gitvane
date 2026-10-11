<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import { isRecord } from '@/composables/validation'
import { isSchedulerSaturated } from '@/utils/ipcError'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import { computeStackLaneLayout } from '@/composables/stackLaneLayout'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import GcStackLaneGraph from '@/components/molecules/GcStackLaneGraph.vue'
import { STACK_VIEW_COPY, STACK_ROW_COPY, STACK_BRANCH_UNAVAILABLE_COPY, STACK_VERDICT_EXPLAINERS, STACK_STEP_LABELS, STACK_ACTION_LABELS, STACK_OUTCOME_COLORS, STACK_VERDICT_COLORS, STACK_ACTIVITY_LABELS, STACK_ACTIVITY_STATE_LABELS } from '@/constants/stackView'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcSettingsSegmented from '@/components/molecules/GcSettingsSegmented.vue'
import GcStackImportOffer from '@/components/molecules/GcStackImportOffer.vue'
import GcStackNodeRow from '@/components/molecules/GcStackNodeRow.vue'
import GcStackConflictAgentHook from '@/components/molecules/GcStackConflictAgentHook.vue'
import GcStackRecoveryBanner from '@/components/molecules/GcStackRecoveryBanner.vue'
import GcStackRestackPreview from '@/components/molecules/GcStackRestackPreview.vue'
import GcStackSubmissionPreview from '@/components/molecules/GcStackSubmissionPreview.vue'
import GcStackUpstreamMergeBanner from '@/components/molecules/GcStackUpstreamMergeBanner.vue'
import GcConflictResolutionPanel from '@/components/organisms/GcConflictResolutionPanel.vue'
import { MILLISECONDS_PER_SECOND } from '@/constants/repositoryView'
import { STACK_OUTCOME_LABELS } from '@/constants/stackView'
import { relativeShort } from '@/composables/useRelativeTime'
import { isStackScopeExclusion, computeStackNextSteps, declinedAnchorVerdict, mergeBaseCollapseForBranch, mergeBaseCollapseForOperation, orderStackTreeNodes, stackNodeDepth, stackRootLabel, resolutionDetailForBranch, resolutionTierForBranch, skippedStackBranches, stackRestoreMovedRefCount } from '@/composables/useStackPlan'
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
const repositoryReady = computed(() => props.repoPath !== null && repository.repoPath === props.repoPath && repository.loadState === 'ready'
  && state.value.repositoryUnavailableError === null)
const repositoryUnavailableCopy = computed(() => {
  if (props.repoPath === null) return STACK_COPY.idle
  if (repository.repoPath === props.repoPath && repository.loadState === 'loading') return STACK_ROW_COPY.unavailable
  return STACK_VIEW_COPY.repositoryUnavailable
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
  failure: () => stack.value === null || isSchedulerSaturated(state.value.reconciliationErrors[stack.value.id]) ? null : state.value.reconciliationErrors[stack.value.id]?.message ?? null })
const branchSummaryPartial = computed(() => state.value.branchSummaries.some((row) => row.unavailable !== null ||
  (stack.value?.nodes.find((node) => node.branchName === row.branchName)?.providerBinding != null && row.pullRequest === null)))
watch([() => props.repoPath, () => stack.value?.id, () => props.repoPath === null ? null : stacks.revisions[props.repoPath],
  () => state.value.repositoryLoadGeneration], ([repoPath]) => {
  expandedCommits.value = []
  rowErrors.value = {}
  rowNotices.value = {}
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
watch([() => props.repoPath, stack, () => state.value.repositoryLoadGeneration], async ([repoPath, candidate], _, onCleanup) => {
  let current = true
  onCleanup(() => { current = false })
  nativeChildByBranch.value = {}
  projectionError.value = null
  if (repoPath === null || candidate === null || state.value.loadState !== 'ready') return
  const repositoryLoadGeneration = stacks.stateFor(repoPath).repositoryLoadGeneration
  try {
    const result = await stacks.getStackProviderProjection(repoPath, candidate)
    if (!current || stacks.stateFor(repoPath).repositoryLoadGeneration !== repositoryLoadGeneration) return
    if (result.status === 'error') throw result.error
    if (result.data.stackId !== candidate.id || !isRecord(result.data.nativeChildByBranch) ||
      !Object.values(result.data.nativeChildByBranch).every((child) => typeof child === 'string')) {
      projectionError.value = stacks.recordRepositoryFailure(repoPath,
        { code: 'validation', message: STACK_COPY.ipcFailed }, repositoryLoadGeneration)
      return
    }
    nativeChildByBranch.value = result.data.nativeChildByBranch
  } catch (reason: unknown) {
    if (current && stacks.stateFor(repoPath).repositoryLoadGeneration === repositoryLoadGeneration) {
      projectionError.value = stacks.recordRepositoryFailure(repoPath, reason, repositoryLoadGeneration)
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
const createStackAttempted = ref(false)
const createStackLocalError = ref<string | null>(null)
const createStackBranches = computed(() => repositoryReady.value && repository.branchesLoaded && repository.branchLoadError === null
  ? repository.localBranches.map((branch) => branch.name) : [])
const createStackAvailabilityCopy = computed(() => !repository.branchesLoaded || repository.branchLoadError !== null
  ? STACK_VIEW_COPY.repositoryUnavailable : STACK_VIEW_COPY.createStackNoBranches)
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
  createStackAttempted.value = false
  createStackLocalError.value = null
  createStackTrunk.value = stack.value?.trunkBranch ?? createStackBranches.value[0] ?? ''
  createStackBranch.value = createStackInitialBranches.value[0] ?? ''
}

async function submitCreateStack(): Promise<void> {
  if (props.repoPath === null || !repositoryReady.value) return
  createStackAttempted.value = true
  const name = createStackName.value.trim()
  if (name.length === 0) {
    createStackLocalError.value = STACK_VIEW_COPY.createStackNameRequired
    return
  }
  if (!createStackBranches.value.includes(createStackTrunk.value) ||
    !createStackInitialBranches.value.includes(createStackBranch.value)) {
    createStackLocalError.value = STACK_VIEW_COPY.createStackBranchRequired
    return
  }
  createStackLocalError.value = null
  if (await stacks.createStack(props.repoPath, name, createStackTrunk.value, createStackBranch.value)) {
    createStackOpen.value = false
  }
}
const createStackErrorMessage = computed(() => {
  const error = state.value.createError
  if (error?.refusal?.kind === 'stack' && error.refusal.reason === 'branchInTwoStacks') {
    return STACK_VIEW_COPY.createStackDuplicate
  }
  return errorMessage(error) ?? STACK_VIEW_COPY.createStackFailed
})
const importStackUnavailable = ref(false)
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
  return root?.forkOid.slice(0, STACK_SHORT_OID_LENGTH) ?? STACK_ROW_COPY.unavailable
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

function pullRequestStatus(branchName: string): { label: string; tone: 'passed' | 'neutral' | 'draft' } {
  const binding = stack.value?.nodes.find((node) => node.branchName === branchName)?.providerBinding
  if (binding === null || binding === undefined) return { label: STACK_VIEW_COPY.noPullRequest, tone: 'draft' }
  const row = state.value.branchSummaryState === 'ready' ? rowSummary(branchName) : null
  const summary = row !== null && row.unavailable === null ? row.pullRequest : null
  if (summary === null || summary === undefined || summary.stale) return { label: STACK_ROW_COPY.prUnavailable, tone: 'neutral' }
  const ciPassed = summary.ciStatus === 'passed'
  return {
    label: STACK_VIEW_COPY.pullRequestChip(binding.changeRequestNumber, summary.state, ciPassed ? STACK_VIEW_COPY.ciShort : null),
    tone: summary.state === 'open' && ciPassed ? 'passed' : 'neutral',
  }
}

function pullRequestDetail(branchName: string): { label: string; tone: 'passed' | 'neutral' | 'draft' } {
  const binding = stack.value?.nodes.find((node) => node.branchName === branchName)?.providerBinding
  if (binding === null || binding === undefined) return { label: STACK_VIEW_COPY.noPullRequest, tone: 'draft' }
  const status = pullRequestStatus(branchName)
  if (status.label === STACK_ROW_COPY.prUnavailable) return status
  const summary = rowSummary(branchName)?.pullRequest
  if (summary === null || summary === undefined) return { label: STACK_ROW_COPY.prUnavailable, tone: 'neutral' }
  return { label: STACK_VIEW_COPY.pullRequestDetail(binding.changeRequestNumber, summary.state, summary.ciStatus === 'passed'), tone: status.tone }
}

function operationBranchNames(entry: StackOperation): string[] {
  return [...new Set(entry.steps.filter((step) => step.action.kind === 'refUpdate').map((step) => step.branchName))]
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
  if (dateTime(milliseconds) === undefined) return STACK_ROW_COPY.unavailable
  return relativeShort(Math.floor(milliseconds / MILLISECONDS_PER_SECOND), Date.now())
}

function dateTime(milliseconds: number): string | undefined {
  const date = new Date(milliseconds)
  return Number.isFinite(date.getTime()) ? date.toISOString() : undefined
}

async function openImport(): Promise<void> {
  if (props.repoPath === null) return
  await stacks.detectImportable(props.repoPath)
  importStackUnavailable.value = state.value.importDetection.kind !== 'importable'
  if (!importStackUnavailable.value) importReview.value = true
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
  importStackUnavailable.value = false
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
  importStackUnavailable.value = false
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

function errorMessage(error: IpcError | null): string | null {
  return error === null || isSchedulerSaturated(error) ? null : stackRefusalMessage(error)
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
  <section :aria-label="STACK_COPY.heading" class="sp-shell" :class="{ 'is-trunk-only': stack?.nodes.length === 0 }">
    <GcIsland as="aside" class="sp-rail">
      <div class="sp-list-head"><GcSectionLabel :label="STACK_VIEW_COPY.stacks" /><span class="font-mono text-gc-11 text-tx3">{{ repositoryReady && state.loadState === 'ready' ? visibleStacks.length : STACK_ROW_COPY.unavailable }}</span></div>
            <nav :aria-label="STACK_LIST_LABEL" data-ui="stacks.list" class="flex flex-col gap-gc-10">
              <GcIsland as="button"
                v-for="candidate in visibleStacks" :key="candidate.id" type="button"
                :data-stack-id="candidate.id" :aria-pressed="candidate.id === stack?.id"
                class="sp-stack-card flex w-full flex-col items-start px-gc-13 py-gc-12 text-left text-gc-12_5"
                :class="candidate.id === stack?.id ? 'is-selected text-tx' : 'text-tx2'"
                @click="selectStack(candidate.id)"
              >
                <span class="sp-card-top"><strong class="truncate">{{ stackTitle(candidate) }}</strong><span class="sp-health-dot" :class="{ 'is-healthy': stackHealth(candidate) === 'healthy', 'is-unavailable': stackHealth(candidate) === 'unavailable' }" :aria-label="stackHealth(candidate) === 'healthy' ? STACK_VIEW_COPY.healthy : stackHealth(candidate) === 'attention' ? STACK_VIEW_COPY.needsAttention : STACK_VIEW_COPY.healthUnavailable" /></span>
                <span v-if="candidate.displayName === null && stackRootLabel(candidate)" data-stack-root class="sp-card-trunk">{{ stackRootLabel(candidate) }}</span>
                <span data-stack-trunk class="sp-card-trunk">{{ STACK_VIEW_COPY.trunkCard(candidate.trunkBranch) }}</span>
                <span class="sp-card-meta"><span class="sp-kind">{{ provenanceLabel(candidate) }}</span><span class="sp-kind">{{ shapeLabel(candidate) }}</span><span>{{ STACK_COPY.nodeCount(candidate.nodes.length) }}</span></span>
                <GcStatusPill v-for="latest in (state.discoveryState === 'available' ? state.operationsByStack[candidate.id] ?? [] : []).slice(0, 1)" :key="latest.id" :tone="STACK_OPERATION_STATE_TONES[latest.state.kind]" :label="operationLabel(latest)" />
              </GcIsland>
            </nav>
      <div v-if="repositoryReady && state.loadState === 'ready' && visibleStacks.length === 0" class="sp-list-empty"><GcIcon name="branch" size="card" class="text-ac" /><strong>{{ STACK_VIEW_COPY.noStacks }}</strong><span>{{ STACK_VIEW_COPY.noStacksDetail }}</span></div>
      <p v-if="repositoryReady && state.loadState === 'ready'" class="sp-list-footer">{{ visibleStacks.length === 0 ? STACK_VIEW_COPY.nativeStackCount(0) : STACK_VIEW_COPY.stackListFooter }}</p>

      <GcStackRecoveryBanner v-if="repositoryReady && state.discoveryState === 'available'" :repo-path="repoPath" @review="showRecoveries = true" />
            <div v-if="repositoryReady && showRecoveries && state.discoveryState === 'available'" data-ui="stacks.recoveries" class="flex flex-col gap-gc-8 border-t border-bd pt-gc-12">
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
    </GcIsland>
    <GcIsland as="main" class="sp-main">
      <div id="stack-import-review" />
      <div v-show="!importReview || !repositoryReady" class="sp-main-content">
      <GcEmptyState v-if="!repositoryReady" icon="branch" :line="repositoryUnavailableCopy" data-stack-unavailable />
          <p v-else-if="state.loadState === 'error'" role="alert" data-stack-load-error class="text-gc-13 text-red">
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
          <GcEmptyState v-if="state.loadState === 'ready' && stack?.nodes.length === 0 && !trunkAvailable" icon="branch" :line="STACK_VIEW_COPY.trunkUnavailable" data-stack-trunk-unavailable />
          <GcIsland v-else-if="state.loadState === 'ready' && stack?.nodes.length === 0" class="sp-trunk-empty" data-stack-trunk-empty>
            <div class="sp-empty-top"><GcSectionLabel :label="STACK_VIEW_COPY.stackOverview" /><GcRefChip :label="stack.trunkBranch" tone="trunk" /></div>
            <div class="sp-empty-hero"><div class="sp-empty-copy">
              <GcSectionLabel :label="STACK_VIEW_COPY.buildFromTrunk" />
              <h2>{{ STACK_VIEW_COPY.trunkOnlyHeading }}</h2>
              <p>{{ STACK_VIEW_COPY.trunkOnlyDetail(stack.trunkBranch) }}</p>
              <div class="sp-empty-actions">
                <GcButton data-stack-create variant="primary" @click="openCreateStack">{{ STACK_VIEW_COPY.createStack }}</GcButton>
                <GcButton data-stack-import variant="secondary" @click="openImport">{{ STACK_VIEW_COPY.importStack }}</GcButton>
              </div>
              <p class="sp-import-hint">{{ STACK_VIEW_COPY.importHint }}</p>
              <p v-if="importStackUnavailable" data-stack-import-unavailable>{{ STACK_VIEW_COPY.importUnavailable }}</p>
            </div>
              <div class="sp-trunk-illustration" aria-hidden="true">
                <svg viewBox="0 0 210 210" fill="none">
                  <path class="sp-next-line" d="M105 145 V114 C105 89 135 89 135 59" />
                  <path class="sp-trunk-line" d="M105 179 V145" />
                  <circle class="sp-trunk-node" cx="105" cy="145" r="7" />
                </svg>
                <span class="sp-next-label">{{ STACK_VIEW_COPY.nextBranch }}</span>
                <GcRefChip class="sp-trunk-chip" :label="stack.trunkBranch" tone="trunk" />
              </div>
            </div>
            <div class="sp-empty-bottom"><GcStatusPill tone="passed" :label="STACK_VIEW_COPY.healthyTrunk" /><span>{{ STACK_VIEW_COPY.readyForBranch }}</span></div>
          </GcIsland>
          <GcButton v-if="state.loadState === 'ready' && state.stacks.length === 0 && state.discoveryCandidates.length === 0" data-stack-create variant="primary" @click="openCreateStack">{{ STACK_VIEW_COPY.createStack }}</GcButton>

      <form v-if="createStackOpen && repositoryReady && state.loadState === 'ready'" data-stack-create-form class="sp-create-form" @submit.prevent="submitCreateStack">
        <label>{{ STACK_VIEW_COPY.createStackName }}<input v-model="createStackName" data-stack-create-name :disabled="state.createBusy" /></label>
        <label>{{ STACK_VIEW_COPY.createStackTrunk }}<select v-model="createStackTrunk" data-stack-create-trunk :disabled="state.createBusy || createStackBranches.length === 0"><option v-for="branch in createStackBranches" :key="branch" :value="branch">{{ branch }}</option></select></label>
        <label>{{ STACK_VIEW_COPY.createStackInitialBranch }}<select v-model="createStackBranch" data-stack-create-branch :disabled="state.createBusy || createStackInitialBranches.length === 0"><option v-for="branch in createStackInitialBranches" :key="branch" :value="branch">{{ branch }}</option></select></label>
        <p v-if="createStackInitialBranches.length === 0" data-stack-create-unavailable>{{ createStackAvailabilityCopy }}</p>
        <p v-if="createStackLocalError !== null" role="alert" data-stack-create-error>{{ createStackLocalError }}</p>
        <p v-else-if="createStackAttempted && state.createError !== null" role="alert" data-stack-create-error>{{ createStackErrorMessage }}</p>
        <GcButton data-stack-create-save variant="primary" :disabled="state.createBusy || createStackInitialBranches.length === 0" @click="submitCreateStack">{{ STACK_VIEW_COPY.createStackSave }}</GcButton>
        <GcButton data-stack-create-cancel variant="ghost" :disabled="state.createBusy" @click="createStackOpen = false">{{ STACK_VIEW_COPY.createStackCancel }}</GcButton>
      </form>

      <template v-if="repositoryReady && state.loadState === 'ready' && state.discoveryState === 'available' && stack !== null && stack.nodes.length > 0">
        <GcIsland as="header" class="sp-title"><div class="sp-title-meta">
          <GcSectionLabel :label="STACK_VIEW_COPY.stackOverview" />
          <GcStatusPill data-stack-provenance-badge tone="neutral" :label="provenanceLabel(stack)" />
        </div>
        <div class="sp-title-name"><h2>{{ stackTitle(stack) }}</h2><GcButton data-stack-rename variant="ghost" :disabled="mutationBusy" @click="beginRename">{{ STACK_VIEW_COPY.renameStack }}</GcButton></div>
        <div v-if="editingTitle" class="sp-name-editor"><label for="stack-display-name">{{ STACK_VIEW_COPY.nameLabel }}</label><input id="stack-display-name" v-model="titleDraft" data-stack-name-input :disabled="state.renameBusy" @keydown.enter.prevent="saveStackName"><GcButton data-stack-rename-save :disabled="state.renameBusy" @click="saveStackName">{{ STACK_VIEW_COPY.saveName }}</GcButton><GcButton data-stack-rename-cancel variant="ghost" :disabled="state.renameBusy" @click="editingTitle = false">{{ STACK_VIEW_COPY.cancelName }}</GcButton></div>
        <p v-if="editingTitle && titleRequired" role="alert" data-stack-name-required>{{ STACK_VIEW_COPY.nameRequired }}</p>
        <p v-if="editingTitle && renameAttempted && state.renameError" role="alert" data-stack-name-error>{{ STACK_VIEW_COPY.renameFailed }}</p>
        <p class="sp-subtitle">{{ STACK_VIEW_COPY.builtOn(stack.trunkBranch, stack.nodes.length, stackFork(stack)) }}</p>
        <div class="sp-mode-row"><GcSettingsSegmented :label="STACK_VIEW_COPY.mode" :model-value="presentationMode" :options="modeOptions" @update:model-value="chooseMode" /><GcSectionLabel :label="STACK_ROW_COPY.summary" /></div>
        <div class="sp-summary" role="status" data-stack-summary>
          <template v-if="summaryCounts.complete">
            <GcStatusPill tone="passed" :label="STACK_ROW_COPY.inSyncCount(summaryCounts.inSync)"><span class="sp-metric-dot" /></GcStatusPill>
            <GcStatusPill tone="running" :label="STACK_ROW_COPY.restackCount(summaryCounts.restack)"><span class="sp-metric-dot" /></GcStatusPill>
            <GcStatusPill tone="neutral" :label="STACK_ROW_COPY.driftCount(summaryCounts.drifted)" class="sp-drift"><span class="sp-metric-dot" /></GcStatusPill>
          </template>
          <time v-if="state.lastRefreshedAt !== null" :datetime="dateTime(state.lastRefreshedAt)" class="sp-updated">{{ STACK_ROW_COPY.lastRefresh(relativeTimestamp(state.lastRefreshedAt)) }}</time>
          <span v-else class="sp-updated">{{ STACK_ROW_COPY.neverRefreshed }}</span>
        </div><div class="sp-tools">
              <GcButton
                data-stack-build-preview variant="primary" :disabled="previewBusy || mutationBusy"
                @click="buildPreview()"
              >
                {{ state.previewState === 'loading' ? STACK_COPY.buildingPreview : skippedRows.size > 0 ? STACK_COPY.retrySkipped : summaryCounts.complete && visibleReconciliationError === null && summaryCounts.restack > 0 ? STACK_VIEW_COPY.restackBranches(summaryCounts.restack) : STACK_COPY.buildPreview }}
              </GcButton>
              <GcButton
                data-stack-submission-preview-open variant="secondary"
                :disabled="previewBusy || mutationBusy"
                @click="previewSubmission()"
              >
                {{ state.submissionPreviewState === 'loading' ? STACK_COPY.submissionPreviewLoading : STACK_COPY.submissionPreview }}
              </GcButton>
          <GcButton data-stack-check-merges variant="ghost" :disabled="mutationBusy" @click="continueUpstreamMergeScan">{{ STACK_VIEW_COPY.checkMerges }}</GcButton>
          <GcButton data-stack-more class="sp-more" variant="secondary" :aria-label="STACK_VIEW_COPY.moreActions" @click="showRecoveries = !showRecoveries">{{ STACK_VIEW_COPY.moreGlyph }}</GcButton>
        </div></GcIsland>
        <div v-if="state.branchSummaryState === 'error'" role="alert" data-stack-row-load-error class="sp-summary-error">
          {{ STACK_ROW_COPY.branchDetailsError }} <GcButton @click="repoPath !== null && stacks.readBranchSummaries(repoPath, stack)">{{ STACK_ROW_COPY.retry }}</GcButton>
        </div>
        <p v-if="branchSummaryPartial" role="status" data-stack-row-partial>{{ STACK_ROW_COPY.partial }}</p>
        <p v-if="visibleReconciliationError !== null && presentationMode === 'tree'" role="alert" data-stack-row-error>{{ errorMessage(visibleReconciliationError) }}</p>
        <p v-if="showRestackPreview && state.preview?.rootBranch" data-stack-preview-scope>{{ STACK_VIEW_COPY.subtreeScope(state.preview.rootBranch) }}</p>
        <p v-if="state.submissionPreview?.rootBranch" data-stack-submission-scope>{{ STACK_VIEW_COPY.subtreeScope(state.submissionPreview.rootBranch) }}</p>
        <GcStackUpstreamMergeBanner v-if="state.submissionPreview === null && (state.upstreamMergeBanner === null || state.upstreamMergeBanner.stackId === stack.id)" :repo-path="repoPath" @continue-scan="continueUpstreamMergeScan" />

          <p v-if="projectionError !== null" role="alert">{{ errorMessage(projectionError) }}</p>
          <GcIsland class="sp-lanes" :data-stack-mode="presentationMode"><div class="sp-branches-head"><strong>{{ STACK_VIEW_COPY.branches }}</strong><span>{{ STACK_VIEW_COPY.branchHint }}</span></div><GcStackLaneGraph :stack="stack" :canonical-step-order="canonicalStepOrder" :native-child-by-branch="presentationMode === 'native' ? nativeChildByBranch : {}" :selected-branch="selectedBranch" :current-branch="state.branchSummaries.find((row) => row.checkedOut)?.branchName ?? null" :node-colors="nodeColors" :expanded-branches="expandedCommits" :compact="presentationMode === 'native'" :show-step="false" :show-legend="false" :overview="presentationMode === 'tree'" @select="selectedBranch = $event">
            <template #state="{ row }">
              <GcStackNodeRow v-if="row.node !== null" compact :branch-name="row.branchName" :verdict="!showRestackPreview || nodeOutcome(row.branchName) !== null ? null : nodeVerdict(row.branchName)"
                :outcome="nodeOutcome(row.branchName)" :state-label="state.submissionPreview?.layersBottomToTop.some((layer) => layer.branchName === row.branchName) ? STACK_VIEW_COPY.layer(stackNodeDepth(stack, row.branchName) + 1) : undefined" :depth="stackNodeDepth(stack, row.branchName)"
                :parent-branches="stack.edges.filter((edge) => edge.childBranch === row.branchName).map((edge) => edge.parentBranch).join(', ')"
                :paused="pausedBranches.has(row.branchName)" :skipped="skippedRows.has(row.branchName)"
                :frozen="stack.frozenBranches?.includes(row.branchName) === true"
                :merge-base-collapse="nodeMergeBaseCollapse(row.branchName)" :join="nodeJoin(row.branchName)" />
              <GcStatusPill v-else tone="passed" :label="STACK_VIEW_COPY.trunk" />
            </template>
            <template #pull-request="{ row }">
              <GcStatusPill v-if="row.node !== null" :tone="pullRequestStatus(row.branchName).tone" :label="pullRequestStatus(row.branchName).label" />
            </template>
            <template #parent-base="{ row }">
              <span v-if="row.node !== null && branchParent(row.branchName) !== null" :title="branchParent(row.branchName)?.name">{{ STACK_VIEW_COPY.parentBase(branchParent(row.branchName)!.name, branchParent(row.branchName)!.fork) }}</span>
              <span v-else>{{ STACK_VIEW_COPY.forkPoint(stackFork(stack)) }}</span>
            </template>
            <template #tip="{ row }">{{ row.node === null ? stackFork(stack) : rowSummary(row.branchName)?.tipOid?.slice(0, STACK_SHORT_OID_LENGTH) ?? STACK_ROW_COPY.unavailable }}</template>
            <template #ahead-behind="{ row }"><span v-if="row.node !== null && rowSummary(row.branchName)?.unavailable === null">{{ STACK_VIEW_COPY.aheadBehindCompact(rowSummary(row.branchName)!.ahead, rowSummary(row.branchName)!.behind) }}</span></template>
            <template #details="{ row }">
              <div v-if="row.node !== null" class="sp-row-details" :data-stack-row-details="row.branchName">
                <div class="sp-row-meta">
                  <span :title="rowSummary(row.branchName)?.tipOid ?? undefined">{{ STACK_VIEW_COPY.tip }} {{ rowSummary(row.branchName)?.tipOid?.slice(0, STACK_SHORT_OID_LENGTH) ?? STACK_ROW_COPY.unavailable }}</span>
                  <GcStatusPill v-if="rowSummary(row.branchName)?.checkedOut" tone="passed" :label="STACK_ROW_COPY.checkedOut" />
                  <span v-if="rowSummary(row.branchName) && rowSummary(row.branchName)?.unavailable === null" data-stack-ahead-behind>{{ STACK_ROW_COPY.aheadBehind(rowSummary(row.branchName)!.ahead, rowSummary(row.branchName)!.behind) }}</span>
                  <span v-if="rowSummary(row.branchName) && rowSummary(row.branchName)?.unavailable === null" data-stack-change-size>{{ STACK_ROW_COPY.changeSize(rowSummary(row.branchName)!.filesChanged, rowSummary(row.branchName)!.additions, rowSummary(row.branchName)!.deletions) }}</span>
                  <span v-if="row.node.providerBinding && pullRequestStatus(row.branchName).label !== STACK_ROW_COPY.prUnavailable" data-stack-pr-state>{{ row.node.providerBinding.provider }} #{{ row.node.providerBinding.changeRequestNumber }} · {{ rowSummary(row.branchName)?.pullRequest?.state }}</span>
                  <span v-if="pullRequestStatus(row.branchName).label !== STACK_ROW_COPY.prUnavailable && rowSummary(row.branchName)?.pullRequest?.ciStatus" data-stack-pr-ci>{{ STACK_ROW_COPY.ci(rowSummary(row.branchName)!.pullRequest!.ciStatus!) }}</span>
                  <span v-if="pullRequestStatus(row.branchName).label !== STACK_ROW_COPY.prUnavailable && rowSummary(row.branchName)?.pullRequest?.reviewDecision" data-stack-pr-review>{{ STACK_ROW_COPY.review(rowSummary(row.branchName)!.pullRequest!.reviewDecision!) }}</span>
                  <span v-if="rowSummary(row.branchName)?.pullRequest?.stale" data-stack-pr-stale>{{ STACK_ROW_COPY.prStale }}</span>
                  <span v-if="row.node.providerBinding && pullRequestStatus(row.branchName).label === STACK_ROW_COPY.prUnavailable" data-stack-pr-unavailable>{{ STACK_ROW_COPY.prUnavailable }}</span>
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
              <span v-else />
            </template>
          </GcStackLaneGraph></GcIsland>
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
    <p v-if="restoredNotice !== null" role="status" data-stack-undo-restored class="text-gc-12 text-tx2">
      {{ restoredNotice }}
    </p>
    </GcIsland>
    <GcIsland v-if="repositoryReady && state.loadState === 'ready'" as="aside" class="sp-inspector">

        <GcIsland v-if="stack !== null && stack.nodes.length > 0" as="section" class="sp-detail" data-stack-selected-detail>
          <GcSectionLabel :label="STACK_VIEW_COPY.details" />
          <template v-if="selectedNode !== null">
            <h3>{{ rowSummary(selectedNode.branchName)?.checkedOut ? STACK_VIEW_COPY.branchState : STACK_VIEW_COPY.selectedBranch }}</h3>
            <strong class="sp-detail-branch font-mono">{{ selectedNode.branchName }}</strong>
            <GcStatusPill v-if="selectedGate !== null" :tone="STACK_JOIN_GATE_TONES[selectedGate]" :label="STACK_JOIN_GATE_LABELS[selectedGate]" />
            <dl>
              <dt>{{ STACK_VIEW_COPY.state }}</dt><dd><GcStatusPill :tone="rowOutcome(selectedNode.branchName) === 'inSync' ? 'passed' : 'neutral'" :label="rowOutcome(selectedNode.branchName) === null ? STACK_COPY.nodeNotChecked : STACK_OUTCOME_LABELS[rowOutcome(selectedNode.branchName)!]" /></dd>
              <template v-for="edge in selectedEdges" :key="edge.parentBranch"><dt>{{ STACK_VIEW_COPY.parent }}</dt><dd>{{ edge.parentBranch }}</dd><dt>{{ STACK_VIEW_COPY.fork }}</dt><dd :title="edge.forkOid">{{ edge.forkOid.slice(0, STACK_SHORT_OID_LENGTH) }}</dd></template>
              <dt>{{ STACK_VIEW_COPY.tip }}</dt><dd :title="selectedNode.tipOid">{{ selectedNode.tipOid.slice(0, STACK_SHORT_OID_LENGTH) }}</dd>
              <dt>{{ STACK_VIEW_COPY.children }}</dt><dd>{{ selectedChildren.join(', ') }}</dd>
              <dt>{{ STACK_VIEW_COPY.subtree }}</dt><dd>{{ selectedSubtreeSize }}</dd>
              <dt>{{ STACK_VIEW_COPY.pullRequest }}</dt><dd><GcStatusPill :tone="pullRequestDetail(selectedNode.branchName).tone" :label="pullRequestDetail(selectedNode.branchName).label" /></dd>
              <dt>{{ STACK_VIEW_COPY.base }}</dt><dd>{{ selectedNode.providerBinding?.targetBranch ?? STACK_ROW_COPY.unavailable }}</dd>
              <dt>{{ STACK_VIEW_COPY.aheadBehind }}</dt><dd>{{ rowSummary(selectedNode.branchName)?.unavailable === null ? `${rowSummary(selectedNode.branchName)!.ahead} / ${rowSummary(selectedNode.branchName)!.behind}` : STACK_ROW_COPY.unavailable }}</dd>
            </dl>
            <details class="sp-detail-actions"><summary>{{ STACK_VIEW_COPY.branchActions }}</summary><div class="sp-tools">
              <GcButton data-stack-restack-subtree :disabled="previewBusy || mutationBusy" @click="buildPreview(selectedNode.branchName)">{{ STACK_VIEW_COPY.restackSubtree }}</GcButton>
              <GcButton data-stack-submit-subtree :disabled="previewBusy || mutationBusy" @click="previewSubmission(selectedNode.branchName)">{{ STACK_VIEW_COPY.submitSubtree }}</GcButton>
            </div></details>
            <div class="sp-walk"><span>{{ STACK_VIEW_COPY.walk(walkPosition + 1, orderedNodes.length) }}</span><div><GcButton data-stack-walk-prev variant="ghost" :disabled="walkPosition <= 0" @click="walkBranch(-1)">{{ STACK_VIEW_COPY.previous }}</GcButton><GcButton data-stack-walk-next variant="ghost" :disabled="walkPosition >= orderedNodes.length - 1" @click="walkBranch(1)">{{ STACK_VIEW_COPY.next }}</GcButton></div></div>
          </template>
          <p v-else>{{ STACK_VIEW_COPY.noSelection }}</p>
        </GcIsland>
        <GcIsland as="section" class="sp-detail" data-stack-timeline>
          <GcSectionLabel :label="STACK_VIEW_COPY.timeline" />
          <ol class="sp-timeline">
            <li v-for="entry in timeline" :key="entry.id" :data-stack-timeline-operation="entry.id">
              <div class="sp-timeline-entry">
                <button type="button" :aria-expanded="expandedOperations.has(entry.id)" @click="toggleOperation(entry.id)"><span class="sp-chevron">{{ expandedOperations.has(entry.id) ? STACK_VIEW_COPY.expandedGlyph : STACK_VIEW_COPY.collapsedGlyph }}</span>{{ timelineLabel(entry) }}</button>
                <time :datetime="dateTime(entry.updatedAtUnixMs)">{{ relativeTimestamp(entry.updatedAtUnixMs) }}</time>
                <GcButton v-if="entry.kind === 'restack' && entry.state.kind === 'completed' && state.restoresByStack[entry.stackId]?.operationId !== entry.id" class="whitespace-nowrap" :disabled="mutationBusy" @click="prepareTimelineUndo(entry)">{{ STACK_COPY.undo }}</GcButton>
              </div>
              <ul v-if="expandedOperations.has(entry.id)" class="sp-operation-branches"><li v-for="branchName in operationBranchNames(entry)" :key="branchName">{{ branchName }}</li><li v-if="state.restorePoints.some((point) => point.operationId === entry.id)">{{ STACK_VIEW_COPY.restorePointLabel }} · {{ stack?.trunkBranch }}</li></ul>
              <p v-if="entry.kind === 'submit' && entry.steps.some((step) => step.state === 'uncertain')">{{ STACK_VIEW_COPY.uncertainSubmissionGuidance }}</p>
              <GcButton v-if="canRecoverSubmission(entry)" :data-stack-recover="entry.id" :disabled="mutationBusy" @click="recoverSubmission(entry)">{{ state.operationBusy && operation?.id === entry.id ? STACK_VIEW_COPY.recoveringSubmission : STACK_VIEW_COPY.recoverSubmission }}</GcButton>
            </li>
          </ol>
          <p class="sp-operations-footer">{{ STACK_VIEW_COPY.restorePointNote }}</p>
        </GcIsland>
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
          <GcIsland data-stack-restore-points class="sp-detail flex flex-col gap-gc-8">
            <GcSectionLabel :label="STACK_COPY.restorePointsHeading" />
            <p v-if="state.restorePointLoadState === 'error'" role="alert" data-stack-restore-points-error class="text-gc-12 text-red">
              {{ errorMessage(state.restorePointError) ?? STACK_COPY.restorePointsLoadFailed }}
            </p>
            <p v-else-if="state.restorePointLoadState === 'ready' && state.restorePoints.length === 0" data-stack-restore-points-empty class="text-gc-12 text-tx2">
              {{ STACK_COPY.restorePointsEmpty }}
            </p>
            <ol class="sp-restore-list"><li v-for="point in restorePoints" :key="point.operationId" :data-stack-restore-point="point.operationId" class="sp-restore-point">
              <div class="sp-restore-row">
                <div class="sp-restore-label">
                  <strong data-stack-restore-title :title="`${point.stackId ?? STACK_COPY.restorePointUnknownStack} — ${point.operationId}`" class="text-gc-12 text-tx">{{ STACK_COPY.restorePointOperation }}</strong>
                  <span class="text-gc-11_5 text-tx3">{{ STACK_COPY.nodeCount(point.branches.length) }}</span>
                  <time v-if="point.writtenAtUnixMs !== null" :datetime="dateTime(point.writtenAtUnixMs)" class="text-gc-11_5 text-tx3">{{ relativeTimestamp(point.writtenAtUnixMs) }}</time>
                </div>
                <GcButton v-if="point.status.kind === 'restorable' && !state.restorePointOperationErrors[point.operationId] && confirmingRestorePointId !== point.operationId" data-stack-restore-action :disabled="mutationBusy" @click="confirmingRestorePointId = point.operationId">{{ STACK_COPY.undo }}</GcButton>
              </div>
              <details class="sp-restore-branches">
                <summary>{{ STACK_VIEW_COPY.showBranches(point.branches.length) }}</summary>
                <ul><li v-for="branch in point.branches" :key="branch.branchName" class="text-gc-12 font-mono text-tx2">{{ STACK_COPY.restorePointBranch(branch.branchName, branch.targetOid.slice(0, STACK_SHORT_OID_LENGTH)) }}</li></ul>
              </details>
              <p v-if="state.restorePointOperationErrors[point.operationId]" role="alert" data-stack-restore-operation-error class="text-gc-12 text-red">{{ errorMessage(state.restorePointOperationErrors[point.operationId] ?? null) }}</p>
              <p v-if="point.status.kind === 'refused'" data-stack-restore-refused class="text-gc-12 text-tx2">
                {{ STACK_RESTORE_POINT_REFUSAL_COPY[point.status.reason] }}
              </p>
              <div v-if="point.status.kind === 'restorable' && !state.restorePointOperationErrors[point.operationId] && confirmingRestorePointId === point.operationId" data-stack-restore-confirm class="flex flex-col gap-gc-6">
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
            </li></ol>
          </GcIsland>
    </GcIsland>
    <div v-if="repositoryReady" class="sp-import"><GcStackImportOffer :repo-path="repoPath" review-target="#stack-import-review" :review-open="importReview" @review="importReview = $event" /></div>
  </section>
</template>

<style scoped>
.sp-shell { display: grid; grid-template-columns: var(--gc-size-260) minmax(0, 1fr) var(--gc-size-326); grid-template-rows: minmax(0, 1fr) auto; flex: 1; min-height: 0; min-width: 0; gap: var(--gc-island-gap); padding: var(--gc-island-gap); font-size: var(--gc-size-12); }
.sp-shell.is-trunk-only { grid-template-columns: var(--gc-size-260) minmax(0, 1fr); }
.sp-rail, .sp-main, .sp-inspector { min-width: 0; overflow: auto; }
.sp-rail { grid-column: 1; grid-row: 1; display: flex; flex-direction: column; gap: var(--gc-size-12); padding: var(--gc-size-18) var(--gc-size-12); }
.sp-list-head, .sp-card-top, .sp-card-meta { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); width: 100%; }
.sp-list-head { padding: 0 var(--gc-size-5); }
.sp-card-top { font-size: var(--gc-size-13); color: var(--gc-tx); }
.sp-card-trunk { margin: var(--gc-size-8) 0; font: var(--gc-size-10_5) var(--gc-font-mono); color: var(--gc-tx2); }
.sp-card-meta { justify-content: flex-start; gap: var(--gc-size-6); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-kind { padding: var(--gc-size-2) var(--gc-size-7); border-radius: var(--gc-size-4); background: var(--gc-elev2); color: var(--gc-tx2); }
.sp-health-dot { width: var(--gc-size-8); height: var(--gc-size-8); flex: none; border-radius: 50%; background: var(--gc-amber); box-shadow: 0 0 0 var(--gc-size-3) var(--gc-running); }
.sp-health-dot.is-healthy { background: var(--gc-green); box-shadow: 0 0 0 var(--gc-size-3) var(--gc-passed); }
.sp-health-dot.is-unavailable { background: var(--gc-tx3); box-shadow: 0 0 0 var(--gc-size-3) var(--gc-elev2); }
.sp-list-footer { margin-top: auto; border-top: 1px solid var(--gc-bd); padding: var(--gc-size-14) var(--gc-size-6) 0; color: var(--gc-tx3); font-size: var(--gc-size-11); line-height: var(--gc-line-description); }
.sp-list-empty { flex: 1; display: flex; flex-direction: column; align-items: center; justify-content: center; gap: var(--gc-size-8); color: var(--gc-tx3); text-align: center; }
.sp-list-empty strong { color: var(--gc-tx2); }
.sp-list-empty span { max-width: var(--gc-size-180); }
.sp-main { grid-column: 2; grid-row: 1 / span 2; padding: 0; }
.sp-main-content { min-height: 100%; }
.sp-inspector { grid-column: 3; grid-row: 1 / span 2; padding: 0; }
.sp-import { grid-column: 1; grid-row: 2; max-height: var(--gc-size-238); overflow: auto; }
.sp-stack-card { --gc-island-border: var(--gc-bd); --gc-island-background: var(--gc-elev); }
.sp-stack-card.is-selected { --gc-island-border: var(--gc-repo-card-border); --gc-island-background: var(--gc-repo-card-active); box-shadow: inset var(--gc-size-3) 0 0 var(--gc-ac); }
.sp-stack-card:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
.sp-title { padding: var(--gc-size-20) var(--gc-size-22) var(--gc-size-18); border: 0; border-bottom: 1px solid var(--gc-bd); border-radius: 0; box-shadow: none; }
.sp-title-meta { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); margin-top: var(--gc-size-8); }
.sp-subtitle { margin: var(--gc-size-7) 0 var(--gc-size-14); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.sp-mode-row { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); }
.sp-summary { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-8); color: var(--gc-tx2); margin-top: var(--gc-size-14); padding-top: var(--gc-size-14); border-top: 1px solid var(--gc-bd2); }
.sp-summary strong { color: var(--gc-tx); }
.sp-metric-dot { width: var(--gc-size-8); height: var(--gc-size-8); border-radius: 50%; background: currentColor; }
.sp-drift { background: var(--gc-ref-blue); color: var(--gc-blue); }
.sp-updated { margin-left: auto; white-space: nowrap; }
.sp-title h2 { font-size: var(--gc-size-24); }
.sp-title-name, .sp-name-editor { display: flex; align-items: center; gap: var(--gc-size-8); flex-wrap: wrap; }
.sp-title-name h2 { min-width: 0; overflow-wrap: anywhere; }
.sp-name-editor { margin-top: var(--gc-size-8); }
.sp-name-editor input { min-width: var(--gc-size-180); padding: var(--gc-size-6) var(--gc-size-8); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); color: var(--gc-tx); }
.sp-create-form { display: flex; flex-wrap: wrap; align-items: end; gap: var(--gc-size-8); padding: var(--gc-size-18); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); }
.sp-create-form label { display: flex; flex-direction: column; gap: var(--gc-size-6); color: var(--gc-tx2); font-size: var(--gc-size-12); }
.sp-create-form input, .sp-create-form select { min-width: var(--gc-size-180); padding: var(--gc-size-6) var(--gc-size-8); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-bg); color: var(--gc-tx); }
.sp-create-form p { flex-basis: 100%; color: var(--gc-tx2); font-size: var(--gc-size-12); }
.sp-title .sp-tools { margin-top: var(--gc-size-14); }
.sp-title .sp-more { margin-left: auto; }
.sp-lanes { padding: 0; margin: 0; border: 0; border-radius: 0; box-shadow: none; }
.sp-branches-head { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); min-height: var(--gc-size-48); padding: 0 var(--gc-size-18); border-bottom: 1px solid var(--gc-bd); }
.sp-branches-head strong { font-size: var(--gc-size-13); }
.sp-branches-head span { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-lanes :deep([data-stack-current-state][data-stack-outcome]) { border: 0; padding: var(--gc-size-3) var(--gc-size-8); font-size: var(--gc-size-10_5); white-space: nowrap; }
.sp-lanes :deep([data-stack-outcome='inSync']) { background: var(--gc-passed); }
.sp-lanes :deep([data-stack-outcome='parentMoved']), .sp-lanes :deep([data-stack-outcome='parentMovedAndTipMovedExternally']) { background: var(--gc-running); }
.sp-lanes :deep([data-stack-outcome='tipMovedExternally']) { background: var(--gc-ref-blue); }
.sp-trunk-empty { display: flex; flex-direction: column; min-height: 100%; padding: 0; border: 0; box-shadow: none; }
.sp-empty-top, .sp-empty-bottom { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-10); padding: var(--gc-size-20) var(--gc-size-24); border-bottom: 1px solid var(--gc-bd); }
.sp-empty-top .gc-island { width: auto; }
.sp-empty-hero { display: grid; grid-template-columns: minmax(0, 1fr) var(--gc-size-260); gap: var(--gc-size-34); align-items: center; flex: 1; padding: var(--gc-size-44); }
.sp-empty-copy h2 { margin: var(--gc-size-10) 0 var(--gc-size-12); font-size: var(--gc-size-26); font-weight: 600; }
.sp-empty-copy > p { max-width: var(--gc-size-392); color: var(--gc-tx2); font-size: var(--gc-size-13); line-height: var(--gc-line-diff); }
.sp-trunk-illustration { position: relative; display: grid; place-items: center; width: var(--gc-size-260); height: var(--gc-size-260); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-14); background: radial-gradient(var(--gc-review-canvas-grid) 1px, transparent 1px); background-size: var(--gc-review-canvas-grid-size) var(--gc-review-canvas-grid-size); }
.sp-trunk-illustration svg { width: var(--gc-size-210); height: var(--gc-size-210); }
.sp-next-label { position: absolute; top: var(--gc-size-60); right: var(--gc-size-24); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-trunk-chip { position: absolute; bottom: var(--gc-size-32); }
.sp-trunk-line, .sp-trunk-node { stroke: var(--gc-green); stroke-width: var(--gc-size-3); }
.sp-trunk-line, .sp-next-line { fill: none; stroke-linecap: round; }
.sp-trunk-node { fill: var(--gc-panel); }
.sp-next-line { stroke: var(--gc-bd); stroke-width: var(--gc-size-2); stroke-dasharray: var(--gc-size-4) var(--gc-size-7); }
.sp-empty-bottom { justify-content: flex-start; margin-top: auto; border-top: 1px solid var(--gc-bd); border-bottom: 0; color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-import-hint { margin-top: var(--gc-size-14); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-empty-actions { display: flex; flex-wrap: wrap; gap: var(--gc-size-10); margin: var(--gc-size-28) 0 0; }
.sp-summary-error { padding: var(--gc-size-8); border: 1px solid var(--gc-bd); border-radius: var(--gc-size-6); }
.sp-row-details { display: flex; flex-direction: column; gap: var(--gc-size-4); min-width: 0; color: var(--gc-tx2); }
.sp-row-meta, .sp-row-actions { display: flex; flex-wrap: wrap; align-items: center; gap: var(--gc-size-6); }
.sp-row-meta { color: var(--gc-tx3); }
.sp-row-explanation { color: var(--gc-tx2); }
.sp-row-commits { overflow: auto; max-height: var(--gc-size-180); border-top: 1px solid var(--gc-bd); padding-top: var(--gc-size-6); }
.sp-row-commits li { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sp-row-commits button { color: var(--gc-tx2); text-align: left; }
.sp-row-commits button:hover, .sp-row-commits button:focus-visible { color: var(--gc-ac2); }
.sp-title h2 { font-weight: 600; }
.sp-tools { display: flex; flex-wrap: wrap; gap: var(--gc-size-6); margin-top: var(--gc-size-8); }
.sp-detail { padding: var(--gc-size-18) var(--gc-size-16); margin: 0; border: 0; border-bottom: 1px solid var(--gc-bd); border-radius: 0; box-shadow: none; }
.sp-detail-branch { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; color: var(--gc-teal); margin-bottom: var(--gc-size-16); }
.sp-detail-actions { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.sp-detail-actions summary { cursor: pointer; }
.sp-walk { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-8); border-top: 1px solid var(--gc-bd2); padding-top: var(--gc-size-13); margin-top: var(--gc-size-16); color: var(--gc-tx3); white-space: nowrap; }
.sp-walk > div { display: flex; }
.sp-detail h3 { font-size: var(--gc-size-13); font-weight: 600; margin: var(--gc-size-6) 0 var(--gc-size-12); }
.sp-detail dl { display: grid; grid-template-columns: var(--gc-size-90) minmax(0, 1fr); gap: var(--gc-size-9) var(--gc-size-10); margin: var(--gc-size-16) 0; font-size: var(--gc-size-11_5); }
.sp-detail dd, .sp-binding { overflow-wrap: anywhere; }
.sp-detail dt, .sp-timeline time { color: var(--gc-tx3); }
.sp-timeline li { border-bottom: var(--gc-size-1) solid var(--gc-bd2); padding: var(--gc-size-10) 0; }
.sp-timeline-entry { display: grid; grid-template-columns: minmax(0, 1fr) auto auto; align-items: center; gap: var(--gc-size-6); white-space: nowrap; }
.sp-restore-row { display: grid; grid-template-columns: minmax(0, 1fr) auto; align-items: center; gap: var(--gc-size-8); white-space: nowrap; }
.sp-timeline-entry > button:first-child { min-width: 0; overflow-wrap: anywhere; }
.sp-timeline-entry > button:last-child, .sp-restore-row > button { flex-shrink: 0; white-space: nowrap; }
.sp-timeline-entry > button:first-child { text-align: left; color: var(--gc-tx); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; }
.sp-chevron { display: inline-block; width: var(--gc-size-14); color: var(--gc-ac); }
.sp-operation-branches { margin: var(--gc-size-9) 0 0 var(--gc-size-9); border-left: 1px solid var(--gc-bd); padding-left: var(--gc-size-11); font: var(--gc-size-10)/1.8 var(--gc-font-mono); color: var(--gc-tx2); }
.sp-operation-branches li { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.sp-operations-footer { margin-top: var(--gc-size-14); padding-top: var(--gc-size-12); border-top: 1px solid var(--gc-bd); color: var(--gc-tx3); font-size: var(--gc-size-10_5); }
.sp-restore-point { border-top: var(--gc-size-1) solid var(--gc-bd); padding-top: var(--gc-size-8); }
.sp-restore-label { display: flex; min-width: 0; align-items: center; gap: var(--gc-size-4); overflow: hidden; }
.sp-restore-label strong { overflow: hidden; text-overflow: ellipsis; }
.sp-restore-label time { flex-shrink: 0; }
.sp-restore-branches summary { color: var(--gc-ac2); cursor: pointer; }
.sp-restore-branches ul { padding: var(--gc-size-6) 0 0 var(--gc-size-12); overflow-wrap: anywhere; }
.sp-table { width: 100%; text-align: left; border-collapse: collapse; }
.sp-table th, .sp-table td { padding: 8px 6px; border-bottom: 1px solid var(--gc-bd); }
.sp-pause { padding: 12px; border: 1px solid var(--gc-amber); border-radius: 8px; background: var(--gc-review-primary-bg); overflow-wrap: anywhere; }
.sp-pause h4 { margin-top: 8px; }
@media (max-width: 1050px) {
  .sp-shell { grid-template-columns: minmax(var(--gc-size-150), 1fr) minmax(0, 4fr); }
  .sp-main { grid-row: 1; }
  .sp-inspector { grid-column: 2; grid-row: 2; max-height: var(--gc-size-238); }
  .sp-empty-hero { grid-template-columns: minmax(0, 1fr); gap: var(--gc-size-20); padding: var(--gc-size-24); }
  .sp-trunk-illustration { width: var(--gc-size-180); height: var(--gc-size-180); }
  .sp-trunk-illustration svg { width: var(--gc-size-180); height: var(--gc-size-180); }
}
</style>
