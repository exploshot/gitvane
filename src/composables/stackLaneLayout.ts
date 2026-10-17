import type { Stack, StackNode, StackProviderProjection, StackUnimportableItem } from '@/types/generated/bindings'
import { STACK_GRAPH, STACK_GRAPH_COPY } from '@/constants/stackGraph'

export interface StackLaneRow {
  branchName: string
  node: StackNode | null
  parentBranch: string | null
  step: number | null
  lane: number
  row: number
  level: number
  descendantCount: number
  collapsed: boolean
}

export interface StackLaneEdge {
  childBranch: string
  parentBranch: string
  childRow: number
  parentRow: number
  childLane: number
  parentLane: number
  lane: number
  primary: boolean
}

export interface StackLaneLayout {
  rows: StackLaneRow[]
  edges: StackLaneEdge[]
  laneCount: number
}

export function isUnimportableEdge(childBranch: string, parentBranch: string, excluded: readonly StackUnimportableItem[]): boolean {
  return excluded.some((item) => item.branchName === childBranch && item.parentBranch === parentBranch)
}

export function isUnimportableBranch(branchName: string, stack: Pick<Stack, 'edges'>, excluded: readonly StackUnimportableItem[]): boolean {
  return excluded.some((item) => item.branchName === branchName) &&
    !stack.edges.some((edge) => edge.childBranch === branchName && !isUnimportableEdge(branchName, edge.parentBranch, excluded))
}

