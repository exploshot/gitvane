import { STACK_SCOPE_EXCLUSION_REF_PREFIX } from '@/constants/stackView'
import { isRecord as record } from '@/composables/validation'
import type {
  ForeignStackTool,
  IpcError,
  Stack,
  StackBackupRestore,
  StackCheckoutRefresh,
  StackEdge,
  StackForeignSnapshot,
  StackImportPreview,
  StackMergeBaseCollapse,
  StackMergeDetection,
  StackMergeKind,
  StackMergePatchPairing,
  StackNavigationJoin,
  StackNavigationLink,
  StackNavigationPosition,
  StackNavigationView,
  StackNode,
  StackNodeMergeBaseCollapse,
  StackNodePreview,
  StackNodeOutcome,
  StackReconciliation,
  StackNodePreviewVerdict,
  StackOperation,
  StackOperationState,
  StackOperationStep,
  StackPreview,
  StackPreviewEdge,
  StackProvenance,
  StackRefreshedCheckout,
  StackResolutionDetail,
  StackResolutionProvenance,
  StackResolutionTier,
  StackRestoredRef,
  StackRestorePoint,
  StackSyntheticAnchorVerdict,
} from '@/types/generated/bindings'
import { STACK_PROVISIONAL_VERDICTS, STACK_RESTORE_POINT_REFUSAL_COPY } from '@/constants/stacks'

const REF_HEADS_PREFIX = 'refs/heads/'

function isOidString(value: unknown): value is string {
  return typeof value === 'string'
}

function isStackNodeOutcome(value: unknown): value is StackNodeOutcome {
  if (!record(value)) return false
  switch (value.kind) {
    case 'inSync':
    case 'tipMovedExternally':
    case 'conflicted':
    case 'orphaned': return true
    case 'parentMoved':
    case 'parentMovedAndTipMovedExternally':
      return Array.isArray(value.movedParents) && value.movedParents.every((parent) => typeof parent === 'string')
    case 'joinBlocked':
      return Array.isArray(value.unmergedSecondaryParents) && value.unmergedSecondaryParents.every((parent) => typeof parent === 'string')
    case 'parentMerged':
      return Array.isArray(value.mergedParents) && value.mergedParents.every((parent) =>
        record(parent) && typeof parent.parentBranch === 'string' && isStackMergeKind(parent.mergeKind))
    default: return false
  }
}

export function isStackReconciliation(value: unknown, stack: Stack): value is StackReconciliation[] {
  if (!Array.isArray(value) || value.length !== stack.nodes.length) return false
  const branches = new Set(stack.nodes.map((node) => node.branchName))
  for (const row of value) {
    if (!record(row) || typeof row.branchName !== 'string' || !branches.delete(row.branchName) || !isStackNodeOutcome(row.outcome)) return false
  }
  return branches.size === 0
}

export function isStackNode(value: unknown): value is StackNode {
  return record(value) && typeof value.branchName === 'string' && typeof value.tipOid === 'string'
}

export function isStackEdge(value: unknown): value is StackEdge {
  return record(value) && typeof value.childBranch === 'string' &&
    typeof value.parentBranch === 'string' && typeof value.forkOid === 'string' &&
    typeof value.primary === 'boolean'
}

const STACK_PROVENANCE_KINDS: readonly StackProvenance['kind'][] = [
  'native', 'imported', 'discoveredFromProvider',
]

function isStackProvenance(value: unknown): value is StackProvenance {
  if (!record(value) || !STACK_PROVENANCE_KINDS.some((kind) => kind === value.kind)) return false
  if (value.kind === 'imported') return record(value.record) && isStackForeignSnapshot(value.record.snapshot)
  if (value.kind === 'discoveredFromProvider') return typeof value.provider === 'string'
  return true
}

export function isStack(value: unknown): value is Stack {
  return record(value) && typeof value.id === 'string' && typeof value.repositoryIdentity === 'string' &&
    typeof value.trunkBranch === 'string' && typeof value.schemaVersion === 'number' &&
    (value.displayName === null || (typeof value.displayName === 'string' && value.displayName.trim().length > 0)) &&
    isStackProvenance(value.provenance) &&
    Array.isArray(value.nodes) && value.nodes.every(isStackNode) &&
    Array.isArray(value.edges) && value.edges.every(isStackEdge) &&
    (value.frozenBranches === undefined ||
      (Array.isArray(value.frozenBranches) && value.frozenBranches.every((branch) => typeof branch === 'string')))
}

