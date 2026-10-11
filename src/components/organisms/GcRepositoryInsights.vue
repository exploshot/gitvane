<script setup lang="ts">
import { computed, onBeforeUnmount, ref, shallowRef, watch } from 'vue'

import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { REMOTE_SESSION_ERROR_CODES, REPOSITORY_GONE_ERROR_CODES } from '@/constants/repositoryRefresh'
import {
  INSIGHTS_COPY as copy, INSIGHTS_DAY_MS, INSIGHTS_DEFAULT_DAYS, INSIGHTS_HEAT_CLASSES,
  INSIGHTS_HISTORY_DAYS, INSIGHTS_HOURS, INSIGHTS_POLL_MS, INSIGHTS_SELECTION_LIMIT,
  INSIGHTS_WEEKDAYS, INSIGHTS_EPOCH_WEEKDAY_OFFSET, INSIGHTS_CALENDAR_DAYS,
  INSIGHTS_SHORT_SHA_LENGTH, INSIGHTS_GROUPINGS, INSIGHTS_PERCENT, INSIGHTS_DATE_CHARS,
  INSIGHTS_CHART_WIDTH, INSIGHTS_CHART_HEIGHT, INSIGHTS_CHART_TOP, INSIGHTS_CHART_BOTTOM,
  INSIGHTS_AXIS_TICKS, INSIGHTS_DATE_TICKS, INSIGHTS_PUNCH_MIN_RADIUS, INSIGHTS_PUNCH_MAX_RADIUS,
  INSIGHTS_DATE_PRESETS, INSIGHTS_PUNCH_HOUR_LABEL_STEP, INSIGHTS_CHART_POINT_RADIUS,
} from '@/constants/repositoryInsights'
import { useMessagesStore } from '@/stores/messages'
import { commands } from '@/types/generated/bindings'
import type {
  ActivityCommit, ActivityGrouping, ActivityQuery, ActivitySelection, IpcError, RepositoryActivity,
} from '@/types/generated/bindings'

const props = defineProps<{ repoPath: string | null }>()
const emit = defineEmits<{ openCommit: [sha: string] }>()
type InsightFailure = { code: string; message: string }

const messages = useMessagesStore()
const number = new Intl.NumberFormat()
const month = new Intl.DateTimeFormat(undefined, { month: 'short', timeZone: 'UTC' })
const axisDate = new Intl.DateTimeFormat(undefined, { month: 'short', day: 'numeric', timeZone: 'UTC' })
const today = Math.floor(Date.now() / INSIGHTS_DAY_MS)
const earliest = today - INSIGHTS_HISTORY_DAYS + 1
const fromDay = ref(today - INSIGHTS_DEFAULT_DAYS + 1)
const throughDay = ref(today)
const grouping = ref<ActivityGrouping>('week')
const activity = shallowRef<RepositoryActivity | null>(null)
const selected = ref<ActivitySelection | null>(null)
const matching = shallowRef<ActivityCommit[]>([])
const hasMore = ref(false)
const loading = ref(false)
const hovered = ref<number | null>(null)
const indexComplete = ref(false)
const snapshot = ref<string | null>(null)
let generation = 0
let requestSerial = 0
let timer: ReturnType<typeof setTimeout> | null = null

useBackgroundStatusTask({ kind: 'component-progress', active: () => activity.value?.state !== 'unavailable'
  && (loading.value || activity.value?.state === 'building' || !indexComplete.value && snapshot.value !== null),
  repoPath: () => props.repoPath, subject: () => copy.loading })

