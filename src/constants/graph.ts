import { pluralize } from '@/utils/pluralize'

export const COMMIT_ROW_HEIGHT_PX = 28
export const COMMIT_GRAPH_RAIL_WIDTH_PX = 48
export const COMMIT_GRAPH_LANE_WIDTH_PX = 10
export const COMMIT_GRAPH_NODE_RADIUS_PX = 4
export const COMMIT_GRAPH_OVERSCAN_ROWS = 8
export const COMMIT_GRAPH_PARTIAL_VIEWPORT_ROWS = 1
export const COMMIT_GRAPH_INVALID_LANE = 'Invalid commit graph lane'
export const COMMIT_GRAPH_INVALID_LAYOUT = 'Graph layout does not match commits'
export const COMMIT_GRAPH_SHORT_SHA_LENGTH = 7
export const COMMIT_GRAPH_ROW_INDEX_ATTRIBUTE = 'data-row-index'
export const COMMIT_GRAPH_NAVIGATION_KEYS = { down: 'ArrowDown', up: 'ArrowUp', first: 'Home', last: 'End' } as const

export const COMMIT_GRAPH_LANE_COLORS = [
  '#60a5fa',
  '#f472b6',
  '#34d399',
  '#fbbf24',
  '#a78bfa',
  '#f87171',
  '#22d3ee',
  '#fb923c',
  '#818cf8',
  '#a3e635',
  '#e879f9',
  '#2dd4bf',
] as const

export const COMMIT_GRAPH_VISIBLE_LANE_LIMIT = 12
export const COMMIT_GRAPH_RENDERED_LANE_LIMIT = COMMIT_GRAPH_VISIBLE_LANE_LIMIT + 1
export const COMMIT_GRAPH_MAX_RAIL_WIDTH_PX = COMMIT_GRAPH_RENDERED_LANE_LIMIT * COMMIT_GRAPH_LANE_WIDTH_PX
export const COMMIT_GRAPH_OVERFLOW_DASH = [3, 3]
export const COMMIT_GRAPH_OVERFLOW_COPY = {
  count: (count: number) => `Overflow: ${pluralize(count, 'lane')}`,
  explanation: 'Additional lanes share the diamond-marked overflow rail. Dashed connections are summarized; sharing this rail does not mean branches merged.',
  lane: (lane: number) => `Lane ${lane + 1} · shared overflow rail. The original lane identity is preserved.`,
} as const
export function renderedGraphLaneCount(count: number): number { return Math.min(count, COMMIT_GRAPH_RENDERED_LANE_LIMIT) }
export function projectedGraphLane(lane: number): number {
  if (!Number.isInteger(lane) || lane < 0) throw new RangeError(COMMIT_GRAPH_INVALID_LANE)
  return Math.min(lane, COMMIT_GRAPH_VISIBLE_LANE_LIMIT)
}