export function isStackList(value: unknown): value is Stack[] {
  return Array.isArray(value) && value.every(isStack)
}

export interface StackListingPayload {
  stacks: Stack[]
  candidates: { stack: Stack; overlappingStackIds: string[] }[]
  rejected: { branchNames: string[]; reason: string }[]
  discoveryState: 'available' | 'repositoryUnavailable'
}

export function isStackListingPayload(value: unknown): value is StackListingPayload {
  return record(value) && isStackList(value.stacks) && Array.isArray(value.candidates) &&
    value.candidates.every((candidate) => record(candidate) && isStack(candidate.stack) &&
      Array.isArray(candidate.overlappingStackIds) && candidate.overlappingStackIds.every((id) => typeof id === 'string')) &&
    Array.isArray(value.rejected) &&
    (value.discoveryState === 'available' || value.discoveryState === 'repositoryUnavailable') &&
    value.rejected.every((candidate) => record(candidate) && Array.isArray(candidate.branchNames) &&
      candidate.branchNames.every((name) => typeof name === 'string') && typeof candidate.reason === 'string')
}

const STACK_NODE_PREVIEW_VERDICTS: readonly StackNodePreviewVerdict[] = [
  'unchanged', 'clean', 'autoResolved', 'needsResolution', 'joinTreeDiverged', 'blockedByUpstreamConflict',
]

export function isStackNodePreviewVerdict(value: unknown): value is StackNodePreviewVerdict {
  return STACK_NODE_PREVIEW_VERDICTS.some((verdict) => verdict === value)
}

const STACK_SYNTHETIC_ANCHOR_VERDICTS = {
  recovered: false,
  declinedUpstreamPartiallyMerged: true,
  declinedUpstreamRebaseMerged: true,
  declinedForkPatchUnpaired: true,
  unrecorded: false,
} as const satisfies Record<StackSyntheticAnchorVerdict, boolean>

export function isStackSyntheticAnchorVerdict(value: unknown): value is StackSyntheticAnchorVerdict {
  return typeof value === 'string' && Object.hasOwn(STACK_SYNTHETIC_ANCHOR_VERDICTS, value)
}

// see NGG-427: a pause on a branch that journalled a declined anchor is an
// upstream rewrite; a tier-1 content conflict journals no collapse at all.
export function declinedAnchorVerdict(
  collapse: StackMergeBaseCollapse | null,
): StackSyntheticAnchorVerdict | null {
  if (collapse === null) return null
  return isStackSyntheticAnchorVerdict(collapse.anchorVerdict) && STACK_SYNTHETIC_ANCHOR_VERDICTS[collapse.anchorVerdict]
    ? collapse.anchorVerdict
    : null
}

function isStackMergeBaseCollapse(value: unknown): value is StackMergeBaseCollapse {
  return record(value) && typeof value.forkOid === 'string' && typeof value.graphMergeBaseOid === 'string' &&
    (value.recoveredAnchorOid === null || typeof value.recoveredAnchorOid === 'string') &&
    isStackSyntheticAnchorVerdict(value.anchorVerdict)
}

function isStackNodeMergeBaseCollapse(value: unknown): value is StackNodeMergeBaseCollapse {
  return record(value) && typeof value.branchName === 'string' && isStackMergeBaseCollapse(value.collapse)
}

function isStackNodePreview(value: unknown): value is StackNodePreview {
  return record(value) && typeof value.branchName === 'string' && isStackNodePreviewVerdict(value.verdict) &&
    (value.mergeBaseCollapse === null || isStackMergeBaseCollapse(value.mergeBaseCollapse))
}

function isStackAffectedRef(value: unknown): boolean {
  return record(value) && typeof value.refName === 'string' && typeof value.currentOid === 'string' &&
    (value.proposedOid === null || typeof value.proposedOid === 'string')
}

export function isStackPreviewEdge(value: unknown): value is StackPreviewEdge {
  return record(value) && typeof value.childBranch === 'string' && typeof value.parentBranch === 'string' &&
    typeof value.primary === 'boolean' &&
    (value.childOid === null || typeof value.childOid === 'string')
}

export function isStackPreviewEdgeList(value: unknown): value is StackPreviewEdge[] {
  return Array.isArray(value) && value.every(isStackPreviewEdge)
}

