import { enableAutoUnmount, mount } from '@vue/test-utils'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { GRAPH_HOVER_DIM_OPACITY, GRAPH_HOVER_TRANSITION_MS, GRAPH_WIP_DASH } from '@/constants/graphWorkspace'
import GcCommitGraphCanvas from '@/components/molecules/GcCommitGraphCanvas.vue'
import { countCommitGraphLanes, type CommitGraphRow } from '@/composables/useCommitGraphLayout'
import { COMMIT_GRAPH_INVALID_LANE, COMMIT_GRAPH_LANE_WIDTH_PX, COMMIT_GRAPH_NODE_RADIUS_PX, COMMIT_ROW_HEIGHT_PX, COMMIT_GRAPH_MAX_RAIL_WIDTH_PX, COMMIT_GRAPH_VISIBLE_LANE_LIMIT, COMMIT_GRAPH_OVERFLOW_DASH, COMMIT_GRAPH_LANE_COLORS } from '@/constants/graph'
import { applyInterfaceScale } from '@/composables/interfaceScale'

enableAutoUnmount(afterEach)

const FORMER_LANE_LIMIT = 24
const PIXEL_RATIO = 2
let nextFrame = 0
const frames = new Map<number, FrameRequestCallback>()
function flushFrames(timestamp = 0): void {
  const pending = [...frames.values()]
  frames.clear()
  pending.forEach(callback => callback(timestamp))
}
const context = {
  setTransform: vi.fn<CanvasRenderingContext2D['setTransform']>(),
  clearRect: vi.fn<CanvasRenderingContext2D['clearRect']>(),
  setLineDash: vi.fn<CanvasRenderingContext2D['setLineDash']>(),
  closePath: vi.fn<CanvasRenderingContext2D['closePath']>(),
  beginPath: vi.fn<CanvasRenderingContext2D['beginPath']>(),
  moveTo: vi.fn<CanvasRenderingContext2D['moveTo']>(),
  lineTo: vi.fn<CanvasRenderingContext2D['lineTo']>(),
  bezierCurveTo: vi.fn<CanvasRenderingContext2D['bezierCurveTo']>(),
  stroke: vi.fn<CanvasRenderingContext2D['stroke']>(),
  arc: vi.fn<CanvasRenderingContext2D['arc']>(),
  fill: vi.fn<CanvasRenderingContext2D['fill']>(),
  globalAlpha: 1,
  strokeStyle: '',
  fillStyle: '',
  lineWidth: 0,
}

beforeEach(() => {
  vi.clearAllMocks()
  frames.clear()
  vi.stubGlobal('requestAnimationFrame', (callback: FrameRequestCallback) => { frames.set(++nextFrame, callback); return nextFrame })
  vi.stubGlobal('cancelAnimationFrame', (id: number) => { frames.delete(id) })
  vi.spyOn(HTMLCanvasElement.prototype, 'getContext').mockReturnValue(context as unknown as CanvasRenderingContext2D)
  vi.stubGlobal('devicePixelRatio', PIXEL_RATIO)
  applyInterfaceScale(100)
})

afterEach(() => {
  applyInterfaceScale(100)
  context.fill.mockReset()
  vi.restoreAllMocks()
  vi.unstubAllGlobals()
})

function mountCanvas(rows: CommitGraphRow[], edgeRows = rows, rowOffset = 0, laneCount = countCommitGraphLanes(rows)) {
  const wrapper = mount(GcCommitGraphCanvas, {
    props: { rows, edgeRows, rowOffset, laneCount, rowHeight: COMMIT_ROW_HEIGHT_PX },
  })
  expect(HTMLCanvasElement.prototype.getContext).toHaveBeenCalledWith('2d')
  expect(context.setTransform).toHaveBeenCalledWith(PIXEL_RATIO, 0, 0, PIXEL_RATIO, 0, 0)
  expect(context.clearRect).toHaveBeenCalledTimes(1)
  return wrapper
}

