export interface LayoutNode {
  key: string
  group: string
}

export interface LayoutEdge {
  id: string
  from: string
  to: string
  kind: 'stack' | 'production' | 'relates'
  critical: boolean
}

export interface LayoutModel {
  nodes: LayoutNode[]
  edges: LayoutEdge[]
}

export interface NodePosition {
  x: number
  y: number
  w: number
  h: number
  col: number
  band: number
}

export interface LaneBand {
  lane: string
  x: number
  y: number
  width: number
  height: number
}

export interface RoutedEdge extends LayoutEdge {
  points: [number, number][]
}

export interface GraphLayout {
  columns: { col: number; x: number }[]
  bands: LaneBand[]
  nodes: Record<string, NodePosition>
  edges: RoutedEdge[]
  width: number
  height: number
}

export interface CycleLayout {
  type: 'cycle'
  edgeIds: string[]
}

export function layoutGraph(model: LayoutModel): GraphLayout | CycleLayout