export function isStackPreview(value: unknown): value is StackPreview {
  return record(value) && typeof value.stackId === 'string' &&
    (value.rootBranch === null || typeof value.rootBranch === 'string') &&
    Array.isArray(value.affectedRefs) && value.affectedRefs.every(isStackAffectedRef) &&
    Array.isArray(value.nodes) && value.nodes.every(isStackNodePreview) &&
    isStackPreviewEdgeList(value.beforeEdges) && isStackPreviewEdgeList(value.afterEdges)
}

const STACK_OPERATION_STATE_KINDS: readonly StackOperationState['kind'][] = [
  'planned', 'running', 'paused', 'completed', 'aborted', 'failed',
]

function isStackOperationStateKind(value: unknown): value is StackOperationState['kind'] {
  return STACK_OPERATION_STATE_KINDS.some((kind) => kind === value)
}

const STACK_RESOLUTION_TIERS: readonly StackResolutionTier[] = ['cherryPick', 'syntheticAnchor', 'structural']

export function isStackResolutionTier(value: unknown): value is StackResolutionTier {
  return STACK_RESOLUTION_TIERS.some((tier) => tier === value)
}

const STACK_RESOLUTION_PROVENANCES: readonly StackResolutionProvenance[] = ['automatic', 'humanApproved']
const MAX_RESOLUTION_ENGINE_VERSION = 0xFFFFFFFF

export function isStackResolutionProvenance(value: unknown): value is StackResolutionProvenance {
  return STACK_RESOLUTION_PROVENANCES.some((provenance) => provenance === value)
}

function isStackResolutionDetail(value: unknown): value is StackResolutionDetail {
  return record(value) && typeof value.engineVersion === 'number' && Number.isInteger(value.engineVersion) &&
    value.engineVersion >= 0 && value.engineVersion <= MAX_RESOLUTION_ENGINE_VERSION &&
    isStackResolutionProvenance(value.provenance)
}

function isStackOperationStep(value: unknown): value is StackOperationStep {
  return record(value) && typeof value.ordinal === 'number' && typeof value.branchName === 'string' &&
    record(value.action) && typeof value.state === 'string' &&
    (value.resolution === null || isStackResolutionTier(value.resolution)) &&
    (value.resolution === 'structural'
      ? isStackResolutionDetail(value.resolutionDetail)
      : value.resolutionDetail === null || value.resolutionDetail === undefined)
}

export function isStackOperation(value: unknown): value is StackOperation {
  return record(value) && typeof value.id === 'string' && typeof value.stackId === 'string' &&
    record(value.state) && isStackOperationStateKind(value.state.kind) &&
    Array.isArray(value.steps) && value.steps.every(isStackOperationStep) &&
    Array.isArray(value.mergeBaseCollapses) && value.mergeBaseCollapses.every(isStackNodeMergeBaseCollapse)
}

// see NGG-403: the journal carries the tier the restack actually used, so a
// resumed operation still tells a synthetic-anchor node from a cherry-pick.
export function resolutionTierForBranch(operation: StackOperation, branchName: string): StackResolutionTier | null {
  const journalled = operation.steps
    .filter((step) => step.branchName === branchName)
    .map((step) => step.resolution)
    .filter(isStackResolutionTier)
  return journalled.at(-1) ?? null
}

// see NGG-548/550: use the latest resolved step for the provenance badge.
export function resolutionDetailForBranch(operation: StackOperation, branchName: string): StackResolutionDetail | null {
  const journalled = operation.steps
    .filter((step) => step.branchName === branchName && isStackResolutionTier(step.resolution))
    .at(-1)
  return journalled?.resolution === 'structural' ? journalled.resolutionDetail ?? null : null
}

// see NGG-449: the operation carries the collapse diagnostic computed at apply
// time, so continue, skip and abort still describe a collapsed merge base.
export function mergeBaseCollapseForOperation(
  operation: StackOperation,
  branchName: string,
): StackMergeBaseCollapse | null {
  return operation.mergeBaseCollapses.find((entry) => entry.branchName === branchName)?.collapse ?? null
}

export function isStackOperationList(value: unknown): value is StackOperation[] {
  return Array.isArray(value) && value.every(isStackOperation)
}