describe('GcCommitGraphCanvas', () => {
  it('redraws a crisp backing store when interface scale changes', () => {
    const wrapper = mountCanvas([{ sha: 'head', row: 0, lane: 0, edges: [] }])
    applyInterfaceScale(150)
    flushFrames()
    const ratio = PIXEL_RATIO * 1.5
    expect(wrapper.get('canvas').element.width).toBe(COMMIT_GRAPH_LANE_WIDTH_PX * ratio)
    expect(wrapper.get('canvas').element.height).toBe(COMMIT_ROW_HEIGHT_PX * ratio)
    expect(context.setTransform).toHaveBeenLastCalledWith(ratio, 0, 0, ratio, 0, 0)
  })
  it('gives every adjacent visible lane a distinct colour', () => {
    expect(COMMIT_GRAPH_LANE_COLORS.length).toBeGreaterThanOrEqual(COMMIT_GRAPH_VISIBLE_LANE_LIMIT)
    for (let lane = 1; lane < COMMIT_GRAPH_VISIBLE_LANE_LIMIT; lane += 1) {
      expect(COMMIT_GRAPH_LANE_COLORS[lane]).not.toBe(COMMIT_GRAPH_LANE_COLORS[lane - 1])
    }
  })

  it('draws a WIP connector vertically in its HEAD lane', () => {
    const lane = 2
    const head: CommitGraphRow = { sha: 'head', row: 1, lane, edges: [] }
    const wip: CommitGraphRow = { sha: 'worktree:/topic', row: 0, lane, worktree: true,
      edges: [{ parentSha: head.sha, parentRow: head.row, parentLane: lane }] }
    const rows = [wip, head]
    const wrapper = mountCanvas(rows)
    expect(context.arc.mock.calls.length).toBe(wrapper.props('rows').length)
    const x = lane * COMMIT_GRAPH_LANE_WIDTH_PX + COMMIT_GRAPH_LANE_WIDTH_PX / 2
    expect(context.moveTo).toHaveBeenCalledWith(x, COMMIT_ROW_HEIGHT_PX / 2)
    expect(context.lineTo).toHaveBeenCalledWith(x, COMMIT_ROW_HEIGHT_PX * 1.5)
    expect(context.bezierCurveTo).not.toHaveBeenCalled()
    expect(context.setLineDash).toHaveBeenCalledWith(GRAPH_WIP_DASH)
  })

  it('deduplicates identical projected strokes for thousands of spanning overflow edges', () => {
    const population = 10_000
    const edgeRows: CommitGraphRow[] = Array.from({ length: population }, (_, index) => ({
      sha: `source-${index}`, row: 0, lane: COMMIT_GRAPH_VISIBLE_LANE_LIMIT + index,
      edges: [{ parentSha: `parent-${index}`, parentRow: 20_000, parentLane: COMMIT_GRAPH_VISIBLE_LANE_LIMIT + index }],
    }))
    expect(edgeRows).toHaveLength(population)
    const visible: CommitGraphRow[] = [{ sha: 'visible', row: 10_000, lane: 0, edges: [] }]
    mountCanvas(visible, edgeRows, 10_000, population + COMMIT_GRAPH_VISIBLE_LANE_LIMIT)
    expect(context.stroke).toHaveBeenCalledTimes(COMMIT_GRAPH_LANE_COLORS.length)
    expect(context.fill).toHaveBeenCalledTimes(1)
    expect(context.lineTo).toHaveBeenCalledTimes(COMMIT_GRAPH_LANE_COLORS.length)
  })

  it('offsets node and parent coordinates from the first window row', async () => {
    const rows: CommitGraphRow[] = [
      { sha: 'child', row: 10, lane: 0, edges: [{ parentSha: 'parent', parentRow: 11, parentLane: 0 }] },
      { sha: 'parent', row: 11, lane: 0, edges: [] },
    ]
    const wrapper = mountCanvas(rows, rows, 10)
    const x = COMMIT_GRAPH_LANE_WIDTH_PX / 2
    expect(context.arc.mock.calls).toHaveLength(wrapper.props('rows').length)
    expect(context.stroke.mock.calls).toHaveLength(rows.flatMap((row) => row.edges).length)
    expect(context.moveTo).toHaveBeenCalledWith(x, COMMIT_ROW_HEIGHT_PX / 2)
    expect(context.lineTo).toHaveBeenCalledWith(x, COMMIT_ROW_HEIGHT_PX * 1.5)
    expect(context.arc).toHaveBeenNthCalledWith(1, x, COMMIT_ROW_HEIGHT_PX / 2, COMMIT_GRAPH_NODE_RADIUS_PX, 0, Math.PI * 2)
    expect(context.arc).toHaveBeenNthCalledWith(2, x, COMMIT_ROW_HEIGHT_PX * 1.5, COMMIT_GRAPH_NODE_RADIUS_PX, 0, Math.PI * 2)
    await wrapper.setProps({ rowOffset: 9 })
    flushFrames()
    expect(context.moveTo).toHaveBeenLastCalledWith(x, COMMIT_ROW_HEIGHT_PX * 1.5)
    await wrapper.setProps({ rowHeight: COMMIT_ROW_HEIGHT_PX * 2 })
    flushFrames()
    expect(context.moveTo).toHaveBeenLastCalledWith(x, COMMIT_ROW_HEIGHT_PX * 3)
  })

  it('keeps empty canvas backing dimensions nonzero', () => {
    const wrapper = mountCanvas([])
    expect(wrapper.props('rows')).toHaveLength(0)
    expect(wrapper.get('canvas').element.width).toBe(COMMIT_GRAPH_LANE_WIDTH_PX * PIXEL_RATIO)
    expect(wrapper.get('canvas').element.height).toBe(COMMIT_ROW_HEIGHT_PX * PIXEL_RATIO)
    expect(context.clearRect).toHaveBeenCalledWith(0, 0, COMMIT_GRAPH_LANE_WIDTH_PX, COMMIT_ROW_HEIGHT_PX)
    expect(context.arc).not.toHaveBeenCalled()
  })

  it('clamps spanning edges to one row outside the visible canvas', async () => {
    const rows: CommitGraphRow[] = [{ sha: 'visible', row: 20, lane: 0, edges: [] }]
    const edgeRows: CommitGraphRow[] = [
      { sha: 'child', row: 0, lane: 0, edges: [{ parentSha: 'parent', parentRow: 40, parentLane: 1 }] },
    ]
    const wrapper = mountCanvas(rows, edgeRows, 20, 2)
    const startY = -COMMIT_ROW_HEIGHT_PX
    const endY = COMMIT_ROW_HEIGHT_PX * 2
    const startX = COMMIT_GRAPH_LANE_WIDTH_PX / 2
    const endX = COMMIT_GRAPH_LANE_WIDTH_PX * 1.5
    const midY = (startY + endY) / 2
    expect(context.stroke.mock.calls).toHaveLength(edgeRows.flatMap((row) => row.edges).length)
    expect(context.stroke.mock.calls.length).toBeGreaterThan(0)
    expect(context.moveTo).toHaveBeenLastCalledWith(startX, startY)
    expect(context.bezierCurveTo).toHaveBeenLastCalledWith(startX, midY, endX, midY, endX, endY)
    expect(context.arc.mock.calls).toHaveLength(wrapper.props('rows').length)
    expect(context.arc).toHaveBeenCalledWith(startX, COMMIT_ROW_HEIGHT_PX / 2, COMMIT_GRAPH_NODE_RADIUS_PX, 0, Math.PI * 2)
    await wrapper.setProps({ rowOffset: 21 })
    flushFrames()
    expect(context.bezierCurveTo).toHaveBeenLastCalledWith(
      startX, midY, endX, midY, endX, endY,
    )
  })

  it('coalesces prop updates into one frame and cancels pending work on unmount', async () => {
    const rows: CommitGraphRow[] = [{ sha: 'visible', row: 20, lane: 0, edges: [] }]
    const wrapper = mountCanvas(rows, rows, 20)
    await wrapper.setProps({ rowOffset: 21 })
    await wrapper.setProps({ rowOffset: 22 })
    expect(frames.size).toBe(1)
    expect(context.clearRect).toHaveBeenCalledTimes(1)
    flushFrames()
    expect(context.clearRect).toHaveBeenCalledTimes(2)
    await wrapper.setProps({ rowOffset: 23 })
    wrapper.unmount()
    expect(frames.size).toBe(0)
  })

  it('keeps all nodes and original lane identities while marking projected overflow', () => {
    const parents = Array.from({ length: FORMER_LANE_LIMIT + 2 }, (_, index) => `parent-${index}`)
    const rows: CommitGraphRow[] = [
      { sha: 'merge', row: 0, lane: 0, edges: parents.map((parent, index) => ({ parentSha: parent, parentRow: index + 1, parentLane: index })) },
      ...parents.map((sha, index) => ({ sha, row: index + 1, lane: index, edges: [] })),
    ]
    const originalLanes = rows.map(row => row.lane)
    const overflow = rows.filter(row => row.lane >= COMMIT_GRAPH_VISIBLE_LANE_LIMIT)
    expect(overflow.length).toBeGreaterThan(0)
    const wrapper = mountCanvas(rows)
    const width = Number.parseFloat(wrapper.get('canvas').element.style.width)
    expect(width).toBe(COMMIT_GRAPH_MAX_RAIL_WIDTH_PX)
    expect(wrapper.get('canvas').attributes('data-overflow-lanes')).toBe(String(parents.length - COMMIT_GRAPH_VISIBLE_LANE_LIMIT))
    expect(rows.map(row => row.lane)).toEqual(originalLanes)
    expect(context.fill).toHaveBeenCalledTimes(rows.length)
    expect(context.arc).toHaveBeenCalledTimes(rows.length - overflow.length)
    expect(context.closePath).toHaveBeenCalledTimes(overflow.length)
    expect(context.setLineDash).toHaveBeenCalledWith(COMMIT_GRAPH_OVERFLOW_DASH)
    expect(context.setLineDash).toHaveBeenLastCalledWith([])
    expect(context.stroke).toHaveBeenCalledTimes(parents.length)
    for (const [x] of [...context.arc.mock.calls, ...context.moveTo.mock.calls, ...context.lineTo.mock.calls]) {
      expect(x).toBeGreaterThanOrEqual(0)
      expect(x).toBeLessThan(width)
    }
    for (const [firstX, , secondX, , endX] of context.bezierCurveTo.mock.calls) {
      for (const x of [firstX, secondX, endX]) expect(x).toBeLessThan(width)
    }
  })

  it('fails a missing lane color lookup instead of substituting a color', () => {
    const rows: CommitGraphRow[] = [{ sha: 'invalid', row: 0, lane: -1, edges: [] }]
    expect(() => mountCanvas(rows)).toThrow(COMMIT_GRAPH_INVALID_LANE)
    expect(HTMLCanvasElement.prototype.getContext).toHaveBeenCalledWith('2d')
  })
})

