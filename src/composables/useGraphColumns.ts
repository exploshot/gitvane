import { computed, ref } from 'vue'

import { COMMIT_GRAPH_MAX_RAIL_WIDTH_PX } from '@/constants/graph'

import { GRAPH_COLUMN_DEFAULTS, GRAPH_COLUMN_IDS, GRAPH_COLUMN_MAXIMUMS, GRAPH_COLUMN_MINIMUMS, GRAPH_COLUMN_SHRINK_ORDER, GRAPH_METADATA_COLLAPSE_ORDER } from '@/constants/graphWorkspace'
import type { GraphColumnId, GraphColumnWidths } from '@/constants/graphWorkspace'

export function graphGridTemplate(widths: GraphColumnWidths): string {
  return GRAPH_COLUMN_IDS.map((column) => `${widths[column]}px`).join(' ')
}

export function graphMinimumWidth(widths: GraphColumnWidths): number {
  return GRAPH_COLUMN_IDS.reduce((total, column) => total + widths[column], 0)
}

export function useGraphColumns() {
  const availableWidth = ref(0)
  const messageResized = ref(false)
  const requested = ref<GraphColumnWidths>({ ...GRAPH_COLUMN_DEFAULTS })
  const requiredRail = ref(GRAPH_COLUMN_MINIMUMS.graph)
  const widths = computed<GraphColumnWidths>(() => {
    const rail = Math.max(GRAPH_COLUMN_MINIMUMS.graph, Math.min(requiredRail.value, COMMIT_GRAPH_MAX_RAIL_WIDTH_PX))
    const columns = { ...requested.value, graph: Math.min(COMMIT_GRAPH_MAX_RAIL_WIDTH_PX, Math.max(requested.value.graph, rail)) }
    if (availableWidth.value > 0) {
      const minima = { ...GRAPH_COLUMN_MINIMUMS, graph: rail, refs: Math.min(requested.value.refs, GRAPH_COLUMN_DEFAULTS.refs) }
      const presentation = { ...minima, message: Math.min(requested.value.message, GRAPH_COLUMN_DEFAULTS.message) }
      for (const column of GRAPH_METADATA_COLLAPSE_ORDER) {
        if (graphMinimumWidth(presentation) <= availableWidth.value) break
        columns[column] = 0
        minima[column] = 0
        presentation[column] = 0
      }
      let excess = graphMinimumWidth(columns) - Math.max(availableWidth.value, graphMinimumWidth(minima))
      for (const column of GRAPH_COLUMN_SHRINK_ORDER) {
        if (excess <= 0) break
        const reduction = Math.min(excess, columns[column] - minima[column])
        columns[column] -= reduction
        excess -= reduction
      }
    }
    const otherWidth = graphMinimumWidth(columns) - columns.message
    if (!messageResized.value) columns.message = Math.max(columns.message, availableWidth.value - otherWidth)
    return columns
  })

  function resize(column: GraphColumnId, width: number): void {
    if (!Number.isFinite(width)) return
    if (column === 'message') messageResized.value = true
    const minimum = column === 'graph' ? Math.max(GRAPH_COLUMN_MINIMUMS.graph, Math.min(requiredRail.value, COMMIT_GRAPH_MAX_RAIL_WIDTH_PX)) : GRAPH_COLUMN_MINIMUMS[column]
    requested.value = { ...requested.value, [column]: Math.max(minimum, Math.min(width, Math.max(minimum, GRAPH_COLUMN_MAXIMUMS[column]))) }
  }

  return { widths, requiredRail, availableWidth, resize }
}
