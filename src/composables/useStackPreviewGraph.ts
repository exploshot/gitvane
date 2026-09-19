import type { StackNodePreview, StackNodePreviewVerdict, StackPreview, StackPreviewEdge } from '@/types/generated/bindings'

export type StackPreviewGraphSide = 'before' | 'after'

export const STACK_GRAPH_SIDES: readonly StackPreviewGraphSide[] = ['before', 'after']

export const STACK_GRAPH_LANE_WIDTH = 124
export const STACK_GRAPH_ROW_HEIGHT = 34
export const STACK_GRAPH_MARGIN_X = 14
export const STACK_GRAPH_MARGIN_Y = 14
export const STACK_GRAPH_NODE_RADIUS = 5
export const STACK_GRAPH_LABEL_GAP = 10

export interface StackPreviewGraphNode {
  branchName: string
  verdict: StackNodePreviewVerdict
  unresolved: boolean
  depth: number
  lane: number
  x: number
  y: number
}

export interface StackPreviewGraphEdge {
  childBranch: string
  parentBranch: string
  primary: boolean
  path: string
}

export interface StackPreviewGraph {
  side: StackPreviewGraphSide
  nodes: StackPreviewGraphNode[]
  edges: StackPreviewGraphEdge[]
  width: number
  height: number
}

function compareBranchNames(left: string, right: string): number {
  if (left === right) return 0
  return left < right ? -1 : 1
}

function collectBranchNames(edges: readonly StackPreviewEdge[], previewNodes: readonly StackNodePreview[]): string[] {
  const names = new Set<string>()
  edges.forEach((edge) => {
    names.add(edge.childBranch)
    names.add(edge.parentBranch)
  })
  previewNodes.forEach((node) => names.add(node.branchName))
  return [...names].sort(compareBranchNames)
}

function groupParentsByChild(edges: readonly StackPreviewEdge[]): Map<string, string[]> {
  const parents = new Map<string, string[]>()
  edges.forEach((edge) => {
    const known = parents.get(edge.childBranch) ?? []
    if (!known.includes(edge.parentBranch)) known.push(edge.parentBranch)
    parents.set(edge.childBranch, known)
  })
  parents.forEach((entry) => entry.sort(compareBranchNames))
  return parents
}

function groupIncomingEdges(edges: readonly StackPreviewEdge[]): Map<string, StackPreviewEdge[]> {
  const incoming = new Map<string, StackPreviewEdge[]>()
  edges.forEach((edge) => {
    const known = incoming.get(edge.childBranch) ?? []
    known.push(edge)
    incoming.set(edge.childBranch, known)
  })
  return incoming
}

function computeDepths(
  branchNames: readonly string[],
  parentsByChild: ReadonlyMap<string, readonly string[]>,
): Map<string, number> {
  const depths = new Map<string, number>()
  const walking = new Set<string>()
  const depthOf = (branchName: string): number => {
    const settled = depths.get(branchName)
    if (settled !== undefined) return settled
    if (walking.has(branchName)) return 0
    walking.add(branchName)
    let depth = 0
    for (const parent of parentsByChild.get(branchName) ?? []) {
      depth = Math.max(depth, depthOf(parent) + 1)
    }
    walking.delete(branchName)
    depths.set(branchName, depth)
    return depth
  }
  branchNames.forEach(depthOf)
  return depths
}

function assignLanes(
  branchNames: readonly string[],
  depths: ReadonlyMap<string, number>,
  parentsByChild: ReadonlyMap<string, readonly string[]>,
): Map<string, number> {
  const lanes = new Map<string, number>()
  const parentLaneAnchor = (branchName: string): number => {
    const assigned = (parentsByChild.get(branchName) ?? [])
      .map((parent) => lanes.get(parent))
      .filter((lane): lane is number => lane !== undefined)
    return assigned.length === 0 ? Number.MAX_SAFE_INTEGER : Math.min(...assigned)
  }
  const deepest = branchNames.reduce((depth, branchName) => Math.max(depth, depths.get(branchName) ?? 0), 0)
  for (let depth = 0; depth <= deepest; depth += 1) {
    const row = branchNames.filter((branchName) => depths.get(branchName) === depth)
    row
      .map((branchName) => ({ branchName, anchor: parentLaneAnchor(branchName) }))
      .sort((left, right) => left.anchor - right.anchor || compareBranchNames(left.branchName, right.branchName))
      .forEach((entry, lane) => lanes.set(entry.branchName, lane))
  }
  return lanes
}

