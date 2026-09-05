<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, toRef, watch } from 'vue'

import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import { useDiffViewport, visibleDiffRows } from '@/composables/useDiffViewport'
import { DIFF_VIEWPORT, DIFF_VIEWPORT_COPY } from '@/constants/diffViewport'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import type { DiffHunk } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{ hunks: readonly DiffHunk[]; mode?: DiffMode; bounded?: boolean; contextKey?: string }>(), { mode: 'unified', bounded: false, contextKey: '' })
defineSlots<{ actions(props: { hunk: DiffHunk }): unknown }>()
const { spans, preparing, rowCount } = useDiffViewport(toRef(props, 'hunks'), toRef(props, 'mode'), toRef(props, 'contextKey'))
const viewport = ref<HTMLElement | null>(null)
const scrollTop = ref(0)
const splitColumnWidth = ref(0)
const height = ref<number>(DIFF_VIEWPORT.initialHeight)
let observer: ResizeObserver | null = null
const rows = computed(() => visibleDiffRows(spans.value,
  Math.max(0, Math.floor(scrollTop.value / DIFF_VIEWPORT.rowHeight) - DIFF_VIEWPORT.overscanRows),
  Math.ceil((scrollTop.value + height.value) / DIFF_VIEWPORT.rowHeight) + DIFF_VIEWPORT.overscanRows,
))
const contentHeight = computed(() => rowCount.value * DIFF_VIEWPORT.rowHeight)
watch([() => props.contextKey, () => props.mode], () => {
  scrollTop.value = 0
  splitColumnWidth.value = 0
  if (viewport.value !== null) { viewport.value.scrollTop = 0; viewport.value.scrollLeft = 0 }
})
watch([rowCount, preparing, height], () => {
  if (preparing.value) return
  scrollTop.value = Math.min(scrollTop.value, Math.max(0, contentHeight.value - height.value))
  if (viewport.value !== null) viewport.value.scrollTop = scrollTop.value
}, { flush: 'post' })
watch(viewport, (element) => {
  observer?.disconnect()
  observer = null
  if (element === null) return
  if (element.clientHeight > 0) height.value = element.clientHeight
  if (typeof ResizeObserver !== 'function') return
  observer = new ResizeObserver(() => { height.value = element.clientHeight })
  observer.observe(element)
})
function measureSplitColumns(): void {
  if (props.mode !== 'split' || viewport.value === null) return
  let width = splitColumnWidth.value
  for (const code of viewport.value.querySelectorAll<HTMLElement>('.split-row code')) {
    width = Math.max(width, code.scrollWidth + DIFF_VIEWPORT.splitGutterWidth)
  }
  splitColumnWidth.value = width
}
watch(rows, measureSplitColumns, { flush: 'post' })
onMounted(measureSplitColumns)
onBeforeUnmount(() => observer?.disconnect())
function onScroll(event: Event): void { scrollTop.value = (event.target as HTMLElement).scrollTop }
</script>

<template>
  <div ref="viewport" class="diff-viewport" :class="{ bounded }" role="region" :aria-label="DIFF_VIEWPORT_COPY.region" :aria-busy="preparing" tabindex="0"
    :style="{ '--diff-row-height': `${DIFF_VIEWPORT.rowHeight}px`, '--diff-header-height': `${DIFF_VIEWPORT.headerRows * DIFF_VIEWPORT.rowHeight}px`, '--diff-initial-height': `${DIFF_VIEWPORT.initialHeight}px`, '--diff-split-width': `${DIFF_VIEWPORT.splitMinimumWidth}px`, ...(bounded ? { height: `${Math.min(DIFF_VIEWPORT.initialHeight, preparing ? DIFF_VIEWPORT.initialHeight : contentHeight)}px` } : {}) }"
    @scroll="onScroll">
    <p v-if="preparing" role="status" class="diff-preparing p-gc-12 text-tx3" :style="{ top: `${scrollTop}px` }">{{ DIFF_VIEWPORT_COPY.preparing }}</p>
    <div class="diff-content" :class="{ split: mode === 'split' }" :style="{ height: `${contentHeight}px`, ...(mode === 'split' ? { minWidth: `${Math.max(DIFF_VIEWPORT.splitMinimumWidth, splitColumnWidth * 2)}px` } : {}) }">
      <template v-for="row in rows" :key="row.index">
        <div v-if="row.kind === 'header'" class="hunk-header" :style="{ top: `${row.index * DIFF_VIEWPORT.rowHeight}px` }" data-diff-hunk>
          <h3>{{ row.hunk.header }}</h3><slot v-if="!preparing" name="actions" :hunk="row.hunk" />
        </div>
        <GcDiffLine v-else-if="row.kind === 'unified' && row.line" :line="row.line" class="diff-line" :style="{ top: `${row.index * DIFF_VIEWPORT.rowHeight}px` }" />
        <div v-else class="split-row" :style="{ top: `${row.index * DIFF_VIEWPORT.rowHeight}px` }" data-split-row>
          <div :class="row.old?.origin"><span>{{ row.old?.oldLineno }}</span><code>{{ row.old?.content }}</code></div>
          <div :class="row.next?.origin"><span>{{ row.next?.newLineno }}</span><code>{{ row.next?.content }}</code></div>
        </div>
      </template>
    </div>
  </div>
</template>

<style scoped>
.diff-viewport { min-width: 0; min-height: 0; height: 100%; overflow: auto; position: relative; overflow-anchor: none; }
.diff-preparing { position: absolute; left: 0; z-index: 2; background: #0e1117; }
.bounded { max-height: var(--diff-initial-height); }
.diff-content { position: relative; min-width: 100%; width: max-content; }
.hunk-header, .diff-line, .split-row { position: absolute; left: 0; min-width: 100%; }
.hunk-header { height: var(--diff-header-height); display: flex; align-items: center; gap: 12px; background: #252337; color: #c3b5ff; padding: 0 12px; }
h3 { white-space: pre; font: 12px monospace; }
.diff-line { height: var(--diff-row-height); line-height: var(--diff-row-height); }
.split { min-width: max(100%, var(--diff-split-width)); width: 100%; }
.split-row { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); height: var(--diff-row-height); font: 12px/var(--diff-row-height) monospace; }
.split-row>div { display: flex; min-width: 0; border-right: 1px solid #2a2f3a; }
.split-row span { width: 48px; flex: none; padding-right: 10px; text-align: right; color: #8c96a8; user-select: none; }
.split-row code { white-space: pre; flex: none; }
.addition { background: #18382b; color: #b1e4c5; }
.deletion { background: #3c252c; color: #e6b1bb; }
</style>
