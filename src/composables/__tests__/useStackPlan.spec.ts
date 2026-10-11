import { describe, expect, it } from 'vitest'

import {
  affectedRefForBranch,
  computeStackNextSteps,
  declinedAnchorVerdict,
  foreignDetectionDigest,
  groupStackPreviewByVerdict,
  isStack,
  isStackBackupRestore,
  isStackEdge,
  isStackImportPreview,
  isStackList,
  isStackListingPayload,
  isStackMergeDetection,
  isStackNode,
  isStackNodePreviewVerdict,
  isStackOperation,
  isStackOperationList,
  isStackPreview,
  isStackResolutionProvenance,
  isStackRestorePointList,
  isStackSyntheticAnchorVerdict,
  mergeBaseCollapseForBranch,
  mergeBaseCollapseForOperation,
  orderStackNodes,
  resolutionDetailForBranch,
  resolutionTierForBranch,
  skippedStackBranches,
  stackPreviewHasConflicts,
  stackPreviewMovingRefCount,
  stackRefToBranchName,
  stackRestoreMovedRefCount,
  stackUpstreamMergeProbeDigest,
  stackUpstreamMergeProbes,
  stackUpstreamMergeUnresolvedEdgeCount,
  verdictForBranch,
} from '@/composables/useStackPlan'
import { STACK_ANCHOR_VERDICT_TONES, STACK_NODE_VERDICT_LABELS, STACK_RESOLUTION_TIER_LABELS } from '@/constants/stacks'
import {
  branchTipsFixture,
  diamondPreviewAllVerdicts,
  diamondStackFixture,
  graphiteImportPreviewFixture,
  GRAPHITE_TOOL,
  linearStackFixture,
  mergedDetectionFixture,
  NODE_A_SHA,
  NODE_B_SHA,
  NODE_JOIN_SHA,
  partiallyMergedDetectionFixture,
  providerBinding,
  RESTACKED_B_SHA,
  stackBackupRestoreFixture,
  stackMergeBaseCollapseFixture,
  stackNodeMergeBaseCollapseFixture,
  stackNodePreview,
  stackOperationFixture,
  stackPreviewFixture,
  stackResolutionDetailFixture,
  TRUNK_SHA,
} from '@/tests/support/stackFixtures'

const EXPECTED_MOVED_BRANCH_COUNT = 2
const EXPECTED_UNMOVED_BRANCH_COUNT = 1

