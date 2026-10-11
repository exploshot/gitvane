import { isRecord as record } from '@/composables/validation';
import type { ForeignStackTool, Stack, StackBackupRestore, StackCheckoutRefresh, StackEdge, StackForeignSnapshot, StackImportPreview, StackMergeBaseCollapse, StackMergeKind, StackNode, StackNodeMergeBaseCollapse, StackNodePreview, StackNodeOutcome, StackReconciliation, StackNodePreviewVerdict, StackOperation, StackOperationState, StackOperationStep, StackPreview, StackPreviewEdge, StackProvenance, StackRefreshedCheckout, StackResolutionDetail, StackResolutionProvenance, StackResolutionTier, StackRestoredRef, StackRestorePoint, StackSyntheticAnchorVerdict } from '@/types/generated/bindings';
import { STACK_RESTORE_POINT_REFUSAL_COPY } from '@/constants/stacks';


export const REF_HEADS_PREFIX = 'refs/heads/'

export function isOidString(value: unknown): value is string {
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


const STACK_MERGE_KINDS: readonly StackMergeKind[] = ['mergeCommit', 'rebase', 'squash']

export function isStackMergeKind(value: unknown): value is StackMergeKind {
  return STACK_MERGE_KINDS.some((kind) => kind === value)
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

