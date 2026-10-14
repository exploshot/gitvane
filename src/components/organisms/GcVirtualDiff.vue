<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { computed, nextTick, onBeforeUnmount, ref, shallowRef, toRef, watch } from 'vue'

import type { DependencyDecorations, DependencyTokenInteraction } from '@/constants/dependencyInsights'

import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcDiffLineSelector from '@/components/atoms/GcDiffLineSelector.vue'
import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import GcDependencySegments from '@/components/atoms/GcDependencySegments.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { DiffRowHeights } from '@/composables/diffRowHeights'
import { findDiffAnchorIndex, useDiffViewport, visibleDiffRows } from '@/composables/useDiffViewport'
import { useDiffLineSelection } from '@/composables/useDiffLineSelection'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import type { BackgroundTaskId } from '@/stores/backgroundTasks'
import { diffSyntaxLanguage, visibleWordEmphasis } from '@/composables/diffPresentation'
import { LINE_SELECTION_COPY } from '@/constants/lineSelection'
import { DIFF_CONTEXT_COPY, contextControlLabel } from '@/constants/diffContext'
import type { DiffContextGap } from '@/constants/diffContext'
import { DIFF_COPY, DIFF_ORIGINS } from '@/constants/diff'
import { DIFF_VIEWPORT, DIFF_VIEWPORT_COPY } from '@/constants/diffViewport'
import { resolveDiffSide, resolveLineNumber } from '@/composables/useAnchorContext'
import { useSettingsStore } from '@/stores/settings'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import type { DiffHunk, DiffLine, DiffSide, HunkSelection, ReviewAnchor } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{ hunks: readonly DiffHunk[]; decorations?: DependencyDecorations; filePath?: string; mode?: DiffMode; bounded?: boolean; contextKey?: string; gaps?: readonly DiffContextGap[]; selectable?: boolean; selectionDisabled?: boolean; selectedAnchor?: ReviewAnchor | null; activeLine?: DiffLine | null; scrollContainer?: HTMLElement | null; stickyHeader?: HTMLElement | null }>(), { filePath: '', bounded: false, scrollContainer: null, stickyHeader: null, contextKey: '', gaps: () => [], selectable: false, selectionDisabled: false, selectedAnchor: null, activeLine: null })
const emit = defineEmits<{ dependencyInteraction: [interaction: DependencyTokenInteraction]; expandContext: [id: number, direction: 'up' | 'down']; lessContext: [id: number] }>()
defineSlots<{
  actions(props: { hunk: DiffHunk; selection: HunkSelection | null; selectedCount: number }): unknown
  'line-actions'?(props: { hunk: DiffHunk; line: DiffLine | null; oldIndex: number | null }): unknown
  'line-affordance'?(props: { line: DiffLine; side: DiffSide }): unknown
}>()
const lineSelection = useDiffLineSelection(toRef(props, 'hunks'), toRef(props, 'contextKey'))
watch(() => props.selectionDisabled, disabled => { if (disabled) lineSelection.clearAll() }, { flush: 'sync' })
const settings = useSettingsStore()
const mode = computed(() => props.mode ?? settings.diffLayout)
const { spans, preparing, rowCount } = useDiffViewport(toRef(props, 'hunks'), mode, toRef(props, 'contextKey'), toRef(props, 'gaps'))
useBackgroundStatusTask({ kind: 'component-progress', active: () => preparing.value,
  subject: () => DIFF_VIEWPORT_COPY.preparing, identityKey: () => props.contextKey })