describe('useStackPlan type guards', () => {
  it('accepts a well-formed stack and its nodes/edges', () => {
    const stack = diamondStackFixture()
    expect(stack.nodes.length).toBeGreaterThan(0)
    expect(stack.edges.length).toBeGreaterThan(stack.nodes.length - 1)
    expect(isStack(stack)).toBe(true)
    expect(stack.nodes.every(isStackNode)).toBe(true)
    expect(stack.edges.every(isStackEdge)).toBe(true)
    expect(isStackList([stack, linearStackFixture()])).toBe(true)
  })

  it('rejects a malformed stack payload rather than trusting it', () => {
    const stack = diamondStackFixture()
    expect(stack.nodes.length).toBeGreaterThan(0)
    expect(isStack({ ...stack, frozenBranches: undefined })).toBe(true)
    expect(isStack({ ...stack, frozenBranches: ['feature/a', 1] })).toBe(false)
    expect(isStack({ ...stack, displayName: ' ' })).toBe(false)
    expect(isStack({ ...stack, displayName: 3 })).toBe(false)
    expect(isStack({ id: 'x' })).toBe(false)
    expect(isStack(null)).toBe(false)
    expect(isStackNode({ branchName: 'a' })).toBe(false)
    expect(isStackEdge({ childBranch: 'a', parentBranch: 'b', forkOid: 'c' })).toBe(false)
    expect(isStackList([diamondStackFixture(), { id: 'x' }])).toBe(false)
  })

  it('requires the discovery state in a stack listing', () => {
    const payload = { stacks: [diamondStackFixture()], candidates: [], rejected: [], discoveryState: 'available' }
    expect(isStackListingPayload(payload)).toBe(true)
    expect(isStackListingPayload({ stacks: payload.stacks, candidates: payload.candidates, rejected: payload.rejected })).toBe(false)
    expect(isStackListingPayload({ ...payload, discoveryState: 'repositoryUnavailable' })).toBe(true)
  })

  it('validates a preview and an operation from untrusted IPC shapes', () => {
    const preview = diamondPreviewAllVerdicts()
    expect(isStackPreview(preview)).toBe(true)
    expect(isStackPreview({ stackId: 'x', affectedRefs: [], nodes: [{ branchName: 'a', verdict: 'not-a-verdict' }] })).toBe(false)
    expect(isStackPreview({ stackId: 'x', affectedRefs: [{ refName: 'r' }], nodes: [] })).toBe(false)
    expect(isStackOperation(stackOperationFixture())).toBe(true)
    expect(isStackOperation({ id: 'x' })).toBe(false)
    expect(isStackOperationList([stackOperationFixture()])).toBe(true)
    expect(isStackOperationList([stackOperationFixture(), { id: 'x' }])).toBe(false)
  })

  it('reads back the resolution tier the journal recorded for each branch, exercising every tier', () => {
    const operation = stackOperationFixture()
    const journalled = operation.steps.filter((step) => step.resolution !== null)
    const expectedTierCount = Object.keys(STACK_RESOLUTION_TIER_LABELS).length
    expect(expectedTierCount).toBeGreaterThan(1)
    expect(journalled.length).toBeGreaterThanOrEqual(expectedTierCount)
    expect(new Set(journalled.map((step) => step.resolution)).size).toBe(expectedTierCount)
    journalled.forEach((step) => {
      expect(resolutionTierForBranch(operation, step.branchName)).toBe(step.resolution)
    })
    expect(resolutionTierForBranch(operation, 'feature/never-journalled')).toBeNull()
  })

  it('reads back the resolution detail the journal recorded only for branches that have one', () => {
    const operation = stackOperationFixture()
    const withDetail = operation.steps.filter((step) => step.resolutionDetail !== null && step.resolutionDetail !== undefined)
    const withoutDetail = operation.steps.filter((step) => step.resolutionDetail === null || step.resolutionDetail === undefined)
    expect(withDetail.length).toBeGreaterThan(0)
    expect(withoutDetail.length).toBeGreaterThan(0)
    withDetail.forEach((step) => {
      expect(resolutionDetailForBranch(operation, step.branchName)).toEqual(step.resolutionDetail)
    })
    withoutDetail.forEach((step) => {
      expect(resolutionDetailForBranch(operation, step.branchName)).toBeNull()
    })
    expect(resolutionDetailForBranch(operation, 'feature/never-journalled')).toBeNull()
    const structural = withDetail[0]
    expect(structural).toBeDefined()
    if (structural === undefined) return
    const later = { ...structural, ordinal: structural.ordinal + operation.steps.length, resolution: 'cherryPick' as const, resolutionDetail: null }
    expect(resolutionDetailForBranch({ ...operation, steps: [...operation.steps, later] }, structural.branchName)).toBeNull()
  })

  it('accepts the modelled resolution provenance kinds and rejects anything else', () => {
    const provenances = ['automatic', 'humanApproved'] as const
    expect(provenances.length).toBeGreaterThan(1)
    provenances.forEach((provenance) => {
      expect(isStackResolutionProvenance(provenance)).toBe(true)
    })
    expect(isStackResolutionProvenance('humanReviewed')).toBe(false)
    expect(isStackResolutionProvenance(null)).toBe(false)
    expect(isStackResolutionProvenance(undefined)).toBe(false)
  })

  it('reads back the merge base collapse the operation journalled for each branch', () => {
    const journalled = [stackNodeMergeBaseCollapseFixture('feature/c')]
    expect(journalled.length).toBeGreaterThan(0)
    const operation = stackOperationFixture({ mergeBaseCollapses: journalled })
    expect(isStackOperation(operation)).toBe(true)
    journalled.forEach((entry) => {
      expect(mergeBaseCollapseForOperation(operation, entry.branchName)).toEqual(entry.collapse)
    })
    expect(mergeBaseCollapseForOperation(operation, 'feature/never-collapsed')).toBeNull()
    expect(mergeBaseCollapseForOperation(stackOperationFixture(), 'feature/c')).toBeNull()
  })

  // see NGG-427: a declined anchor and a plain conflict differ only here.
  it('names the declined synthetic anchor verdicts and reports nothing for the recovered one', () => {
    const declined = [
      'declinedUpstreamPartiallyMerged',
      'declinedUpstreamRebaseMerged',
      'declinedForkPatchUnpaired',
    ] as const
    const failedToneCount = Object.values(STACK_ANCHOR_VERDICT_TONES).filter((tone) => tone === 'danger').length
    expect(failedToneCount).toBeGreaterThan(0)
    expect(declined).toHaveLength(failedToneCount)
    declined.forEach((anchorVerdict) => {
      expect(isStackSyntheticAnchorVerdict(anchorVerdict)).toBe(true)
      const collapse = stackMergeBaseCollapseFixture({ recoveredAnchorOid: null, anchorVerdict })
      expect(declinedAnchorVerdict(collapse)).toBe(anchorVerdict)
      expect(isStackPreview(stackPreviewFixture('x', [stackNodePreview('a', 'needsResolution', collapse)]))).toBe(true)
      expect(isStackOperation(stackOperationFixture({
        mergeBaseCollapses: [stackNodeMergeBaseCollapseFixture('a', { recoveredAnchorOid: null, anchorVerdict })],
      }))).toBe(true)
    })
    expect(declinedAnchorVerdict(stackMergeBaseCollapseFixture())).toBeNull()
    expect(declinedAnchorVerdict(stackMergeBaseCollapseFixture({ anchorVerdict: 'unrecorded' }))).toBeNull()
    expect(declinedAnchorVerdict(null)).toBeNull()
    expect(isStackSyntheticAnchorVerdict('declined')).toBe(false)
  })

  it('rejects an operation whose journalled merge base collapse is malformed or missing', () => {
    const operation = stackOperationFixture({ mergeBaseCollapses: [stackNodeMergeBaseCollapseFixture('feature/c')] })
    const withoutCollapses: Record<string, unknown> = { ...operation }
    delete withoutCollapses.mergeBaseCollapses
    expect(isStackOperation(withoutCollapses)).toBe(false)
    expect(isStackOperation({ ...operation, mergeBaseCollapses: [{ branchName: 'feature/c' }] })).toBe(false)
    const withoutVerdict: Record<string, unknown> = { ...stackMergeBaseCollapseFixture() }
    delete withoutVerdict.anchorVerdict
    expect(isStackOperation({
      ...operation,
      mergeBaseCollapses: [{ branchName: 'feature/c', collapse: withoutVerdict }],
    })).toBe(false)
    expect(isStackOperation({ ...operation, mergeBaseCollapses: [] })).toBe(true)
  })

  it('rejects an operation step whose resolution tier is not a modelled variant', () => {
    const operation = stackOperationFixture()
    expect(operation.steps.length).toBeGreaterThan(0)
    const [first] = operation.steps
    expect(isStackOperation({ ...operation, steps: [{ ...first, resolution: 'handResolved' }] })).toBe(false)
    expect(isStackOperation({ ...operation, steps: [{ ...first, resolution: null }] })).toBe(true)
  })

  it('rejects malformed or mismatched resolution detail and accepts a valid structural one', () => {
    const operation = stackOperationFixture()
    const detailed = operation.steps.find((step) => step.resolutionDetail !== null && step.resolutionDetail !== undefined)
    expect(detailed).toBeDefined()
    if (detailed === undefined) return
    expect(isStackOperation({
      ...operation,
      steps: [{ ...detailed, resolutionDetail: { ...detailed.resolutionDetail, provenance: 'humanReviewed' } }],
    })).toBe(false)
    expect(isStackOperation({
      ...operation,
      steps: [{ ...detailed, resolutionDetail: { provenance: 'automatic' } }],
    })).toBe(false)
    expect(isStackOperation({ ...operation, steps: [{ ...detailed, resolutionDetail: null }] })).toBe(false)
    expect(isStackOperation({ ...operation, steps: [{ ...detailed, resolutionDetail: undefined }] })).toBe(false)
    expect(isStackOperation({ ...operation, steps: [{ ...detailed, resolution: 'cherryPick' }] })).toBe(false)
    expect(isStackOperation({ ...operation, steps: [{ ...detailed, resolution: 'syntheticAnchor' }] })).toBe(false)
    expect(isStackOperation({ ...operation, steps: [{ ...detailed, resolution: null }] })).toBe(false)
    expect(isStackOperation({ ...operation, steps: [{ ...detailed, resolutionDetail: { ...detailed.resolutionDetail, engineVersion: -1 } }] })).toBe(false)
    expect(isStackOperation({ ...operation, steps: [{ ...detailed, resolutionDetail: { ...detailed.resolutionDetail, engineVersion: 1.5 } }] })).toBe(false)
    expect(isStackOperation({
      ...operation,
      steps: [{ ...detailed, resolutionDetail: stackResolutionDetailFixture({ provenance: 'automatic' }) }],
    })).toBe(true)
  })

  it('validates a node preview whose merge base collapse is present, absent or malformed', () => {
    const collapse = stackMergeBaseCollapseFixture()
    const withCollapse = stackPreviewFixture('x', [stackNodePreview('a', 'autoResolved', collapse)])
    const withoutCollapse = stackPreviewFixture('x', [stackNodePreview('a', 'clean')])
    expect(isStackPreview(withCollapse)).toBe(true)
    expect(isStackPreview(withoutCollapse)).toBe(true)
    expect(
      isStackPreview({
        ...withCollapse,
        nodes: [{ branchName: 'a', verdict: 'autoResolved', mergeBaseCollapse: { forkOid: 'f' } }],
      }),
    ).toBe(false)
    expect(
      isStackPreview({
        ...withCollapse,
        nodes: [{ branchName: 'a', verdict: 'autoResolved', mergeBaseCollapse: 'not-an-object' }],
      }),
    ).toBe(false)
  })

  it('counts only the restored refs whose oid actually changed', () => {
    const operationId = stackOperationFixture().id
    const movedBranches = ['feature/b', 'feature/c']
    const unmovedBranches = ['feature/a']
    expect(movedBranches).toHaveLength(EXPECTED_MOVED_BRANCH_COUNT)
    expect(unmovedBranches).toHaveLength(EXPECTED_UNMOVED_BRANCH_COUNT)
    const restore = stackBackupRestoreFixture(operationId, movedBranches, unmovedBranches)
    expect(restore.restoredRefs).toHaveLength(EXPECTED_MOVED_BRANCH_COUNT + EXPECTED_UNMOVED_BRANCH_COUNT)
    expect(stackRestoreMovedRefCount(restore)).toBe(movedBranches.length)
    expect(stackRestoreMovedRefCount(stackBackupRestoreFixture(operationId, [], unmovedBranches))).toBe(0)
    expect(stackRestoreMovedRefCount(stackBackupRestoreFixture(operationId, movedBranches))).toBe(movedBranches.length)
  })

  it('validates a backup restore and rejects one whose restored refs are malformed', () => {
    const operationId = stackOperationFixture().id
    const restore = stackBackupRestoreFixture(operationId, ['feature/b', 'feature/c'])
    expect(restore.restoredRefs.length).toBeGreaterThan(1)
    expect(isStackBackupRestore(restore)).toBe(true)
    expect(isStackBackupRestore({ ...restore, restoredRefs: [{ ...restore.restoredRefs[0], restoredOid: null }] })).toBe(false)
    expect(isStackBackupRestore({ ...restore, restoredRefs: [{ branchName: 'feature/b' }] })).toBe(false)
    expect(isStackBackupRestore({ operationId, stackId: restore.stackId })).toBe(false)
  })

  it('accepts an invalid-ref restore point with no branches and rejects any other empty point', () => {
    const invalidRef = {
      operationId: 'restack-op-..', stackId: null, branches: [], writtenAtUnixMs: null,
      status: { kind: 'refused', reason: 'invalidRef' },
    }
    const restorable = {
      operationId: stackOperationFixture().id, stackId: stackOperationFixture().stackId,
      branches: [{ branchName: 'feature/b', targetOid: NODE_B_SHA }], writtenAtUnixMs: null,
      status: { kind: 'restorable' },
    }
    const points = [invalidRef, restorable]
    expect(points).toHaveLength(2)
    expect(isStackRestorePointList(points)).toBe(true)
    expect(isStackRestorePointList([{ ...invalidRef, status: { kind: 'refused', reason: 'stackChanged' } }])).toBe(false)
    expect(isStackRestorePointList([{ ...restorable, branches: [] }])).toBe(false)
    expect(isStackRestorePointList([{ ...restorable, status: { kind: 'refused', reason: 'checkoutStale' } }])).toBe(true)
    expect(isStackRestorePointList([{ ...restorable, status: { kind: 'refused', reason: 'checkoutStaleUnrefreshable' } }])).toBe(true)
  })

  it('rejects a stack whose provenance or operation state kind is not a modelled variant', () => {
    const nativeStack = diamondStackFixture()
    expect(isStack(nativeStack)).toBe(true)
    expect(isStack({ ...nativeStack, provenance: { kind: 'unmodelledKind' } })).toBe(false)
    expect(isStack({ ...nativeStack, provenance: { kind: 'imported', record: { snapshot: { tool: 'unmodelledTool' } } } })).toBe(false)
    expect(isStackOperation({ ...stackOperationFixture(), state: { kind: 'unmodelledState' } })).toBe(false)
  })

  it('requires the foreign snapshot on an import preview', () => {
    const preview = graphiteImportPreviewFixture()
    expect(isStackImportPreview(preview)).toBe(true)
    expect(isStackImportPreview({ ...preview, snapshot: undefined })).toBe(false)
    expect(isStackImportPreview({ ...preview, stacks: [{ id: 'x' }] })).toBe(false)
  })

  it('accepts exactly the declared verdicts', () => {
    const declared = Object.keys(STACK_NODE_VERDICT_LABELS)
    expect(declared.length).toBeGreaterThan(1)
    declared.forEach((verdict) => { expect(isStackNodePreviewVerdict(verdict)).toBe(true) })
    expect(isStackNodePreviewVerdict('not-a-verdict')).toBe(false)
  })
})

