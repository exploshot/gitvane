<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'

import type { CommitGraphRow } from '@/composables/useCommitGraphLayout'
import { COMMIT_GRAPH_INVALID_LANE, COMMIT_GRAPH_LANE_COLORS, COMMIT_GRAPH_LANE_WIDTH_PX, COMMIT_GRAPH_NODE_RADIUS_PX, COMMIT_GRAPH_VISIBLE_LANE_LIMIT, COMMIT_GRAPH_OVERFLOW_DASH, renderedGraphLaneCount, projectedGraphLane } from '@/constants/graph'

import { GRAPH_HOVER_DIM_OPACITY, GRAPH_HOVER_TRANSITION_MS, GRAPH_WIP_DASH } from '@/constants/graphWorkspace'
import { INTERFACE_SCALE_EVENT } from '@/constants/settings'
import { canvasPixelRatio } from '@/composables/interfaceScale'

const MINIMUM_CANVAS_DIMENSION_PX = 1
const COMMIT_GRAPH_EDGE_STROKE_WIDTH_PX = 2

const props = defineProps<{
  rows: readonly CommitGraphRow[]
  edgeRows: readonly CommitGraphRow[]
  rowCount?: number
  rowHeight: number
  rowOffset: number
  laneCount: number
  dimUnrelated?: boolean
  ancestry?: ReadonlySet<string> | null
  dimmedShas?: ReadonlySet<string>
}>()

const canvasRef = ref<HTMLCanvasElement | null>(null)
let frame: number | null = null
let fadeStart: number | null = null
let fadePending = false
let dimOpacity = GRAPH_HOVER_DIM_OPACITY

function scheduleDraw(): void {
  if (frame !== null) return
  frame = requestAnimationFrame(timestamp => {
    frame = null
    if (fadePending) {
      if (fadeStart === null) fadeStart = timestamp
      const reduced = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches === true
      const progress = reduced ? 1 : Math.min(1, (timestamp - fadeStart) / GRAPH_HOVER_TRANSITION_MS)
      dimOpacity = 1 + (GRAPH_HOVER_DIM_OPACITY - 1) * progress
      fadePending = progress < 1
    }
    draw()
    if (fadePending) scheduleDraw()
  })
}

function laneColor(lane: number): string {
  const color = COMMIT_GRAPH_LANE_COLORS[lane % COMMIT_GRAPH_LANE_COLORS.length]
  if (color === undefined) throw new RangeError(COMMIT_GRAPH_INVALID_LANE)
  return color
}

function laneX(lane: number): number {
  return projectedGraphLane(lane) * COMMIT_GRAPH_LANE_WIDTH_PX + COMMIT_GRAPH_LANE_WIDTH_PX / 2
}

function rowY(row: number): number {
  return (row - props.rowOffset) * props.rowHeight + props.rowHeight / 2
}

