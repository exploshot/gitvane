import type {
  ForeignStackTool,
  Stack,
  StackBackupRestore,
  StackCheckoutRefresh,
  StackEdge,
  StackForeignSnapshot,
  StackImportOutcome,
  StackImportPreview,
  StackMergeBaseCollapse,
  StackMergeDetection,
  StackNode,
  StackNodeMergeBaseCollapse,
  StackNodePreview,
  StackNodePreviewVerdict,
  StackOperation,
  StackOperationStep,
  StackPause,
  StackPreview,
  StackProviderBinding,
  StackResolutionDetail,
  StackRestoredRef,
} from '@/types/generated/bindings'

export const TRUNK_SHA = '1'.repeat(40)
export const NODE_A_SHA = '2'.repeat(40)
export const NODE_B_SHA = '3'.repeat(40)
const NODE_C_SHA = '4'.repeat(40)
export const NODE_JOIN_SHA = '5'.repeat(40)
export const NODE_D_SHA = '6'.repeat(40)

export const RESTACKED_B_SHA = '7'.repeat(40)
const RESTACKED_C_SHA = '8'.repeat(40)
const RESTACKED_JOIN_SHA = '9'.repeat(40)
const RESTACKED_D_SHA = 'a'.repeat(40)

const DIAMOND_STACK_ID = 'stack-diamond'
const LINEAR_STACK_ID = 'stack-linear'
const REPOSITORY_IDENTITY = '/qa/gitvane/.git'
const STACK_SCHEMA_VERSION = 2
const UNKNOWN_FIXTURE_BRANCH = 'unknown fixture branch: '
const WORKTREE_ROOT_FIXTURE = '/qa/gitvane/.gitvane/worktrees'

const CURRENT_OID_BY_BRANCH: Readonly<Record<string, string>> = {
  main: TRUNK_SHA,
  'feature/a': NODE_A_SHA,
  'feature/b': NODE_B_SHA,
  'feature/c': NODE_C_SHA,
  'feature/join': NODE_JOIN_SHA,
  'feature/d': NODE_D_SHA,
}

export function branchTipsFixture(overrides: Readonly<Record<string, string>> = {}): Map<string, string> {
  return new Map(Object.entries({ ...CURRENT_OID_BY_BRANCH, ...overrides }))
}

const RESTACKED_OID_BY_BRANCH: Readonly<Record<string, string>> = {
  'feature/b': RESTACKED_B_SHA,
  'feature/c': RESTACKED_C_SHA,
  'feature/join': RESTACKED_JOIN_SHA,
  'feature/d': RESTACKED_D_SHA,
}

export function providerBinding(changeRequestNumber: number, targetBranch: string, overrides: Partial<StackProviderBinding> = {}): StackProviderBinding {
  return {
    provider: 'gitHub',
    accountId: 'account-1',
    remoteRepositoryId: 'gitvane/ngg',
    sourceRepositoryId: null,
    changeRequestNumber,
    lastSeenHeadOid: NODE_A_SHA,
    targetBranch,
    state: 'open',
    ...overrides,
  }
}

export function stackNode(branchName: string, tipOid: string, overrides: Partial<StackNode> = {}): StackNode {
  return { branchName, tipOid, providerBinding: null, ...overrides }
}

export function stackEdge(childBranch: string, parentBranch: string, forkOid: string, primary = true): StackEdge {
  return { childBranch, parentBranch, forkOid, primary }
}

export function linearStackFixture(overrides: Partial<Stack> = {}): Stack {
  return {
    id: LINEAR_STACK_ID,
    repositoryIdentity: REPOSITORY_IDENTITY,
    trunkBranch: 'main',
    displayName: null,
    schemaVersion: STACK_SCHEMA_VERSION,
    provenance: { kind: 'native' },
    nodes: [stackNode('feature/a', NODE_A_SHA)],
    edges: [stackEdge('feature/a', 'main', TRUNK_SHA)],
    nativeChainOverrides: [], frozenBranches: [],
    ...overrides,
  }
}