function isStackRestoredRef(value: unknown): value is StackRestoredRef {
  return record(value) && typeof value.branchName === 'string' && typeof value.refName === 'string' &&
    isOidString(value.restoredOid) && isOidString(value.revertedOid)
}

export function stackRestoreMovedRefCount(restore: StackBackupRestore): number {
  return restore.restoredRefs.filter((entry) => entry.restoredOid !== entry.revertedOid).length
}

export function isStackBackupRestore(value: unknown): value is StackBackupRestore {
  return record(value) && typeof value.operationId === 'string' && typeof value.stackId === 'string' &&
    Array.isArray(value.restoredRefs) && value.restoredRefs.every(isStackRestoredRef)
}

export function isStackRestorePointList(value: unknown): value is StackRestorePoint[] {
  return Array.isArray(value) && value.every((point) =>
    record(point) && typeof point.operationId === 'string' &&
    (point.stackId === null || typeof point.stackId === 'string') &&
    (point.writtenAtUnixMs === null || (typeof point.writtenAtUnixMs === 'number' && Number.isFinite(point.writtenAtUnixMs))) &&
    Array.isArray(point.branches) &&
    (point.branches.length > 0 || (record(point.status) && point.status.kind === 'refused' && point.status.reason === 'invalidRef')) &&
    point.branches.every((branch: unknown) => record(branch) &&
      typeof branch.branchName === 'string' && isOidString(branch.targetOid)) &&
    record(point.status) && (point.status.kind === 'restorable' ||
      (point.status.kind === 'refused' && typeof point.status.reason === 'string' &&
        point.status.reason in STACK_RESTORE_POINT_REFUSAL_COPY)))
}

function isStackRefreshedCheckout(value: unknown): value is StackRefreshedCheckout {
  return record(value) && typeof value.branchName === 'string' && typeof value.worktreePath === 'string' &&
    isOidString(value.headOid) && isOidString(value.staleOid)
}

export function isStackCheckoutRefresh(value: unknown): value is StackCheckoutRefresh {
  return record(value) && typeof value.operationId === 'string' && typeof value.stackId === 'string' &&
    Array.isArray(value.refreshedCheckouts) && value.refreshedCheckouts.every(isStackRefreshedCheckout)
}

export const FOREIGN_STACK_TOOLS: readonly ForeignStackTool[] = ['ghStack', 'graphite', 'gitButler']

function isForeignStackTool(value: unknown): value is ForeignStackTool {
  return FOREIGN_STACK_TOOLS.some((tool) => tool === value)
}

function isStackForeignSnapshot(value: unknown): value is StackForeignSnapshot {
  return record(value) && isForeignStackTool(value.tool) && typeof value.location === 'string' &&
    typeof value.detectedFormat === 'string' && typeof value.detectedVersion === 'string' &&
    typeof value.digest === 'string'
}

export function isStackImportPreview(value: unknown): value is StackImportPreview {
  return record(value) && isStackForeignSnapshot(value.snapshot) &&
    Array.isArray(value.stacks) && value.stacks.every(isStack) &&
    Array.isArray(value.unimportable) && Array.isArray(value.membershipChoices) &&
    Array.isArray(value.bindingHints) && Array.isArray(value.frozenBranches)
}

export function orderStackNodes(stack: Pick<Stack, 'nodes' | 'edges'>): StackNode[] {
  const nodeByBranch = new Map(stack.nodes.map((node) => [node.branchName, node]))
  const incoming = new Map<string, number>()
  const children = new Map<string, string[]>()
  stack.nodes.forEach((node) => incoming.set(node.branchName, 0))
  stack.edges.forEach((edge) => {
    if (!nodeByBranch.has(edge.childBranch) || !nodeByBranch.has(edge.parentBranch)) return
    incoming.set(edge.childBranch, (incoming.get(edge.childBranch) ?? 0) + 1)
    const siblings = children.get(edge.parentBranch) ?? []
    siblings.push(edge.childBranch)
    children.set(edge.parentBranch, siblings)
  })
  const queue = stack.nodes.filter((node) => (incoming.get(node.branchName) ?? 0) === 0).map((node) => node.branchName)
  const visited = new Set<string>()
  const order: StackNode[] = []
  while (queue.length > 0) {
    const branchName = queue.shift()
    if (branchName === undefined || visited.has(branchName)) continue
    visited.add(branchName)
    const node = nodeByBranch.get(branchName)
    if (node !== undefined) order.push(node)
    const readyChildren: string[] = []
    for (const child of children.get(branchName) ?? []) {
      const remaining = (incoming.get(child) ?? 0) - 1
      incoming.set(child, remaining)
      if (remaining <= 0) readyChildren.push(child)
    }
    queue.unshift(...readyChildren)
  }
  stack.nodes.forEach((node) => { if (!visited.has(node.branchName)) order.push(node) })
  return order
}