it('fades classified unrelated canvas nodes and leaves known ancestry bright', async () => {
  const rows: CommitGraphRow[] = [
    { sha: 'hovered', row: 0, lane: 0, edges: [] },
    { sha: 'other', row: 1, lane: 1, edges: [] },
  ]
  const wrapper = mountCanvas(rows)
  const painted: number[] = []
  context.fill.mockImplementation(() => { painted.push(context.globalAlpha) })
  await wrapper.setProps({ ancestry: new Set(['hovered']), dimUnrelated: true })
  flushFrames(0)
  expect(painted.slice(-2)).toEqual([1, 1])
  flushFrames(GRAPH_HOVER_TRANSITION_MS / 2)
  expect(painted.at(-2)).toBe(1)
  expect(painted.at(-1)).toBeCloseTo((1 + GRAPH_HOVER_DIM_OPACITY) / 2)
  flushFrames(GRAPH_HOVER_TRANSITION_MS)
  expect(painted.at(-2)).toBe(1)
  expect(painted.at(-1)).toBeCloseTo(GRAPH_HOVER_DIM_OPACITY)
  expect(frames.size).toBe(0)
  await wrapper.setProps({ ancestry: null })
  flushFrames(GRAPH_HOVER_TRANSITION_MS)
  expect(painted.slice(-2)).toEqual([1, 1])
})