export function diamondStackFixture(overrides: Partial<Stack> = {}): Stack {
  return {
    id: DIAMOND_STACK_ID,
    repositoryIdentity: REPOSITORY_IDENTITY,
    trunkBranch: 'main',
    displayName: null,
    schemaVersion: STACK_SCHEMA_VERSION,
    provenance: { kind: 'native' },
    nodes: [
      stackNode('feature/a', NODE_A_SHA),
      stackNode('feature/b', NODE_B_SHA, { providerBinding: providerBinding(101, 'main') }),
      stackNode('feature/c', NODE_C_SHA, { providerBinding: providerBinding(102, 'feature/a') }),
      stackNode('feature/join', NODE_JOIN_SHA, { providerBinding: providerBinding(103, 'feature/c') }),
      stackNode('feature/d', NODE_D_SHA),
    ],
    edges: [
      stackEdge('feature/a', 'main', TRUNK_SHA),
      stackEdge('feature/b', 'feature/a', NODE_A_SHA),
      stackEdge('feature/c', 'feature/a', NODE_A_SHA),
      stackEdge('feature/join', 'feature/b', NODE_B_SHA),
      stackEdge('feature/join', 'feature/c', NODE_C_SHA, false),
      stackEdge('feature/d', 'feature/join', NODE_JOIN_SHA),
    ],
    nativeChainOverrides: [], frozenBranches: [],
    ...overrides,
  }
}

export function stackNodePreview(
  branchName: string,
  verdict: StackNodePreviewVerdict,
  mergeBaseCollapse: StackMergeBaseCollapse | null = null,
): StackNodePreview {
  return { branchName, verdict, mergeBaseCollapse }
}

export function stackMergeBaseCollapseFixture(overrides: Partial<StackMergeBaseCollapse> = {}): StackMergeBaseCollapse {
  return {
    forkOid: NODE_A_SHA,
    graphMergeBaseOid: TRUNK_SHA,
    recoveredAnchorOid: NODE_B_SHA,
    anchorVerdict: 'recovered',
    ...overrides,
  }
}

export function stackNodeMergeBaseCollapseFixture(
  branchName: string,
  overrides: Partial<StackMergeBaseCollapse> = {},
): StackNodeMergeBaseCollapse {
  return { branchName, collapse: stackMergeBaseCollapseFixture(overrides) }
}

const DIAMOND_PREVIEW_EDGE_TOPOLOGY: ReadonlyArray<{ childBranch: string; parentBranch: string; primary: boolean }> = [
  { childBranch: 'feature/a', parentBranch: 'main', primary: true },
  { childBranch: 'feature/b', parentBranch: 'feature/a', primary: true },
  { childBranch: 'feature/c', parentBranch: 'feature/a', primary: true },
  { childBranch: 'feature/join', parentBranch: 'feature/b', primary: true },
  { childBranch: 'feature/join', parentBranch: 'feature/c', primary: false },
  { childBranch: 'feature/d', parentBranch: 'feature/join', primary: true },
]

function previewEdgeCurrentOid(branchName: string): string {
  return CURRENT_OID_BY_BRANCH[branchName] ?? NODE_A_SHA
}

function previewEdgeProposedOid(branchName: string, verdict: StackNodePreviewVerdict): string | null {
  if (verdict === 'unchanged') return previewEdgeCurrentOid(branchName)
  if (verdict === 'blockedByUpstreamConflict') return null
  return RESTACKED_OID_BY_BRANCH[branchName] ?? RESTACKED_B_SHA
}

function verdictOrThrow(verdictByBranch: ReadonlyMap<string, StackNodePreviewVerdict>, branchName: string): StackNodePreviewVerdict {
  const verdict = verdictByBranch.get(branchName)
  if (verdict === undefined) throw new Error(`${UNKNOWN_FIXTURE_BRANCH}${branchName}`)
  return verdict
}

export function stackPreviewFixture(stackId: string, nodes: StackNodePreview[]): StackPreview {
  const verdictByBranch = new Map(nodes.map((node) => [node.branchName, node.verdict]))
  const relevantEdges = DIAMOND_PREVIEW_EDGE_TOPOLOGY.filter((edge) => verdictByBranch.has(edge.childBranch))
  return {
    stackId,
    operationKind: 'restack',
    rootBranch: null,
    affectedRefs: nodes.map((node) => ({
      refName: `refs/heads/${node.branchName}`,
      currentOid: previewEdgeCurrentOid(node.branchName),
      proposedOid: previewEdgeProposedOid(node.branchName, node.verdict),
    })),
    nodes,
    beforeEdges: relevantEdges.map((edge) => ({
      childBranch: edge.childBranch,
      parentBranch: edge.parentBranch,
      primary: edge.primary,
      childOid: previewEdgeCurrentOid(edge.childBranch),
    })),
    afterEdges: relevantEdges.map((edge) => ({
      childBranch: edge.childBranch,
      parentBranch: edge.parentBranch,
      primary: edge.primary,
      childOid: previewEdgeProposedOid(edge.childBranch, verdictOrThrow(verdictByBranch, edge.childBranch)),
    })),
  }
}

