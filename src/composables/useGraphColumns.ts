import { computed, ref } from 'vue'

import { GRAPH_COLUMN_DEFAULTS, GRAPH_COLUMN_IDS, GRAPH_COLUMN_MAXIMUMS, GRAPH_COLUMN_MINIMUMS } from '@/constants/graphWorkspace'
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
    const columns = { ...requested.value, graph: Math.max(requested.value.graph, requiredRail.value) }
    const otherWidth = graphMinimumWidth(columns) - columns.message
    if (!messageResized.value) columns.message = Math.max(columns.message, availableWidth.value - otherWidth)
    return columns
  })

  function resize(column: GraphColumnId, width: number): void {
    if (!Number.isFinite(width)) return
    if (column === 'message') messageResized.value = true
    const minimum = column === 'graph' ? requiredRail.value : GRAPH_COLUMN_MINIMUMS[column]
    requested.value = { ...requested.value, [column]: Math.max(minimum, Math.min(width, Math.max(minimum, GRAPH_COLUMN_MAXIMUMS[column]))) }
  }

  return { widths, requiredRail, availableWidth, resize }
}
