<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import { computed, onBeforeUnmount, ref, shallowRef, watch } from 'vue'

import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcInsightsBarChart from '@/components/molecules/GcInsightsBarChart.vue'
import GcInsightsChartFrame from '@/components/molecules/GcInsightsChartFrame.vue'
import { calendarCellSize, presetRange, punchOpacity, punchRadius, useInsightsWidth } from '@/composables/insightsChart'
import { REMOTE_SESSION_ERROR_CODES, REPOSITORY_GONE_ERROR_CODES } from '@/constants/repositoryRefresh'
import {
  INSIGHTS_COPY as copy, INSIGHTS_DAY_MS, INSIGHTS_DEFAULT_DAYS, INSIGHTS_HEAT_CLASSES,
  INSIGHTS_HISTORY_DAYS, INSIGHTS_HOURS, INSIGHTS_POLL_MS, INSIGHTS_SELECTION_LIMIT,
  INSIGHTS_WEEKDAYS, INSIGHTS_EPOCH_WEEKDAY_OFFSET, INSIGHTS_CALENDAR_DAYS,
  INSIGHTS_GROUPINGS, INSIGHTS_DATE_CHARS, INSIGHTS_LARGEST_INITIAL_LIMIT,
  INSIGHTS_DATE_PRESETS, INSIGHTS_PUNCH_HOUR_LABEL_STEP, INSIGHTS_PUNCH_LABEL_WIDTH,
  INSIGHTS_CHART_MIN_WIDTH, INSIGHTS_DIAMETER_FACTOR, INSIGHTS_CALENDAR_MAX_CELL,
  INSIGHTS_CALENDAR_SIDE_BY_SIDE_MAX_WEEKS, INSIGHTS_CALENDAR_GAP, INSIGHTS_CALENDAR_LABEL_WIDTH,
} from '@/constants/repositoryInsights'
import { useMessagesStore } from '@/stores/messages'
import { UI_LOCALE } from '@/constants/locale'
import { relativeShort } from '@/composables/useRelativeTime'
import { commands } from '@/types/generated/bindings'
import type {
  ActivityCommit, ActivityGrouping, ActivityQuery, ActivitySelection, IpcError, RepositoryActivity,
} from '@/types/generated/bindings'

const props = defineProps<{ repoPath: string | null }>()
const emit = defineEmits<{ openCommit: [sha: string] }>()
type InsightFailure = { code: string; message: string }

const messages = useMessagesStore()
const number = new Intl.NumberFormat(UI_LOCALE)
const month = new Intl.DateTimeFormat(UI_LOCALE, { month: 'short', timeZone: 'UTC' })
const today = Math.floor(Date.now() / INSIGHTS_DAY_MS)
const earliest = today - INSIGHTS_HISTORY_DAYS + 1
const fromDay = ref(today - INSIGHTS_DEFAULT_DAYS + 1)
const throughDay = ref(today)
const grouping = ref<ActivityGrouping>('week')
const presetTabs = INSIGHTS_DATE_PRESETS.map(id => ({ id, label: id === 0 ? copy.all : copy.days(id) }))
const groupingTabs = INSIGHTS_GROUPINGS.map(id => ({ id, label: copy[id] }))
const selectedPreset = computed(() => INSIGHTS_DATE_PRESETS.find(days => fromDay.value === presetRange(days, today, earliest).from && throughDay.value === today) ?? null)
const activity = shallowRef<RepositoryActivity | null>(null)
const displayFromDay = ref(fromDay.value)
const displayThroughDay = ref(throughDay.value)
const displayGrouping = ref<ActivityGrouping>(grouping.value)
const refreshing = ref(false)
const largestExpanded = ref(false)
const selected = ref<ActivitySelection | null>(null)
const matching = shallowRef<ActivityCommit[]>([])
const hasMore = ref(false)
const loading = ref(false)
const hasError = ref(false)
const calendarHost = ref<HTMLElement | null>(null)
const calendarWidth = useInsightsWidth(calendarHost)
const punchHost = ref<HTMLElement | null>(null)
const punchWidth = useInsightsWidth(punchHost)
const indexComplete = ref(false)
const snapshot = ref<string | null>(null)
let generation = 0
let requestSerial = 0
let timer: ReturnType<typeof setTimeout> | null = null

