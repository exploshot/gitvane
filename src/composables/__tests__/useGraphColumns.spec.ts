import { describe, expect, it } from 'vitest'

import { graphGridTemplate, graphMinimumWidth, useGraphColumns } from '@/composables/useGraphColumns'
import { COMMIT_GRAPH_MAX_RAIL_WIDTH_PX } from '@/constants/graph'
import { GRAPH_COLUMN_IDS, GRAPH_COLUMN_MINIMUMS } from '@/constants/graphWorkspace'

describe('useGraphColumns', () => {
  it('keeps all six column widths shared and enforces minima', () => {
    const columns = useGraphColumns()
    expect(GRAPH_COLUMN_IDS).toHaveLength(6)
    for (const column of GRAPH_COLUMN_IDS) {
      columns.resize(column, 0)
      expect(columns.widths.value[column]).toBeGreaterThanOrEqual(GRAPH_COLUMN_MINIMUMS[column])
    }
    expect(graphGridTemplate(columns.widths.value).split(' ')).toHaveLength(GRAPH_COLUMN_IDS.length)
  })

  it('fills available width while bounding even excessive requested lane widths', () => {
    const columns = useGraphColumns()
    columns.availableWidth.value = 1400
    expect(graphMinimumWidth(columns.widths.value)).toBe(1400)
    columns.requiredRail.value = 900
    expect(columns.widths.value.graph).toBe(COMMIT_GRAPH_MAX_RAIL_WIDTH_PX)
    columns.resize('graph', 100)
    expect(columns.widths.value.graph).toBe(COMMIT_GRAPH_MAX_RAIL_WIDTH_PX)
    expect(columns.widths.value.message).toBeGreaterThanOrEqual(GRAPH_COLUMN_MINIMUMS.message)
  })
  it('fits all columns into the viewport after oversized column resizing', () => {
    const columns = useGraphColumns()
    columns.availableWidth.value = 700
    columns.requiredRail.value = 16_000
    for (const column of GRAPH_COLUMN_IDS) columns.resize(column, 10_000)
    expect(graphMinimumWidth(columns.widths.value)).toBe(700)
    expect(columns.widths.value.graph).toBe(COMMIT_GRAPH_MAX_RAIL_WIDTH_PX)
    for (const column of GRAPH_COLUMN_IDS) expect(columns.widths.value[column]).toBeGreaterThanOrEqual(GRAPH_COLUMN_MINIMUMS[column])
  })

  it('lets a manually resized message column shrink below its initial auto-filled width', () => {
    const columns = useGraphColumns()
    columns.availableWidth.value = 1400
    expect(columns.widths.value.message).toBeGreaterThan(320)
    columns.resize('message', 240)
    expect(columns.widths.value.message).toBe(240)
    columns.availableWidth.value = 1800
    expect(columns.widths.value.message).toBe(240)
  })

})
