<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { computed, onScopeDispose, ref, shallowRef, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSelect from '@/components/molecules/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { GRAPH_INSIGHTS_COPY, GRAPH_INSIGHT_UNAVAILABLE_ERROR_CODES, GRAPH_HEAT_RANGE_LIMIT, GRAPH_HEAT_REQUEST_DELAY_MS, GRAPH_MINIMAP_BAR_MAX_PERCENT, GRAPH_MINIMAP_BAR_MIN_PERCENT, GRAPH_MINIMAP_MAX_BINS } from '@/constants/graphInsights'
import { graphDateBinCount, graphDateBounds, graphDateWindow, graphInsightsIpc } from '@/composables/graphInsights'
import { isSuperseded } from '@/utils/superseded'
import type { GraphDateMap, GraphDateSelection, GraphHeatMetric } from '@/composables/graphInsights'
import type { IndexedHistoryError } from '@/types/indexedHistory'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import type { BackgroundTaskRetry } from '@/stores/backgroundTasks'
import { ephemeralJobId } from '@/utils/jobId'
import { errorMessage, ipcErrorCode, isNonFailureOperation } from '@/utils/ipcError'
import { isRepositoryChangeCode } from '@/utils/transientErrors'

const GRAPH_DATE_MAP_JOB_PREFIX = 'graph-date-map:'
const GRAPH_DATE_SELECTION_JOB_PREFIX = 'graph-date-selection:'
const GRAPH_HEAT_RANGE_JOB_PREFIX = 'graph-heat-range:'
const graphReadOwner = {}
const props = defineProps<{ repositoryKey: string | null; snapshot: string | null; indexedCount: number;
  indexComplete: boolean; historyError: string | null; historyIpcError: IndexedHistoryError | null;
  visibleStart: number; visibleCount: number }>()
const insightsEnabled = defineModel<boolean>('enabled', { required: true })
const emit = defineEmits<{ selection: [selection: GraphDateSelection | null]; resetRows: []; recapture: [code: string];
  heatState: [state: { metric: GraphHeatMetric | 'off'; values: Map<number, number>; status: 'off' | 'loading' | 'ready' | 'unavailable' | 'error' }] }>()
const backgroundTasks = useBackgroundTasksStore()
type InsightOperation = 'date-map' | 'date-selection' | 'heat-range'

function insightStart(repository: string, snapshot: string, operation: InsightOperation, unit: readonly unknown[]) {
  return { kind: 'component-progress' as const, repoPath: repository, subject: operation,
    identityKey: JSON.stringify([snapshot, ...unit]) }
}

function failInsight(start: ReturnType<typeof insightStart>, reason: unknown, retry: BackgroundTaskRetry): void {
  if (isNonFailureOperation(reason)) return
  backgroundTasks.recordFailure({ ...start, detail: errorMessage(reason, GRAPH_INSIGHTS_COPY.failed) },
    GRAPH_INSIGHTS_COPY.failed, retry, true, ipcErrorCode(reason))
}

function invalidInsight(start: ReturnType<typeof insightStart>, retry: BackgroundTaskRetry): void {
  backgroundTasks.recordFailure({ ...start, detail: GRAPH_INSIGHTS_COPY.invalid },
    GRAPH_INSIGHTS_COPY.failed, retry, true, 'validation')
}

function recaptureInsight(reason: unknown): boolean {
  const code = ipcErrorCode(reason)
  if (code === undefined || !isRepositoryChangeCode(code)) return false
  emit('recapture', code)
  return true
}
const insightsState = ref<'off' | 'loading' | 'ready' | 'unavailable' | 'error'>('off')
const insightsError = ref<string | null>(null)
const dateMap = shallowRef<GraphDateMap | null>(null)
const dateSelection = shallowRef<GraphDateSelection | null>(null)
const dateWindow = computed(() => graphDateWindow(dateSelection.value))
const dateFromBin = ref(0)
const dateToBin = ref(0)
const heatMetric = ref<GraphHeatMetric | 'off'>('off')
const heatValues = shallowRef(new Map<number, number>())
const dateMapAttempt = ref(0)
let insightsGeneration = 0
let brushTimer: ReturnType<typeof setTimeout> | null = null
onScopeDispose(() => {
  insightsGeneration += 1
  if (brushTimer !== null) clearTimeout(brushTimer)
})

function resetInsightRows(): void {
  emit('resetRows')
}

function setInsightsUnavailable(): void {
  insightsGeneration += 1
  if (brushTimer !== null) clearTimeout(brushTimer)
  brushTimer = null
  if (dateSelection.value !== null) resetInsightRows()
  dateMap.value = null
  dateSelection.value = null
  heatValues.value = new Map()
  insightsError.value = null
  insightsState.value = 'unavailable'
  if (props.repositoryKey !== null) backgroundTasks.warn({ kind: 'component-progress', repoPath: props.repositoryKey,
    subject: GRAPH_INSIGHTS_COPY.loading, identityKey: 'insights-unavailable' }, GRAPH_INSIGHTS_COPY.unavailable)
}

watch([insightsEnabled, () => props.snapshot, () => props.indexComplete, () => props.historyError, () => props.historyIpcError, () => props.repositoryKey, dateMapAttempt], async ([enabled, snapshot, complete, historyError, historyIpcError, repository], _, onCleanup) => {
  insightsGeneration += 1
  const generation = insightsGeneration
  let cancelled = false
  onCleanup(() => {
    cancelled = true
    if (brushTimer !== null) clearTimeout(brushTimer)
    brushTimer = null
  })
  const hadSelection = dateSelection.value !== null
  dateMap.value = null
  dateSelection.value = null
  heatValues.value = new Map()
  insightsError.value = null
  if (hadSelection) resetInsightRows()
  if (!enabled) { insightsState.value = 'off'; return }
  if (repository === null) { setInsightsUnavailable(); return }
  if (historyError !== null) {
    if (historyIpcError !== null && !historyIpcError.refusal
      && GRAPH_INSIGHT_UNAVAILABLE_ERROR_CODES.has(historyIpcError.code)) { setInsightsUnavailable(); return }
    insightsState.value = 'error'; insightsError.value = historyError; return
  }
  if (snapshot === null || !complete) {
    insightsState.value = 'loading'
    return
  }
  insightsState.value = 'loading'
  const job = await ephemeralJobId(GRAPH_DATE_MAP_JOB_PREFIX, [repository, snapshot])
  let submittedJob = job
  const start = insightStart(repository, snapshot, 'date-map', [])
  const retry: BackgroundTaskRetry = {
    available: () => insightsEnabled.value && props.repositoryKey === repository && props.snapshot === snapshot,
    run: () => { dateMapAttempt.value += 1 },
  }
  const task = backgroundTasks.begin({ ...start, job })
  try {
    const outcome = await graphInsightsIpc.dateMap(repository, snapshot, job, graphReadOwner,
      () => !cancelled && generation === insightsGeneration && retry.available(), currentJob => { submittedJob = currentJob })
    if (!cancelled && generation === insightsGeneration && outcome.status === 'ready') backgroundTasks.submitted(task, submittedJob,
      () => { if (retry.available()) retry.run() })
    if (cancelled || generation !== insightsGeneration) return
    if (isSuperseded(outcome)) { insightsState.value = 'off'; return }
    if (outcome.status === 'unavailable') { setInsightsUnavailable(); return }
    const map = outcome.data
    const binnedCount = map.bins.reduce((total, bin) => total + bin.count, 0)
    if (map.snapshot !== snapshot || map.indexedCount !== props.indexedCount
      || map.bins.length > GRAPH_MINIMAP_MAX_BINS
      || (map.bins.length === 0) !== (map.indexedCount === 0)
      || map.bins.length > 0 && graphDateBinCount(map) !== map.bins.length
      || !Number.isSafeInteger(map.earliestTimestamp) || !Number.isSafeInteger(map.latestTimestamp)
      || map.bins.some(bin => !Number.isSafeInteger(bin.count) || bin.count < 0 || !Number.isSafeInteger(bin.startTimestamp))
      || !Number.isSafeInteger(binnedCount) || binnedCount !== map.indexedCount
      || map.bins.some((bin, index) => graphDateBounds(map, index, index)?.[0] !== bin.startTimestamp)
      || map.earliestTimestamp > map.latestTimestamp) {
      insightsState.value = 'error'
      insightsError.value = GRAPH_INSIGHTS_COPY.invalid
      invalidInsight(start, retry)
      return
    }
    dateMap.value = map
    dateFromBin.value = 0
    dateToBin.value = Math.max(0, map.bins.length - 1)
    insightsState.value = 'ready'
    backgroundTasks.settle(task)
  } catch (reason: unknown) {
    if (!cancelled && generation === insightsGeneration) {
      if (recaptureInsight(reason)) return
      if (isNonFailureOperation(reason)) insightsState.value = 'off'
      else {
        insightsState.value = 'error'
        insightsError.value = errorMessage(reason, GRAPH_INSIGHTS_COPY.failed)
        failInsight(start, reason, retry)
      }
    }
  } finally {
    backgroundTasks.abandon(task)
  }
})

async function applyDateBrush(): Promise<void> {
  const map = dateMap.value
  const snapshot = props.snapshot
  const repository = props.repositoryKey
  if (map === null || snapshot === null || repository === null || insightsState.value !== 'ready') return
  const bounds = graphDateBounds(map, dateFromBin.value, dateToBin.value)
  if (bounds === null) return
  const generation = ++insightsGeneration
  const job = await ephemeralJobId(GRAPH_DATE_SELECTION_JOB_PREFIX, [repository, snapshot, bounds[0], bounds[1]])
  let submittedJob = job
  const start = insightStart(repository, snapshot, 'date-selection', bounds)
  const retry: BackgroundTaskRetry = {
    available: () => insightsEnabled.value && props.repositoryKey === repository && props.snapshot === snapshot
      && dateMap.value === map,
    run: () => { insightsState.value = 'ready'; void applyDateBrush() },
  }
  const task = backgroundTasks.begin({ ...start, job })
  try {
    const outcome = await graphInsightsIpc.dateSelection(repository, snapshot, bounds[0], bounds[1], job, graphReadOwner,
      () => generation === insightsGeneration && retry.available(), currentJob => { submittedJob = currentJob })
    if (generation === insightsGeneration && repository === props.repositoryKey && snapshot === props.snapshot
      && outcome.status === 'ready') backgroundTasks.submitted(task, submittedJob,
      () => { if (retry.available()) retry.run() })
    if (generation !== insightsGeneration || repository !== props.repositoryKey || snapshot !== props.snapshot || isSuperseded(outcome)) return
    if (outcome.status === 'unavailable') { setInsightsUnavailable(); return }
    const selection = outcome.data
    if (selection.snapshot !== snapshot || selection.indexedCount !== props.indexedCount
      || selection.fromTimestamp !== bounds[0] || selection.toTimestamp !== bounds[1]
      || (selection.firstPosition === null) !== (selection.lastPosition === null)
      || selection.firstPosition !== null && (!Number.isSafeInteger(selection.firstPosition) || selection.firstPosition < 0)
      || selection.lastPosition !== null && (!Number.isSafeInteger(selection.lastPosition) || selection.lastPosition >= props.indexedCount)
      || selection.firstPosition !== null && selection.lastPosition !== null && selection.firstPosition > selection.lastPosition) {
      insightsState.value = 'error'
      insightsError.value = GRAPH_INSIGHTS_COPY.invalid
      dateSelection.value = null
      invalidInsight(start, retry)
      return
    }
    dateSelection.value = selection
    backgroundTasks.settle(task)
    resetInsightRows()
  } catch (reason: unknown) {
    if (generation === insightsGeneration && !isNonFailureOperation(reason)) {
      if (recaptureInsight(reason)) return
      insightsState.value = 'error'
      insightsError.value = errorMessage(reason, GRAPH_INSIGHTS_COPY.failed)
      dateSelection.value = null
      failInsight(start, reason, retry)
    }
  } finally {
    backgroundTasks.abandon(task)
  }
}

function brushInput(event: Event, edge: 'from' | 'to'): void {
  const target = event.target
  if (!(target instanceof HTMLInputElement)) return
  const value = Number(target.value)
  if (!Number.isSafeInteger(value) || value < 0 || value >= (dateMap.value?.bins.length ?? 0)) return
  if (edge === 'from') dateFromBin.value = Math.min(value, dateToBin.value)
  else dateToBin.value = Math.max(value, dateFromBin.value)
  insightsGeneration += 1
  if (brushTimer !== null) clearTimeout(brushTimer)
  brushTimer = setTimeout(() => { brushTimer = null; void applyDateBrush() }, GRAPH_HEAT_REQUEST_DELAY_MS)
}

function metricInput(event: Event): void {
  const target = event.target
  if (!(target instanceof HTMLSelectElement)) return
  const value = target.value
  if (value === 'off' || value === 'churn' || value === 'filesChanged') heatMetric.value = value
}

function clearDateBrush(): void {
  insightsGeneration += 1
  if (brushTimer !== null) clearTimeout(brushTimer)
  brushTimer = null
  dateSelection.value = null
  dateFromBin.value = 0
  dateToBin.value = Math.max(0, (dateMap.value?.bins.length ?? 1) - 1)
  resetInsightRows()
}

const minimapMax = computed(() => Math.max(1, ...(dateMap.value?.bins.map(bin => bin.count) ?? [])))
function minimapHeight(count: number): string {
  return `${Math.max(GRAPH_MINIMAP_BAR_MIN_PERCENT, count / minimapMax.value * GRAPH_MINIMAP_BAR_MAX_PERCENT)}%`
}
watch(dateSelection, selection => emit('selection', selection), { immediate: true })
watch([heatMetric, heatValues, insightsState], () => emit('heatState', { metric: heatMetric.value, values: heatValues.value, status: insightsState.value }), { immediate: true })
watch([() => props.visibleStart, () => props.visibleCount, heatMetric, heatValues, insightsState, () => props.snapshot, () => props.repositoryKey], (_, __, onCleanup) => {
  if (insightsState.value !== 'ready' || heatMetric.value === 'off' || props.repositoryKey === null || props.snapshot === null) return
  const visibleStart = props.visibleStart
  const visibleEnd = Math.min(props.indexedCount, visibleStart + props.visibleCount)
  if (visibleStart >= visibleEnd) return
  let start = visibleStart
  while (start < visibleEnd && heatValues.value.has(start)) start += 1
  if (start === visibleEnd) return
  let end = start + 1
  while (end < visibleEnd && end - start < GRAPH_HEAT_RANGE_LIMIT && !heatValues.value.has(end)) end += 1
  const count = end - start
  const repository = props.repositoryKey
  const snapshot = props.snapshot
  const metric = heatMetric.value
  const generation = insightsGeneration
  const timer = setTimeout(async () => {
    const job = await ephemeralJobId(GRAPH_HEAT_RANGE_JOB_PREFIX, [repository, snapshot, start, count, metric])
    let submittedJob = job
    const startIdentity = insightStart(repository, snapshot, 'heat-range', [start, count, metric])
    const retry: BackgroundTaskRetry = {
      available: () => insightsEnabled.value && props.repositoryKey === repository && props.snapshot === snapshot
        && heatMetric.value === metric && dateMap.value !== null,
      run: () => { insightsState.value = 'ready'; heatValues.value = new Map() },
    }
    const task = backgroundTasks.begin({ ...startIdentity, job })
    try {
      const outcome = await graphInsightsIpc.heatRange(repository, snapshot, start, count, metric, job, graphReadOwner,
        () => generation === insightsGeneration && insightsState.value === 'ready' && retry.available(),
        currentJob => { submittedJob = currentJob })
      if (generation === insightsGeneration && repository === props.repositoryKey && snapshot === props.snapshot
        && metric === heatMetric.value && outcome.status === 'ready') backgroundTasks.submitted(task, submittedJob,
        () => { if (retry.available()) retry.run() })
      if (generation !== insightsGeneration || repository !== props.repositoryKey || snapshot !== props.snapshot
        || metric !== heatMetric.value || insightsState.value !== 'ready' || isSuperseded(outcome)) return
      if (outcome.status === 'unavailable') {
        setInsightsUnavailable()
        return
      }
      const range = outcome.data
      if (range.snapshot !== snapshot || range.start !== start || range.metric !== metric
        || range.points.length === 0 || range.points.length > count
        || range.points.some((point, offset) => point.position !== start + offset || !Number.isSafeInteger(point.value) || point.value < 0)) {
        insightsState.value = 'error'
        insightsError.value = GRAPH_INSIGHTS_COPY.invalid
        invalidInsight(startIdentity, retry)
        return
      }
      const currentStart = props.visibleStart
      const currentEnd = Math.min(props.indexedCount, currentStart + props.visibleCount)
      const updated = new Map([...heatValues.value].filter(([position]) => position >= currentStart && position < currentEnd))
      range.points.forEach((point, offset) => {
        const position = start + offset
        if (position >= currentStart && position < currentEnd) updated.set(position, point.value)
      })
      heatValues.value = updated
      backgroundTasks.settle(task)
    } catch (reason: unknown) {
      if (generation === insightsGeneration && repository === props.repositoryKey && snapshot === props.snapshot
        && !isNonFailureOperation(reason)) {
        if (recaptureInsight(reason)) return
        insightsState.value = 'error'
        insightsError.value = errorMessage(reason, GRAPH_INSIGHTS_COPY.failed)
        failInsight(startIdentity, reason, retry)
      }
    } finally {
      backgroundTasks.abandon(task)
    }
  }, GRAPH_HEAT_REQUEST_DELAY_MS)
  onCleanup(() => clearTimeout(timer))
})
watch(heatMetric, () => { heatValues.value = new Map() }, { flush: 'sync' })
</script>

<template>
    <div v-if="insightsEnabled && insightsState === 'ready' && dateMap !== null" class="flex shrink-0 flex-col gap-gc-4 border-b border-bd text-gc-11_5 text-tx2">
        <GcToolbar :label="GRAPH_INSIGHTS_COPY.overlay" density="compact"><template #start>
        <GcFormField inline class="flex items-center gap-gc-4" :label="GRAPH_INSIGHTS_COPY.overlay">
          <GcSelect data-ui="graph-insights.metric" class="rounded border border-bd bg-bg px-gc-4" :value="heatMetric" @change="metricInput">
            <option value="off">{{ GRAPH_INSIGHTS_COPY.off }}</option>
            <option value="churn">{{ GRAPH_INSIGHTS_COPY.churn }}</option>
            <option value="filesChanged">{{ GRAPH_INSIGHTS_COPY.filesChanged }}</option>
          </GcSelect>
        </GcFormField>
        </template></GcToolbar>
        <div v-if="dateMap.bins.length > 0" data-ui="graph-insights.minimap" role="group" :aria-label="GRAPH_INSIGHTS_COPY.minimap">
          <div class="flex h-gc-24 items-end gap-px" aria-hidden="true">
            <div v-for="(bin, index) in dateMap.bins" :key="index" class="min-w-0 flex-1 bg-ac2" :class="index < dateFromBin || index > dateToBin ? 'opacity-30' : 'opacity-80'" :style="{ height: minimapHeight(bin.count) }" />
          </div>
          <GcToolbar :label="GRAPH_INSIGHTS_COPY.minimap" density="compact"><template #start>
            <GcFormField class="min-w-0 flex-1" :label="GRAPH_INSIGHTS_COPY.from">
              <GcTextInput data-ui="graph-insights.from" type="range" class="w-full" :min="0" :max="dateMap.bins.length - 1" :value="dateFromBin" @input="brushInput($event, 'from')" />
            </GcFormField>
            <GcFormField class="min-w-0 flex-1" :label="GRAPH_INSIGHTS_COPY.to">
              <GcTextInput data-ui="graph-insights.to" type="range" class="w-full" :min="0" :max="dateMap.bins.length - 1" :value="dateToBin" @input="brushInput($event, 'to')" />
            </GcFormField>
            <GcButton size="text" variant="link" v-if="dateSelection !== null" data-ui="graph-insights.clear" type="button"  @click="clearDateBrush">{{ GRAPH_INSIGHTS_COPY.clear }}</GcButton>
          </template></GcToolbar>
        </div>
    </div>
    <GcEmptyState v-if="dateWindow?.count === 0" data-ui="graph-insights.empty" role="status" icon="search" :line="GRAPH_INSIGHTS_COPY.none" />
</template>