describe('orderStackNodes', () => {
  it('orders a diamond topologically with the join after both of its parents', () => {
    const stack = diamondStackFixture()
    const order = orderStackNodes(stack).map((node) => node.branchName)
    expect(order).toHaveLength(stack.nodes.length)
    expect(new Set(order).size).toBe(stack.nodes.length)
    expect(order.indexOf('feature/a')).toBeLessThan(order.indexOf('feature/b'))
    expect(order.indexOf('feature/a')).toBeLessThan(order.indexOf('feature/c'))
    expect(order.indexOf('feature/b')).toBeLessThan(order.indexOf('feature/join'))
    expect(order.indexOf('feature/c')).toBeLessThan(order.indexOf('feature/join'))
    expect(order.indexOf('feature/join')).toBeLessThan(order.indexOf('feature/d'))
  })

  it('gives the join exactly one primary parent and one secondary parent', () => {
    const stack = diamondStackFixture()
    const joinEdges = stack.edges.filter((edge) => edge.childBranch === 'feature/join')
    expect(joinEdges).toHaveLength(2)
    expect(joinEdges.filter((edge) => edge.primary)).toHaveLength(1)
    stack.nodes.forEach((node) => {
      const primaries = stack.edges.filter((edge) => edge.childBranch === node.branchName && edge.primary)
      expect(primaries).toHaveLength(1)
    })
  })

  it('falls back to appending unreached nodes instead of throwing on a cyclic input', () => {
    const stack = linearStackFixture({
      nodes: [
        { branchName: 'x', tipOid: NODE_A_SHA, providerBinding: null },
        { branchName: 'y', tipOid: NODE_B_SHA, providerBinding: null },
      ],
      edges: [
        { childBranch: 'x', parentBranch: 'y', forkOid: NODE_A_SHA, primary: true },
        { childBranch: 'y', parentBranch: 'x', forkOid: NODE_B_SHA, primary: true },
      ],
    })
    expect(() => orderStackNodes(stack)).not.toThrow()
    expect(orderStackNodes(stack).map((node) => node.branchName).sort()).toEqual(['x', 'y'])
  })
})

