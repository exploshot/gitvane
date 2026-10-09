import { invoke } from '@tauri-apps/api/core'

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

export function graphDateBounds(map: GraphDateMap, fromBin: number, toBin: number): [number, number] | null {
  if (fromBin < 0 || toBin < fromBin || toBin >= map.bins.length) return null
  const from = map.bins[fromBin]?.startTimestamp
  const next = map.bins[toBin + 1]?.startTimestamp
  if (from === undefined) return null
  return [from, next === undefined ? map.latestTimestamp : next - 1]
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
    invoke<GraphDateSelection>('get_graph_date_selection', { repoPath, snapshot, fromTimestamp, toTimestamp }),
  heatRange: (repoPath: string, snapshot: string, start: number, count: number, metric: GraphHeatMetric) =>
    invoke<GraphHeatRange>('get_graph_heat_range', { repoPath, snapshot, start, count, metric }),
}