const available = computed(() => activity.value?.state === 'ready' ? activity.value : null)
const visibleLargest = computed(() => largestExpanded.value ? available.value?.largest ?? []
  : available.value?.largest.slice(0, INSIGHTS_LARGEST_INITIAL_LIMIT) ?? [])
const calendarCounts = computed(() => new Map(available.value?.calendar.map(day => [day.day, day.commits]) ?? []))
const calendarStart = computed(() => Math.max(displayFromDay.value, displayThroughDay.value - INSIGHTS_CALENDAR_DAYS + 1))
const calendarDays = computed(() => Array.from({ length: displayThroughDay.value - calendarStart.value + 1 }, (_, index) => {
  const day = calendarStart.value + index
  return { day, commits: calendarCounts.value.get(day) ?? 0 }
}))
const calendarPeak = computed(() => Math.max(1, ...calendarDays.value.map(day => day.commits)))
const hasCalendarActivity = computed(() => calendarDays.value.some(day => day.commits > 0))
const totals = computed(() => (available.value?.calendar ?? []).reduce((sum, day) => ({
  commits: sum.commits + day.commits, additions: sum.additions + day.additions,
  deletions: sum.deletions + day.deletions, activeDays: sum.activeDays + Number(day.commits > 0),
}), { commits: 0, additions: 0, deletions: 0, activeDays: 0 }))
const chartRows = computed(() => {
  const rows = available.value?.volume ?? []
  if (rows.length === 0) return []
  const byPeriod = new Map(rows.map(row => [periodStart(row.startDay), row]))
  const result: typeof rows = []
  for (let day = periodStart(displayFromDay.value); day <= displayThroughDay.value; day = nextPeriod(day)) {
    const row = byPeriod.get(day)
    result.push(row === undefined ? { startDay: day, commits: 0, additions: 0, deletions: 0 } : { ...row, startDay: day })
  }
  return result
})
const calendarOffset = computed(() => (calendarStart.value + INSIGHTS_EPOCH_WEEKDAY_OFFSET) % INSIGHTS_WEEKDAYS.length)
const calendarColumns = computed(() => Math.ceil((calendarOffset.value + calendarDays.value.length) / INSIGHTS_WEEKDAYS.length))
const calendarRangeWeeks = computed(() => Math.ceil((displayThroughDay.value - displayFromDay.value + 1) / INSIGHTS_WEEKDAYS.length))
const compactCalendar = computed(() => calendarRangeWeeks.value <= INSIGHTS_CALENDAR_SIDE_BY_SIDE_MAX_WEEKS)
const calendarCell = computed(() => compactCalendar.value ? INSIGHTS_CALENDAR_MAX_CELL : calendarCellSize(calendarWidth.value, calendarColumns.value))
const calendarGridWidth = computed(() => INSIGHTS_CALENDAR_LABEL_WIDTH + INSIGHTS_CALENDAR_GAP
  + calendarColumns.value * calendarCell.value + (calendarColumns.value - 1) * INSIGHTS_CALENDAR_GAP)