export function computeStackLaneLayout(
  stack: Pick<Stack, 'nodes' | 'edges' | 'trunkBranch'>,
  collapsedBranches: ReadonlySet<string> = new Set(),
  excluded: readonly StackUnimportableItem[] = [],
  nativeChildByBranch: Readonly<StackProviderProjection['nativeChildByBranch']> = {},
  canonicalStepOrder: readonly string[] = [],
  forkTrunkChildren = false,
): StackLaneLayout {
  const nodes = new Map<string, StackNode | null>(stack.nodes.map((node) => [node.branchName, node]))
  for (const item of excluded) {
    if (!nodes.has(item.branchName)) nodes.set(item.branchName, null)
    if (item.parentBranch !== null && item.parentBranch !== stack.trunkBranch && !nodes.has(item.parentBranch)) {
      nodes.set(item.parentBranch, null)
    }
  }
  const recordedParents = new Map([
    ...stack.edges.filter((edge) => edge.primary).map((edge) => [edge.childBranch, edge.parentBranch] as const),
    ...excluded.map((item) => [item.branchName, item.parentBranch] as const),
  ])
  const primaryChildren = new Set(stack.edges.filter((edge) => edge.primary).map((edge) => edge.childBranch))
  const edgeParents = new Map<string, Set<string>>()
  for (const edge of stack.edges) {
    const parents = edgeParents.get(edge.childBranch) ?? new Set<string>()
    parents.add(edge.parentBranch)
    edgeParents.set(edge.childBranch, parents)
  }
  const displayEdges = [...stack.edges, ...excluded.flatMap((item) => {
    if (item.parentBranch === null) return []
    const knownParents = edgeParents.get(item.branchName) ?? new Set<string>()
    if (knownParents.has(item.parentBranch)) return []
    knownParents.add(item.parentBranch)
    edgeParents.set(item.branchName, knownParents)
    const visited = new Set([item.branchName])
    let ancestor: string | null | undefined = item.parentBranch
    while (ancestor !== null && ancestor !== undefined && !visited.has(ancestor)) {
      visited.add(ancestor)
      ancestor = recordedParents.get(ancestor)
    }
    const primary = !primaryChildren.has(item.branchName) && (ancestor === null || ancestor === undefined)
    if (primary) primaryChildren.add(item.branchName)
    return [{ childBranch: item.branchName, parentBranch: item.parentBranch, primary }]
  })]
  const children = new Map<string, string[]>()
  const parents = new Map<string, string>()
  for (const edge of displayEdges.filter((edge) => edge.primary)) {
    if (parents.has(edge.childBranch)) throw new Error(STACK_GRAPH_COPY.multipleParents)
    parents.set(edge.childBranch, edge.parentBranch)
    const siblings = children.get(edge.parentBranch) ?? []
    siblings.push(edge.childBranch)
    children.set(edge.parentBranch, siblings)
  }
  const orphanRoots = [...nodes.keys()].filter((branchName) => {
    const parent = parents.get(branchName)
    return branchName !== stack.trunkBranch && parent !== stack.trunkBranch &&
      (parent === undefined || !nodes.has(parent))
  })
  const visited = new Set<string>()
  const active = new Set<string>()
  const steps = new Map(canonicalStepOrder.map((branchName, index) => [branchName, index + 1]))
  const descendants = new Map<string, number>()
  const visible: string[] = []
  const levels = new Map<string, number>()
  function walk(branchName: string, hidden: boolean, level: number): number {
    if (active.has(branchName)) throw new Error(STACK_GRAPH_COPY.cycle)
    if (visited.has(branchName)) return 0
    if (branchName !== stack.trunkBranch && !nodes.has(branchName)) throw new Error(STACK_GRAPH_COPY.missingBranch)
    levels.set(branchName, level)
    active.add(branchName)
    visited.add(branchName)
    let count = 0
    for (const child of children.get(branchName) ?? []) {
      count += 1 + walk(child, hidden || collapsedBranches.has(branchName), level + 1)
    }
    descendants.set(branchName, count)
    if (!hidden) visible.push(branchName)
    active.delete(branchName)
    return count
  }
  walk(stack.trunkBranch, false, STACK_GRAPH.rootLevel)
  visible.splice(visible.indexOf(stack.trunkBranch), 1)
  orphanRoots.forEach((branchName) => walk(branchName, false, STACK_GRAPH.rootLevel))
  visible.push(stack.trunkBranch)
  if (stack.nodes.some((node) => !visited.has(node.branchName))) throw new Error(STACK_GRAPH_COPY.cycle)
  const rows: StackLaneRow[] = visible.map((branchName, row) => {
    const level = levels.get(branchName)
    if (level === undefined) throw new Error(STACK_GRAPH_COPY.missingBranch)
    return {
      branchName,
      node: nodes.get(branchName) ?? null,
      parentBranch: parents.get(branchName) ?? excluded.find((item) => item.branchName === branchName)?.parentBranch ?? null,
      step: steps.get(branchName) ?? null,
      row,
      level,
      lane: 0,
      descendantCount: descendants.get(branchName) ?? 0,
      collapsed: collapsedBranches.has(branchName),
    }
  })
  const rowByBranch = new Map(rows.map((row) => [row.branchName, row]))
  const busy: [number, number][][] = []
  function reserve(lane: number, start: number, end: number): number {
    const intervals = busy[lane] ?? []
    intervals.push([Math.min(start, end), Math.max(start, end)])
    busy[lane] = intervals
    return lane
  }
  function lowest(from: number, start: number, end: number): number {
    const lo = Math.min(start, end)
    const hi = Math.max(start, end)
    let lane = from
    while ((busy[lane] ?? []).some(([a, b]) => a <= hi && lo <= b)) lane += 1
    return reserve(lane, lo, hi)
  }
  function place(branchName: string): void {
    const parent = rowByBranch.get(branchName)
    if (parent === undefined) throw new Error(STACK_GRAPH_COPY.missingBranch)
    const visibleChildren = (children.get(branchName) ?? [])
      .map((child) => rowByBranch.get(child)).filter((row): row is StackLaneRow => row !== undefined)
    const nativeChild = nativeChildByBranch[branchName]
    const continuation = forkTrunkChildren && branchName === stack.trunkBranch ? undefined
      : nativeChild === undefined ? visibleChildren[0]
        : visibleChildren.find((child) => child.branchName === nativeChild)
    reserve(parent.lane, continuation?.row ?? parent.row, parent.row)
    visibleChildren.forEach((child) => {
      child.lane = child === continuation ? parent.lane
        : lowest(STACK_GRAPH.firstForkLane, child.row, parent.row)
    })
    visibleChildren.forEach((child) => place(child.branchName))
  }
  reserve(0, rows.length - 1, rows.length - 1)
  place(stack.trunkBranch)
  for (const branchName of orphanRoots) {
    const root = rowByBranch.get(branchName)
    if (root === undefined) throw new Error(STACK_GRAPH_COPY.missingBranch)
    root.lane = lowest(STACK_GRAPH.firstForkLane, root.row - (root.collapsed ? 0 : root.descendantCount), root.row)
    place(branchName)
  }
  const edges: StackLaneEdge[] = []
  for (const edge of displayEdges) {
    const child = rowByBranch.get(edge.childBranch)
    const parent = rowByBranch.get(edge.parentBranch)
    if (child === undefined || parent === undefined) continue
    const lane = edge.primary ? child.lane
      : lowest(Math.max(child.lane, parent.lane) + 1, child.row, parent.row)
    edges.push({ childBranch: child.branchName, parentBranch: parent.branchName,
      childRow: child.row, parentRow: parent.row, childLane: child.lane,
      parentLane: parent.lane, lane, primary: edge.primary })
  }
  return { rows, edges, laneCount: busy.length }
}