function draw(): void {
  const canvas = canvasRef.value
  if (canvas === null) return
  const ctx = canvas.getContext('2d')
  if (ctx === null) return

  const width = Math.max(MINIMUM_CANVAS_DIMENSION_PX, renderedGraphLaneCount(props.laneCount)) * COMMIT_GRAPH_LANE_WIDTH_PX
  const height = Math.max(MINIMUM_CANVAS_DIMENSION_PX, props.rowCount ?? props.rows.length) * props.rowHeight
  const pixelRatio = canvasPixelRatio()
  const backingWidth = Math.round(width * pixelRatio)
  const backingHeight = Math.round(height * pixelRatio)
  if (canvas.width !== backingWidth) canvas.width = backingWidth
  if (canvas.height !== backingHeight) canvas.height = backingHeight
  canvas.style.width = `${width}px`
  canvas.style.height = `${height}px`
  ctx.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0)
  ctx.clearRect(0, 0, width, height)

  const paintedEdges = new Set<string>()
  props.edgeRows.forEach((row) => {
    const y = Math.max(-props.rowHeight, Math.min(height + props.rowHeight, rowY(row.row)))
    row.edges.forEach((edge) => {
      const parentY = Math.max(-props.rowHeight, Math.min(height + props.rowHeight, rowY(edge.parentRow)))
      const overflow = row.lane >= COMMIT_GRAPH_VISIBLE_LANE_LIMIT || edge.parentLane >= COMMIT_GRAPH_VISIBLE_LANE_LIMIT
      const fromX = laneX(row.lane)
      const toX = laneX(edge.parentLane)
      const color = laneColor(row.lane)
      const key = `${fromX}:${y}:${toX}:${parentY}:${color}:${overflow}`
      if (paintedEdges.has(key)) return
      paintedEdges.add(key)
      ctx.globalAlpha = props.dimmedShas !== undefined
        ? (props.dimmedShas.has(row.sha) || props.dimmedShas.has(edge.parentSha) ? dimOpacity : 1)
        : props.dimUnrelated === false || props.ancestry == null || (props.ancestry.has(row.sha) && props.ancestry.has(edge.parentSha)) ? 1 : dimOpacity
      ctx.setLineDash(row.worktree ? GRAPH_WIP_DASH : overflow ? COMMIT_GRAPH_OVERFLOW_DASH : [])
      ctx.strokeStyle = color
      ctx.lineWidth = COMMIT_GRAPH_EDGE_STROKE_WIDTH_PX
      ctx.beginPath()
      ctx.moveTo(fromX, y)
      if (fromX === toX) {
        ctx.lineTo(toX, parentY)
      } else {
        const midY = (y + parentY) / 2
        ctx.bezierCurveTo(fromX, midY, toX, midY, toX, parentY)
      }
      ctx.stroke()
    })
  })

  ctx.setLineDash([])
  props.rows.forEach((row) => {
    const y = rowY(row.row)
    ctx.globalAlpha = props.dimmedShas !== undefined
      ? (props.dimmedShas.has(row.sha) ? dimOpacity : 1)
      : props.dimUnrelated === false || props.ancestry == null || props.ancestry.has(row.sha) ? 1 : dimOpacity
    ctx.fillStyle = laneColor(row.lane)
    ctx.strokeStyle = laneColor(row.lane)
    ctx.setLineDash(row.worktree ? GRAPH_WIP_DASH : [])
    ctx.beginPath()
    const x = laneX(row.lane)
    if (row.lane >= COMMIT_GRAPH_VISIBLE_LANE_LIMIT) {
      ctx.moveTo(x, y - COMMIT_GRAPH_NODE_RADIUS_PX)
      ctx.lineTo(x + COMMIT_GRAPH_NODE_RADIUS_PX, y)
      ctx.lineTo(x, y + COMMIT_GRAPH_NODE_RADIUS_PX)
      ctx.lineTo(x - COMMIT_GRAPH_NODE_RADIUS_PX, y)
      ctx.closePath()
    } else ctx.arc(x, y, COMMIT_GRAPH_NODE_RADIUS_PX, 0, Math.PI * 2)
    if (row.worktree) ctx.stroke()
    else ctx.fill()
  })
}

watch(() => [props.ancestry, props.dimUnrelated, props.dimmedShas], () => {
  fadeStart = null
  fadePending = props.dimmedShas !== undefined ? props.dimmedShas.size > 0 : props.ancestry != null && props.dimUnrelated !== false
  dimOpacity = fadePending ? 1 : GRAPH_HOVER_DIM_OPACITY
  scheduleDraw()
}, { flush: 'sync' })
onMounted(() => { draw(); window.addEventListener(INTERFACE_SCALE_EVENT, scheduleDraw) })
watch(() => [props.rows, props.edgeRows, props.rowOffset, props.rowHeight, props.laneCount, props.ancestry, props.rowCount, props.dimUnrelated], scheduleDraw)
onBeforeUnmount(() => { if (frame !== null) cancelAnimationFrame(frame); window.removeEventListener(INTERFACE_SCALE_EVENT, scheduleDraw) })
</script>

<template>
  <canvas ref="canvasRef" :data-overflow-lanes="Math.max(0, laneCount - COMMIT_GRAPH_VISIBLE_LANE_LIMIT)" class="pointer-events-none" />
</template>
