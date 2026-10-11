<script setup lang="ts">
import { GRAPH_HOVER_NODE_LIMIT, type GraphColumnWidths } from '@/constants/graphWorkspace'
import { storeToRefs } from 'pinia'
import { indexedGraphRows } from '@/composables/useIndexedGraphRows'
import { useGraphHover } from '@/composables/useGraphHover'
import { computed, nextTick, onMounted, onBeforeUnmount, ref, shallowRef, toRef, watch } from 'vue'

import { useIndexedCommitReveal } from '@/composables/useIndexedCommitReveal'
import type { GraphRevealTarget } from '@/composables/useGraphDisplayRows'
import { buildIndexedRowMapping } from '@/composables/useIndexedRowMapping'
import { useWorktreeRowGroups } from '@/composables/useWorktreeRowGroups'
import { INDEX_COPY, INDEX_OVERSCAN_ROWS, INDEX_VISIBLE_ROW_PADDING } from '@/constants/indexedHistory'
import { GRAPH_INSIGHTS_COPY, GRAPH_INSIGHT_UNAVAILABLE_ERROR_CODES, GRAPH_HEAT_ALPHA_BASE, GRAPH_HEAT_ALPHA_RANGE, GRAPH_HEAT_RANGE_LIMIT, GRAPH_HEAT_REQUEST_DELAY_MS, GRAPH_HEAT_RGB, GRAPH_HEAT_SATURATION, GRAPH_HEAT_STRIPE_WIDTH_PX, GRAPH_MINIMAP_BAR_MAX_PERCENT, GRAPH_MINIMAP_BAR_MIN_PERCENT, GRAPH_MINIMAP_MAX_BINS } from '@/constants/graphInsights'
import { graphDateBinCount, graphDateBounds, graphDateWindow, graphInsightsIpc } from '@/composables/graphInsights'
import { isSuperseded } from '@/utils/superseded'
import type { GraphDateMap, GraphDateSelection, GraphHeatMetric } from '@/composables/graphInsights'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { ephemeralJobId } from '@/utils/jobId'
import GcCommitGraphCanvas from '@/components/molecules/GcCommitGraphCanvas.vue'
import GcCommitGraphRow from '@/components/organisms/GcCommitGraphRow.vue'
import GcCommitHoverHost from '@/components/organisms/GcCommitHoverHost.vue'
import GcUncommittedRow from '@/components/molecules/GcUncommittedRow.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import { countCommitGraphLanes } from '@/composables/useCommitGraphLayout'
import { COMMIT_GRAPH_LANE_WIDTH_PX, COMMIT_GRAPH_RAIL_WIDTH_PX, renderedGraphLaneCount } from '@/constants/graph'
import type { GraphWorktree } from '@/composables/useGraphWorktrees'
import type { GraphRefRequest, GraphRefWorktree } from '@/composables/useGraphRefMenu'
import type { CommitActionRequest } from '@/constants/commitActions'
import type { HistoryReorderDrop } from '@/composables/historyReorder'
import { useHistoryReorderModifier } from '@/composables/useHistoryReorderModifier'
import { HISTORY_REORDER_COPY, HISTORY_REORDER_DRAG_DATA, HISTORY_REORDER_TOP_HALF } from '@/constants/historyReorder'
import { useScrollbarWidth } from '@/composables/useScrollbarWidth'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useRepositoryStore } from '@/stores/repository'
import { commands } from '@/api/ipcCommands'
import { errorMessage } from '@/utils/ipcError'
import { commitRange, type CommitRangeResult } from '@/utils/commitSelection'
import { useIndexedHistory, anchoredPhysicalScroll, logicalScroll, physicalScroll, INDEX_ROW_HEIGHT, INDEX_TRACK_LIMIT } from '@/composables/useIndexedHistory'
import type { BranchRef, CommitNode, GraphLayoutRow, GraphSeedFilter } from '@/types/generated/bindings'

const COMMIT_RANGE_BATCH_SIZE = 1024
const GRAPH_DATE_MAP_JOB_PREFIX = 'graph-date-map:'
const GRAPH_DATE_SELECTION_JOB_PREFIX = 'graph-date-selection:'
const GRAPH_HEAT_RANGE_JOB_PREFIX = 'graph-heat-range:'
const graphReadOwner = {}

const props = defineProps<{
  revealTarget?: GraphRevealTarget | null
  repositoryKey: string | null; contextKey: string; seedFilter: GraphSeedFilter | null
  commits: readonly CommitNode[]; layout: readonly GraphLayoutRow[]; refsBySha: ReadonlyMap<string, BranchRef[]>; selectedSha: string | null
  now: number; widths: GraphColumnWidths; worktrees: readonly GraphWorktree[]; selectedWorktree: string | null
  worktreeBranches: readonly GraphRefWorktree[]; refActionPending: boolean; refActionError: string | null; pinnedRef: string | null; pinnedSha: string | null
  reorderableShas?: ReadonlySet<string>; reorderReason?: string | null; compareSha?: string | null; selectionShas?: ReadonlySet<string>
}>()
const emit = defineEmits<{ select: [sha: string]; hydrate: [node: CommitNode]; inspectWorktree: [path: string]; openWorktree: [request: { path: string; contextKey: string | null; repositoryKey: string | null }]; switchRef: [request: GraphRefRequest]; openRefWorktree: [request: GraphRefRequest]; commitAction: [request: CommitActionRequest]; scrollbarWidth: [width: number]; railWidth: [width: number]; reorder: [drop: HistoryReorderDrop] }>()
const indexContext = computed(() => JSON.stringify([props.contextKey, [...props.refsBySha].map(([sha, refs]) => [sha, refs.map(ref => [ref.fullName, ref.targetSha, ref.isHead])]), props.worktrees.map(tree => [tree.path, tree.headOid])]))
const history = useIndexedHistory(toRef(props, 'repositoryKey'), indexContext, toRef(props, 'seedFilter'), toRef(props, 'pinnedSha'))
const indexedCount = history.indexedCount
const indexComplete = history.isComplete
const backgroundTasks = useBackgroundTasksStore()
const messages = useMessagesStore()
function reportFailure(message: string, source: string, key: string): void {
  messages.add({ key, severity: 'error', source, text: message })
}
const insightsEnabled = ref(false)
const insightsState = ref<'off' | 'loading' | 'ready' | 'unavailable' | 'error'>('off')
const insightsError = ref<string | null>(null)
const dateMap = shallowRef<GraphDateMap | null>(null)
const dateSelection = shallowRef<GraphDateSelection | null>(null)
const dateFromBin = ref(0)
const dateToBin = ref(0)
const heatMetric = ref<GraphHeatMetric | 'off'>('off')
const heatValues = shallowRef(new Map<number, number>())
const dateWindow = computed(() => graphDateWindow(dateSelection.value))
let insightsGeneration = 0
let brushTimer: ReturnType<typeof setTimeout> | null = null

