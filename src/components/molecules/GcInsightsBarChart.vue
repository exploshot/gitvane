<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { barGeometry, chartY, divergingY, niceAxis, tooltipPercent, useInsightsWidth } from '@/composables/insightsChart'
import { UI_LOCALE } from '@/constants/locale'
import {
  INSIGHTS_CHART_BOTTOM, INSIGHTS_CHART_HEIGHT, INSIGHTS_CHART_TOP, INSIGHTS_DATE_TICKS,
  INSIGHTS_DAY_MS, INSIGHTS_TOOLTIP_MAX_WIDTH, INSIGHTS_COPY as copy,
} from '@/constants/repositoryInsights'

type ActivityRow = { startDay: number; commits: number; additions: number; deletions: number }
const props = defineProps<{ rows: ActivityRow[]; mode: 'volume' | 'churn'; label: string }>()
const emit = defineEmits<{ select: [day: number] }>()
const plot = ref<HTMLElement | null>(null)
const width = useInsightsWidth(plot)
const hovered = ref<number | null>(null)
const number = new Intl.NumberFormat(UI_LOCALE)
const axisDate = new Intl.DateTimeFormat(UI_LOCALE, { month: 'short', day: 'numeric', timeZone: 'UTC' })
const maximum = computed(() => niceAxis(Math.max(0, ...props.rows.map(row => props.mode === 'volume'
  ? row.commits : Math.max(row.additions, row.deletions)))))
const ticks = computed(() => props.mode === 'volume'
  ? maximum.value.ticks.slice().reverse().map(value => ({ value, y: chartY(value, maximum.value.maximum) }))
  : [...maximum.value.ticks.slice(1).reverse().map(value => ({ value, y: divergingY(value, maximum.value.maximum) })),
    { value: 0, y: divergingY(0, maximum.value.maximum) },
    ...maximum.value.ticks.slice(1).map(value => ({ value: -value, y: divergingY(-value, maximum.value.maximum) }))])
const dateTicks = computed(() => {
  const count = Math.min(INSIGHTS_DATE_TICKS, props.rows.length)
  return Array.from({ length: count }, (_, index) => {
    const position = Math.round(index * (props.rows.length - 1) / Math.max(1, count - 1))
    return { row: props.rows[position]!, position: (position + 0.5) / props.rows.length * 100 }
  })
})
const active = computed(() => hovered.value === null ? null : props.rows[hovered.value] ?? null)
watch(() => props.rows, () => { hovered.value = null })

function locate(event: MouseEvent): number {
  const svg = event.currentTarget as SVGSVGElement
  const bounds = svg.getBoundingClientRect()
  if (bounds.width <= 0) return props.rows.length - 1
  return Math.max(0, Math.min(props.rows.length - 1, Math.floor((event.clientX - bounds.left) / bounds.width * props.rows.length)))
}
function select(): void {
  const row = props.rows[hovered.value ?? 0]
  if (row !== undefined) emit('select', row.startDay)
}
function selectAt(event: MouseEvent): void {
  hovered.value = locate(event)
  select()
}
function date(day: number): string { return new Date(day * INSIGHTS_DAY_MS).toISOString().slice(0, 10) }
</script>

