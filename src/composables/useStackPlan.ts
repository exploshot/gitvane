import { STACK_SCOPE_EXCLUSION_REF_PREFIX } from '@/constants/stackView';
import { isRecord as record } from '@/composables/validation';
import type { ForeignStackTool, IpcError, Stack, StackEdge, StackForeignSnapshot, StackImportPreview, StackMergeBaseCollapse, StackMergeDetection, StackMergePatchPairing, StackNavigationJoin, StackNavigationLink, StackNavigationPosition, StackNavigationView, StackNode, StackNodePreview, StackNodePreviewVerdict, StackOperation, StackOperationStep, StackPreview } from '@/types/generated/bindings';
import { STACK_PROVISIONAL_VERDICTS } from '@/constants/stacks';
import { LOCAL_BRANCH_REF_PREFIX } from '@/constants/gitRefs';
import { isOidString, isStackNodePreviewVerdict, isStackMergeKind } from '@/composables/stackPlanValidation';

export * from '@/composables/stackPlanValidation'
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
  return refName.startsWith(LOCAL_BRANCH_REF_PREFIX) ? refName.slice(LOCAL_BRANCH_REF_PREFIX.length) : refName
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
  detect(repoPath: string, current?: () => boolean): Promise<ForeignStackProbeResult[]>
}

export function isStackScopeExclusion(operation: StackOperation, step: StackOperationStep): boolean {
  return step.state === 'skipped' && step.action.kind === 'refUpdate' &&
    step.action.expectedOid === step.action.newOid &&
    step.action.refName === `${LOCAL_BRANCH_REF_PREFIX}${step.branchName}` &&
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