export function diamondPreviewAllVerdicts(): StackPreview {
  return stackPreviewFixture(DIAMOND_STACK_ID, [
    stackNodePreview('feature/a', 'unchanged'),
    stackNodePreview('feature/b', 'clean'),
    stackNodePreview('feature/c', 'autoResolved', stackMergeBaseCollapseFixture()),
    stackNodePreview('feature/join', 'needsResolution'),
    stackNodePreview('feature/side', 'joinTreeDiverged'),
    stackNodePreview('feature/d', 'blockedByUpstreamConflict'),
  ])
}

export function stackPause(branchName: string, overrides: Partial<StackPause> = {}): StackPause {
  return {
    branchName,
    worktreePath: `/qa/gitvane/.gitvane-worktrees/${branchName.replace('/', '-')}`,
    conflictedPaths: ['src/lib.rs'],
    divergedPaths: [],
    blockedDescendants: [],
    reason: 'conflict',
    ...overrides,
  }
}

export function stackResolutionDetailFixture(overrides: Partial<StackResolutionDetail> = {}): StackResolutionDetail {
  return { engineVersion: 1, provenance: 'humanApproved', ...overrides }
}

function refUpdateStep(
  ordinal: number,
  branchName: string,
  expectedOid: string,
  newOid: string,
  state: StackOperationStep['state'] = 'applied',
  resolution: StackOperationStep['resolution'] = 'cherryPick',
  resolutionDetail: StackOperationStep['resolutionDetail'] = null,
): StackOperationStep {
  return {
    ordinal,
    branchName,
    action: {
      kind: 'refUpdate',
      refName: `refs/heads/${branchName}`,
      expectedOid,
      newOid,
      backupRef: `refs/gitvane/stack-backup/${branchName}`,
    },
    state,
    resolution,
    resolutionDetail,
  }
}

export function stackOperationFixture(overrides: Partial<StackOperation> = {}): StackOperation {
  return {
    id: '00000000-0000-4000-8000-000000000099',
    stackId: DIAMOND_STACK_ID,
    kind: 'restack',
    state: { kind: 'completed' },
    steps: [
      refUpdateStep(0, 'feature/b', NODE_B_SHA, RESTACKED_B_SHA),
      refUpdateStep(1, 'feature/c', NODE_C_SHA, RESTACKED_C_SHA, 'applied', 'syntheticAnchor'),
      refUpdateStep(2, 'feature/join', NODE_JOIN_SHA, RESTACKED_JOIN_SHA, 'applied', 'structural', stackResolutionDetailFixture()),
    ],
    mergeBaseCollapses: [],
    createdAtUnixMs: 1_788_512_400_000,
    updatedAtUnixMs: 1_788_512_400_000,
    ...overrides,
  }
}

export function pausedStackOperationFixture(pauses: StackPause[]): StackOperation {
  return stackOperationFixture({ state: { kind: 'paused', pauses } })
}

function restoredOidFor(branchName: string): string {
  const oid = CURRENT_OID_BY_BRANCH[branchName]
  if (oid === undefined) throw new Error(`${UNKNOWN_FIXTURE_BRANCH}${branchName}`)
  return oid
}

function revertedOidFor(branchName: string): string {
  const oid = RESTACKED_OID_BY_BRANCH[branchName]
  if (oid === undefined) throw new Error(`${UNKNOWN_FIXTURE_BRANCH}${branchName}`)
  return oid
}

function movedRestoredRef(branchName: string): StackRestoredRef {
  return {
    branchName,
    refName: `refs/heads/${branchName}`,
    restoredOid: restoredOidFor(branchName),
    revertedOid: revertedOidFor(branchName),
  }
}

function unmovedRestoredRef(branchName: string): StackRestoredRef {
  const oid = restoredOidFor(branchName)
  return { branchName, refName: `refs/heads/${branchName}`, restoredOid: oid, revertedOid: oid }
}