describe('groupStackPreviewByVerdict / verdictForBranch', () => {
  it('populates every declared verdict from a single diamond preview', () => {
    const preview = diamondPreviewAllVerdicts()
    const declared = Object.keys(STACK_NODE_VERDICT_LABELS)
    const groups = groupStackPreviewByVerdict(preview)
    expect(Object.keys(groups)).toHaveLength(declared.length)
    const populated = Object.values(groups).filter((nodes) => nodes.length > 0)
    expect(populated).toHaveLength(declared.length)
    expect(groups.unchanged.map((node) => node.branchName)).toContain('feature/a')
    expect(groups.clean.map((node) => node.branchName)).toContain('feature/b')
    expect(groups.autoResolved.map((node) => node.branchName)).toContain('feature/c')
    expect(groups.needsResolution.map((node) => node.branchName)).toContain('feature/join')
    expect(groups.blockedByUpstreamConflict.map((node) => node.branchName)).toContain('feature/d')
    expect(verdictForBranch(preview, 'feature/b')).toBe('clean')
    expect(verdictForBranch(preview, 'unknown-branch')).toBe('unchanged')
    expect(stackPreviewHasConflicts(preview)).toBe(true)
  })

  it('reports the merge base collapse only for the branch that carries one', () => {
    const preview = diamondPreviewAllVerdicts()
    const collapsed = preview.nodes.filter((node) => node.mergeBaseCollapse !== null)
    expect(collapsed).toHaveLength(1)
    expect(collapsed[0]?.branchName).toBe('feature/c')
    expect(mergeBaseCollapseForBranch(preview, 'feature/c')).toEqual(collapsed[0]?.mergeBaseCollapse)
    expect(mergeBaseCollapseForBranch(preview, 'feature/b')).toBeNull()
    expect(mergeBaseCollapseForBranch(preview, 'unknown-branch')).toBeNull()
  })

  it('drops a node whose verdict is not a declared verdict', () => {
    const preview = diamondPreviewAllVerdicts()
    const poisoned = { ...preview, nodes: [...preview.nodes, stackNodePreview('feature/x', 'shipIt' as never)] }
    const grouped = groupStackPreviewByVerdict(poisoned)
    const total = Object.values(grouped).reduce((sum, nodes) => sum + nodes.length, 0)
    expect(poisoned.nodes.length).toBeGreaterThan(preview.nodes.length)
    expect(total).toBe(preview.nodes.length)
  })

  it('counts moving refs only where the proposed oid differs from current and is not null', () => {
    const preview = diamondPreviewAllVerdicts()
    const count = stackPreviewMovingRefCount(preview)
    expect(preview.affectedRefs.length).toBeGreaterThan(0)
    expect(count).toBeGreaterThan(0)
    expect(count).toBeLessThan(preview.affectedRefs.length)
    const excluded = preview.affectedRefs.filter((ref) => ref.proposedOid === null || ref.proposedOid === ref.currentOid)
    expect(excluded.length).toBe(preview.affectedRefs.length - count)
    expect(excluded.some((ref) => ref.proposedOid === null)).toBe(true)
    expect(excluded.some((ref) => ref.proposedOid === ref.currentOid)).toBe(true)
  })

  it('resolves an affected ref back to its branch', () => {
    const preview = diamondPreviewAllVerdicts()
    expect(stackRefToBranchName('refs/heads/feature/b')).toBe('feature/b')
    expect(stackRefToBranchName('feature/b')).toBe('feature/b')
    expect(affectedRefForBranch(preview, 'feature/b')?.refName).toBe('refs/heads/feature/b')
    expect(affectedRefForBranch(preview, 'feature/missing')).toBeNull()
  })
})