const backgroundTasks = useBackgroundTasksStore()
const gapTasks = new Map<string, BackgroundTaskId>()
watch(() => props.gaps.map(gap => ({ key: JSON.stringify([props.contextKey, gap.id]), loading: gap.loading,
  error: gap.error, job: gap.job ?? null, submitted: gap.submitted === true })), gaps => {
  const current = new Map(gaps.map(gap => [gap.key, gap]))
  for (const [key, id] of gapTasks) {
    const gap = current.get(key)
    if (gap?.loading === true) continue
    if (gap === undefined) backgroundTasks.abandon(id)
    else if (gap.error !== null) backgroundTasks.fail(id, gap.error, null)
    else backgroundTasks.settle(id)
    gapTasks.delete(key)
  }
  for (const gap of gaps) {
    if (gap.loading && !gapTasks.has(gap.key)) {
      const task = backgroundTasks.begin({ phase: gap.job === null ? BACKGROUND_TASK_UNSCHEDULED_PHASE : 'queued',
        job: gap.job ?? undefined, kind: 'component-progress', subject: DIFF_CONTEXT_COPY.loading, identityKey: gap.key })
      gapTasks.set(gap.key, task)
    }
    const task = gapTasks.get(gap.key)
    if (gap.loading && gap.job !== null && task !== undefined) {
      backgroundTasks.setJob(task, gap.job)
      if (gap.submitted) backgroundTasks.submitted(task, gap.job)
    }
  }
}, { immediate: true, flush: 'sync' })
const viewport = ref<HTMLElement | null>(null)
const scrollTop = ref(0)
const height = ref<number>(DIFF_VIEWPORT.initialHeight)
const sizes = shallowRef(new DiffRowHeights(rowCount.value, DIFF_VIEWPORT.rowHeight))
const measurementRevision = ref(0)
let observer: ResizeObserver | null = null
let rowObserver: ResizeObserver | null = null
let measurementFrame: number | null = null
let viewportMeasurementPending = false
let disposed = false
let viewportWidth = 0
let expandedRevealPending = false
const observed = new Set<Element>()
const rows = computed(() => {
  void measurementRevision.value
  return visibleDiffRows(spans.value,
    Math.max(0, sizes.value.indexAt(scrollTop.value) - DIFF_VIEWPORT.overscanRows),
    sizes.value.indexAt(scrollTop.value + height.value) + DIFF_VIEWPORT.overscanRows,
  )
})
const contentHeight = computed(() => { void measurementRevision.value; return sizes.value.offset(rowCount.value) })
const syntaxLanguage = computed(() => diffSyntaxLanguage(props.filePath))
const wordEmphasis = computed(() => visibleWordEmphasis(props.filePath === '' ? [] : rows.value))
const hunkBounds = computed(() => {
  const bounds = new Map<DiffHunk, { bodyStart: number; end: number }>()
  for (const span of spans.value) {
    if (span.kind === 'header') {
      bounds.set(span.hunk, { bodyStart: span.start + span.count, end: span.start + span.count })
    } else if (span.kind !== 'gap' && span.sourceLines === undefined) {
      const bound = bounds.get(span.hunk)
      if (bound !== undefined) bound.end = span.start + span.count
    }
  }
  return bounds
})
const pinnedHeader = computed<{ text: string; top: number } | null>(() => {
  void measurementRevision.value
  if (props.hunks.length < DIFF_VIEWPORT.stickyMinimumHunks) return null
  const topIndex = sizes.value.indexAt(scrollTop.value)
  const row = rows.value.find(candidate => candidate.index === topIndex)
  if (row === undefined) return null
  const bound = hunkBounds.value.get(row.hunk)
  if (bound === undefined || topIndex < bound.bodyStart || topIndex >= bound.end) return null
  const headerHeight = DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight
  return { text: row.hunk.header, top: Math.min(scrollTop.value, sizes.value.offset(bound.end) - headerHeight) }
})
function rowTop(index: number): string { return `${sizes.value.offset(index)}px` }
function clampScroll(top: number): number { return Math.max(0, Math.min(top, Math.max(0, contentHeight.value - height.value))) }
function stickyInset(): number { return props.stickyHeader?.offsetHeight ?? 0 }
function externalScrollTop(container: HTMLElement, element: HTMLElement): number {
  return stickyInset() + container.getBoundingClientRect().top - element.getBoundingClientRect().top
}
function syncExternalScroll(): void {
  const container = props.scrollContainer
  if (container === null || viewport.value === null) return
  height.value = Math.max(DIFF_VIEWPORT.rowHeight, container.clientHeight - stickyInset())
  scrollTop.value = clampScroll(externalScrollTop(container, viewport.value))
}
type ScrollIntent = 'preserve' | 'reveal'
function visibleScrollTop(): number {
  const container = props.scrollContainer
  if (container === null || viewport.value === null) return scrollTop.value
  return externalScrollTop(container, viewport.value)
}
function setExternalScroll(container: HTMLElement, top: number, intent: ScrollIntent): void {
  if (viewport.value === null) return
  const current = externalScrollTop(container, viewport.value)
  const settled = intent === 'reveal' ? current : clampScroll(current)
  if (Math.abs(settled - top) < DIFF_VIEWPORT.externalScrollTolerancePx) return
  container.scrollTop += top - current
}
function setScroll(top: number, intent: ScrollIntent = 'preserve'): void {
  scrollTop.value = clampScroll(top)
  const nextTop = scrollTop.value
  if (props.scrollContainer !== null) { setExternalScroll(props.scrollContainer, nextTop, intent); return }
  if (viewport.value !== null) viewport.value.scrollTop = nextTop
  void nextTick(() => {
    if (scrollTop.value === nextTop && viewport.value !== null) viewport.value.scrollTop = nextTop
  })
}
function withAnchor(update: () => void): void {
  syncExternalScroll()
  const index = sizes.value.indexAt(scrollTop.value)
  const remainder = scrollTop.value - sizes.value.offset(index)
  update()
  setScroll(sizes.value.offset(index) + remainder)
}
function resetMeasurements(): void {
  withAnchor(() => { sizes.value = new DiffRowHeights(rowCount.value, DIFF_VIEWPORT.rowHeight) })
  void nextTick(measureRows)
}
function measureElements(elements: readonly Element[]): void {
  syncExternalScroll()
  const anchorIndex = sizes.value.indexAt(scrollTop.value)
  const anchorRemainder = scrollTop.value - sizes.value.offset(anchorIndex)
  let changed = false
  for (const element of elements) {
    if (!observed.has(element) || !viewport.value?.contains(element)) continue
    const index = Number(element.getAttribute('data-row-index'))
    const units = (element.hasAttribute('data-diff-hunk') || element.hasAttribute('data-context-gap')) ? DIFF_VIEWPORT.headerRows : 1
    changed = sizes.value.measure(index, (element as HTMLElement).offsetHeight, units) || changed
  }
  if (!changed) return
  setScroll(sizes.value.offset(anchorIndex) + anchorRemainder)
  measurementRevision.value += 1
  if (expandedRevealPending) {
    expandedRevealPending = false
    void nextTick(revealExpandedLine)
  }
}
function cancelMeasurements(): void {
  if (measurementFrame !== null) cancelAnimationFrame(measurementFrame)
  measurementFrame = null
  viewportMeasurementPending = false
}
function scheduleMeasurements(element: HTMLElement, includeViewport = false): void {
  if (disposed || viewport.value !== element) return
  viewportMeasurementPending = viewportMeasurementPending || includeViewport
  if (measurementFrame !== null) return
  measurementFrame = requestAnimationFrame(() => {
    measurementFrame = null
    const measureViewport = viewportMeasurementPending
    viewportMeasurementPending = false
    if (disposed || viewport.value !== element) return
    if (measureViewport) {
      if (props.scrollContainer === null && element.clientHeight > 0) height.value = element.clientHeight
      syncExternalScroll()
      if (viewportWidth !== element.clientWidth) {
        viewportWidth = element.clientWidth
        resetMeasurements()
      }
    }
    measureRows()
  })
}
function measureRows(): void {
  if (viewport.value === null) return
  const elements = [...viewport.value.querySelectorAll('[data-row-index]')]
  const current = new Set(elements)
  for (const element of observed) {
    if (!current.has(element)) { rowObserver?.unobserve(element); observed.delete(element) }
  }
  for (const element of elements) {
    if (!observed.has(element)) { observed.add(element); rowObserver?.observe(element) }
  }
  measureElements(elements)
}
watch(spans, resetMeasurements)
watch([() => props.contextKey, () => props.mode], () => {
  if (props.scrollContainer === null) setScroll(0)
  if (viewport.value !== null) viewport.value.scrollLeft = 0
})
watch([contentHeight, preparing, height], () => {
  syncExternalScroll()
  if (!preparing.value) setScroll(scrollTop.value)
}, { flush: 'post' })
watch(viewport, (element) => {
  cancelMeasurements()
  observer?.disconnect()
  rowObserver?.disconnect()
  observed.clear()
  observer = null
  rowObserver = null
  if (element === null) return
  if (props.scrollContainer === null && element.clientHeight > 0) height.value = element.clientHeight
  syncExternalScroll()
  viewportWidth = element.clientWidth
  if (typeof ResizeObserver === 'function') {
    rowObserver = new ResizeObserver(() => scheduleMeasurements(element))
    observer = new ResizeObserver(() => scheduleMeasurements(element, true))
    observer.observe(element)
    if (props.scrollContainer !== null) observer.observe(props.scrollContainer)
  }
  measureRows()
  void nextTick(revealAnchor)
}, { flush: 'post' })
watch(rows, measureRows, { flush: 'post' })
watch(() => props.scrollContainer, (container, previous) => {
  previous?.removeEventListener('scroll', syncExternalScroll)
  if (previous !== null && previous !== undefined) observer?.unobserve(previous)
  container?.addEventListener('scroll', syncExternalScroll, { passive: true })
  if (container !== null) observer?.observe(container)
  syncExternalScroll()
}, { immediate: true, flush: 'post' })
onBeforeUnmount(() => { disposed = true; for (const id of gapTasks.values()) backgroundTasks.abandon(id); gapTasks.clear(); cancelMeasurements(); observer?.disconnect(); rowObserver?.disconnect(); observed.clear(); props.scrollContainer?.removeEventListener('scroll', syncExternalScroll) })
function onScroll(event: Event): void { if (props.scrollContainer === null) scrollTop.value = (event.target as HTMLElement).scrollTop }
function matchesExpandedLine(line: DiffLine | null): boolean {
  const active = props.activeLine
  if (active === null || line === null) return false
  return resolveDiffSide(active) === resolveDiffSide(line)
    && resolveLineNumber(active) === resolveLineNumber(line)
}
function revealExpandedLine(): void {
  const element = viewport.value?.querySelector('[data-expanded-line]') as HTMLElement | null
  if (element === null || viewport.value === null) return
  syncExternalScroll()
  const visibleTop = visibleScrollTop()
  const viewportBottom = visibleTop + height.value
  const elementBottom = element.offsetTop + element.offsetHeight
  if (element.offsetTop < visibleTop || elementBottom > viewportBottom) {
    setScroll(elementBottom - height.value + DIFF_VIEWPORT.rowHeight, 'reveal')
  }
}
function matchesAnchor(line: DiffLine | null): boolean {
  const anchor = props.selectedAnchor
  const number = line === null ? null : resolveLineNumber(line)
  return anchor !== null && line !== null && number !== null && resolveDiffSide(line) === anchor.side
    && number >= anchor.lineStart && number <= anchor.lineEnd
}
function revealAnchor(): void {
  const anchor = props.selectedAnchor
  if (anchor === null) return
  const index = findDiffAnchorIndex(spans.value, anchor)
  if (index !== null) setScroll(sizes.value.offset(index) - DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight, 'reveal')
}
watch([spans, () => props.selectedAnchor], () => { void nextTick(revealAnchor) }, { flush: 'post', immediate: true })
watch(() => props.activeLine, (line) => {
  expandedRevealPending = line !== null
  if (line !== null) void nextTick(revealExpandedLine)
}, { flush: 'post' })
</script>