const available = computed(() => activity.value?.state === 'ready' ? activity.value : null)
const calendarCounts = computed(() => new Map(available.value?.calendar.map(day => [day.day, day.commits]) ?? []))
const calendarStart = computed(() => Math.max(fromDay.value, throughDay.value - INSIGHTS_CALENDAR_DAYS + 1))
const calendarDays = computed(() => Array.from({ length: throughDay.value - calendarStart.value + 1 }, (_, index) => {
  const day = calendarStart.value + index
  return { day, commits: calendarCounts.value.get(day) ?? 0 }
}))
const calendarPeak = computed(() => Math.max(1, ...calendarDays.value.map(day => day.commits)))
const totals = computed(() => (available.value?.calendar ?? []).reduce((sum, day) => ({
  commits: sum.commits + day.commits, additions: sum.additions + day.additions,
  deletions: sum.deletions + day.deletions, activeDays: sum.activeDays + Number(day.commits > 0),
}), { commits: 0, additions: 0, deletions: 0, activeDays: 0 }))
const chartRows = computed(() => {
  const rows = available.value?.volume ?? []
  if (rows.length === 0) return []
  const byPeriod = new Map(rows.map(row => [periodStart(row.startDay), row]))
  const result: typeof rows = []
  for (let day = periodStart(fromDay.value); day <= throughDay.value; day = nextPeriod(day)) {
    const row = byPeriod.get(day)
    result.push(row ?? { startDay: day, commits: 0, additions: 0, deletions: 0 })
  }
  return result
})
const volumePeak = computed(() => Math.max(1, ...chartRows.value.map(row => row.commits)))
const churnPeak = computed(() => Math.max(1, ...chartRows.value.map(row => Math.max(row.additions, row.deletions))))
const volumePath = computed(() => linePath(chartRows.value.map(row => row.commits), volumePeak.value))
const additionsPath = computed(() => linePath(chartRows.value.map(row => row.additions), churnPeak.value))
const deletionsPath = computed(() => linePath(chartRows.value.map(row => row.deletions), churnPeak.value))
const volumeArea = computed(() => areaPath(volumePath.value, chartRows.value.length))
const chartTicks = computed(() => Array.from({ length: INSIGHTS_AXIS_TICKS + 1 }, (_, index) => index / INSIGHTS_AXIS_TICKS))
const dateTicks = computed(() => Array.from({ length: Math.min(INSIGHTS_DATE_TICKS, chartRows.value.length) }, (_, index) => {
  const last = chartRows.value.length - 1
  const count = Math.min(INSIGHTS_DATE_TICKS, chartRows.value.length)
  return chartRows.value[Math.round(index * last / Math.max(1, count - 1))]
}).filter((row): row is NonNullable<typeof row> => row !== undefined))
const calendarOffset = computed(() => (calendarStart.value + INSIGHTS_EPOCH_WEEKDAY_OFFSET) % INSIGHTS_WEEKDAYS.length)
const calendarColumns = computed(() => Math.ceil((calendarOffset.value + calendarDays.value.length) / INSIGHTS_WEEKDAYS.length))
const monthLabels = computed(() => calendarDays.value.filter((entry, index) => index === 0 || new Date(entry.day * INSIGHTS_DAY_MS).getUTCDate() === 1)
  .map(entry => ({ day: entry.day, column: Math.floor((entry.day - calendarStart.value + calendarOffset.value) / INSIGHTS_WEEKDAYS.length) + 1,
    label: month.format(new Date(entry.day * INSIGHTS_DAY_MS)) })))
const punchPeak = computed(() => Math.max(1, ...(available.value?.punchCard.map(cell => cell.commits) ?? [])))
const punchRows = computed(() => INSIGHTS_WEEKDAYS.map((weekday, index) => ({
  weekday, cells: available.value?.punchCard.slice(index * INSIGHTS_HOURS, (index + 1) * INSIGHTS_HOURS) ?? [],
})))