export function orderStackTreeNodes(stack: Stack): StackNode[] {
  return orderStackNodes({ ...stack, edges: stack.edges.filter((edge) => edge.primary) })
}

export function stackRootLabel(stack: Stack): string {
  return stack.edges.filter((edge) => edge.primary && edge.parentBranch === stack.trunkBranch)
    .map((edge) => edge.childBranch).join(', ')
}

export function stackNodeDepth(stack: Stack, branchName: string): number {
  const parents = new Map(stack.edges.filter((edge) => edge.primary)
    .map((edge) => [edge.childBranch, edge.parentBranch]))
  const visited = new Set<string>([branchName])
  let depth = 0
  let parent = parents.get(branchName)
  while (parent !== undefined && parent !== stack.trunkBranch && !visited.has(parent)) {
    visited.add(parent)
    depth += 1
    parent = parents.get(parent)
  }
  return depth
}

export function groupStackPreviewByVerdict(preview: StackPreview): Record<StackNodePreviewVerdict, StackNodePreview[]> {
  const groups: Record<StackNodePreviewVerdict, StackNodePreview[]> = {
    unchanged: [], clean: [], autoResolved: [], needsResolution: [], joinTreeDiverged: [],
    blockedByUpstreamConflict: [],
  }
  preview.nodes.forEach((node) => {
    if (!isStackNodePreviewVerdict(node.verdict)) return
    groups[node.verdict].push(node)
  })
  return groups
}

export function verdictForBranch(preview: StackPreview, branchName: string): StackNodePreviewVerdict {
  return preview.nodes.find((node) => node.branchName === branchName)?.verdict ?? 'unchanged'
}

export function mergeBaseCollapseForBranch(preview: StackPreview, branchName: string): StackMergeBaseCollapse | null {
  return preview.nodes.find((node) => node.branchName === branchName)?.mergeBaseCollapse ?? null
}

export function stackRefToBranchName(refName: string): string {
  return refName.startsWith(REF_HEADS_PREFIX) ? refName.slice(REF_HEADS_PREFIX.length) : refName
}

export function affectedRefForBranch(preview: StackPreview, branchName: string): StackPreview['affectedRefs'][number] | null {
  return preview.affectedRefs.find((ref) => stackRefToBranchName(ref.refName) === branchName) ?? null
}

export function isProvisionalBranch(preview: StackPreview, branchName: string): boolean {
  return STACK_PROVISIONAL_VERDICTS.has(verdictForBranch(preview, branchName))
}

function movingRefs(preview: StackPreview): StackPreview['affectedRefs'] {
  return preview.affectedRefs.filter((ref) => ref.proposedOid !== null && ref.proposedOid !== ref.currentOid)
}

function settledMovingRefs(preview: StackPreview): StackPreview['affectedRefs'] {
  return movingRefs(preview).filter((ref) => !isProvisionalBranch(preview, stackRefToBranchName(ref.refName)))
}

export function stackPreviewMovingRefCount(preview: StackPreview): number {
  return movingRefs(preview).length
}

export function stackPreviewHasConflicts(preview: StackPreview): boolean {
  return preview.nodes.some((node) => node.verdict === 'needsResolution' ||
    node.verdict === 'joinTreeDiverged' || node.verdict === 'blockedByUpstreamConflict')
}

export interface StackNextSteps {
  pushBranches: string[]
  retargetBranches: { branchName: string; targetBranch: string }[]
}

export function computeStackNextSteps(stack: Stack, preview: StackPreview): StackNextSteps {
  const movedBranches = new Set(settledMovingRefs(preview).map((ref) => stackRefToBranchName(ref.refName)))
  const pushBranches = stack.nodes
    .filter((node) => movedBranches.has(node.branchName) && node.providerBinding !== null)
    .map((node) => node.branchName)
  const retargetBranches = stack.edges
    .filter((edge) => edge.primary && movedBranches.has(edge.childBranch))
    .map((edge) => {
      const node = stack.nodes.find((candidate) => candidate.branchName === edge.childBranch)
      if (node?.providerBinding === null || node?.providerBinding === undefined) return null
      if (node.providerBinding.targetBranch === edge.parentBranch) return null
      return { branchName: edge.childBranch, targetBranch: edge.parentBranch }
    })
    .filter((entry): entry is { branchName: string; targetBranch: string } => entry !== null)
  return { pushBranches, retargetBranches }
}