it('skips canvas motion for reduced motion and never dims unknown ancestry', async () => {
  vi.stubGlobal('matchMedia', () => ({ matches: true }))
  const rows: CommitGraphRow[] = [{ sha: 'other', row: 0, lane: 0, edges: [] }]
  const wrapper = mountCanvas(rows)
  await wrapper.setProps({ ancestry: new Set(['hovered']), dimUnrelated: true })
  flushFrames()
  expect(context.globalAlpha).toBeCloseTo(GRAPH_HOVER_DIM_OPACITY)
  expect(frames.size).toBe(0)
  await wrapper.setProps({ dimUnrelated: false })
  flushFrames()
  expect(context.globalAlpha).toBe(1)
  expect(frames.size).toBe(0)
})

it('fades proven descendant nodes and edges while incomplete ancestry stays bright', async () => {
  const rows: CommitGraphRow[] = [
    { sha: 'newer', row: 0, lane: 0, edges: [{ parentSha: 'hovered', parentRow: 1, parentLane: 0 }] },
    { sha: 'hovered', row: 1, lane: 0, edges: [{ parentSha: 'older', parentRow: 2, parentLane: 0 }] },
    { sha: 'older', row: 2, lane: 0, edges: [] },
    { sha: 'unknown', row: 3, lane: 1, edges: [] },
  ]
  const wrapper = mountCanvas(rows)
  const nodes: number[] = []
  const edges: number[] = []
  context.fill.mockImplementation(() => { nodes.push(context.globalAlpha) })
  context.stroke.mockImplementation(() => { edges.push(context.globalAlpha) })
  await wrapper.setProps({ ancestry: new Set(['hovered', 'older']), dimUnrelated: false, dimmedShas: new Set(['newer']) })
  flushFrames(0)
  flushFrames(GRAPH_HOVER_TRANSITION_MS)
  expect(nodes.at(-4)).toBeCloseTo(GRAPH_HOVER_DIM_OPACITY)
  expect(nodes.slice(-3)).toEqual([1, 1, 1])
  expect(edges.at(-2)).toBeCloseTo(GRAPH_HOVER_DIM_OPACITY)
  expect(edges.at(-1)).toBe(1)
  await wrapper.setProps({ ancestry: null, dimmedShas: new Set() })
  flushFrames(GRAPH_HOVER_TRANSITION_MS)
  expect(nodes.slice(-4)).toEqual([1, 1, 1, 1])
  context.stroke.mockReset()
})