describe('computeStackNextSteps', () => {
  it('pushes every moved bound node and retargets only along primary edges', () => {
    const stack = diamondStackFixture()
    const preview = diamondPreviewAllVerdicts()
    const boundBranches = stack.nodes.filter((node) => node.providerBinding !== null).map((node) => node.branchName)
    expect(boundBranches.length).toBeGreaterThan(1)

    const steps = computeStackNextSteps(stack, preview)

    expect(steps.pushBranches).toEqual(['feature/b', 'feature/c', 'feature/join'])
    expect(steps.retargetBranches).toEqual([
      { branchName: 'feature/b', targetBranch: 'feature/a' },
      { branchName: 'feature/join', targetBranch: 'feature/b' },
    ])
    const secondaryParents = stack.edges.filter((edge) => !edge.primary).map((edge) => edge.parentBranch)
    expect(secondaryParents.length).toBeGreaterThan(0)
    secondaryParents.forEach((parentBranch) => {
      expect(steps.retargetBranches.some((entry) => entry.targetBranch === parentBranch)).toBe(false)
    })
  })

  it('reports no next steps when nothing moved', () => {
    const stack = diamondStackFixture()
    const unchanged = stackPreviewFixture(stack.id, stack.nodes.map((node) => stackNodePreview(node.branchName, 'unchanged')))
    const steps = computeStackNextSteps(stack, unchanged)
    expect(unchanged.nodes.length).toBeGreaterThan(0)
    expect(unchanged.affectedRefs).toHaveLength(stack.nodes.length)
    expect(unchanged.affectedRefs.every((ref) => ref.proposedOid === ref.currentOid)).toBe(true)
    expect(steps.pushBranches).toHaveLength(0)
    expect(steps.retargetBranches).toHaveLength(0)
  })

  it('excludes a bound node blocked by an upstream conflict from push next-steps', () => {
    const stack = diamondStackFixture({
      nodes: diamondStackFixture().nodes.map((node) =>
        node.branchName === 'feature/d' ? { ...node, providerBinding: providerBinding(104, 'feature/join') } : node),
    })
    const preview = diamondPreviewAllVerdicts()
    const blockedNode = preview.nodes.find((node) => node.verdict === 'blockedByUpstreamConflict')
    expect(blockedNode?.branchName).toBe('feature/d')
    const boundBlockedNode = stack.nodes.find((node) => node.branchName === blockedNode?.branchName)
    expect(boundBlockedNode?.providerBinding).not.toBeNull()

    const steps = computeStackNextSteps(stack, preview)

    expect(steps.pushBranches.length).toBeGreaterThan(0)
    expect(steps.pushBranches).not.toContain('feature/d')
  })
})