<template>
  <div ref="viewport" class="diff-viewport" :class="{ bounded, external: scrollContainer !== null }" role="region" :aria-label="DIFF_VIEWPORT_COPY.region" :aria-busy="preparing" tabindex="0"
    :style="{ '--diff-row-height': `${DIFF_VIEWPORT.rowHeight}px`, '--diff-header-height': `${DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight}px`, '--diff-initial-height': `${DIFF_VIEWPORT.initialHeight}px`, ...(bounded ? { height: `${Math.min(DIFF_VIEWPORT.initialHeight, preparing ? DIFF_VIEWPORT.initialHeight : contentHeight)}px` } : {}) }"
    @scroll="onScroll">
    <div v-if="!preparing && pinnedHeader !== null" class="diff-sticky" aria-hidden="true" data-diff-sticky :style="{ top: `${pinnedHeader.top}px` }">{{ pinnedHeader.text }}</div>
    <div class="diff-content" :style="{ height: `${contentHeight}px` }">
      <template v-for="row in rows" :key="row.index">
        <div v-if="row.kind === 'header'" class="hunk-header" :style="{ top: rowTop(row.index) }" :data-row-index="row.index" data-diff-hunk>
          <h3>{{ row.hunk.header }}</h3>
          <span v-if="selectable && lineSelection.count(row.hunk) > 0" class="selected-summary">{{ LINE_SELECTION_COPY.selected(lineSelection.count(row.hunk)) }} <GcButton size="text" variant="ghost" type="button" class="underline" :disabled="selectionDisabled || preparing" @click="lineSelection.clear(row.hunk)">{{ LINE_SELECTION_COPY.clear }}</GcButton></span>
          <slot v-if="!preparing" name="actions" :hunk="row.hunk" :selection="lineSelection.selection(row.hunk)" :selected-count="lineSelection.count(row.hunk)" />
        </div>
        <div v-else-if="row.kind === 'gap' && row.gap" class="context-gap" :style="{ top: rowTop(row.index) }" :data-row-index="row.index" :data-context-gap="row.gap.id">
          <GcTooltip v-if="row.gap.allowUp && row.gap.count > 0" v-slot="{ describedBy }" :text="DIFF_CONTEXT_COPY.above">
            <GcButton size="context" variant="muted" type="button" data-context-up :aria-label="contextControlLabel(DIFF_CONTEXT_COPY.above, filePath, row.gap)" :aria-describedby="describedBy" :disabled="preparing || row.gap.loading" @click="emit('expandContext', row.gap.id, 'up')"><GcIcon name="chevronUp" aria-hidden="true" /></GcButton>
          </GcTooltip>
          <GcTooltip v-if="row.gap.allowDown && row.gap.count > 0" v-slot="{ describedBy }" :text="DIFF_CONTEXT_COPY.below">
            <GcButton size="context" variant="muted" type="button" data-context-down :aria-label="contextControlLabel(DIFF_CONTEXT_COPY.below, filePath, row.gap)" :aria-describedby="describedBy" :disabled="preparing || row.gap.loading" @click="emit('expandContext', row.gap.id, 'down')"><GcIcon name="chevronDown" aria-hidden="true" /></GcButton>
          </GcTooltip>
          <span v-if="!row.gap.loading">{{ row.gap.count > 0 ? `${row.gap.count} ${DIFF_CONTEXT_COPY.unchanged}` : DIFF_CONTEXT_COPY.allShown }}</span>
          <GcButton size="context" variant="muted" v-if="row.gap.head.length + row.gap.tail.length > 0" type="button" data-context-less :aria-label="contextControlLabel(DIFF_CONTEXT_COPY.less, filePath, row.gap)" :disabled="preparing || row.gap.loading" @click="emit('lessContext', row.gap.id)">{{ DIFF_CONTEXT_COPY.less }}</GcButton>
        </div>
        <div v-else-if="row.kind === 'unified' && row.line" class="diff-line" :class="{ 'selected-line': lineSelection.selected(row.hunk, row.oldIndex), 'review-anchor-line': matchesAnchor(row.line), 'active-line': matchesExpandedLine(row.line) }" :style="{ top: rowTop(row.index) }" :data-row-index="row.index" :data-expanded-line="matchesExpandedLine(row.line) ? '' : undefined">
          <div class="diff-line-row">
            <GcDiffLineSelector v-if="selectable && row.hunk.selection !== null" :line="row.line" :index="row.oldIndex" :selected="lineSelection.selected(row.hunk, row.oldIndex)" :disabled="preparing || selectionDisabled" @toggle="lineSelection.toggle(row.hunk, $event)" />
            <GcDiffLine :line="row.line" :decorations="decorations" :language="syntaxLanguage" :changed="wordEmphasis.get(row.line)" @dependency-interaction="emit('dependencyInteraction', $event)" class="line-content">
              <template #gutter><slot name="line-affordance" :line="row.line" :side="resolveDiffSide(row.line)" /></template>
            </GcDiffLine>
          </div>
          <slot name="line-actions" :hunk="row.hunk" :line="row.line" :old-index="row.oldIndex" />
        </div>
        <div v-else class="split-row" :style="{ top: rowTop(row.index) }" :data-row-index="row.index" :data-expanded-line="matchesExpandedLine(row.old) || matchesExpandedLine(row.next) ? '' : undefined" data-split-row>
          <div
            v-for="side in [
              { line: row.old, index: row.oldIndex, number: row.old?.oldLineno, label: DIFF_COPY.oldLine, side: 'old' as const },
              { line: row.next, index: row.nextIndex, number: row.next?.newLineno, label: DIFF_COPY.newLine, side: 'new' as const },
            ]"
            :key="side.label"
            :data-origin="side.line?.origin"
            :class="[side.line ? DIFF_ORIGINS[side.line.origin].classes : undefined, { 'selected-line': lineSelection.selected(row.hunk, side.index), 'review-anchor-line': matchesAnchor(side.line), 'active-line': matchesExpandedLine(side.line) }]"
          >
            <GcDiffLineSelector v-if="selectable && row.hunk.selection !== null" :line="side.line" :index="side.index" :selected="lineSelection.selected(row.hunk, side.index)" :disabled="preparing || selectionDisabled" @toggle="lineSelection.toggle(row.hunk, $event)" />
            <span class="line-number" :aria-label="side.label">{{ side.number }}</span>
            <span class="origin-marker" :aria-label="side.line ? DIFF_COPY.origins[side.line.origin] : undefined">{{ side.line ? DIFF_ORIGINS[side.line.origin].marker : '' }}</span>
            <slot v-if="side.line" name="line-affordance" :line="side.line" :side="side.side" />
            <GcDependencySegments :line="side.line" :decorations="decorations" :language="syntaxLanguage" :changed="side.line === null ? null : wordEmphasis.get(side.line)" @dependency-interaction="emit('dependencyInteraction', $event)" />
          </div>
          <div
            v-if="row.old && row.old !== row.next"
            class="split-row-actions split-row-actions--old"
          >
            <slot name="line-actions" :hunk="row.hunk" :line="row.old" :old-index="row.oldIndex" />
          </div>
          <div
            v-if="row.next"
            class="split-row-actions split-row-actions--new"
          >
            <slot name="line-actions" :hunk="row.hunk" :line="row.next" :old-index="row.nextIndex" />
          </div>
        </div>
      </template>
    </div>
  </div>
