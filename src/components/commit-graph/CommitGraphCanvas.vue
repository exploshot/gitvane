<script setup lang="ts">
import { onMounted, ref, watch } from 'vue'

import type { CommitGraphRow } from '@/composables/useCommitGraphLayout'
import { COMMIT_GRAPH_LANE_COLORS, COMMIT_GRAPH_LANE_WIDTH_PX, COMMIT_GRAPH_NODE_RADIUS_PX } from '@/constants/graph'

const props = defineProps<{
  rows: readonly CommitGraphRow[]
  rowHeight: number
  rowOffset: number
  laneCount: number
}>()

const canvasRef = ref<HTMLCanvasElement | null>(null)

function laneColor(lane: number): string {
  return COMMIT_GRAPH_LANE_COLORS[lane % COMMIT_GRAPH_LANE_COLORS.length] ?? COMMIT_GRAPH_LANE_COLORS[0]
}

function laneX(lane: number): number {
  return lane * COMMIT_GRAPH_LANE_WIDTH_PX + COMMIT_GRAPH_LANE_WIDTH_PX / 2
}

function draw(): void {
  const canvas = canvasRef.value
  if (canvas === null) return
  const ctx = canvas.getContext('2d')
  if (ctx === null) return

  const width = Math.max(1, props.laneCount) * COMMIT_GRAPH_LANE_WIDTH_PX
  const height = Math.max(1, props.rows.length) * props.rowHeight
  const pixelRatio = window.devicePixelRatio || 1
  canvas.width = Math.round(width * pixelRatio)
  canvas.height = Math.round(height * pixelRatio)
  canvas.style.width = `${width}px`
  canvas.style.height = `${height}px`
  ctx.setTransform(pixelRatio, 0, 0, pixelRatio, 0, 0)
  ctx.clearRect(0, 0, width, height)

  props.rows.forEach((row) => {
    const y = (row.row - props.rowOffset) * props.rowHeight + props.rowHeight / 2
    row.edges.forEach((edge) => {
      const parentY = (edge.parentRow - props.rowOffset) * props.rowHeight + props.rowHeight / 2
      ctx.strokeStyle = laneColor(row.lane)
      ctx.lineWidth = 2
      ctx.beginPath()
      ctx.moveTo(laneX(row.lane), y)
      if (edge.parentLane === row.lane) {
        ctx.lineTo(laneX(edge.parentLane), parentY)
      } else {
        const midY = (y + parentY) / 2
        ctx.bezierCurveTo(laneX(row.lane), midY, laneX(edge.parentLane), midY, laneX(edge.parentLane), parentY)
      }
      ctx.stroke()
    })
  })

  props.rows.forEach((row) => {
    const y = (row.row - props.rowOffset) * props.rowHeight + props.rowHeight / 2
    ctx.fillStyle = laneColor(row.lane)
    ctx.beginPath()
    ctx.arc(laneX(row.lane), y, COMMIT_GRAPH_NODE_RADIUS_PX, 0, Math.PI * 2)
    ctx.fill()
  })
}

onMounted(draw)
watch(() => [props.rows, props.rowOffset, props.laneCount], draw)
</script>

<template>
  <canvas ref="canvasRef" class="pointer-events-none" />
</template>