describe('carried provisional tips', () => {
  const CARRIED_BRANCH = 'feature/d'
  const CARRIED_TIP_SHA = 'c'.repeat(40)

  function carriedPreview() {
    const preview = diamondPreviewAllVerdicts()
    return {
      ...preview,
      affectedRefs: preview.affectedRefs.map((ref) =>
        stackRefToBranchName(ref.refName) === CARRIED_BRANCH ? { ...ref, proposedOid: CARRIED_TIP_SHA } : ref),
    }
  }

  it('never offers a push or retarget for a carried node with a provisional proposed oid', () => {
    const stack = diamondStackFixture({
      nodes: diamondStackFixture().nodes.map((node) =>
        node.branchName === CARRIED_BRANCH ? { ...node, providerBinding: providerBinding(104, 'feature/b') } : node),
    })
    const preview = carriedPreview()
    const carried = preview.affectedRefs.filter((ref) => ref.proposedOid === CARRIED_TIP_SHA)
    expect(carried).toHaveLength(1)
    expect(verdictForBranch(preview, CARRIED_BRANCH)).toBe('blockedByUpstreamConflict')

    const steps = computeStackNextSteps(stack, preview)

    expect(steps.pushBranches.length).toBeGreaterThan(0)
    expect(steps.pushBranches).not.toContain(CARRIED_BRANCH)
    expect(steps.retargetBranches.some((entry) => entry.branchName === CARRIED_BRANCH)).toBe(false)
  })

  it('counts a carried provisional move because apply moves that ref', () => {
    const preview = carriedPreview()
    const carried = preview.affectedRefs.filter((ref) => ref.proposedOid === CARRIED_TIP_SHA)
    expect(carried).toHaveLength(1)
    expect(stackPreviewMovingRefCount(preview))
      .toBe(stackPreviewMovingRefCount(diamondPreviewAllVerdicts()) + carried.length)
  })
})

