import { invoke } from '@tauri-apps/api/core'
import { GRAPH_MINIMAP_MAX_BINS } from '@/constants/graphInsights'

export type GraphHeatMetric = 'churn' | 'filesChanged'
export type GraphHeatRange = {
  snapshot: string
  start: number
  metric: GraphHeatMetric
  points: { position: number; value: number }[]
}
export type GraphDateMap = {
  snapshot: string
  indexedCount: number
  earliestTimestamp: number
  latestTimestamp: number
  bins: { startTimestamp: number; count: number }[]
}
export type GraphDateSelection = {
  snapshot: string
  indexedCount: number
  fromTimestamp: number
  toTimestamp: number
  firstPosition: number | null
  lastPosition: number | null
}

export function graphDateBinCount(map: GraphDateMap): number | null {
  if (!Number.isSafeInteger(map.earliestTimestamp) || !Number.isSafeInteger(map.latestTimestamp)
    || map.earliestTimestamp > map.latestTimestamp) return null
  const span = BigInt(map.latestTimestamp) - BigInt(map.earliestTimestamp) + 1n
  const limit = BigInt(GRAPH_MINIMAP_MAX_BINS)
  return Number(span < limit ? span : limit)
}

export function graphDateBounds(map: GraphDateMap, fromBin: number, toBin: number): [number, number] | null {
  const count = graphDateBinCount(map)
  if (count === null || map.bins.length !== count || !Number.isSafeInteger(fromBin)
    || !Number.isSafeInteger(toBin) || fromBin < 0 || toBin < fromBin || toBin >= count) return null
  const span = BigInt(map.latestTimestamp) - BigInt(map.earliestTimestamp) + 1n
  const divisor = BigInt(count)
  const start = BigInt(map.earliestTimestamp) + (span * BigInt(fromBin) + divisor - 1n) / divisor
  const end = BigInt(map.earliestTimestamp) + (span * BigInt(toBin + 1) + divisor - 1n) / divisor - 1n
  return [Number(start), Number(end)]
}

export function graphDateWindow(selection: GraphDateSelection | null): { first: number; count: number } | null {
  if (selection === null) return null
  const first = selection.firstPosition
  const last = selection.lastPosition
  if (first === null || last === null || !Number.isSafeInteger(first) || !Number.isSafeInteger(last)
    || first < 0 || last < first || last >= selection.indexedCount) {
    return { first: 0, count: 0 }
  }
  return { first, count: last - first + 1 }
}

export const graphInsightsIpc = {
  dateMap: (repoPath: string, snapshot: string) => invoke<GraphDateMap>('get_graph_date_map', { repoPath, snapshot }),
  dateSelection: (repoPath: string, snapshot: string, fromTimestamp: number, toTimestamp: number) =>
    invoke<GraphDateSelection>('get_graph_date_selection', { repoPath, request: { snapshot, fromTimestamp, toTimestamp } }),
  heatRange: (repoPath: string, snapshot: string, start: number, count: number, metric: GraphHeatMetric) =>
    invoke<GraphHeatRange>('get_graph_heat_range', { repoPath, request: { snapshot, start, count, metric } }),
}