function periodStart(day: number): number {
  if (grouping.value === 'day') return day
  if (grouping.value === 'week') return day - (day + INSIGHTS_EPOCH_WEEKDAY_OFFSET) % INSIGHTS_WEEKDAYS.length
  const value = new Date(day * INSIGHTS_DAY_MS)
  return Math.floor(Date.UTC(value.getUTCFullYear(), value.getUTCMonth(), 1) / INSIGHTS_DAY_MS)
}
function nextPeriod(day: number): number {
  if (grouping.value === 'day') return day + 1
  if (grouping.value === 'week') return day + INSIGHTS_WEEKDAYS.length
  const value = new Date(day * INSIGHTS_DAY_MS)
  return Math.floor(Date.UTC(value.getUTCFullYear(), value.getUTCMonth() + 1, 1) / INSIGHTS_DAY_MS)
}
function xPosition(index: number, length: number): number {
  return length <= 1 ? INSIGHTS_CHART_WIDTH / 2 : index / (length - 1) * INSIGHTS_CHART_WIDTH
}
function yPosition(value: number, peak: number): number {
  return INSIGHTS_CHART_BOTTOM - value / peak * (INSIGHTS_CHART_BOTTOM - INSIGHTS_CHART_TOP)
}
function linePath(values: number[], peak: number): string {
  return values.map((value, index) => `${index === 0 ? 'M' : 'L'}${xPosition(index, values.length)},${yPosition(value, peak)}`).join(' ')
}
function areaPath(path: string, length: number): string {
  return length === 0 ? '' : `${path} L${xPosition(length - 1, length)},${INSIGHTS_CHART_BOTTOM} L${xPosition(0, length)},${INSIGHTS_CHART_BOTTOM} Z`
}
function chartIndex(event: MouseEvent): number | null {
  const bounds = (event.currentTarget as SVGSVGElement).getBoundingClientRect()
  if (chartRows.value.length === 0) return null
  if (bounds.width <= 0) return chartRows.value.length - 1
  return Math.max(0, Math.min(chartRows.value.length - 1, Math.round((event.clientX - bounds.left) / bounds.width * (chartRows.value.length - 1))))
}
function hoverChart(event: MouseEvent): void { hovered.value = chartIndex(event) }
function chooseChart(event: MouseEvent): void {
  const index = chartIndex(event)
  if (index !== null) chooseVolume(chartRows.value[index]!.startDay)
}
function radius(count: number): number {
  return count === 0 ? 0 : INSIGHTS_PUNCH_MIN_RADIUS
    + Math.sqrt(count / punchPeak.value) * (INSIGHTS_PUNCH_MAX_RADIUS - INSIGHTS_PUNCH_MIN_RADIUS)
}
function preset(days: number): void {
  fromDay.value = days === 0 ? earliest : today - days + 1
  throughDay.value = today
  if (days === 0) grouping.value = 'month'
}
function setDate(kind: 'from' | 'through', value: string): void {
  const parsed = Date.parse(`${value}T00:00:00Z`)
  if (!Number.isFinite(parsed)) return
  const day = Math.max(earliest, Math.min(today, Math.floor(parsed / INSIGHTS_DAY_MS)))
  if (kind === 'from') fromDay.value = Math.min(day, throughDay.value)
  else throughDay.value = Math.max(day, fromDay.value)
}
function date(day: number): string { return new Date(day * INSIGHTS_DAY_MS).toISOString().slice(0, INSIGHTS_DATE_CHARS) }
function heat(count: number, peak: number): string {
  const last = INSIGHTS_HEAT_CLASSES.length - 1
  const level = count === 0 ? 0 : Math.max(1, Math.ceil(Math.log1p(count) / Math.log1p(peak) * last))
  return INSIGHTS_HEAT_CLASSES[level]!
}
function calendarColumn(day: number): number {
  return Math.floor((day - calendarStart.value + calendarOffset.value) / INSIGHTS_WEEKDAYS.length) + 1
}
function calendarRow(day: number): number {
  return (day + INSIGHTS_EPOCH_WEEKDAY_OFFSET) % INSIGHTS_WEEKDAYS.length + 1
}
function unavailable(reason: 'repository' | 'remoteSession' = 'repository'): void {
  clearTimer()
  activity.value = { state: 'unavailable', reason }
  loading.value = false
  snapshot.value = null
  indexComplete.value = true
  selected.value = null
  matching.value = []
  hasMore.value = false
}
function failed(error: InsightFailure): void {
  clearTimer()
  messages.add({ key: `repository-insights:${props.repoPath ?? 'none'}`, severity: 'error', source: copy.heading,
    text: `${error.code}: ${error.message}` })
  activity.value = null
  loading.value = false
  snapshot.value = null
  indexComplete.value = true
  selected.value = null
  matching.value = []
  hasMore.value = false
}
function handleError(error: IpcError): void {
  if (REPOSITORY_GONE_ERROR_CODES.has(error.code)) unavailable()
  else if (REMOTE_SESSION_ERROR_CODES.has(error.code)) unavailable('remoteSession')
  else failed(error)
}
function clearTimer(): void {
  if (timer !== null) clearTimeout(timer)
  timer = null
}
function query(): ActivityQuery {
  return { fromDay: fromDay.value, throughDay: throughDay.value, grouping: grouping.value, selection: selected.value }
}
function identity(owner: number, repo: string, token: string, request: ActivityQuery): string {
  return JSON.stringify([owner, repo, token, request])
}
async function load(owner: number, append = false): Promise<void> {
  const repo = props.repoPath
  const token = snapshot.value
  if (repo === null || token === null) return
  const request = query()
  const serial = ++requestSerial
  const current = identity(owner, repo, token, request)
  const isCurrent = () => serial === requestSerial && props.repoPath !== null && snapshot.value !== null
    && current === identity(generation, props.repoPath, snapshot.value, query())
  loading.value = true
  try {
    const result = await commands.getRepositoryActivity(repo, token, request)
    if (!isCurrent()) return
    if (result.status === 'error') { handleError(result.error); return }
    activity.value = result.data
    if (result.data.state === 'unavailable') clearTimer()
    if (result.data.state === 'building') schedule(owner, token)
    if (result.data.state === 'ready' && request.selection !== null && result.data.matches !== null) {
      matching.value = append ? [...matching.value, ...result.data.matches.commits] : result.data.matches.commits
      hasMore.value = result.data.matches.hasMore
    }
  } catch {
    if (isCurrent()) failed({ code: 'ipc', message: copy.failed })
  } finally {
    if (isCurrent()) loading.value = false
  }
}
function schedule(owner: number, token: string): void {
  clearTimer()
  timer = setTimeout(() => { void poll(owner, token) }, INSIGHTS_POLL_MS)
}
function shouldPoll(): boolean {
  return activity.value?.state !== 'unavailable'
    && (!indexComplete.value || activity.value?.state === 'building')
}
async function poll(owner: number, token: string): Promise<void> {
  const repo = props.repoPath
  const serial = requestSerial
  if (owner !== generation || repo === null || snapshot.value !== token) return
  try {
    const result = await commands.getCommitIndexProgress(repo, token)
    if (owner !== generation || props.repoPath !== repo || snapshot.value !== token || serial !== requestSerial) return
    if (result.status === 'error') { handleError(result.error); return }
    if (result.data.snapshot !== token) { failed({ code: 'validation', message: copy.snapshotMismatch }); return }
    indexComplete.value = result.data.isComplete
    const activityLoad = load(owner)
    const loadSerial = requestSerial
    await activityLoad
    if (owner === generation && props.repoPath === repo && snapshot.value === token && loadSerial === requestSerial
      && shouldPoll()) schedule(owner, token)
  } catch {
    if (owner === generation && props.repoPath === repo && snapshot.value === token && serial === requestSerial)
      failed({ code: 'ipc', message: copy.failed })
  }
}
async function start(repo: string | null): Promise<void> {
  const owner = ++generation
  clearTimer()
  activity.value = null
  snapshot.value = null
  indexComplete.value = false
  selected.value = null
  matching.value = []
  hasMore.value = false
  if (repo === null) { unavailable(); return }
  loading.value = true
  try {
    const result = await commands.getCommitIndexStatus(repo, null, false)
    if (owner !== generation) return
    if (result.status === 'error') { handleError(result.error); return }
    snapshot.value = result.data.snapshot
    indexComplete.value = result.data.isComplete
    const activityLoad = load(owner)
    const loadSerial = requestSerial
    await activityLoad
    if (owner === generation && snapshot.value !== null && loadSerial === requestSerial
      && shouldPoll()) schedule(owner, snapshot.value)
  } catch {
    if (owner === generation) failed({ code: 'ipc', message: copy.failed })
  }
}
function choose(from: number, through: number, weekday: number | null = null, hour: number | null = null): void {
  selected.value = {
    fromDay: Math.max(fromDay.value, from), throughDay: Math.min(throughDay.value, through),
    weekday, hour, offset: 0, limit: INSIGHTS_SELECTION_LIMIT,
  }
  matching.value = []
  hasMore.value = false
  void load(generation)
}
function chooseVolume(start: number): void {
  const end = grouping.value === 'day' ? start
    : grouping.value === 'week' ? start + INSIGHTS_WEEKDAYS.length - 1
      : Math.floor(Date.UTC(new Date(start * INSIGHTS_DAY_MS).getUTCFullYear(), new Date(start * INSIGHTS_DAY_MS).getUTCMonth() + 1, 1) / INSIGHTS_DAY_MS) - 1
  choose(start, end)
}
function more(): void {
  if (selected.value === null || !hasMore.value) return
  selected.value = { ...selected.value, offset: matching.value.length }
  void load(generation, true)
}