const calendarCells = computed(() => Array.from({ length: calendarColumns.value * INSIGHTS_WEEKDAYS.length }, (_, index) => {
  const day = calendarStart.value - calendarOffset.value + index
  const inRange = day >= calendarStart.value && day <= displayThroughDay.value
  return { day, inRange, commits: inRange ? calendarCounts.value.get(day) ?? 0 : 0 }
}))
const monthLabels = computed(() => {
  const labels = new Map<number, { day: number; column: number; label: string }>()
  calendarDays.value.forEach((entry, index) => {
    const value = new Date(entry.day * INSIGHTS_DAY_MS)
    if (index === 0 || value.getUTCDate() === 1) {
      const column = calendarColumn(entry.day)
      labels.set(column, { day: entry.day, column, label: month.format(value) })
    }
  })
  return [...labels.values()]
})
const punchPeak = computed(() => Math.max(1, ...(available.value?.punchCard.map(cell => cell.commits) ?? [])))
const hasPunchActivity = computed(() => available.value?.punchCard.some(cell => cell.commits > 0) ?? false)
const punchRows = computed(() => INSIGHTS_WEEKDAYS.map((weekday, index) => ({
  weekday, cells: available.value?.punchCard.slice(index * INSIGHTS_HOURS, (index + 1) * INSIGHTS_HOURS) ?? [],
})))

