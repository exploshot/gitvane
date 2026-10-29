import { commandsForOwner } from '@/api/ipcCommands'
import { isSuperseded } from '@/utils/superseded'
import type { Superseded } from '@/utils/superseded'
import { unwrapIpc } from '@/api/ipcResult'
import type { GraphDateMap, GraphDateMapOutcome, GraphDateSelection, GraphDateSelectionOutcome, GraphHeatMetric, GraphHeatRangeOutcome, JobId } from '@/types/generated/bindings'
import { GRAPH_MINIMAP_MAX_BINS } from '@/constants/graphInsights'
import { retryTransientRead } from '@/utils/ipcError'

export type { GraphHeatMetric, GraphHeatRangeOutcome, GraphDateMap, GraphDateSelection } from '@/types/generated/bindings'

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
  dateMap: async (repoPath: string, snapshot: string, job: JobId, owner: object, wait: () => boolean): Promise<GraphDateMapOutcome | Superseded> => {
    const result = await retryTransientRead(() => commandsForOwner(owner).getGraphDateMap(repoPath, snapshot, job), { wait })
    return isSuperseded(result) ? result : unwrapIpc(result)
  },
  dateSelection: async (repoPath: string, snapshot: string, fromTimestamp: number, toTimestamp: number, job: JobId, owner: object, wait: () => boolean): Promise<GraphDateSelectionOutcome | Superseded> => {
    const result = await retryTransientRead(() => commandsForOwner(owner).getGraphDateSelection(repoPath, { snapshot, fromTimestamp, toTimestamp }, job), { wait })
    return isSuperseded(result) ? result : unwrapIpc(result)
  },
  heatRange: async (repoPath: string, snapshot: string, start: number, count: number, metric: GraphHeatMetric, job: JobId, owner: object, wait: () => boolean): Promise<GraphHeatRangeOutcome | Superseded> => {
    const result = await retryTransientRead(() => commandsForOwner(owner).getGraphHeatRange(repoPath, { snapshot, start, count, metric }, job), { wait })
    return isSuperseded(result) ? result : unwrapIpc(result)
  },
}
