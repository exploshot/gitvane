export type NodeCanvasState =
  | 'idle'
  | 'queued'
  | 'running'
  | 'waiting'
  | 'done'
  | 'failed'
  | 'attention'

export interface NodeCanvasPort {
  readonly id: string
  readonly label: string
}

export interface NodeCanvasNode {
  readonly id: string
  readonly label: string
  readonly subtitle: string
  readonly icon: string
  readonly x: number
  readonly y: number
  readonly state: NodeCanvasState
  readonly input: boolean
  readonly outputs: readonly NodeCanvasPort[]
  readonly problems: readonly string[]
  readonly run?: {
    readonly status: string
    readonly attempts: string | null
    readonly duration: string | null
    readonly checkpoint: boolean
    readonly checkpointRevision: number | null
  }
}

export interface NodeCanvasEdge {
  readonly id: string
  readonly from: string
  readonly port: string
  readonly to: string
  readonly label: string
  readonly taken: boolean
  readonly takenCount?: number
}

export interface NodeCanvasGraph {
  readonly nodes: readonly NodeCanvasNode[]
  readonly edges: readonly NodeCanvasEdge[]
}