describe('stackUpstreamMergeProbes', () => {
  const DIAMOND_PROBE_CHILDREN = ['feature/b', 'feature/c', 'feature/join', 'feature/d']

  it('probes each primary edge whose parent has a primary parent of its own', () => {
    const stack = diamondStackFixture()
    const probes = stackUpstreamMergeProbes(stack, branchTipsFixture())

    expect(probes.map((probe) => probe.edge.childBranch)).toEqual(DIAMOND_PROBE_CHILDREN)
    expect(stack.nodes.length).toBeGreaterThan(probes.length)
    probes.forEach((probe) => { expect(probe.edge.primary).toBe(true) })
    const bProbe = probes.find((probe) => probe.edge.childBranch === 'feature/b')
    expect(bProbe?.upstreamBranch).toBe(stack.trunkBranch)
    expect(bProbe?.upstreamTipOid).toBe(TRUNK_SHA)
    const joinProbe = probes.find((probe) => probe.edge.childBranch === 'feature/join')
    expect(joinProbe?.upstreamBranch).toBe('feature/a')
    expect(joinProbe?.parentTipOid).toBe(NODE_B_SHA)
    expect(joinProbe?.upstreamTipOid).toBe(NODE_A_SHA)
    const descendantProbe = probes.find((probe) => probe.edge.childBranch === 'feature/d')
    expect(descendantProbe?.parentTipOid).toBe(NODE_JOIN_SHA)
  })

  it('reads every probed tip from the live branch map, never from the recorded node tip', () => {
    const stack = diamondStackFixture()
    const recordedTip = stack.nodes.find((node) => node.branchName === 'feature/b')?.tipOid ?? null
    expect(recordedTip).toBe(NODE_B_SHA)
    expect(RESTACKED_B_SHA).not.toBe(recordedTip)

    const probes = stackUpstreamMergeProbes(stack, branchTipsFixture({ 'feature/b': RESTACKED_B_SHA }))
    const movedAsParent = probes.filter((probe) => probe.edge.parentBranch === 'feature/b')
    const movedAsUpstream = probes.filter((probe) => probe.upstreamBranch === 'feature/b')

    expect(probes.map((probe) => probe.edge.childBranch)).toEqual(DIAMOND_PROBE_CHILDREN)
    expect(movedAsParent.length + movedAsUpstream.length).toBeGreaterThan(1)
    movedAsParent.forEach((probe) => { expect(probe.parentTipOid).toBe(RESTACKED_B_SHA) })
    movedAsUpstream.forEach((probe) => { expect(probe.upstreamTipOid).toBe(RESTACKED_B_SHA) })
    expect(probes.every((probe) => probe.parentTipOid !== recordedTip && probe.upstreamTipOid !== recordedTip)).toBe(true)
  })

  it('skips edges whose branch tips are unknown', () => {
    const stack = diamondStackFixture()
    const allTips = branchTipsFixture()
    const withoutTrunk = branchTipsFixture()
    withoutTrunk.delete(stack.trunkBranch)

    const withTrunk = stackUpstreamMergeProbes(stack, allTips)
    const trunkless = stackUpstreamMergeProbes(stack, withoutTrunk)

    expect(withTrunk.length).toBeGreaterThan(trunkless.length)
    expect(trunkless.length).toBeGreaterThan(0)
    expect(trunkless.every((probe) => probe.upstreamBranch !== stack.trunkBranch)).toBe(true)
  })

  it('finds nothing to probe in a single-node stack', () => {
    const stack = linearStackFixture()
    expect(stack.nodes).toHaveLength(1)
    expect(stackUpstreamMergeProbes(stack, branchTipsFixture())).toHaveLength(0)
  })

  it('falls back to the recorded node tip when a parent branch has no live ref, and still probes past it', () => {
    const stack = diamondStackFixture()
    const tipsWithoutDeletedParent = branchTipsFixture()
    tipsWithoutDeletedParent.delete('feature/a')

    const probes = stackUpstreamMergeProbes(stack, tipsWithoutDeletedParent)

    expect(probes.map((probe) => probe.edge.childBranch)).toEqual(DIAMOND_PROBE_CHILDREN)
    const bProbe = probes.find((probe) => probe.edge.childBranch === 'feature/b')
    const cProbe = probes.find((probe) => probe.edge.childBranch === 'feature/c')
    const joinProbe = probes.find((probe) => probe.edge.childBranch === 'feature/join')
    expect(bProbe?.parentTipOid).toBe(NODE_A_SHA)
    expect(cProbe?.parentTipOid).toBe(NODE_A_SHA)
    expect(joinProbe?.upstreamTipOid).toBe(NODE_A_SHA)
    expect(stackUpstreamMergeUnresolvedEdgeCount(stack, tipsWithoutDeletedParent)).toBe(0)
  })

  it('counts an edge as unresolved only when neither the live nor the recorded tip exists', () => {
    const stack = diamondStackFixture()
    const withoutTrunk = branchTipsFixture()
    withoutTrunk.delete(stack.trunkBranch)

    expect(stackUpstreamMergeUnresolvedEdgeCount(stack, branchTipsFixture())).toBe(0)
    expect(stackUpstreamMergeUnresolvedEdgeCount(stack, withoutTrunk)).toBeGreaterThan(0)
  })
})