export interface StackUpstreamMergeProbe {
  edge: StackEdge
  upstreamBranch: string
  parentTipOid: string
  forkOid: string
  upstreamTipOid: string
}

// NGG-379: prefers the live ref, so a moved branch changes the probe and its
// key; falls back to the recorded tip when a branch has no live ref (deleted
// after its merge landed) instead of dropping the probe (NGG-379 Major 1).
function resolveProbeTip(
  branchName: string,
  branchTips: ReadonlyMap<string, string>,
  recordedTipByBranch: ReadonlyMap<string, string>,
): string | undefined {
  return branchTips.get(branchName) ?? recordedTipByBranch.get(branchName)
}

interface StackUpstreamMergeScan {
  probes: StackUpstreamMergeProbe[]
  unresolvedEdgeCount: number
}

function scanStackUpstreamMergeProbes(stack: Stack, branchTips: ReadonlyMap<string, string>): StackUpstreamMergeScan {
  const primaryParentEdge = new Map<string, StackEdge>()
  stack.edges.forEach((edge) => { if (edge.primary) primaryParentEdge.set(edge.childBranch, edge) })
  const recordedTipByBranch = new Map(stack.nodes.map((node) => [node.branchName, node.tipOid]))

  const probes: StackUpstreamMergeProbe[] = []
  let unresolvedEdgeCount = 0
  for (const edge of stack.edges) {
    if (!edge.primary) continue
    const parentEdge = primaryParentEdge.get(edge.parentBranch)
    if (parentEdge === undefined) continue
    const parentTipOid = resolveProbeTip(edge.parentBranch, branchTips, recordedTipByBranch)
    const upstreamBranch = parentEdge.parentBranch
    const upstreamTipOid = resolveProbeTip(upstreamBranch, branchTips, recordedTipByBranch)
    if (parentTipOid === undefined || upstreamTipOid === undefined) {
      unresolvedEdgeCount += 1
      continue
    }
    probes.push({ edge, upstreamBranch, parentTipOid, forkOid: parentEdge.forkOid, upstreamTipOid })
  }
  return { probes, unresolvedEdgeCount }
}

export function stackUpstreamMergeProbes(stack: Stack, branchTips: ReadonlyMap<string, string>): StackUpstreamMergeProbe[] {
  return scanStackUpstreamMergeProbes(stack, branchTips).probes
}

// NGG-379: an edge neither its live nor its recorded tip resolves is a
// genuine gap, not a silent drop; the caller surfaces it as an incomplete scan.
export function stackUpstreamMergeUnresolvedEdgeCount(stack: Stack, branchTips: ReadonlyMap<string, string>): number {
  return scanStackUpstreamMergeProbes(stack, branchTips).unresolvedEdgeCount
}

export function stackUpstreamMergeProbeDigest(probe: StackUpstreamMergeProbe): string {
  return `${probe.edge.childBranch}:${probe.parentTipOid}:${probe.forkOid}:${probe.upstreamTipOid}`
}

const STACK_MERGE_KINDS: readonly StackMergeKind[] = ['mergeCommit', 'rebase', 'squash']

function isStackMergeKind(value: unknown): value is StackMergeKind {
  return STACK_MERGE_KINDS.some((kind) => kind === value)
}

function isStackMergePatchPairing(value: unknown): value is StackMergePatchPairing {
  return record(value) && typeof value.branchCommitOid === 'string' && typeof value.upstreamCommitOid === 'string'
}

export function isStackMergeDetection(value: unknown): value is StackMergeDetection {
  if (!record(value)) return false
  if (value.kind === 'notMerged') return true
  if (!isStackMergeKind(value.mergeKind)) return false
  if (!Array.isArray(value.matched) || !value.matched.every(isStackMergePatchPairing)) return false
  if (value.kind === 'merged') return true
  if (value.kind !== 'partiallyMerged') return false
  return Array.isArray(value.unmatchedBranchCommits) && value.unmatchedBranchCommits.every(isOidString)
}