</template>

<style scoped>
.diff-viewport { min-width: 0; min-height: 0; height: 100%; overflow: auto; position: relative; overflow-anchor: none; }
.diff-sticky { position: absolute; left: 0; width: 100%; z-index: 2; pointer-events: none; height: var(--diff-header-height); padding: 0 var(--gc-size-12); background-color: var(--gc-panel); background-image: linear-gradient(var(--gc-diff-hunk-bg), var(--gc-diff-hunk-bg)); color: var(--gc-diff-hunk); font: var(--gc-size-12)/var(--diff-header-height) var(--gc-font-mono); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.bounded { max-height: var(--diff-initial-height); }
.external { height: auto; flex: none; overflow-x: auto; overflow-y: hidden; }
.diff-content { position: relative; width: 100%; min-width: 0; }
.hunk-header, .context-gap, .diff-line, .split-row { position: absolute; left: 0; width: 100%; min-width: 0; }
.hunk-header, .context-gap { min-height: var(--diff-header-height); display: flex; align-items: center; gap: var(--gc-size-12); background: var(--gc-diff-hunk-bg); color: var(--gc-diff-hunk); padding: 0 var(--gc-size-12); }
.context-gap { flex-wrap: wrap; }
.context-gap span { min-width: 0; overflow-wrap: anywhere; }
.context-gap .context-error { color: var(--gc-red); flex-basis: 100%; }
h3 { white-space: pre-wrap; overflow-wrap: anywhere; min-width: 0; flex: 1; font: var(--gc-size-12) var(--gc-font-mono); }
.diff-line { display: flex; flex-direction: column; min-height: var(--diff-row-height); }
.diff-line-row { display: flex; line-height: var(--diff-row-height); }
.line-content { flex: 1; min-width: 0; }
.diff-line :deep(.line-comment-affordance), .split-row :deep(.line-comment-affordance) { width: var(--gc-size-24); height: var(--gc-size-24); flex: none; align-self: center; border-radius: var(--gc-size-4); color: var(--gc-tx3); font: inherit; line-height: 1; opacity: 0; pointer-events: none; }
.diff-line.active-line :deep(.line-comment-affordance), .split-row>div.active-line :deep(.line-comment-affordance) { opacity: var(--gc-dimmed); pointer-events: auto; }
.diff-line:hover :deep(.line-comment-affordance), .diff-line :deep(.line-comment-affordance:focus-visible), .split-row>div:hover :deep(.line-comment-affordance), .split-row :deep(.line-comment-affordance:focus-visible) { opacity: 1; pointer-events: auto; background: var(--gc-elev2); color: var(--gc-tx2); }
.diff-line :deep(.line-comment-affordance:focus-visible), .split-row :deep(.line-comment-affordance:focus-visible) { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: calc(var(--gc-size-1) * -1); }
.selected-line { box-shadow: inset var(--gc-size-2) 0 var(--gc-ac); }
.selected-summary { font-size: var(--gc-size-11); flex: none; }
.split-row { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); min-height: var(--diff-row-height); font: var(--gc-size-12)/var(--diff-row-height) var(--gc-font-mono); }
.split-row-actions { min-width: 0; grid-row: 2; }
.split-row-actions--old { grid-column: 1; }
.split-row-actions--new { grid-column: 2; }
.split-row>div { display: flex; min-width: 0; }
.split-row>div:first-child { border-right: var(--gc-size-1) solid var(--gc-bd); }
.split-row>div[data-origin='addition'] { box-shadow: inset var(--gc-size-2) 0 0 var(--gc-diff-addition); }
.split-row>div[data-origin='deletion'] { box-shadow: inset var(--gc-size-2) 0 0 var(--gc-diff-deletion); }
.line-number { width: var(--gc-review-gutter-width, var(--gc-size-56)); flex: none; padding-right: var(--gc-size-6); text-align: right; color: var(--gc-tx3); user-select: none; font-variant-numeric: tabular-nums; }
.origin-marker { width: var(--gc-size-20); flex: none; text-align: center; white-space: pre; user-select: none; }
.split-row code { white-space: pre-wrap; overflow-wrap: anywhere; min-width: 0; flex: 1; padding-right: var(--gc-size-12); }
.split-row>div.selected-line { box-shadow: inset var(--gc-size-2) 0 var(--gc-ac); }
.review-anchor-line { background: var(--gc-acbg); }
</style>
