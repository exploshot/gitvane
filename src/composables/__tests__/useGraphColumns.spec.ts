import { describe, expect, it } from 'vitest'

import { graphGridTemplate, graphMinimumWidth, useGraphColumns } from '@/composables/useGraphColumns'
import { COMMIT_GRAPH_MAX_RAIL_WIDTH_PX } from '@/constants/graph'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_COLUMN_IDS, GRAPH_COLUMN_MINIMUMS } from '@/constants/graphWorkspace'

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
    for (const column of GRAPH_COLUMN_IDS) {
      const width = columns.widths.value[column]
      if (width === 0) expect(['when', 'author', 'sha']).toContain(column)
      else expect(width).toBeGreaterThanOrEqual(GRAPH_COLUMN_MINIMUMS[column])
    }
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

  it('progressively hides metadata while protecting readable refs and message space', () => {
    const columns = useGraphColumns()
    columns.availableWidth.value = 720
    expect(columns.widths.value.when).toBeGreaterThan(0)
    expect(columns.widths.value.author).toBeGreaterThan(0)
    expect(columns.widths.value.sha).toBe(0)
    columns.availableWidth.value = 600
    expect(columns.widths.value.author).toBe(0)
    expect(columns.widths.value.when).toBe(0)
    columns.availableWidth.value = 520
    expect(columns.widths.value.sha).toBe(0)
    expect(columns.widths.value.refs).toBeLessThan(GRAPH_COLUMN_DEFAULTS.refs)
    expect(columns.widths.value.message).toBeGreaterThanOrEqual(GRAPH_COLUMN_MINIMUMS.message)
    expect(graphMinimumWidth(columns.widths.value)).toBe(520)
  })

  it('gives the subject room while keeping author and date at a typical history width', () => {
    const columns = useGraphColumns()
    columns.availableWidth.value = 720
    expect(columns.widths.value.message).toBeGreaterThanOrEqual(GRAPH_COLUMN_DEFAULTS.message)
    expect(columns.widths.value.refs).toBeGreaterThanOrEqual(GRAPH_COLUMN_MINIMUMS.refs)
    expect(columns.widths.value.author).toBeGreaterThan(0)
    expect(columns.widths.value.when).toBeGreaterThan(0)
  })

  it('restores explicit column widths when a constrained center panel grows again', () => {
    const columns = useGraphColumns()
    columns.resize('refs', 220)
    columns.resize('author', 180)
    columns.resize('when', 90)
    columns.resize('sha', 110)
    columns.resize('message', 420)
    columns.availableWidth.value = 1400
    const requested = { ...columns.widths.value }
    columns.availableWidth.value = 400
    expect(columns.widths.value.author).toBe(0)
    expect(columns.widths.value.when).toBe(0)
    expect(columns.widths.value.sha).toBe(0)
    columns.availableWidth.value = 1400
    expect(columns.widths.value).toEqual(requested)
  })

  it('allows deliberate horizontal overflow before crushing branch labels or required graph lanes', () => {
    const columns = useGraphColumns()
    columns.requiredRail.value = COMMIT_GRAPH_MAX_RAIL_WIDTH_PX
    columns.availableWidth.value = 300
    expect(columns.widths.value.refs).toBe(GRAPH_COLUMN_MINIMUMS.refs)
    expect(columns.widths.value.graph).toBe(COMMIT_GRAPH_MAX_RAIL_WIDTH_PX)
    expect(columns.widths.value.message).toBe(GRAPH_COLUMN_MINIMUMS.message)
    expect(graphMinimumWidth(columns.widths.value)).toBeGreaterThan(columns.availableWidth.value)
  })

  it('caps lanes and gives commit messages the remaining width in a narrow pane', () => {
    const columns = useGraphColumns()
    columns.requiredRail.value = 1000
    columns.availableWidth.value = 430
    expect(columns.widths.value.graph).toBeLessThanOrEqual(COMMIT_GRAPH_MAX_RAIL_WIDTH_PX)
    expect(columns.widths.value.message).toBeGreaterThanOrEqual(GRAPH_COLUMN_MINIMUMS.message)
    expect(columns.widths.value.refs).toBeLessThan(GRAPH_COLUMN_DEFAULTS.refs)
  })

})