function resetInsightRows(): void {
  scroll.value = 0
  focused.value = 0
  if (container.value !== null) container.value.scrollTop = 0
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

watch([insightsEnabled, history.snapshot, history.isComplete, history.error, history.ipcError, () => props.repositoryKey], async ([enabled, snapshot, complete, historyError, historyIpcError, repository], _, onCleanup) => {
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
  const task = backgroundTasks.begin({ kind: 'component-progress', repoPath: repository, subject: GRAPH_INSIGHTS_COPY.loading, job })
  try {
    const outcome = await graphInsightsIpc.dateMap(repository, snapshot, job, graphReadOwner)
    if (cancelled || generation !== insightsGeneration) return
    if (isSuperseded(outcome)) { insightsState.value = 'off'; return }
    if (outcome.status === 'unavailable') { setInsightsUnavailable(); return }
    const map = outcome.data
    const binnedCount = map.bins.reduce((total, bin) => total + bin.count, 0)
    if (map.snapshot !== snapshot || map.indexedCount !== history.indexedCount.value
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
      return
    }
    dateMap.value = map
    dateFromBin.value = 0
    dateToBin.value = Math.max(0, map.bins.length - 1)
    insightsState.value = 'ready'
  } catch (reason: unknown) {
    if (!cancelled && generation === insightsGeneration) {
      insightsState.value = 'error'
      insightsError.value = errorMessage(reason, GRAPH_INSIGHTS_COPY.failed)
    }
  } finally {
    backgroundTasks.abandon(task)
  }
})

async function applyDateBrush(): Promise<void> {
  const map = dateMap.value
  const snapshot = history.snapshot.value
  const repository = props.repositoryKey
  if (map === null || snapshot === null || repository === null || insightsState.value !== 'ready') return
  const bounds = graphDateBounds(map, dateFromBin.value, dateToBin.value)
  if (bounds === null) return
  const generation = ++insightsGeneration
  const job = await ephemeralJobId(GRAPH_DATE_SELECTION_JOB_PREFIX, [repository, snapshot, bounds[0], bounds[1]])
  const task = backgroundTasks.begin({ kind: 'component-progress', repoPath: repository, subject: GRAPH_INSIGHTS_COPY.brushing, job })
  try {
    const outcome = await graphInsightsIpc.dateSelection(repository, snapshot, bounds[0], bounds[1], job, graphReadOwner)
    if (generation !== insightsGeneration || repository !== props.repositoryKey || snapshot !== history.snapshot.value || isSuperseded(outcome)) return
    if (outcome.status === 'unavailable') { setInsightsUnavailable(); return }
    const selection = outcome.data
    if (selection.snapshot !== snapshot || selection.indexedCount !== history.indexedCount.value
      || selection.fromTimestamp !== bounds[0] || selection.toTimestamp !== bounds[1]
      || (selection.firstPosition === null) !== (selection.lastPosition === null)
      || selection.firstPosition !== null && (!Number.isSafeInteger(selection.firstPosition) || selection.firstPosition < 0)
      || selection.lastPosition !== null && (!Number.isSafeInteger(selection.lastPosition) || selection.lastPosition >= history.indexedCount.value)
      || selection.firstPosition !== null && selection.lastPosition !== null && selection.firstPosition > selection.lastPosition) {
      insightsState.value = 'error'
      insightsError.value = GRAPH_INSIGHTS_COPY.invalid
      dateSelection.value = null
      return
    }
    dateSelection.value = selection
    resetInsightRows()
  } catch (reason: unknown) {
    if (generation === insightsGeneration) {
      insightsState.value = 'error'
      insightsError.value = errorMessage(reason, GRAPH_INSIGHTS_COPY.failed)
      dateSelection.value = null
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

function heatColor(position: number): string | undefined {
  if (insightsState.value !== 'ready' || heatMetric.value === 'off') return undefined
  const value = heatValues.value.get(position)
  if (value === undefined) return undefined
  const cap = GRAPH_HEAT_SATURATION[heatMetric.value]
  const intensity = Math.min(1, Math.log1p(value) / Math.log1p(cap))
  const color = `rgba(${GRAPH_HEAT_RGB}, ${GRAPH_HEAT_ALPHA_BASE + GRAPH_HEAT_ALPHA_RANGE * intensity})`
  return `linear-gradient(to right, ${color} 0 ${GRAPH_HEAT_STRIPE_WIDTH_PX}px, transparent ${GRAPH_HEAT_STRIPE_WIDTH_PX}px)`
}

const minimapMax = computed(() => Math.max(1, ...(dateMap.value?.bins.map(bin => bin.count) ?? [])))
function minimapHeight(count: number): string {
  return `${Math.max(GRAPH_MINIMAP_BAR_MIN_PERCENT, count / minimapMax.value * GRAPH_MINIMAP_BAR_MAX_PERCENT)}%`
}
function indexedNode(position: number): CommitNode | undefined {
  return history.nodes.value.get(position) ?? history.retiredNodes.value.get(position)
}
const indexedLayout = computed(() => history.retiredLayout.value.size === 0 ? history.layout.value
  : new Map([...history.retiredLayout.value, ...history.layout.value]))
const toasts = useToastStore()
watch([insightsState, insightsError], ([state, error]) => {
  if (state === 'error' && error !== null && history.error.value === null) {
    toasts.show({ key: `graph-insights:${props.repositoryKey}`, kind: 'error', message: GRAPH_INSIGHTS_COPY.failed, details: error })
  }
})
const repositoryStore = useRepositoryStore()
const { commitIndexError } = storeToRefs(repositoryStore)
watch([() => props.repositoryKey, history.error, commitIndexError], ([repositoryKey, historyError, indexError], previous) => {
  if (previous !== undefined && previous[0] !== repositoryKey) toasts.remove(`history-index:${previous[0]}`)
  const key = `history-index:${repositoryKey}`
  const error = indexError?.message ?? historyError
  if (error !== null) toasts.show({
    key,
    failure: { kind: 'indexing', code: indexError?.code ?? history.ipcError.value?.code },
    kind: 'error',
    message: INDEX_COPY.historyLoadFailed,
    details: error,
    action: { label: INDEX_COPY.retry, run: async () => {
      await history.retry()
      if (repositoryKey !== null) repositoryStore.clearCommitIndexError(repositoryKey)
    } },
  })
  else toasts.remove(key)
}, { immediate: true })
onBeforeUnmount(() => toasts.remove(`history-index:${props.repositoryKey}`))
const groups = useWorktreeRowGroups(toRef(props, 'repositoryKey'), history.snapshot, history.indexedCount, history.isComplete,
  toRef(props, 'worktrees'), toRef(props, 'commits'), message => {
    const key = `history-wip-positions:${props.repositoryKey}`
    if (message === null) toasts.remove(key)
    else toasts.show({ key, kind: 'error', message })
  })
const mapping = computed(() => buildIndexedRowMapping(groups.value))
const activeMapping = computed(() => dateWindow.value === null ? mapping.value : buildIndexedRowMapping([]))
function commitIndexForDisplayRow(index: number): number {
  if (dateWindow.value !== null) return dateWindow.value.first + index
  const lookup = mapping.value.fromDisplayRow(index)
  return lookup.kind === 'worktree' ? lookup.group.commitPosition : lookup.commitIndex
}
const container = ref<HTMLElement | null>(null)
const scroll = ref(0)
const viewport = ref(560)
const focused = ref(0)
let focusGeneration = 0
const recordFocusChange = () => { focusGeneration += 1 }
onMounted(() => document.addEventListener('focusin', recordFocusChange, true))
onBeforeUnmount(() => document.removeEventListener('focusin', recordFocusChange, true))
type PendingRowFocus = {
  owner: Element; container: HTMLElement; generation: number
  repository: string | null; context: string; indexContext: string; snapshot: string | null
  revealTarget: GraphRevealTarget | null | undefined
  commitSha: string | null
  lookup: ReturnType<ReturnType<typeof buildIndexedRowMapping>['fromDisplayRow']>
}
const pendingRowFocus = shallowRef<PendingRowFocus | null>(null)
watch([pendingRowFocus, mapping, history.snapshot, history.nodes], async () => {
  const pending = pendingRowFocus.value
  if (pending === null) return
  await nextTick()
  if (pendingRowFocus.value !== pending) return
  const lostReplacedFocus = !pending.owner.isConnected && document.activeElement === document.body
  if (container.value !== pending.container || focusGeneration !== pending.generation
    || (document.activeElement !== pending.owner && !lostReplacedFocus)
    || props.repositoryKey !== pending.repository || props.contextKey !== pending.context
    || indexContext.value !== pending.indexContext || props.revealTarget !== pending.revealTarget) { pendingRowFocus.value = null; return }
  if (history.snapshot.value === null && pending.snapshot !== null) return
  if (history.snapshot.value !== pending.snapshot) { pendingRowFocus.value = null; return }
  const lookup = pending.lookup
  let targetRow: number
  if (lookup.kind === 'commit') targetRow = mapping.value.toDisplayRow(lookup.commitIndex)
  else {
    const group = mapping.value.groups.findIndex(entry => entry.worktrees.some(tree => tree.path === lookup.worktree.path))
    if (group < 0) { pendingRowFocus.value = null; return }
    targetRow = mapping.value.worktreeRow(group, mapping.value.groups[group].worktrees.findIndex(tree => tree.path === lookup.worktree.path))
  }
  const rendered = rows.value.find(row => row.index === targetRow)
  if (lookup.kind === 'commit') {
    const verified = history.indexedCount.value === 0 ? rendered?.node : history.nodes.value.get(lookup.commitIndex)
    if (pending.commitSha === null || verified?.sha !== pending.commitSha) return
  } else if (rendered?.worktree?.path !== lookup.worktree.path
    || rendered.worktree.headOid !== lookup.worktree.headOid) return
  const target = pending.container.querySelector<HTMLElement>(`[data-index-row="${targetRow}"]`)
  if (target === null) return
  pendingRowFocus.value = null
  focused.value = targetRow
  target.focus({ preventScroll: true })
}, { flush: 'post' })
const activeRefSha = ref<string | null>(null)
const count = computed(() => dateWindow.value?.count ?? (history.totalCount.value ?? (history.indexedCount.value || props.commits.length)) + mapping.value.extraRows)
watch([mapping, count, viewport, () => props.repositoryKey, () => props.contextKey, history.snapshot],
  ([nextMapping, nextCount, nextViewport, nextRepository, nextContext, nextSnapshot], previous) => {
    if (previous === undefined) return
    const [previousMapping, previousCount, previousViewport, previousRepository, previousContext, previousSnapshot] = previous
    if (nextRepository !== previousRepository || nextContext !== previousContext) {
      pendingRowFocus.value = null
      return
    }
    const focusContainer = container.value
    const focusOwner = document.activeElement
    if (pendingRowFocus.value === null && focusContainer !== null && focusOwner !== null
      && focusContainer.querySelector(`[data-index-row="${focused.value}"]`) === focusOwner) {
      pendingRowFocus.value = {
        owner: focusOwner, container: focusContainer, generation: focusGeneration,
        repository: nextRepository, context: nextContext, indexContext: indexContext.value,
        commitSha: focusOwner.getAttribute('data-index-commit-sha'),
        snapshot: previousSnapshot, revealTarget: props.revealTarget, lookup: previousMapping.fromDisplayRow(focused.value),
      }
    }
    if (nextSnapshot !== previousSnapshot) return
    const mappingChanged = nextMapping !== previousMapping
    if (!mappingChanged && nextCount === previousCount && nextViewport === previousViewport) return
    const relocate = (row: number): number | null => {
      const lookup = previousMapping.fromDisplayRow(row)
      if (lookup.kind === 'commit') return nextMapping.toDisplayRow(lookup.commitIndex)
      const groupIndex = nextMapping.groups.findIndex(group => group.worktrees.some(tree => tree.path === lookup.worktree.path))
      if (groupIndex < 0) return null
      const offset = nextMapping.groups[groupIndex].worktrees.findIndex(tree => tree.path === lookup.worktree.path)
      return nextMapping.worktreeRow(groupIndex, offset)
    }
    if (mappingChanged) focused.value = relocate(focused.value) ?? focused.value
    const oldLogical = logicalScroll(scroll.value, previousCount, previousViewport)
    const topRow = Math.floor(oldLogical / INDEX_ROW_HEIGHT)
    const topNext = mappingChanged ? relocate(topRow) ?? topRow : topRow
    if (topNext === topRow && nextCount === previousCount && nextViewport === previousViewport) return
    const fraction = oldLogical - topRow * INDEX_ROW_HEIGHT
    scroll.value = mappingChanged
      ? physicalScroll(topNext * INDEX_ROW_HEIGHT + fraction, nextCount, nextViewport)
      : anchoredPhysicalScroll(scroll.value, previousCount, previousViewport, nextCount, nextViewport)
    if (container.value !== null) container.value.scrollTop = scroll.value
  }, { flush: 'sync' })
const track = computed(() => Math.min(count.value * INDEX_ROW_HEIGHT, INDEX_TRACK_LIMIT))
const logical = computed(() => logicalScroll(scroll.value, count.value, viewport.value))
const first = computed(() => Math.max(0, Math.floor(logical.value / INDEX_ROW_HEIGHT) - INDEX_OVERSCAN_ROWS))
const visibleCount = computed(() => Math.ceil(viewport.value / INDEX_ROW_HEIGHT) + INDEX_VISIBLE_ROW_PADDING)
const rows = computed(() => Array.from({ length: Math.max(0, Math.min(visibleCount.value, count.value - first.value)) }, (_, offset) => {
  const index = first.value + offset
  const top = scroll.value + index * INDEX_ROW_HEIGHT - logical.value
  const lookup = dateWindow.value === null ? mapping.value.fromDisplayRow(index)
    : { kind: 'commit' as const, commitIndex: dateWindow.value.first + index }
  if (lookup.kind === 'worktree') return { index, top, worktree: lookup.worktree as GraphWorktree | undefined, node: undefined as CommitNode | undefined, commitIndex: lookup.group.commitPosition }
  const node = history.indexedCount.value === 0 ? props.commits[lookup.commitIndex] : indexedNode(lookup.commitIndex)
  return { index, top, worktree: undefined as GraphWorktree | undefined, node, commitIndex: lookup.commitIndex }
}))
const commitHover = ref<InstanceType<typeof GcCommitHoverHost> | null>(null)
const commitCardSha = ref<string | null>(null)
const renderedCommitShas = computed(() => rows.value.flatMap(row => row.node === undefined || !inDateRange(row.node) ? [] : [row.node.sha]))
const commitHoverIdentity = computed(() => JSON.stringify([props.repositoryKey, props.contextKey, history.snapshot.value]))
const dragSource = ref<string | null>(null)
const dragTarget = ref<{ sha: string; top: number; before: boolean } | null>(null)
const dragControlHeld = ref(false)
const reorderModifierHeld = useHistoryReorderModifier()
const dragReason = computed(() => {
  const source = dragSource.value
  if (source === null) return null
  if (!dragControlHeld.value) return HISTORY_REORDER_COPY.holdControl
  if (props.reorderReason !== null && props.reorderReason !== undefined) return props.reorderReason
  const target = dragTarget.value
  return !props.reorderableShas?.has(source) || target !== null && !props.reorderableShas?.has(target.sha)
    ? HISTORY_REORDER_COPY.boundary : null
})
function onDragStart(event: DragEvent): void {
  const target = event.target
  const row = target instanceof Element ? target.closest<HTMLElement>('[data-commit-row]') : null
  const sha = row?.dataset.commitSha
  if (!event.ctrlKey || sha === undefined || target instanceof Element && target.closest('[data-ref-column]') !== null) {
    onDragEnd()
    event.preventDefault()
    return
  }
  dragSource.value = sha
  dragControlHeld.value = true
  event.dataTransfer?.setData(HISTORY_REORDER_DRAG_DATA, sha)
  if (event.dataTransfer !== null) event.dataTransfer.effectAllowed = 'move'
  window.addEventListener('dragend', onDragEnd)
  window.addEventListener('drop', onDragEnd)
}
function onDragOver(event: DragEvent): void {
  if (dragSource.value === null || container.value === null) return
  event.preventDefault()
  dragControlHeld.value = event.ctrlKey
  const y = event.clientY - container.value.getBoundingClientRect().top + logical.value
  const index = Math.floor(y / INDEX_ROW_HEIGHT)
  const row = rows.value.find(candidate => candidate.index === index)
  const before = y / INDEX_ROW_HEIGHT - index < HISTORY_REORDER_TOP_HALF
  dragTarget.value = row?.node === undefined || !inDateRange(row.node) ? null : { sha: row.node.sha, top: row.top, before }
  if (event.dataTransfer !== null) event.dataTransfer.dropEffect = dragReason.value === null && dragTarget.value !== null ? 'move' : 'none'
}
function onDrop(event: DragEvent): void {
  if (dragSource.value === null) return
  onDragOver(event)
  event.preventDefault()
  const target = dragTarget.value
  if (target !== null && dragReason.value === null && target.sha !== dragSource.value) emit('reorder', { sourceSha: dragSource.value, targetSha: target.sha, before: target.before })
  onDragEnd()
}
function onDragEnd(): void {
  dragSource.value = null
  dragTarget.value = null
  dragControlHeld.value = false
  window.removeEventListener('dragend', onDragEnd)
  window.removeEventListener('drop', onDragEnd)
}
onBeforeUnmount(onDragEnd)
const inDateRange = (node: CommitNode): boolean => dateSelection.value === null
  || node.author.timestamp >= dateSelection.value.fromTimestamp && node.author.timestamp <= dateSelection.value.toTimestamp
const hoverNodes = computed(() => rows.value.slice(0, GRAPH_HOVER_NODE_LIMIT).flatMap(row => row.worktree !== undefined ? [{ sha: `worktree:${row.worktree.path}`, parents: [row.worktree.headOid] }] : row.node === undefined || !inDateRange(row.node) ? [] : [row.node]))
const hover = useGraphHover(hoverNodes, computed(() => JSON.stringify([props.repositoryKey, props.contextKey])))
const graphRows = computed(() => {
  const entries = rows.value.flatMap(row => row.node === undefined || !inDateRange(row.node) ? [] : [[row.commitIndex, row.node] as const])
  const included = new Set(entries.map(([index]) => index))
  for (const group of activeMapping.value.groups) {
    const position = group.commitPosition
    if (included.has(position)) continue
    const node = history.indexedCount.value > 0 ? indexedNode(position) : position < GRAPH_HOVER_NODE_LIMIT ? props.commits[position] : undefined
    if (node === undefined || !group.worktrees.some(tree => tree.headOid === node.sha)) continue
    entries.push([position, node])
    included.add(position)
  }
  entries.sort(([left], [right]) => left - right)
  const layout = history.indexedCount.value > 0 ? indexedLayout.value : new Map(entries.flatMap(([index]) => {
    const row = props.layout[index]
    return row === undefined ? [] : [[index, row] as const]
  }))
  const graph = indexedGraphRows(entries, activeMapping.value, layout)
  const window = dateWindow.value
  if (window === null) return graph
  const loadedPositions = new Set(rows.value.flatMap(row => row.node === undefined ? [] : [row.commitIndex]))
  const visiblePositions = new Set(entries.map(([position]) => position))
  return graph.map(row => ({ ...row, row: row.row - window.first,
    edges: row.edges.filter(edge => edge.parentRow >= window.first && edge.parentRow < window.first + window.count
      && (!loadedPositions.has(edge.parentRow) || visiblePositions.has(edge.parentRow)))
      .map(edge => ({ ...edge, parentRow: edge.parentRow - window.first })) }))
})
const worktreeLaneByPath = computed(() => new Map(
  graphRows.value.filter(row => row.worktree === true).map(row => [row.sha.slice('worktree:'.length), row.lane]),
))
const visibleGraphRows = computed(() => graphRows.value.filter(row => row.row >= first.value && row.row < first.value + visibleCount.value))
const laneCount = computed(() => Math.max(1, countCommitGraphLanes(graphRows.value)))
const railWidthPx = computed(() => Math.max(COMMIT_GRAPH_RAIL_WIDTH_PX, renderedGraphLaneCount(laneCount.value) * COMMIT_GRAPH_LANE_WIDTH_PX))
const widths = computed(() => ({ ...props.widths, graph: Math.max(props.widths.graph, railWidthPx.value) }))
let pendingKeyboardFocus = false
watch(history.nodes, async () => {
  if (!pendingKeyboardFocus) return
  await nextTick()
  if (document.activeElement !== document.body && container.value?.contains(document.activeElement) !== true) { pendingKeyboardFocus = false; return }
  container.value?.querySelector<HTMLElement>(`[data-index-row="${focused.value}"]`)?.focus()
  if (rows.value.some(row => row.index === focused.value && row.node !== undefined)) pendingKeyboardFocus = false
})
const scrollbar = useScrollbarWidth(container, element => { viewport.value = element.clientHeight || 560 })
watch(scrollbar, width => emit('scrollbarWidth', width), { immediate: true })
watch(railWidthPx, width => emit('railWidth', width), { immediate: true })
watch([first, visibleCount, () => history.indexedCount.value, mapping, dateWindow], () => history.request(Math.max(0, commitIndexForDisplayRow(first.value)), visibleCount.value), { immediate: true })
watch([first, visibleCount, heatMetric, heatValues, insightsState, history.snapshot, dateWindow, () => props.repositoryKey], (_, __, onCleanup) => {
  if (insightsState.value !== 'ready' || heatMetric.value === 'off' || props.repositoryKey === null || history.snapshot.value === null) return
  const visibleStart = commitIndexForDisplayRow(first.value)
  const visibleEnd = Math.min(history.indexedCount.value, visibleStart + visibleCount.value)
  if (visibleStart >= visibleEnd) return
  let start = visibleStart
  while (start < visibleEnd && heatValues.value.has(start)) start += 1
  if (start === visibleEnd) return
  let end = start + 1
  while (end < visibleEnd && end - start < GRAPH_HEAT_RANGE_LIMIT && !heatValues.value.has(end)) end += 1
  const count = end - start
  const repository = props.repositoryKey
  const snapshot = history.snapshot.value
  const metric = heatMetric.value
  const generation = insightsGeneration
  const timer = setTimeout(async () => {
    const job = await ephemeralJobId(GRAPH_HEAT_RANGE_JOB_PREFIX, [repository, snapshot, start, count, metric])
    const task = backgroundTasks.begin({ kind: 'component-progress', repoPath: repository, subject: GRAPH_INSIGHTS_COPY.overlay, job })
    try {
      const outcome = await graphInsightsIpc.heatRange(repository, snapshot, start, count, metric, job, graphReadOwner)
      if (generation !== insightsGeneration || repository !== props.repositoryKey || snapshot !== history.snapshot.value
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
        return
      }
      const currentStart = commitIndexForDisplayRow(first.value)
      const currentEnd = Math.min(history.indexedCount.value, currentStart + visibleCount.value)
      const updated = new Map([...heatValues.value].filter(([position]) => position >= currentStart && position < currentEnd))
      range.points.forEach((point, offset) => {
        const position = start + offset
        if (position >= currentStart && position < currentEnd) updated.set(position, point.value)
      })
      heatValues.value = updated
    } catch (reason: unknown) {
      if (generation === insightsGeneration && repository === props.repositoryKey && snapshot === history.snapshot.value) {
        insightsState.value = 'error'
        insightsError.value = errorMessage(reason, GRAPH_INSIGHTS_COPY.failed)
      }
    } finally {
      backgroundTasks.abandon(task)
    }
  }, GRAPH_HEAT_REQUEST_DELAY_MS)
  onCleanup(() => clearTimeout(timer))
})
watch(heatMetric, () => { heatValues.value = new Map() }, { flush: 'sync' })
watch(() => props.contextKey, () => { scroll.value = 0; focused.value = 0; if (container.value !== null) container.value.scrollTop = 0 })
const selectedWorktreeHead = computed(() => props.worktrees.find(tree => tree.path === props.selectedWorktree)?.headOid)
const selectedWorktreeHasRow = computed(() => mapping.value.groups.some(group => group.worktrees.some(tree => tree.path === props.selectedWorktree)))
let fallbackReveal: { source: Extract<GraphRevealTarget, { kind: 'worktree' }>; head: string; target: Extract<GraphRevealTarget, { kind: 'commit' }> } | null = null
const revealSha = computed(() => {
  const target = props.revealTarget
  if (target?.kind === 'commit') return target
  if (target?.kind !== 'worktree' || mapping.value.groups.some(group => group.worktrees.some(tree => tree.path === target.path))) return null
  const head = props.worktrees.find(tree => tree.path === target.path)?.headOid
  if (head === undefined) return null
  if (fallbackReveal?.source === target && fallbackReveal.head === head) return fallbackReveal.target
  const resolved: Extract<GraphRevealTarget, { kind: 'commit' }> = { kind: 'commit', sha: head }
  fallbackReveal = { source: target, head, target: resolved }
  return resolved
})
function revealRow(index: number): void {
  focused.value = index
  scroll.value = physicalScroll(Math.max(0, (index - 1) * INDEX_ROW_HEIGHT), count.value, viewport.value)
  if (container.value !== null) container.value.scrollTop = scroll.value
  history.request(Math.max(0, commitIndexForDisplayRow(index) - 1), visibleCount.value)
}
function coldSeedIndex(sha: string): number {
  const limit = Math.min(props.commits.length, GRAPH_HOVER_NODE_LIMIT)
  for (let index = 0; index < limit; index += 1) if (props.commits[index]?.sha === sha) return index
  return -1
}
let provisionalReveal: { target: GraphRevealTarget; context: string; repository: string | null } | null = null
watch([revealSha, () => props.commits, () => props.worktrees, history.indexedCount, container, () => props.contextKey, () => props.repositoryKey], ([target]) => {
  if (provisionalReveal !== null && (provisionalReveal.target !== target
    || provisionalReveal.context !== props.contextKey || provisionalReveal.repository !== props.repositoryKey)) provisionalReveal = null
  if (target === null || history.indexedCount.value !== 0 || container.value === null || provisionalReveal !== null) return
  const index = coldSeedIndex(target.sha)
  if (index < 0) return
  revealRow(mapping.value.toDisplayRow(index))
  provisionalReveal = { target, context: props.contextKey, repository: props.repositoryKey }
}, { immediate: true })
useIndexedCommitReveal(toRef(props, 'repositoryKey'), history.snapshot, history.indexedCount, history.isComplete, revealSha,
  index => revealRow(mapping.value.toDisplayRow(index)), message => {
    const key = `history-reveal:${props.repositoryKey}`
    if (message === null) toasts.remove(key)
    else toasts.show({ key, kind: 'error', message })
  })
let revealedWorktree: { target: unknown; path: string; context: string; repository: string | null; headOid: string | null } | null = null
const revealedWorktreeHead = computed(() => {
  const target = props.revealTarget
  if (target?.kind !== 'worktree') return null
  return props.worktrees.find(tree => tree.path === target.path)?.headOid ?? null
})
watch([() => props.revealTarget, revealedWorktreeHead, mapping, container, () => props.contextKey, () => props.repositoryKey], ([target, headOid, activeMapping, element, contextKey, repositoryKey]) => {
  if (target?.kind !== 'worktree') { revealedWorktree = null; return }
  if (element === null) return
  const groupIndex = activeMapping.groups.findIndex(group => group.worktrees.some(tree => tree.path === target.path))
  if (groupIndex < 0) { revealedWorktree = null; return }
  const offset = activeMapping.groups[groupIndex].worktrees.findIndex(tree => tree.path === target.path)
  const row = activeMapping.worktreeRow(groupIndex, offset)
  if (revealedWorktree !== null && revealedWorktree.target === target && revealedWorktree.path === target.path && revealedWorktree.context === contextKey
    && revealedWorktree.repository === repositoryKey && revealedWorktree.headOid === headOid) return
  revealRow(row)
  revealedWorktree = { target, path: target.path, context: contextKey, repository: repositoryKey, headOid }
}, { immediate: true })
watch([history.nodes, revealSha], ([, target]) => {
  if (target === null) return
  const node = history.nodesBySha.get(target.sha)
  if (node !== undefined) emit('hydrate', node)
})
function select(node: CommitNode): void { emit('hydrate', node); emit('select', node.sha) }
async function resolveCommitRange(anchor: string, target: string): Promise<CommitRangeResult> {
  const repository = props.repositoryKey
  const token = history.snapshot.value
  if (repository === null || token === null) return { status: 'unresolved', reason: 'index-unavailable' }
  try {
    const positions = await Promise.all([
      commands.getCommitPosition(repository, token, anchor),
      commands.getCommitPosition(repository, token, target),
    ])
    const startResult = positions[0]
    const endResult = positions[1]
    if (startResult.status === 'error' || endResult.status === 'error') return { status: 'unresolved', reason: 'index-unavailable' }
    const startPosition = startResult.data
    const endPosition = endResult.data
    if (startPosition === null || endPosition === null) return { status: 'unresolved', reason: 'endpoint-missing' }
    if (![startPosition, endPosition].every(position => Number.isSafeInteger(position) && position >= 0 && position < history.indexedCount.value)) {
      return { status: 'unresolved', reason: 'endpoint-missing' }
    }
    const first = Math.min(startPosition, endPosition)
    const last = Math.max(startPosition, endPosition)
    const nodes: CommitNode[] = []
    for (let position = first; position <= last; position += COMMIT_RANGE_BATCH_SIZE) {
      const count = Math.min(COMMIT_RANGE_BATCH_SIZE, last - position + 1)
      const result = await commands.getCommitRange(repository, { snapshot: token, start: position, count, pinnedSha: props.pinnedSha })
      if (result.status === 'error' || result.data.snapshot !== token || result.data.start !== position
        || result.data.nodes.length !== count) return { status: 'unresolved', reason: 'index-unavailable' }
      nodes.push(...result.data.nodes)
    }
    return commitRange(nodes.map(node => node.sha), anchor, target)
  } catch {
    return { status: 'unresolved', reason: 'index-unavailable' }
  }
}
defineExpose({ resolveCommitRange })
function action(node: CommitNode, request: CommitActionRequest): void { emit('hydrate', node); emit('commitAction', request) }
function onFocus(event: FocusEvent): void {
  if (!(event.target instanceof Element)) return
  const attribute = event.target.closest('[data-index-row]')?.getAttribute('data-index-row')
  if (attribute === null || attribute === undefined) return
  const index = Number(attribute)
  if (Number.isSafeInteger(index) && index >= 0 && index < count.value) focused.value = index
}
async function keydown(event: KeyboardEvent): Promise<void> {
  if ((event.target as HTMLElement).closest('[role=menu],input,textarea,select') !== null) return
  let next = focused.value
  if (event.key === 'ArrowDown') next += 1
  else if (event.key === 'ArrowUp') next -= 1
  else if (event.key === 'Home') next = 0
  else if (event.key === 'End') next = count.value - 1
  else if (event.key === 'Enter') {
    if (event.target instanceof HTMLButtonElement) return
    const row = rows.value.find(row => row.index === focused.value)
    if (row?.node !== undefined && inDateRange(row.node)) select(row.node)
    else if (row?.worktree !== undefined) emit('inspectWorktree', row.worktree.path)
    return
  } else return
  event.preventDefault()
  pendingKeyboardFocus = true
  focused.value = Math.max(0, Math.min(count.value - 1, next))
  const top = focused.value * INDEX_ROW_HEIGHT
  const target = top < logical.value ? top : top + INDEX_ROW_HEIGHT > logical.value + viewport.value ? top + INDEX_ROW_HEIGHT - viewport.value : logical.value
  scroll.value = physicalScroll(target, count.value, viewport.value)
  if (container.value !== null) container.value.scrollTop = scroll.value
  await nextTick()
  container.value?.querySelector<HTMLElement>(`[data-index-row="${focused.value}"]`)?.focus()
}
</script>

<template>
  <div class="relative flex min-h-0 flex-1 flex-col">
    <GcIconButton v-if="!insightsEnabled" data-ui="graph-insights.toggle" icon="scanSearch" :label="GRAPH_INSIGHTS_COPY.show" bordered class="absolute right-gc-8 top-gc-8 z-10 bg-panel" @click="insightsEnabled = true" />
    <div v-if="insightsEnabled" class="shrink-0 border-b border-bd px-gc-8 py-gc-4 text-gc-11_5 text-tx2">
      <button data-ui="graph-insights.toggle" type="button" class="underline" @click="insightsEnabled = false">{{ GRAPH_INSIGHTS_COPY.hide }}</button>
      <span v-if="insightsState === 'unavailable'" data-ui="graph-insights.unavailable" class="ml-gc-8" />
      <div v-else-if="insightsState === 'ready' && dateMap !== null" class="mt-gc-4 flex flex-col gap-gc-4">
        <label class="flex items-center gap-gc-4">{{ GRAPH_INSIGHTS_COPY.overlay }}
          <select data-ui="graph-insights.metric" class="rounded border border-bd bg-bg px-gc-4" :value="heatMetric" @change="metricInput">
            <option value="off">{{ GRAPH_INSIGHTS_COPY.off }}</option>
            <option value="churn">{{ GRAPH_INSIGHTS_COPY.churn }}</option>
            <option value="filesChanged">{{ GRAPH_INSIGHTS_COPY.filesChanged }}</option>
          </select>
        </label>
        <div v-if="dateMap.bins.length > 0" data-ui="graph-insights.minimap" role="group" :aria-label="GRAPH_INSIGHTS_COPY.minimap">
          <div class="flex h-gc-24 items-end gap-px" aria-hidden="true">
            <div v-for="(bin, index) in dateMap.bins" :key="index" class="min-w-0 flex-1 bg-ac2" :class="index < dateFromBin || index > dateToBin ? 'opacity-30' : 'opacity-80'" :style="{ height: minimapHeight(bin.count) }" />
          </div>
          <div class="flex gap-gc-8">
            <label class="min-w-0 flex-1">{{ GRAPH_INSIGHTS_COPY.from }}
              <input data-ui="graph-insights.from" type="range" class="w-full" :min="0" :max="dateMap.bins.length - 1" :value="dateFromBin" @input="brushInput($event, 'from')">
            </label>
            <label class="min-w-0 flex-1">{{ GRAPH_INSIGHTS_COPY.to }}
              <input data-ui="graph-insights.to" type="range" class="w-full" :min="0" :max="dateMap.bins.length - 1" :value="dateToBin" @input="brushInput($event, 'to')">
            </label>
            <button v-if="dateSelection !== null" data-ui="graph-insights.clear" type="button" class="underline" @click="clearDateBrush">{{ GRAPH_INSIGHTS_COPY.clear }}</button>
          </div>
        </div>
      </div>
    </div>
    <div v-if="dateWindow?.count === 0" data-ui="graph-insights.empty" role="status" class="px-gc-8 py-gc-4 text-gc-11_5 text-tx3">{{ GRAPH_INSIGHTS_COPY.none }}</div>
    <div v-if="history.error.value !== null || commitIndexError !== null" class="flex min-h-0 flex-1 flex-col items-center justify-center gap-gc-8" role="status" data-ui="indexed-history.unavailable">
      <GcEmptyState icon="repository" :line="INDEX_COPY.indexUnavailable" :detail="INDEX_COPY.historyLoadFailed" />
      <button type="button" class="underline" @click="history.retry()">{{ INDEX_COPY.retry }}</button>
    </div>
    <div v-else ref="container" data-ui="indexed-history-scroll" :data-repo-path="repositoryKey" :data-indexed-count="indexedCount" :data-index-complete="indexComplete ? 'true' : 'false'" class="relative min-h-0 flex-1 overflow-y-auto" tabindex="0" role="group" :aria-label="INDEX_COPY.history" :aria-description="`${HISTORY_REORDER_COPY.holdControl} ${HISTORY_REORDER_COPY.keyboard}`" @scroll="hover.leave(); commitHover?.dismiss(); scroll = ($event.target as HTMLElement).scrollTop" @keydown="keydown" @focusin="onFocus" @dragstart="onDragStart" @dragover="onDragOver" @drop="onDrop" @dragend="onDragEnd">
      <p v-if="dragSource !== null" role="status" data-reorder-status class="sticky top-0 z-20 h-0 text-gc-12" :class="dragReason === null ? 'text-ac2' : 'text-red'"><span class="absolute bg-panel p-gc-8">{{ HISTORY_REORDER_COPY.drop }} {{ HISTORY_REORDER_COPY.keyboard }}</span></p>
      <div class="relative" :style="{ height: `${track}px` }" data-ui="indexed-history-track">
        <div v-if="dragTarget !== null" data-reorder-indicator class="pointer-events-none absolute inset-x-0 z-20 border-t-2" :class="dragReason === null ? 'border-ac' : 'border-red'" :style="{ top: `${dragTarget.top + (dragTarget.before ? 0 : INDEX_ROW_HEIGHT)}px` }" />
        <GcCommitGraphCanvas :dimmed-shas="hover.dimmed.value" :dim-unrelated="hover.dimUnrelated.value" :ancestry="hover.ancestry.value" class="absolute z-[1] pointer-events-none" :row-count="rows.length" :rows="visibleGraphRows" :edge-rows="graphRows" :row-offset="first" :row-height="INDEX_ROW_HEIGHT" :lane-count="laneCount" :style="{ top: `${scroll + first * INDEX_ROW_HEIGHT - logical}px`, left: `${widths.refs}px` }" />
        <template v-for="row in rows" :key="`${history.snapshot.value}:${row.index}`">
          <GcUncommittedRow :lane="worktreeLaneByPath.get(row.worktree.path) ?? 0" v-if="row.worktree !== undefined" :path="row.worktree.path" :counts="row.worktree.counts" :pending="refActionPending" :change-count="row.worktree.changeCount" :current="row.worktree.isCurrent" :selected="selectedWorktree === row.worktree.path" :widths="widths" class="absolute inset-x-0" :data-index-row="row.index" :tabindex="focused === row.index ? 0 : -1" :style="{ top: `${row.top}px` }" @hover="$event ? hover.enter(`worktree:${row.worktree.path}`) : hover.leave()" :dimmed="hover.dimmed.value.has(`worktree:${row.worktree.path}`)" :highlighted="hover.target.value === `worktree:${row.worktree.path}`" @open="emit('openWorktree', { path: row.worktree.path, repositoryKey, contextKey })" @select="emit('inspectWorktree', row.worktree.path)" />
          <GcCommitGraphRow v-else-if="row.node !== undefined && inDateRange(row.node)" :commit="row.node" :reorder-modifier-held="reorderModifierHeld" :data-index-commit-sha="row.node.sha" @hover="$event === null ? hover.leave() : hover.enter($event)" :dimmed="hover.dimmed.value.has(row.node.sha)" :highlighted="hover.ancestry.value?.has(row.node.sha)" :hover-origin="hover.target.value === row.node.sha" :refs="refsBySha.get(row.node.sha) ?? []" :current="selectedWorktree === null ? selectedSha === row.node.sha : !selectedWorktreeHasRow && row.node.sha === selectedWorktreeHead" :selected="(selectedWorktree === null ? selectedSha === row.node.sha : !selectedWorktreeHasRow && row.node.sha === selectedWorktreeHead) || compareSha === row.node.sha || selectionShas?.has(row.node.sha) === true" :selection-member="selectionShas?.has(row.node.sha) === true" :now="now" :widths="widths" :repository-key="repositoryKey" :context-key="contextKey" :worktree-paths="worktrees.filter(tree => tree.headOid === row.node?.sha).map(tree => tree.path)" :worktree-branches="worktreeBranches" :ref-action-pending="refActionPending" :ref-action-error="refActionError" :active-ref-sha="activeRefSha" :pinned-ref="pinnedRef" :commit-card-open="commitCardSha === row.node.sha" class="absolute inset-x-0" :data-index-row="row.index" :tabindex="focused === row.index ? 0 : -1" :style="{ top: `${row.top}px`, backgroundImage: heatColor(row.commitIndex) }" @select="select(row.node)" @ref-menu-open="activeRefSha = $event; commitHover?.dismiss()" @commit-hover="commitHover?.onHover(row.node, $event)" @commit-card-focus="commitHover?.focus(row.node, $event)" @issue-hover="commitHover?.dismiss()" @switch-ref="emit('switchRef', $event)" @open-ref-worktree="emit('openRefWorktree', $event)" @commit-action="action(row.node, $event)" @failure="reportFailure" />
          <div v-else-if="row.node !== undefined" class="absolute inset-x-0" :data-index-row="row.index" :tabindex="focused === row.index ? 0 : -1" role="group" :aria-label="GRAPH_INSIGHTS_COPY.excluded" :style="{ top: `${row.top}px`, height: `${INDEX_ROW_HEIGHT}px` }" />
          <div v-else class="absolute inset-x-0 border-b border-bd px-gc-14 text-gc-12 text-tx3" :data-index-row="row.index" :tabindex="focused === row.index ? 0 : -1" :style="{ top: `${row.top}px`, height: `${INDEX_ROW_HEIGHT}px` }" aria-busy="true" />
        </template>
      </div>
      <GcCommitHoverHost ref="commitHover" :rendered-shas="renderedCommitShas" :refs-by-sha="refsBySha" :now="now"
        :identity="commitHoverIdentity" @active="commitCardSha = $event" />
    </div>
  </div>
</template>