function laneCenterX(lane: number): number {
  return STACK_GRAPH_MARGIN_X + lane * STACK_GRAPH_LANE_WIDTH
}

function depthCenterY(depth: number): number {
  return STACK_GRAPH_MARGIN_Y + depth * STACK_GRAPH_ROW_HEIGHT
}

function verdictByBranchName(previewNodes: readonly StackNodePreview[]): Map<string, StackNodePreviewVerdict> {
  return new Map(previewNodes.map((node) => [node.branchName, node.verdict]))
}

function isUnresolved(incoming: readonly StackPreviewEdge[], isParent: boolean): boolean {
  if (incoming.length === 0) return !isParent
  return incoming.every((edge) => edge.childOid === null)
}

function edgePath(parent: StackPreviewGraphNode, child: StackPreviewGraphNode): string {
  const bend = (child.y - parent.y) / 2
  return `M ${parent.x} ${parent.y} C ${parent.x} ${parent.y + bend} ${child.x} ${child.y - bend} ${child.x} ${child.y}`
}

function sortedEdges(edges: readonly StackPreviewEdge[]): StackPreviewEdge[] {
  return [...edges].sort((left, right) =>
    compareBranchNames(left.childBranch, right.childBranch) ||
    compareBranchNames(left.parentBranch, right.parentBranch))
}

export function computeStackPreviewGraph(
  side: StackPreviewGraphSide,
  edges: readonly StackPreviewEdge[],
  previewNodes: readonly StackNodePreview[],
): StackPreviewGraph {
  const branchNames = collectBranchNames(edges, previewNodes)
  const parentsByChild = groupParentsByChild(edges)
  const incomingByChild = groupIncomingEdges(edges)
  const parentBranches = new Set(edges.map((edge) => edge.parentBranch))
  const depths = computeDepths(branchNames, parentsByChild)
  const lanes = assignLanes(branchNames, depths, parentsByChild)
  const verdicts = verdictByBranchName(previewNodes)

  const nodes = branchNames.map<StackPreviewGraphNode>((branchName) => {
    const depth = depths.get(branchName) ?? 0
    const lane = lanes.get(branchName) ?? 0
    return {
      branchName,
      verdict: verdicts.get(branchName) ?? 'unchanged',
      unresolved: isUnresolved(incomingByChild.get(branchName) ?? [], parentBranches.has(branchName)),
      depth,
      lane,
      x: laneCenterX(lane),
      y: depthCenterY(depth),
    }
  })

  const nodeByBranch = new Map(nodes.map((node) => [node.branchName, node]))
  const graphEdges = sortedEdges(edges).flatMap<StackPreviewGraphEdge>((edge) => {
    const child = nodeByBranch.get(edge.childBranch)
    const parent = nodeByBranch.get(edge.parentBranch)
    if (child === undefined || parent === undefined) return []
    return [{
      childBranch: edge.childBranch,
      parentBranch: edge.parentBranch,
      primary: edge.primary,
      path: edgePath(parent, child),
    }]
  })

  const widestLane = nodes.reduce((lane, node) => Math.max(lane, node.lane), 0)
  const deepestDepth = nodes.reduce((depth, node) => Math.max(depth, node.depth), 0)
  return {
    side,
    nodes,
    edges: graphEdges,
    width: STACK_GRAPH_MARGIN_X + (widestLane + 1) * STACK_GRAPH_LANE_WIDTH,
    height: depthCenterY(deepestDepth) + STACK_GRAPH_MARGIN_Y,
  }
}

export function stackPreviewGraphEdgesFor(preview: StackPreview, side: StackPreviewGraphSide): StackPreviewEdge[] {
  return side === 'before' ? preview.beforeEdges : preview.afterEdges
}

export function stackPreviewHasGraph(preview: StackPreview): boolean {
  return preview.beforeEdges.length > 0 || preview.afterEdges.length > 0
}