export function stackBackupRestoreFixture(
  operationId: string,
  movedBranches: readonly string[],
  unmovedBranches: readonly string[] = [],
): StackBackupRestore {
  return {
    operationId,
    stackId: DIAMOND_STACK_ID,
    restoredRefs: [...movedBranches.map(movedRestoredRef), ...unmovedBranches.map(unmovedRestoredRef)],
  }
}

export function stackCheckoutRefreshFixture(
  operationId: string,
  staleBranches: readonly string[],
): StackCheckoutRefresh {
  return {
    operationId,
    stackId: DIAMOND_STACK_ID,
    refreshedCheckouts: staleBranches.map((branchName) => ({
      branchName,
      worktreePath: `${WORKTREE_ROOT_FIXTURE}/${branchName}`,
      headOid: restoredOidFor(branchName),
      staleOid: revertedOidFor(branchName),
    })),
  }
}

export function graphiteSnapshotFixture(overrides: Partial<StackForeignSnapshot> = {}): StackForeignSnapshot {
  return {
    tool: 'graphite',
    location: '/qa/gitvane/.git/.graphite_cache_persist',
    detectedFormat: 'graphite-cache-persist',
    detectedVersion: '1',
    digest: 'digest-graphite-1',
    ...overrides,
  }
}

export function graphiteImportPreviewFixture(overrides: Partial<StackImportPreview> = {}): StackImportPreview {
  return {
    snapshot: graphiteSnapshotFixture(),
    stacks: [
      linearStackFixture({ id: 'stack-imported-1' }),
      linearStackFixture({
        id: 'stack-imported-2',
        nodes: [stackNode('feature/e', NODE_C_SHA)],
        edges: [stackEdge('feature/e', 'main', TRUNK_SHA)],
        frozenBranches: ['feature/e'],
      }),
    ],
    unimportable: [
      { branchName: 'feature/orphan', parentBranch: null, reason: 'parentMissing' },
      { branchName: 'feature/gone', parentBranch: null, reason: 'branchMissing' },
    ],
    membershipChoices: [
      { branchName: 'feature/a', existingStackId: LINEAR_STACK_ID, importedStackId: 'stack-imported-1', keep: 'imported' },
    ],
    bindingHints: [{ branchName: 'feature/a', changeRequestNumber: 101 }],
    frozenBranches: ['feature/e'],
    ...overrides,
  }
}

export const STACK_IMPORTED_AT_UNIX_MS = 1_788_512_400_000

export function partiallyRetainedImportPreviewFixture(): StackImportPreview {
  const preview = graphiteImportPreviewFixture({ membershipChoices: [] })
  const retained = preview.stacks[0]
  if (retained === undefined) throw new Error('Missing retained import fixture stack')
  retained.nodes = [
    stackNode('feature/a', NODE_A_SHA),
    stackNode('feature/b', NODE_B_SHA),
    stackNode('feature/c', NODE_C_SHA),
  ]
  retained.edges = [
    stackEdge('feature/a', 'main', TRUNK_SHA),
    stackEdge('feature/b', 'feature/a', NODE_A_SHA),
    stackEdge('feature/c', 'feature/b', NODE_B_SHA),
  ]
  return preview
}

export function stackImportOutcomeFixture(preview: StackImportPreview): StackImportOutcome {
  return {
    record: { snapshot: preview.snapshot, importedAtUnixMs: STACK_IMPORTED_AT_UNIX_MS },
    importedStacks: [...preview.stacks],
    rewrittenStacks: [],
    verificationIssues: preview.bindingHints.map((hint) => ({ hint, reason: 'noMatchingRequest' })),
    removedStackIds: [],
  }
}

export function mergedDetectionFixture(): StackMergeDetection {
  return { kind: 'merged', mergeKind: 'squash', matched: [{ branchCommitOid: NODE_A_SHA, upstreamCommitOid: TRUNK_SHA }] }
}

export function partiallyMergedDetectionFixture(): StackMergeDetection {
  return {
    kind: 'partiallyMerged',
    mergeKind: 'rebase',
    matched: [{ branchCommitOid: NODE_A_SHA, upstreamCommitOid: TRUNK_SHA }],
    unmatchedBranchCommits: [NODE_B_SHA],
  }
}

export const GRAPHITE_TOOL: ForeignStackTool = 'graphite'