function periodStart(day: number): number {
  if (displayGrouping.value === 'day') return day
  if (displayGrouping.value === 'week') return day - (day + INSIGHTS_EPOCH_WEEKDAY_OFFSET) % INSIGHTS_WEEKDAYS.length
  const value = new Date(day * INSIGHTS_DAY_MS)
  return Math.floor(Date.UTC(value.getUTCFullYear(), value.getUTCMonth(), 1) / INSIGHTS_DAY_MS)
}
function nextPeriod(day: number): number {
  if (displayGrouping.value === 'day') return day + 1
  if (displayGrouping.value === 'week') return day + INSIGHTS_WEEKDAYS.length
  const value = new Date(day * INSIGHTS_DAY_MS)
  return Math.floor(Date.UTC(value.getUTCFullYear(), value.getUTCMonth() + 1, 1) / INSIGHTS_DAY_MS)
}
function preset(days: number): void {
  const range = presetRange(days, today, earliest)
  fromDay.value = range.from
  throughDay.value = range.through
  if (days === 0) grouping.value = 'month'
}
function punchDotRadius(count: number): number {
  const radius = punchRadius(count, punchPeak.value)
  if (punchWidth.value <= INSIGHTS_CHART_MIN_WIDTH) return radius
  return Math.min(radius, Math.max(0, (punchWidth.value - INSIGHTS_PUNCH_LABEL_WIDTH) / INSIGHTS_HOURS / INSIGHTS_DIAMETER_FACTOR))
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
  hasError.value = false
  activity.value = { state: 'unavailable', reason }
  loading.value = false
  refreshing.value = false
  snapshot.value = null
  indexComplete.value = true
  selected.value = null
  matching.value = []
  hasMore.value = false
}
function failed(error: InsightFailure): void {
  clearTimer()
  hasError.value = true
  messages.add({ key: `repository-insights:${props.repoPath ?? 'none'}`, severity: 'error', source: copy.heading,
    text: `${error.code}: ${error.message}` })
  activity.value = null
  loading.value = false
  refreshing.value = false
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
    hasError.value = false
    if (result.data.state === 'ready') {
      if (displayFromDay.value !== request.fromDay || displayThroughDay.value !== request.throughDay
        || displayGrouping.value !== request.grouping) largestExpanded.value = false
      activity.value = result.data
      displayFromDay.value = request.fromDay
      displayThroughDay.value = request.throughDay
      displayGrouping.value = request.grouping
      refreshing.value = false
    } else if (result.data.state === 'building') {
      if (activity.value?.state !== 'ready') activity.value = result.data
      refreshing.value = true
      schedule(owner, token)
    } else {
      activity.value = result.data
      refreshing.value = false
      clearTimer()
    }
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
    && (!indexComplete.value || refreshing.value || activity.value?.state === 'building'
      || activity.value?.state === 'ready' && !activity.value.isComplete)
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
  hasError.value = false
  activity.value = null
  refreshing.value = false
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
      <GcToolbar class="insights-controls" :label="copy.dateRange">
        <template #start>
        <GcTabs class="insights-presets" :label="copy.dateRange" :tabs="presetTabs" :model-value="selectedPreset"
          size="compact" @update:model-value="preset" />
        </template>
        <template #end>
        <div class="insights-custom-range"><span>{{ copy.customRange }}</span>
          <GcFormField :label="copy.from"> <GcTextInput data-ui="insights.from" type="date" :min="date(earliest)" :max="date(throughDay)" :value="date(fromDay)" @change="setDate('from', ($event.target as HTMLInputElement).value)" /></GcFormField>
          <GcFormField :label="copy.through"> <GcTextInput data-ui="insights.through" type="date" :min="date(fromDay)" :max="date(today)" :value="date(throughDay)" @change="setDate('through', ($event.target as HTMLInputElement).value)" /></GcFormField>
        </div>
        </template>
      </GcToolbar>
    </header>
    <p v-if="available !== null && (loading || refreshing || !available.isComplete)" class="insights-refresh-status" role="status">{{ !available.countsComplete ? copy.buildingCounts : !available.linesComplete ? copy.buildingLines : copy.refreshing }}</p>
    <GcEmptyState v-if="activity?.state === 'unavailable'" data-ui="insights.unavailable" icon="warning" layout="stage"
      :line="activity.reason === 'remoteSession' ? copy.remoteSessionUnavailable : copy.unavailable" />
    <div v-else-if="hasError" />
    <div v-else-if="available === null && (loading || activity?.state === 'building')" data-ui="insights.loading" class="insights-skeleton" :aria-label="copy.loadingState">
      <span v-for="index in INSIGHTS_DATE_PRESETS" :key="index" class="animate-pulse motion-reduce:animate-none" />
    </div>
    <GcEmptyState v-else-if="available === null" icon="clock" layout="stage" :line="copy.empty" />
    <template v-else>
      <div class="insights-stats">
        <div><span>{{ copy.totalCommits }}</span><strong>{{ number.format(totals.commits) }}</strong></div>
        <div><span>{{ copy.totalAdditions }}</span><strong v-if="available.linesComplete" class="text-green">+{{ number.format(totals.additions) }}</strong><span v-else>{{ copy.buildingLines }}</span></div>
        <div><span>{{ copy.totalDeletions }}</span><strong v-if="available.linesComplete" class="text-red">−{{ number.format(totals.deletions) }}</strong><span v-else>{{ copy.buildingLines }}</span></div>
        <div><span>{{ copy.activeDays }}</span><strong>{{ number.format(totals.activeDays) }}</strong></div>
      </div>
      <div class="insights-grid">
        <div class="insights-calendar-row" :class="{ 'insights-calendar-row--compact': compactCalendar }">
        <GcInsightsChartFrame class="insights-paired-card" :title="copy.calendar" :subtitle="calendarStart > displayFromDay ? copy.calendarWindow : undefined">
          <GcEmptyState v-if="!hasCalendarActivity" icon="clock" :line="copy.noActivity" layout="stage" />
          <div v-else ref="calendarHost" class="insights-calendar-host">
            <div class="insights-calendar-content" :style="{ width: `${calendarGridWidth}px` }">
            <div class="insights-calendar" :style="{ '--calendar-columns': calendarColumns, '--calendar-cell-size': `${calendarCell}px` }">
              <div class="insights-months"><span v-for="label in monthLabels" :key="label.day" :style="{ gridColumn: label.column }">{{ label.label }}</span></div>
              <div class="insights-weekdays"><span v-for="weekday in INSIGHTS_WEEKDAYS" :key="weekday">{{ weekday }}</span></div>
              <div class="insights-days">
                <GcButton unstyled v-for="day in calendarCells" :key="day.day" type="button" class="insights-day"
                  :class="heat(day.commits, calendarPeak)" :disabled="day.commits === 0"
                  :style="{ gridColumn: calendarColumn(day.day), gridRow: calendarRow(day.day) }"
                  :aria-hidden="!day.inRange || undefined"
                  :aria-label="day.inRange ? copy.dayCell(date(day.day), number.format(day.commits)) : undefined"
                  :title="day.inRange ? copy.dayCell(date(day.day), number.format(day.commits)) : undefined"
                  @click="choose(day.day, day.day)" />
              </div>
            </div>
            <div class="insights-calendar-legend"><span>{{ copy.less }}</span><span v-for="(level, index) in INSIGHTS_HEAT_CLASSES" :key="index" class="insights-legend-square" :class="level" /><span>{{ copy.moreActivity }}</span></div>
            </div>
          </div>
        </GcInsightsChartFrame>
        <GcInsightsChartFrame class="insights-paired-card" :title="copy.punchCard">
          <GcEmptyState v-if="!hasPunchActivity" icon="clock" :line="copy.noActivity" layout="stage" />
          <div v-else ref="punchHost" class="insights-punch-host"><table class="insights-punch"><thead><tr><th scope="col" />
            <th v-for="hour in INSIGHTS_HOURS" :key="hour" scope="col">{{ (hour - 1) % INSIGHTS_PUNCH_HOUR_LABEL_STEP === 0 ? hour - 1 : '' }}</th>
          </tr></thead><tbody><tr v-for="row in punchRows" :key="row.weekday"><th scope="row">{{ row.weekday }}</th>
            <td v-for="cell in row.cells" :key="cell.hour"><GcButton unstyled type="button" class="insights-punch-cell"
              :style="{ width: `${punchDotRadius(cell.commits) * INSIGHTS_DIAMETER_FACTOR}px`, height: `${punchDotRadius(cell.commits) * INSIGHTS_DIAMETER_FACTOR}px`, opacity: punchOpacity(cell.commits, punchPeak) }"
              :disabled="cell.commits === 0" :aria-label="copy.punchCell(row.weekday, cell.hour, number.format(cell.commits))"
              :title="copy.punchCell(row.weekday, cell.hour, number.format(cell.commits))" @click="choose(displayFromDay, displayThroughDay, cell.weekday, cell.hour)" /></td>
          </tr></tbody></table></div>
          <template #legend><span :aria-label="copy.punchLegend(number.format(0))">{{ number.format(0) }}</span><span v-for="(level, index) in INSIGHTS_HEAT_CLASSES" :key="index" class="insights-legend-dot"
            :style="{ width: `${punchRadius(index + 1, INSIGHTS_HEAT_CLASSES.length) * INSIGHTS_DIAMETER_FACTOR}px`, height: `${punchRadius(index + 1, INSIGHTS_HEAT_CLASSES.length) * INSIGHTS_DIAMETER_FACTOR}px`, opacity: punchOpacity(index + 1, INSIGHTS_HEAT_CLASSES.length) }"
            :title="copy.punchLegend(number.format(Math.round((index + 1) / INSIGHTS_HEAT_CLASSES.length * punchPeak)))" /><span :aria-label="copy.punchLegend(number.format(punchPeak))">{{ number.format(punchPeak) }}</span></template>
        </GcInsightsChartFrame>
        </div>
        <GcInsightsChartFrame :title="copy.volume" :subtitle="copy.volumeSummary(number.format(totals.commits))">
          <template #controls><GcToolbar :label="copy.volume" density="compact"><template #start><GcTabs v-model="grouping" :label="copy.volume" :tabs="groupingTabs" size="compact" /></template></GcToolbar></template>
          <GcInsightsBarChart :rows="chartRows" mode="volume" :label="copy.volume" @select="chooseVolume" />
        </GcInsightsChartFrame>
        <GcInsightsChartFrame :title="copy.churn" :subtitle="available.linesComplete ? copy.churnSummary(number.format(totals.additions), number.format(totals.deletions)) : undefined">
          <p v-if="!available.linesComplete" role="status">{{ copy.buildingLines }}</p>
          <GcInsightsBarChart v-else :rows="chartRows" mode="churn" :label="copy.churn" @select="chooseVolume" />
          <template #controls><span class="insights-churn-legend"><span class="text-green">● {{ copy.additions }}</span><span class="text-red">● {{ copy.deletions }}</span></span></template>
        </GcInsightsChartFrame>
      <section :aria-label="copy.largest" class="insights-card">
        <GcSectionHeader variant="panel" as="h3" :title="copy.largest" class="mb-gc-10" />
        <p v-if="!available.linesComplete" role="status">{{ copy.buildingLines }}</p>
        <GcEmptyState v-else-if="available.largest.length === 0" icon="clock" :line="copy.empty" />
        <ul v-else class="insights-largest-list">
          <li v-for="commit in visibleLargest" :key="commit.sha">
            <GcListRow density="compact" :title="commit.summary" @click="emit('openCommit', commit.sha)">
              <template #leading><GcOidToken :oid="commit.sha" mode="short" /></template>
              <template #title><span class="insights-commit-subject" :title="commit.summary">{{ commit.summary }}</span></template>
              <template #subtitle>{{ commit.author }} · {{ relativeShort(commit.timestamp, Date.now()) }}</template>
              <template #meta><span class="insights-line-count text-green">+{{ number.format(commit.additions) }}</span><span class="insights-line-count text-red">−{{ number.format(commit.deletions) }}</span></template>
            </GcListRow>
          </li>
        </ul>
        <GcButton v-if="available.linesComplete && !largestExpanded && available.largest.length > INSIGHTS_LARGEST_INITIAL_LIMIT" data-ui="insights.largest.more"
          size="compact" type="button" class="mt-gc-10" @click="largestExpanded = true">{{ copy.showMore }}</GcButton>
      </section>
      <section v-if="selected !== null" data-ui="insights.matches" :aria-label="copy.matches" class="insights-card">
        <GcSectionHeader variant="panel" as="h3" :title="copy.matches" class="mb-gc-10" />
        <GcEmptyState v-if="matching.length === 0" icon="clock" :line="copy.empty" />
        <ul v-else class="space-y-gc-4">
          <li v-for="commit in matching" :key="commit.sha">
            <GcButton unstyled type="button" class="w-full text-left hover:text-ac" @click="emit('openCommit', commit.sha)">
              <span class="font-mono"><GcOidToken :oid="commit.sha" mode="short" /></span> {{ commit.summary }}
            </GcButton>
          </li>
        </ul>
        <GcButton size="compact" v-if="hasMore" type="button" class="mt-gc-10" @click="more">{{ copy.more }}</GcButton>
      </section>
      </div>
    </template>
  </section>
</template>

<style scoped>
.insights-page { display: flex; flex: 1; min-height: 0; min-width: 0; flex-direction: column; gap: var(--gc-size-18); overflow-y: auto; padding: var(--gc-size-22); color: var(--gc-tx); }
.insights-heading { display: flex; align-items: flex-start; justify-content: space-between; flex-wrap: wrap; gap: var(--gc-size-12); }
.insights-heading h2 { font-size: var(--gc-size-18); font-weight: 650; }
.insights-heading p { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.insights-custom-range { display: flex; align-items: center; flex-wrap: wrap; gap: var(--gc-size-6); }
.insights-custom-range { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.insights-custom-range label { display: flex; align-items: center; gap: var(--gc-size-6); }
.insights-controls input { max-width: var(--gc-size-150); padding: var(--gc-size-4) var(--gc-size-6); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); color: var(--gc-tx); }
.insights-stats { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--gc-size-10); }
.insights-stats > div { display: flex; flex-direction: column; gap: var(--gc-size-6); padding: var(--gc-size-14); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-panel); }
.insights-stats span { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.insights-stats strong { font-size: var(--gc-size-20); font-variant-numeric: tabular-nums; }
.insights-grid { display: grid; grid-template-columns: minmax(0, 1fr); gap: var(--gc-size-14); min-width: 0; }
.insights-calendar-row { display: grid; grid-template-columns: minmax(0, 1fr); gap: var(--gc-size-14); min-width: 0; }
.insights-card { min-width: 0; padding: var(--gc-size-16); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-panel); }
.insights-calendar-host, .insights-punch-host { width: 100%; min-width: 0; }
.insights-calendar-host { overflow-x: auto; }
.insights-calendar { display: grid; grid-template-columns: var(--gc-size-28) max-content; column-gap: var(--gc-size-2); width: max-content; }
.insights-calendar-legend { display: flex; align-items: center; justify-content: flex-end; flex-wrap: wrap; gap: var(--gc-size-5); margin-top: var(--gc-size-12); color: var(--gc-tx3); font-size: var(--gc-size-10); }
.insights-months { grid-column: 2; display: grid; grid-template-columns: repeat(var(--calendar-columns), var(--calendar-cell-size)); column-gap: var(--gc-size-2); color: var(--gc-tx3); font-size: var(--gc-size-10); }
.insights-months span { white-space: nowrap; }
.insights-months span:last-child { justify-self: end; }
.insights-weekdays { grid-column: 1; display: grid; grid-template-rows: repeat(7, var(--calendar-cell-size)); row-gap: var(--gc-size-2); color: var(--gc-tx3); font-size: var(--gc-size-10); }
.insights-days { grid-column: 2; display: grid; grid-template-columns: repeat(var(--calendar-columns), var(--calendar-cell-size)); grid-template-rows: repeat(7, var(--calendar-cell-size)); gap: var(--gc-size-2); }
.insights-day { min-width: 0; min-height: 0; padding: 0; border: 0; border-radius: var(--gc-size-2); }
.insights-heat-0 { background: var(--gc-elev2); }
.insights-heat-1 { background: color-mix(in srgb, var(--gc-green) 20%, var(--gc-panel)); }
.insights-heat-2 { background: color-mix(in srgb, var(--gc-green) 40%, var(--gc-panel)); }
.insights-heat-3 { background: color-mix(in srgb, var(--gc-green) 65%, var(--gc-panel)); }
.insights-heat-4 { background: var(--gc-green); }
.insights-day:hover:not(:disabled), .insights-punch-cell:hover:not(:disabled) { outline: var(--gc-size-2) solid var(--gc-ac2); outline-offset: var(--gc-size-1); }
.insights-legend-square { width: var(--gc-size-12); height: var(--gc-size-12); border-radius: var(--gc-size-2); }
.insights-legend-dot { flex: none; border-radius: 50%; background: var(--gc-green); }
.insights-punch { width: 100%; border-collapse: collapse; table-layout: fixed; color: var(--gc-tx3); font-size: var(--gc-size-10); }
.insights-punch th { font-weight: 400; }
.insights-punch th:first-child { width: var(--gc-size-28); }
.insights-punch td { height: var(--gc-size-28); text-align: center; }
.insights-punch-cell { display: block; margin: auto; padding: 0; border: 0; border-radius: 50%; background: var(--gc-green); }
.insights-refresh-status { color: var(--gc-tx3); font-size: var(--gc-size-11); }
.insights-churn-legend { display: flex; gap: var(--gc-size-10); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.insights-largest-list { display: grid; gap: var(--gc-size-2); }
.insights-commit-subject { display: block; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.insights-line-count { display: inline-block; min-width: var(--gc-size-90); text-align: right; font-variant-numeric: tabular-nums; }
.insights-skeleton { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--gc-size-14); }
.insights-skeleton span { min-height: var(--gc-size-120); border-radius: var(--gc-size-8); background: var(--gc-elev2); }
@media (min-width: 48rem) { .insights-calendar-row--compact { grid-template-columns: max-content minmax(0, 1fr); } .insights-calendar-row--compact .insights-paired-card { display: flex; flex-direction: column; justify-content: center; } .insights-calendar-row--compact .insights-calendar-host { width: max-content; max-width: 100%; } }
@media (max-width: 800px) { .insights-stats { grid-template-columns: repeat(2, minmax(0, 1fr)); } .insights-page { padding: var(--gc-size-14); } .insights-skeleton { grid-template-columns: minmax(0, 1fr); } }
</style>