watch(() => props.repoPath, repo => { void start(repo) }, { immediate: true })
watch([fromDay, throughDay, grouping], () => {
  if (snapshot.value === null) return
  if (activity.value?.state === 'unavailable') { void load(generation); return }
  activity.value = null
  selected.value = null
  matching.value = []
  hasMore.value = false
  void load(generation)
})
onBeforeUnmount(() => { generation += 1; clearTimer() })
</script>

<template>
  <section data-ui="repo.insights" class="insights-page" :aria-label="copy.heading">
    <header class="insights-heading">
      <div><h2>{{ copy.heading }}</h2><p>{{ copy.activity }}</p></div>
      <div class="insights-controls">
        <div class="insights-presets" role="group" :aria-label="copy.dateRange">
          <button v-for="days in INSIGHTS_DATE_PRESETS" :key="days" type="button" class="gc-settings-button"
            :aria-pressed="fromDay === (days === 0 ? earliest : today - days + 1) && throughDay === today"
            @click="preset(days)">{{ days === 0 ? copy.all : copy.days(days) }}</button>
        </div>
        <label>{{ copy.from }} <input data-ui="insights.from" type="date" :min="date(earliest)" :max="date(throughDay)" :value="date(fromDay)" @change="setDate('from', ($event.target as HTMLInputElement).value)" /></label>
        <label>{{ copy.through }} <input data-ui="insights.through" type="date" :min="date(fromDay)" :max="date(today)" :value="date(throughDay)" @change="setDate('through', ($event.target as HTMLInputElement).value)" /></label>
      </div>
    </header>
    <div v-if="activity?.state === 'unavailable'" data-ui="insights.unavailable" class="insights-state">{{ activity.reason === 'remoteSession' ? copy.remoteSessionUnavailable : copy.unavailable }}</div>
    <div v-else-if="available === null" data-ui="insights.loading" class="insights-state">{{ loading || activity?.state === 'building' ? copy.loadingState : copy.empty }}</div>
    <template v-else>
      <div class="insights-stats">
        <div><span>{{ copy.totalCommits }}</span><strong>{{ number.format(totals.commits) }}</strong></div>
        <div><span>{{ copy.totalAdditions }}</span><strong class="text-green">+{{ number.format(totals.additions) }}</strong></div>
        <div><span>{{ copy.totalDeletions }}</span><strong class="text-red">−{{ number.format(totals.deletions) }}</strong></div>
        <div><span>{{ copy.activeDays }}</span><strong>{{ number.format(totals.activeDays) }}</strong></div>
      </div>
      <div class="insights-grid">
        <section :aria-label="copy.calendar" class="insights-card insights-wide">
          <header><h3>{{ copy.calendar }}</h3><span v-if="calendarStart > fromDay" class="insights-muted">{{ copy.calendarWindow }}</span></header>
          <div class="insights-calendar-scroll">
            <div class="insights-calendar" :style="{ '--calendar-columns': calendarColumns }">
              <div class="insights-months"><span v-for="label in monthLabels" :key="label.day" :style="{ gridColumn: label.column }">{{ label.label }}</span></div>
              <div class="insights-weekdays"><span v-for="weekday in INSIGHTS_WEEKDAYS" :key="weekday">{{ weekday }}</span></div>
              <div class="insights-days">
                <button v-for="day in calendarDays" :key="day.day" type="button" class="insights-day"
                  :class="heat(day.commits, calendarPeak)" :disabled="day.commits === 0"
                  :style="{ gridColumn: calendarColumn(day.day), gridRow: calendarRow(day.day) }"
                  :aria-label="copy.dayCell(date(day.day), day.commits)" :title="copy.dayCell(date(day.day), day.commits)"
                  @click="choose(day.day, day.day)" />
              </div>
            </div>
          </div>
          <div class="insights-legend"><span>{{ copy.less }}</span><span v-for="(level, index) in INSIGHTS_HEAT_CLASSES" :key="index" class="insights-legend-square" :class="level" /><span>{{ copy.moreActivity }}</span></div>
        </section>
        <section :aria-label="copy.punchCard" class="insights-card insights-wide">
          <header><h3>{{ copy.punchCard }}</h3><span class="insights-muted">{{ copy.timezone }}</span></header>
          <div class="insights-punch-scroll"><table class="insights-punch"><thead><tr><th scope="col" />
            <th v-for="hour in INSIGHTS_HOURS" :key="hour" scope="col">{{ (hour - 1) % INSIGHTS_PUNCH_HOUR_LABEL_STEP === 0 ? hour - 1 : '' }}</th>
          </tr></thead><tbody><tr v-for="row in punchRows" :key="row.weekday"><th scope="row">{{ row.weekday }}</th>
            <td v-for="cell in row.cells" :key="cell.hour"><button type="button" class="insights-punch-cell" :class="heat(cell.commits, punchPeak)"
              :style="{ width: `${radius(cell.commits) * 2}px`, height: `${radius(cell.commits) * 2}px` }"
              :disabled="cell.commits === 0" :aria-label="copy.punchCell(row.weekday, cell.hour, cell.commits)"
              :title="copy.punchCell(row.weekday, cell.hour, cell.commits)" @click="choose(fromDay, throughDay, cell.weekday, cell.hour)" /></td>
          </tr></tbody></table></div>
          <div class="insights-legend"><span>{{ copy.less }}</span><span v-for="(level, index) in INSIGHTS_HEAT_CLASSES" :key="index" class="insights-legend-dot" :class="level" :style="{ width: `${INSIGHTS_PUNCH_MIN_RADIUS * 2 + index * (INSIGHTS_PUNCH_MAX_RADIUS - INSIGHTS_PUNCH_MIN_RADIUS) / INSIGHTS_HEAT_CLASSES.length * 2}px`, height: `${INSIGHTS_PUNCH_MIN_RADIUS * 2 + index * (INSIGHTS_PUNCH_MAX_RADIUS - INSIGHTS_PUNCH_MIN_RADIUS) / INSIGHTS_HEAT_CLASSES.length * 2}px` }" /><span>{{ copy.moreActivity }}</span></div>
        </section>
        <section :aria-label="copy.volume" class="insights-card insights-wide">
          <header><div><h3>{{ copy.volume }}</h3><p class="insights-muted">{{ copy.volumeSummary(number.format(totals.commits)) }}</p></div>
            <div role="group" :aria-label="copy.volume" class="insights-groupings"><button v-for="period in INSIGHTS_GROUPINGS" :key="period" type="button" class="gc-settings-button" :aria-pressed="grouping === period" @click="grouping = period">{{ copy[period] }}</button></div></header>
          <div v-if="chartRows.length === 0" class="insights-chart-empty">{{ copy.noActivity }}</div>
          <div v-else class="insights-chart">
            <div class="insights-y-axis"><span v-for="tick in chartTicks" :key="tick">{{ number.format(Math.round(volumePeak * (1 - tick))) }}</span></div>
            <div class="insights-plot"><svg :viewBox="`0 0 ${INSIGHTS_CHART_WIDTH} ${INSIGHTS_CHART_HEIGHT}`" preserveAspectRatio="none" role="button" tabindex="0" :aria-label="copy.volume" @keydown.enter="chooseVolume(chartRows[hovered ?? 0]!.startDay)" @mousemove="hoverChart" @mouseleave="hovered = null" @click="chooseChart">
              <line v-for="tick in chartTicks" :key="tick" :x2="INSIGHTS_CHART_WIDTH" :y1="INSIGHTS_CHART_TOP + tick * (INSIGHTS_CHART_BOTTOM - INSIGHTS_CHART_TOP)" :y2="INSIGHTS_CHART_TOP + tick * (INSIGHTS_CHART_BOTTOM - INSIGHTS_CHART_TOP)" class="insights-gridline" />
              <path :d="volumeArea" class="insights-area" /><path :d="volumePath" class="insights-volume-line" />
              <circle v-if="chartRows.length === 1" :cx="xPosition(0, 1)" :cy="yPosition(chartRows[0]!.commits, volumePeak)" :r="INSIGHTS_CHART_POINT_RADIUS" class="insights-volume-point" />
              <line v-if="hovered !== null" :x1="xPosition(hovered, chartRows.length)" :x2="xPosition(hovered, chartRows.length)" :y1="INSIGHTS_CHART_TOP" :y2="INSIGHTS_CHART_BOTTOM" class="insights-cursor" />
            </svg><div v-if="hovered !== null && chartRows[hovered]" class="insights-tooltip" :style="{ left: `${xPosition(hovered, chartRows.length) / INSIGHTS_CHART_WIDTH * INSIGHTS_PERCENT}%` }">{{ copy.volumeCell(date(chartRows[hovered]!.startDay), chartRows[hovered]!.commits, chartRows[hovered]!.additions, chartRows[hovered]!.deletions) }}</div>
              <div class="insights-x-axis"><span v-for="row in dateTicks" :key="row.startDay">{{ axisDate.format(new Date(row.startDay * INSIGHTS_DAY_MS)) }}</span></div>
            </div>
          </div>
        </section>
        <section :aria-label="copy.churn" class="insights-card insights-wide">
          <header><div><h3>{{ copy.churn }}</h3><p class="insights-muted">{{ copy.churnSummary(number.format(totals.additions), number.format(totals.deletions)) }}</p></div><div class="insights-series"><span class="text-green">● {{ copy.additions }}</span><span class="text-red">● {{ copy.deletions }}</span></div></header>
          <div v-if="chartRows.length === 0" class="insights-chart-empty">{{ copy.noActivity }}</div>
          <div v-else class="insights-chart">
            <div class="insights-y-axis"><span v-for="tick in chartTicks" :key="tick">{{ number.format(Math.round(churnPeak * (1 - tick))) }}</span></div>
            <div class="insights-plot"><svg :viewBox="`0 0 ${INSIGHTS_CHART_WIDTH} ${INSIGHTS_CHART_HEIGHT}`" preserveAspectRatio="none" role="button" tabindex="0" :aria-label="copy.churn" @keydown.enter="chooseVolume(chartRows[hovered ?? 0]!.startDay)" @mousemove="hoverChart" @mouseleave="hovered = null" @click="chooseChart">
              <line v-for="tick in chartTicks" :key="tick" :x2="INSIGHTS_CHART_WIDTH" :y1="INSIGHTS_CHART_TOP + tick * (INSIGHTS_CHART_BOTTOM - INSIGHTS_CHART_TOP)" :y2="INSIGHTS_CHART_TOP + tick * (INSIGHTS_CHART_BOTTOM - INSIGHTS_CHART_TOP)" class="insights-gridline" />
              <path :d="additionsPath" class="insights-additions-line" /><path :d="deletionsPath" class="insights-deletions-line" />
              <template v-if="chartRows.length === 1"><circle :cx="xPosition(0, 1)" :cy="yPosition(chartRows[0]!.additions, churnPeak)" :r="INSIGHTS_CHART_POINT_RADIUS" class="insights-additions-point" /><circle :cx="xPosition(0, 1)" :cy="yPosition(chartRows[0]!.deletions, churnPeak)" :r="INSIGHTS_CHART_POINT_RADIUS" class="insights-deletions-point" /></template>
              <line v-if="hovered !== null" :x1="xPosition(hovered, chartRows.length)" :x2="xPosition(hovered, chartRows.length)" :y1="INSIGHTS_CHART_TOP" :y2="INSIGHTS_CHART_BOTTOM" class="insights-cursor" />
            </svg><div v-if="hovered !== null && chartRows[hovered]" class="insights-tooltip" :style="{ left: `${xPosition(hovered, chartRows.length) / INSIGHTS_CHART_WIDTH * INSIGHTS_PERCENT}%` }">{{ copy.volumeCell(date(chartRows[hovered]!.startDay), chartRows[hovered]!.commits, chartRows[hovered]!.additions, chartRows[hovered]!.deletions) }}</div>
              <div class="insights-x-axis"><span v-for="row in dateTicks" :key="row.startDay">{{ axisDate.format(new Date(row.startDay * INSIGHTS_DAY_MS)) }}</span></div>
            </div>
          </div>
        </section>
      <section :aria-label="copy.largest" class="insights-card">
        <h3 class="mb-gc-10 font-semibold">{{ copy.largest }}</h3>
        <p v-if="available.largest.length === 0">{{ copy.empty }}</p>
        <ul v-else class="space-y-gc-4">
          <li v-for="commit in available.largest" :key="commit.sha">
            <button type="button" class="w-full text-left hover:text-ac" @click="emit('openCommit', commit.sha)">
              <span class="font-mono">{{ commit.sha.slice(0, INSIGHTS_SHORT_SHA_LENGTH) }}</span> {{ commit.summary }}
              <span class="text-tx3"> · +{{ commit.additions }} −{{ commit.deletions }}</span>
            </button>
          </li>
        </ul>
      </section>
      <section v-if="selected !== null" data-ui="insights.matches" :aria-label="copy.matches" class="insights-card">
        <h3 class="mb-gc-10 font-semibold">{{ copy.matches }}</h3>
        <p v-if="matching.length === 0">{{ copy.empty }}</p>
        <ul v-else class="space-y-gc-4">
          <li v-for="commit in matching" :key="commit.sha">
            <button type="button" class="w-full text-left hover:text-ac" @click="emit('openCommit', commit.sha)">
              <span class="font-mono">{{ commit.sha.slice(0, INSIGHTS_SHORT_SHA_LENGTH) }}</span> {{ commit.summary }}
            </button>
          </li>
        </ul>
        <button v-if="hasMore" type="button" class="gc-settings-button mt-gc-10" @click="more">{{ copy.more }}</button>
      </section>
      </div>
    </template>
  </section>