describe('stackUpstreamMergeProbeDigest', () => {
  it('changes for every probe whose tips moved and stays stable for the rest', () => {
    const stack = diamondStackFixture()
    const before = stackUpstreamMergeProbes(stack, branchTipsFixture())
    const after = stackUpstreamMergeProbes(stack, branchTipsFixture({ 'feature/a': RESTACKED_B_SHA }))

    expect(before.length).toBe(after.length)
    expect(before.length).toBeGreaterThan(1)
    const beforeDigests = before.map(stackUpstreamMergeProbeDigest)
    const afterDigests = after.map(stackUpstreamMergeProbeDigest)
    expect(new Set(beforeDigests).size).toBe(before.length)
    const changed = before
      .filter((probe, index) => beforeDigests[index] !== afterDigests[index])
      .map((probe) => probe.edge.childBranch)

    expect(changed).toEqual(['feature/b', 'feature/c', 'feature/join'])
  })
})

describe('isStackMergeDetection', () => {
  it('accepts the modelled verdicts and rejects unmodelled or malformed payloads', () => {
    const accepted: unknown[] = [{ kind: 'notMerged' }, mergedDetectionFixture(), partiallyMergedDetectionFixture()]
    const rejected: unknown[] = [
      null,
      { kind: 'mergedByProvider', mergeKind: 'squash', matched: [] },
      { kind: 'merged', mergeKind: 'cherryPick', matched: [] },
      { kind: 'merged', matched: [] },
      { kind: 'merged', mergeKind: 'squash', matched: [{ branchCommitOid: NODE_A_SHA }] },
      { kind: 'partiallyMerged', mergeKind: 'rebase', matched: [] },
    ]

    expect(accepted.length).toBeGreaterThan(2)
    expect(rejected.length).toBeGreaterThan(accepted.length)
    accepted.forEach((value) => { expect(isStackMergeDetection(value)).toBe(true) })
    rejected.forEach((value) => { expect(isStackMergeDetection(value)).toBe(false) })
  })
})

describe('foreignDetectionDigest', () => {
  it('reads the digest from an importable detection and reports none for a quiet one', () => {
    const preview = graphiteImportPreviewFixture()
    expect(foreignDetectionDigest({ kind: 'importable', tool: GRAPHITE_TOOL, preview })).toBe(preview.snapshot.digest)
    expect(foreignDetectionDigest({ kind: 'nothingImportable', tool: GRAPHITE_TOOL, snapshot: preview.snapshot })).toBe(preview.snapshot.digest)
    expect(foreignDetectionDigest({ kind: 'none' })).toBeNull()
    expect(foreignDetectionDigest({ kind: 'busy', tool: GRAPHITE_TOOL, detail: 'rebase in progress' })).toBeNull()
  })
})


describe('skippedStackBranches', () => {
  it.each(['applied', 'pending', 'rolledBack'] as const)('uses the final applied tip after a descendant restore (%s)', (restoreState) => {
    const operation = stackOperationFixture()
    expect(operation.steps.length).toBeGreaterThan(0)
    const root = operation.steps.find((step) => step.branchName === 'feature/b')
    const descendant = operation.steps.find((step) => step.branchName === 'feature/join')
    if (root === undefined || root.action.kind !== 'refUpdate' || descendant === undefined || descendant.action.kind !== 'refUpdate') {
      throw new Error('Missing root and descendant ref updates')
    }
    root.state = 'skipped'
    root.action.newOid = root.action.expectedOid
    operation.steps.push({
      ...descendant, ordinal: operation.steps.length, state: restoreState, resolution: null, resolutionDetail: null,
      action: { ...descendant.action, expectedOid: descendant.action.newOid, newOid: descendant.action.expectedOid },
    })
    operation.steps.reverse()
    const stack = diamondStackFixture()
    expect(stack.edges.length).toBeGreaterThan(0)
    const result = skippedStackBranches(operation, stack)
    expect(result.roots).toEqual(['feature/b'])
    expect([...result.branches]).toEqual(restoreState === 'applied'
      ? ['feature/b', 'feature/join', 'feature/d'] : ['feature/b'])
  })
})
