<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import type { ConflictHunkText } from '@/composables/useConflicts'
import {
  CONFLICT_COPY, CONFLICT_LAYOUT, CONFLICT_RESULT_TONES, EMPTY_COUNT, FIRST_LINE_NUMBER, LINE_BREAK,
} from '@/constants/conflict'
import type { ConflictChoiceKind } from '@/constants/conflict'

type Provenance = keyof typeof CONFLICT_RESULT_TONES
interface Region { start: number; end: number }
interface TrackedResult {
  path: string
  text: string
  regions: (Region | null)[]
  manual: Region[]
  side: 'ours' | 'theirs'
  source: string
  hunks: ConflictHunkText[]
}

const props = defineProps<{
  text: string
  active: boolean
  choice: ConflictChoiceKind | null
  ours: string | null
  theirs: string | null
  hunks: ConflictHunkText[]
  hunkIndex: number
  path: string
}>()
const emit = defineEmits<{ choose: []; update: [text: string] }>()
const textarea = ref<HTMLTextAreaElement | null>(null)
const mirror = ref<HTMLElement | null>(null)
const tracked = ref<TrackedResult | null>(null)
const lines = computed(() => props.text.split(LINE_BREAK))

function lineOffsets(text: string): number[] {
  const offsets = [EMPTY_COUNT]
  for (let index = EMPTY_COUNT; index < text.length; index++) {
    if (text[index] === LINE_BREAK) offsets.push(index + FIRST_LINE_NUMBER)
  }
  return offsets
}

function lineOffset(offsets: readonly number[], line: number, length: number): number {
  if (line === offsets.length) return length
  const offset = offsets[line]
  if (offset === undefined) throw new Error(CONFLICT_COPY.invalid)
  return offset
}

function initialize(): void {
  const side = props.choice === 'theirs' || props.ours === null ? 'theirs' : 'ours'
  const source = props[side] ?? props.text
  const offsets = lineOffsets(source)
  const regions = props.hunks.map((hunk): Region => {
    const startLine = side === 'ours' ? hunk.oursStart : hunk.theirsStart
    const endLine = side === 'ours' ? hunk.oursEnd : hunk.theirsEnd
    const start = lineOffset(offsets, startLine, source.length)
    const end = lineOffset(offsets, endLine, source.length)
    if (source.slice(start, end) !== hunk[side]) throw new Error(CONFLICT_COPY.invalid)
    return { start, end }
  })
  tracked.value = { path: props.path, text: source, regions, manual: [], side, source, hunks: props.hunks }
  applyEdit(props.text)
}

function intersects(region: Region, start: number, end: number): boolean {
  if (region.start === region.end) return region.start >= start && region.start <= end
  if (start === end) return region.start < start && start < region.end
  return region.start < end && start < region.end
}

function shifted(region: Region, start: number, end: number, delta: number): Region | null {
  if (intersects(region, start, end)) return null
  if (region.start >= end) return { start: region.start + delta, end: region.end + delta }
  return region
}

function applyEdit(nextText: string): void {
  const previous = tracked.value
  if (previous === null || previous.text === nextText) return
  let prefix = EMPTY_COUNT
  while (prefix < previous.text.length && prefix < nextText.length
    && previous.text[prefix] === nextText[prefix]) prefix++
  let suffix = EMPTY_COUNT
  while (suffix < previous.text.length - prefix && suffix < nextText.length - prefix
    && previous.text[previous.text.length - suffix - FIRST_LINE_NUMBER]
      === nextText[nextText.length - suffix - FIRST_LINE_NUMBER]) suffix++
  const oldEnd = previous.text.length - suffix
  const newEnd = nextText.length - suffix
  const delta = newEnd - oldEnd
  const resolved: Region[] = []
  const regions = previous.regions.map((region) => {
    if (region === null) return null
    const mapped = shifted(region, prefix, oldEnd, delta)
    if (mapped === null) {
      resolved.push({ start: Math.min(region.start, prefix), end: Math.max(region.end + delta, newEnd) })
    }
    return mapped
  })
  const manual = previous.manual.flatMap((region) => {
    const mapped = shifted(region, prefix, oldEnd, delta)
    return mapped === null ? [] : [mapped]
  })
  manual.push(...resolved, { start: prefix, end: newEnd })
  tracked.value = { ...previous, text: nextText, regions, manual }
}

watch(() => [props.path, props.choice, props.ours, props.theirs, props.text, props.hunks] as const,
  ([path, choice]) => {
    if (tracked.value === null || tracked.value.path !== path || tracked.value.hunks !== props.hunks
      || tracked.value.source !== (props[tracked.value.side] ?? props.text)
      || choice === 'ours' || choice === 'theirs'
      || tracked.value.side === 'theirs' && props.ours !== null && choice === null) initialize()
    else applyEdit(props.text)
  }, { immediate: true })

const activeRegion = computed(() => tracked.value?.regions[props.hunkIndex] ?? null)
const offsets = computed(() => lineOffsets(props.text))
const activeLine = computed(() => {
  const region = activeRegion.value
  if (region === null || region.start === region.end) return null
  let start = EMPTY_COUNT
  let end = offsets.value.length
  while (start < end) {
    const middle = Math.floor((start + end) / 2)
    if (offsets.value[middle]! <= region.start) start = middle + FIRST_LINE_NUMBER
    else end = middle
  }
  return start - FIRST_LINE_NUMBER
})
const mirrorRows = computed(() => {
  const rows: { line: string; index: number; hunkIndex: number | null }[] = []
  for (let index = EMPTY_COUNT; index <= lines.value.length; index++) {
    const boundary = offsets.value[index] ?? (index === lines.value.length
      && offsets.value[offsets.value.length - FIRST_LINE_NUMBER]! < props.text.length ? props.text.length : null)
    tracked.value?.regions.forEach((region, hunkIndex) => {
      if (region !== null && region.start === region.end && region.start === boundary) {
        rows.push({ line: '', index, hunkIndex })
      }
    })
    if (index < lines.value.length) rows.push({ line: lines.value[index]!, index, hunkIndex: null })
  }
  return rows
})