</template>

<style scoped>
.insights-page { display: flex; flex: 1; min-height: 0; min-width: 0; flex-direction: column; gap: var(--gc-size-18); overflow-y: auto; padding: var(--gc-size-22); color: var(--gc-tx); }
.insights-heading, .insights-card > header { display: flex; align-items: flex-start; justify-content: space-between; flex-wrap: wrap; gap: var(--gc-size-12); }
.insights-heading h2 { font-size: var(--gc-size-18); font-weight: 650; }
.insights-heading p, .insights-muted { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.insights-controls, .insights-presets, .insights-groupings, .insights-series { display: flex; align-items: center; flex-wrap: wrap; gap: var(--gc-size-6); }
.insights-controls label { display: flex; align-items: center; gap: var(--gc-size-6); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.insights-controls input { max-width: var(--gc-size-150); padding: var(--gc-size-4) var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); color: var(--gc-tx); }
.insights-presets button[aria-pressed='true'], .insights-groupings button[aria-pressed='true'] { background: var(--gc-acbg); color: var(--gc-ac2); }
.insights-stats { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--gc-size-10); }
.insights-stats > div, .insights-card { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-panel); }
.insights-stats > div { display: flex; flex-direction: column; gap: var(--gc-size-6); padding: var(--gc-size-14); }
.insights-stats span { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.insights-stats strong { font-size: var(--gc-size-20); font-variant-numeric: tabular-nums; }
.insights-grid { display: grid; grid-template-columns: minmax(0, 1fr); gap: var(--gc-size-14); min-width: 0; }
.insights-card { min-width: 0; padding: var(--gc-size-16); }
.insights-card h3 { font-size: var(--gc-size-13); font-weight: 650; }
.insights-card > header { margin-bottom: var(--gc-size-14); }
.insights-calendar-scroll, .insights-punch-scroll { width: 100%; overflow-x: auto; }
.insights-calendar { min-width: 400px; width: 100%; display: grid; grid-template-columns: var(--gc-size-28) minmax(0, 1fr); gap: var(--gc-size-4); }
.insights-months { grid-column: 2; display: grid; grid-template-columns: repeat(var(--calendar-columns), minmax(0, 1fr)); color: var(--gc-tx3); font-size: var(--gc-size-10); }
.insights-months span { white-space: nowrap; }
.insights-weekdays { grid-column: 1; display: grid; grid-template-rows: repeat(7, minmax(0, 1fr)); gap: var(--gc-size-2); color: var(--gc-tx3); font-size: var(--gc-size-10); }
.insights-days { grid-column: 2; display: grid; grid-template-columns: repeat(var(--calendar-columns), minmax(0, 1fr)); grid-template-rows: repeat(7, minmax(0, 1fr)); gap: var(--gc-size-2); }
.insights-day { aspect-ratio: 1; min-width: 0; border-radius: var(--gc-size-2); }
.insights-heat-0 { background: var(--gc-elev2); }
.insights-heat-1 { background: color-mix(in srgb, var(--gc-green) 20%, var(--gc-panel)); }
.insights-heat-2 { background: color-mix(in srgb, var(--gc-green) 40%, var(--gc-panel)); }
.insights-heat-3 { background: color-mix(in srgb, var(--gc-green) 65%, var(--gc-panel)); }
.insights-heat-4 { background: var(--gc-green); }
.insights-day:hover:not(:disabled), .insights-punch-cell:hover:not(:disabled) { outline: var(--gc-size-2) solid var(--gc-ac2); outline-offset: var(--gc-size-1); }
.insights-legend { display: flex; align-items: center; justify-content: flex-end; gap: var(--gc-size-5); margin-top: var(--gc-size-12); color: var(--gc-tx3); font-size: var(--gc-size-10); }
.insights-legend-square { width: var(--gc-size-12); height: var(--gc-size-12); border-radius: var(--gc-size-2); }
.insights-legend-dot { flex: none; border-radius: 50%; }
.insights-punch { width: 100%; min-width: 520px; border-collapse: collapse; table-layout: fixed; color: var(--gc-tx3); font-size: var(--gc-size-10); }
.insights-punch th { font-weight: 400; }
.insights-punch td { height: var(--gc-size-28); text-align: center; }
.insights-punch-cell { display: block; margin: auto; border-radius: 50%; }
.insights-chart { display: grid; grid-template-columns: var(--gc-size-44) minmax(0, 1fr); gap: var(--gc-size-8); height: 260px; }
.insights-y-axis { display: flex; flex-direction: column; justify-content: space-between; height: 200px; color: var(--gc-tx3); text-align: right; font-size: var(--gc-size-10); font-variant-numeric: tabular-nums; }
.insights-plot { position: relative; min-width: 0; }
.insights-plot svg { display: block; width: 100%; height: 220px; overflow: visible; cursor: crosshair; }
.insights-gridline { stroke: var(--gc-bd2); stroke-width: 1; vector-effect: non-scaling-stroke; }
.insights-area { fill: var(--gc-acbg); }
.insights-volume-line, .insights-additions-line, .insights-deletions-line { fill: none; stroke-width: 2; vector-effect: non-scaling-stroke; }
.insights-volume-line { stroke: var(--gc-ac2); }
.insights-volume-point { fill: var(--gc-ac2); }
.insights-additions-point { fill: var(--gc-green); }
.insights-deletions-point { fill: var(--gc-red); }
.insights-additions-line { stroke: var(--gc-green); }
.insights-deletions-line { stroke: var(--gc-red); }
.insights-cursor { stroke: var(--gc-tx2); stroke-dasharray: 3 3; vector-effect: non-scaling-stroke; }
.insights-x-axis { display: flex; justify-content: space-between; color: var(--gc-tx3); font-size: var(--gc-size-10); }
.insights-tooltip { position: absolute; top: var(--gc-size-4); z-index: 1; max-width: 240px; transform: translateX(-50%); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); padding: var(--gc-size-7); box-shadow: 0 var(--gc-size-4) var(--gc-size-12) var(--gc-shadow); font-size: var(--gc-size-11); pointer-events: none; }
.insights-chart-empty, .insights-state { display: grid; min-height: 180px; place-items: center; color: var(--gc-tx3); }
@media (max-width: 800px) { .insights-stats { grid-template-columns: repeat(2, minmax(0, 1fr)); } .insights-page { padding: var(--gc-size-14); } }
</style>