function isStackNavigationLink(value: unknown): value is StackNavigationLink {
  return record(value) && typeof value.branchName === 'string' &&
    (value.changeRequestNumber === null || typeof value.changeRequestNumber === 'number')
}

function isStackNavigationLinkList(value: unknown): value is StackNavigationLink[] {
  return Array.isArray(value) && value.every(isStackNavigationLink)
}

function isStackNavigationPosition(value: unknown): value is StackNavigationPosition {
  return record(value) && typeof value.index === 'number' && typeof value.count === 'number'
}

// see NGG-453: gateOpen is derived by the engine, so the boundary only checks
// its shape here and never recomputes it from the stack record.
export function isStackNavigationJoin(value: unknown): value is StackNavigationJoin {
  return record(value) && typeof value.gateOpen === 'boolean' &&
    isStackNavigationLinkList(value.secondaryParents)
}

export function isStackNavigationView(value: unknown): value is StackNavigationView {
  return record(value) && typeof value.stackId === 'string' &&
    typeof value.branchName === 'string' && isStackNavigationPosition(value.position) &&
    isStackNavigationLinkList(value.parents) && isStackNavigationLinkList(value.children) &&
    (value.join === null || isStackNavigationJoin(value.join))
}

export function stackJoinBranchNames(stack: Stack): string[] {
  const joined = new Set(stack.edges.filter((edge) => !edge.primary).map((edge) => edge.childBranch))
  return [...joined].sort()
}

export type ForeignStackDetection =
  | { kind: 'none' }
  | { kind: 'unsupportedVersion'; tool: ForeignStackTool; detail: string }
  | { kind: 'busy'; tool: ForeignStackTool; detail: string }
  | { kind: 'nothingImportable'; tool: ForeignStackTool; snapshot: StackForeignSnapshot }
  | { kind: 'importable'; tool: ForeignStackTool; preview: StackImportPreview }

export function foreignDetectionDigest(detection: ForeignStackDetection): string | null {
  if (detection.kind === 'importable') return detection.preview.snapshot.digest
  if (detection.kind === 'nothingImportable') return detection.snapshot.digest
  return null
}

export type ForeignStackProbeResult =
  | ForeignStackDetection
  | { kind: 'failed'; tool: ForeignStackTool; error: IpcError }

export interface StackForeignStackSource {
  detect(repoPath: string): Promise<ForeignStackProbeResult[]>
}

export function isStackScopeExclusion(operation: StackOperation, step: StackOperationStep): boolean {
  return step.state === 'skipped' && step.action.kind === 'refUpdate' &&
    step.action.expectedOid === step.action.newOid &&
    step.action.refName === `${REF_HEADS_PREFIX}${step.branchName}` &&
    step.action.backupRef === `${STACK_SCOPE_EXCLUSION_REF_PREFIX}${operation.id}/${step.branchName}`
}

export function skippedStackBranches(operation: StackOperation, stack: Stack | null): { roots: string[]; branches: Set<string> } {
  const excluded = new Set(operation.steps.filter((step) => isStackScopeExclusion(operation, step)).map((step) => step.branchName))
  const roots = [...new Set(operation.steps.filter((step) => step.state === 'skipped' && !excluded.has(step.branchName)).map((step) => step.branchName))]
  const originalTips = new Map<string, string>()
  const finalTips = new Map<string, string>()
  for (const step of [...operation.steps].sort((left, right) => left.ordinal - right.ordinal)) {
    if (step.action.kind !== 'refUpdate') continue
    if (!originalTips.has(step.branchName)) originalTips.set(step.branchName, step.action.expectedOid)
    if (step.state === 'applied') finalTips.set(step.branchName, step.action.newOid)
  }
  const branches = new Set(roots)
  if (stack !== null && stack.id === operation.stackId) {
    const pending = [...roots]
    while (pending.length > 0) {
      const parent = pending.pop()
      for (const edge of stack.edges) {
        if (edge.parentBranch !== parent || branches.has(edge.childBranch) || excluded.has(edge.childBranch)) continue
        const finalTip = finalTips.get(edge.childBranch)
        if (finalTip !== undefined && finalTip !== originalTips.get(edge.childBranch)) continue
        branches.add(edge.childBranch)
        pending.push(edge.childBranch)
      }
    }
  }
  return { roots, branches }
}