<template>
  <GcEmptyState v-if="rows.length === 0" class="insights-chart-empty" icon="clock" :line="copy.noActivity" layout="stage" />
  <div v-else class="insights-chart" :style="{ '--chart-height': `${INSIGHTS_CHART_HEIGHT}px`, '--axis-width': `${number.format(maximum.maximum).length}ch`, '--tooltip-max-width': `${INSIGHTS_TOOLTIP_MAX_WIDTH}px` }">
    <div class="insights-y-axis">
      <span v-for="tick in ticks" :key="tick.value" :style="{ top: `${tick.y / INSIGHTS_CHART_HEIGHT * 100}%` }">{{ number.format(tick.value) }}</span>
    </div>
    <div ref="plot" class="insights-plot">
      <svg :viewBox="`0 0 ${width} ${INSIGHTS_CHART_HEIGHT}`" role="button" tabindex="0" :aria-label="label"
        @mousemove="hovered = locate($event)" @mouseleave="hovered = null" @click="selectAt" @keydown.enter="select">
        <line v-for="tick in ticks" :key="tick.value" :class="tick.value === 0 && mode === 'churn' ? 'insights-zero-line' : 'insights-gridline'" :x2="width"
          :y1="tick.y" :y2="tick.y" />
        <template v-for="(row, index) in rows" :key="row.startDay">
          <rect v-if="mode === 'volume'" class="insights-volume-bar"
            :x="barGeometry(index, rows.length, width, 0, 1).x" :width="barGeometry(index, rows.length, width, 0, 1).width"
            :y="chartY(row.commits, maximum.maximum)" :height="INSIGHTS_CHART_BOTTOM - chartY(row.commits, maximum.maximum)" />
          <template v-else>
            <rect class="insights-additions-bar" :x="barGeometry(index, rows.length, width, 0, 1).x"
              :width="barGeometry(index, rows.length, width, 0, 1).width" :y="divergingY(row.additions, maximum.maximum)"
              :height="divergingY(0, maximum.maximum) - divergingY(row.additions, maximum.maximum)" />
            <rect class="insights-deletions-bar" :x="barGeometry(index, rows.length, width, 0, 1).x"
              :width="barGeometry(index, rows.length, width, 0, 1).width" :y="divergingY(0, maximum.maximum)"
              :height="divergingY(-row.deletions, maximum.maximum) - divergingY(0, maximum.maximum)" />
          </template>
        </template>
        <line v-if="hovered !== null" class="insights-cursor" :x1="(hovered + 0.5) / rows.length * width"
          :x2="(hovered + 0.5) / rows.length * width" :y1="INSIGHTS_CHART_TOP" :y2="INSIGHTS_CHART_BOTTOM" />
      </svg>
      <div v-if="active !== null && hovered !== null" class="insights-tooltip" :style="{ left: `${tooltipPercent(hovered, rows.length, width)}%` }">
        {{ copy.volumeCell(date(active.startDay), number.format(active.commits), number.format(active.additions), number.format(active.deletions)) }}
      </div>
      <div class="insights-x-axis"><span v-for="tick in dateTicks" :key="tick.row.startDay"
        :style="{ left: `${tick.position}%` }">{{ axisDate.format(new Date(tick.row.startDay * INSIGHTS_DAY_MS)) }}</span></div>
    </div>
  </div>
</template>

<style scoped>
.insights-chart { display: grid; grid-template-columns: max(4ch, var(--axis-width)) minmax(0, 1fr); gap: var(--gc-size-8); min-width: 0; }
.insights-y-axis { position: relative; height: var(--chart-height); color: var(--gc-tx3); font-size: var(--gc-size-10); font-variant-numeric: tabular-nums; }
.insights-y-axis span { position: absolute; right: 0; transform: translateY(-50%); }
.insights-plot { position: relative; min-width: 0; }
.insights-plot svg { display: block; width: 100%; height: var(--chart-height); cursor: crosshair; }
.insights-gridline { stroke: var(--gc-bd2); stroke-width: 1; vector-effect: non-scaling-stroke; }
.insights-zero-line { stroke: var(--gc-tx3); stroke-width: 1; vector-effect: non-scaling-stroke; }
.insights-volume-bar { fill: var(--gc-ac2); }
.insights-additions-bar { fill: var(--gc-green); }
.insights-deletions-bar { fill: var(--gc-red); }
.insights-cursor { stroke: var(--gc-tx2); stroke-dasharray: 3 3; vector-effect: non-scaling-stroke; }
.insights-x-axis { position: relative; height: var(--gc-size-18); color: var(--gc-tx3); font-size: var(--gc-size-10); }
.insights-x-axis span { position: absolute; transform: translateX(-50%); white-space: nowrap; }
.insights-x-axis span:first-child { transform: none; }
.insights-x-axis span:last-child { transform: translateX(-100%); }
.insights-tooltip { position: absolute; top: var(--gc-size-4); z-index: 1; width: max-content; max-width: min(var(--tooltip-max-width), 100%); transform: translateX(-50%); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); padding: var(--gc-size-7); box-shadow: 0 var(--gc-size-4) var(--gc-size-12) var(--gc-shadow); color: var(--gc-tx); font-size: var(--gc-size-11); pointer-events: none; }
.insights-chart-empty { min-height: 180px; }
</style>