function provenance(index: number): Provenance {
  const result = tracked.value
  if (result === null) return 'manual'
  const start = offsets.value[index] ?? result.text.length
  const end = offsets.value[index + FIRST_LINE_NUMBER] ?? result.text.length
  if (result.manual.some((region) => region.start === region.end
    ? region.start >= start && (region.start < end || index === lines.value.length - FIRST_LINE_NUMBER && region.start === end)
    : region.start < end && start < region.end)) return 'manual'
  if (result.regions.some((region) => region !== null && region.start !== region.end
    && intersects(region, start, end))) {
    if (props.choice === null) return 'unresolved'
    return props.choice === 'merged' ? result.side : props.choice
  }
  return 'ancestor'
}

function rowProvenance(hunkIndex: number | null, index: number): Provenance {
  if (hunkIndex === null) return provenance(index)
  if (props.choice === null) return 'unresolved'
  return props.choice === 'merged' ? 'manual' : props.choice
}

function isActiveRow(hunkIndex: number | null, index: number): boolean {
  if (hunkIndex !== null) return hunkIndex === props.hunkIndex
  return activeLine.value === index
}

function relayInput(event: Event): void {
  if (!(event.target instanceof HTMLTextAreaElement)) return
  applyEdit(event.target.value)
  emit('update', event.target.value)
}

function syncScroll(): void {
  if (textarea.value === null || mirror.value === null) return
  mirror.value.scrollTop = textarea.value.scrollTop
  mirror.value.scrollLeft = textarea.value.scrollLeft
}

watch(() => [props.path, props.hunkIndex], async () => {
  await nextTick()
  const target = mirror.value?.querySelector<HTMLElement>('[data-active-hunk]')
  if (target === undefined || target === null || textarea.value === null) return
  textarea.value.scrollTop = target.offsetTop
  syncScroll()
}, { immediate: true, flush: 'post' })
</script>
<template>
  <section :data-active="active" :class="CONFLICT_LAYOUT.resultPane" data-merged-editor class="flex min-w-0 flex-col overflow-hidden border-x border-bd">
    <header :class="CONFLICT_LAYOUT.paneHeader" class="flex shrink-0 items-center justify-between gap-gc-8 border-b border-bd bg-elev px-gc-10">
      <span class="truncate text-gc-11 font-semibold uppercase tracking-gc-section text-tx2">{{ CONFLICT_COPY.resultLabel }}</span>
      <span class="shrink-0 text-gc-11 text-tx3">{{ CONFLICT_COPY.editable }}</span>
      <GcButton :variant="active ? 'primary' : 'ghost'" data-choose="merged" @click="emit('choose')">{{ CONFLICT_COPY.choices.merged }}</GcButton>
    </header>
    <div class="relative min-h-0 min-w-0 flex-1 bg-bg font-mono text-gc-12 leading-gc-body">
      <div ref="mirror" aria-hidden="true" data-merged-mirror class="pointer-events-none absolute inset-0 overflow-hidden p-gc-12 text-tx">
        <div class="min-w-max">
          <div
            v-for="(row, rowIndex) in mirrorRows" :key="rowIndex" :data-provenance="rowProvenance(row.hunkIndex, row.index)"
            :data-active-hunk="isActiveRow(row.hunkIndex, row.index) ? '' : undefined"
            :data-insertion-marker="row.hunkIndex === null ? undefined : ''"
            :class="[CONFLICT_RESULT_TONES[rowProvenance(row.hunkIndex, row.index)].line,
              row.hunkIndex !== null && row.index < lines.length ? 'relative z-10 h-0' : undefined]"
            class="flex whitespace-pre"
          >
            <span :class="[CONFLICT_LAYOUT.gutter, CONFLICT_RESULT_TONES[rowProvenance(row.hunkIndex, row.index)].marker,
              row.hunkIndex === null ? undefined : CONFLICT_RESULT_TONES[rowProvenance(row.hunkIndex, row.index)].line]" :title="CONFLICT_COPY.provenance[rowProvenance(row.hunkIndex, row.index)]" class="shrink-0 select-none border-l-2 text-center">{{ CONFLICT_COPY.markers[rowProvenance(row.hunkIndex, row.index)] }}</span>
            <code class="whitespace-pre pr-gc-12 font-mono text-gc-12">{{ row.line }}</code>
          </div>
        </div>
      </div>
      <textarea
        ref="textarea"
        :value="text"
        :aria-label="CONFLICT_COPY.resultEditorLabel"
        spellcheck="false"
        wrap="off"
        data-merged-text
        class="absolute inset-0 h-full w-full resize-none overflow-auto bg-transparent p-gc-12 pl-gc-42 font-mono text-gc-12 leading-gc-body text-transparent caret-tx selection:text-tx focus-visible:outline focus-visible:outline-ac"
        @input="relayInput"
        @scroll="syncScroll"
      />
    </div>
  </section>
</template>
