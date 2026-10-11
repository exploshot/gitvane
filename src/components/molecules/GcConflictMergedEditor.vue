<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import type { ConflictEditorState, ConflictHunkText } from '@/composables/useConflicts'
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
  initialText: string
  initialRanges: Region[]
}
interface PendingEdit { start: number; end: number; text: string }

const props = defineProps<{
  text: string
  active: boolean
  choice: ConflictChoiceKind | null
  ours: string | null
  theirs: string | null
  editor: ConflictEditorState
  hunks: ConflictHunkText[]
  hunkIndex: number
  path: string
}>()
const emit = defineEmits<{ choose: []; update: [text: string] }>()
const textarea = ref<HTMLTextAreaElement | null>(null)
const mirror = ref<HTMLElement | null>(null)
const tracked = ref<TrackedResult | null>(null)
const pendingEdit = ref<PendingEdit | null>(null)
const lines = computed(() => props.text.split(LINE_BREAK))

function lineOffsets(text: string): number[] {
  const offsets = [EMPTY_COUNT]
  for (let index = EMPTY_COUNT; index < text.length; index++) {
    if (text[index] === LINE_BREAK) offsets.push(index + FIRST_LINE_NUMBER)
  }
  return offsets
}

function initialize(): void {
  pendingEdit.value = null
  if (props.editor.kind === 'unavailable') {
    tracked.value = null
    return
  }
  tracked.value = {
    path: props.path, text: props.editor.text, regions: props.editor.ranges.map((range) => ({ ...range })),
    manual: [], side: 'ours', initialText: props.editor.text,
    initialRanges: props.editor.ranges.map((range) => ({ ...range })),
  }
  applyProgrammatic(props.text, props.choice)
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

function applyReplacement(nextText: string, start: number, end: number, insertedLength: number): void {
  const previous = tracked.value
  if (previous === null || previous.text === nextText) return
  const newEnd = start + insertedLength
  const delta = insertedLength - (end - start)
  const resolved: Region[] = []
  const regions = previous.regions.map((region) => {
    if (region === null) return null
    const mapped = shifted(region, start, end, delta)
    if (mapped === null) {
      resolved.push({ start: Math.min(region.start, start), end: Math.max(region.end + delta, newEnd) })
    }
    return mapped
  })
  const manual = previous.manual.flatMap((region) => {
    const mapped = shifted(region, start, end, delta)
    return mapped === null ? [] : [mapped]
  })
  manual.push(...resolved, { start, end: newEnd })
  tracked.value = { ...previous, text: nextText, regions, manual }
}

function applyProgrammatic(nextText: string, choice: ConflictChoiceKind | null): void {
  const previous = tracked.value
  if (previous === null || previous.text === nextText) return
  if (props.editor.kind === 'ready' && nextText === props.editor.text) {
    tracked.value = {
      ...previous, text: nextText, regions: props.editor.ranges.map((range) => ({ ...range })),
      manual: [], side: 'ours',
    }
    return
  }
  if (props.editor.kind === 'ready' && (choice === 'ours' || choice === 'theirs')) {
    let text = props.editor.text
    const regions: Region[] = []
    let delta = EMPTY_COUNT
    for (let index = EMPTY_COUNT; index < props.editor.ranges.length; index++) {
      const range = props.editor.ranges[index]
      const replacement = props.hunks[index]?.[choice]
      if (range === undefined || replacement === null || replacement === undefined) break
      regions.push({ start: range.start + delta, end: range.start + delta + replacement.length })
      delta += replacement.length - (range.end - range.start)
    }
    for (let index = props.editor.ranges.length - FIRST_LINE_NUMBER; index >= EMPTY_COUNT; index--) {
      const range = props.editor.ranges[index]
      const replacement = props.hunks[index]?.[choice]
      if (range === undefined || replacement === null || replacement === undefined) break
      text = text.slice(EMPTY_COUNT, range.start) + replacement + text.slice(range.end)
    }
    if (regions.length === props.editor.ranges.length && text === nextText) {
      tracked.value = { ...previous, text: nextText, regions, manual: [], side: choice }
      return
    }
    tracked.value = {
      ...previous, text: nextText, regions: [{ start: EMPTY_COUNT, end: nextText.length }],
      manual: [], side: choice,
    }
    return
  }
  tracked.value = {
    ...previous, text: nextText, regions: previous.regions.map(() => null),
    manual: [{ start: EMPTY_COUNT, end: nextText.length }],
  }
}

watch(() => [props.path, props.choice, props.text, props.hunks, props.editor] as const,
  ([path, choice, text, hunks, editor]) => {
    const previous = tracked.value
    if (previous === null || previous.path !== path || editor.kind !== 'ready'
      || previous.initialText !== editor.text || previous.initialRanges.length !== editor.ranges.length
      || previous.initialRanges.some((range, index) => range.start !== editor.ranges[index]?.start
        || range.end !== editor.ranges[index]?.end)
      || hunks.length !== editor.ranges.length) initialize()
    else if (pendingEdit.value === null) applyProgrammatic(text, choice)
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
  return 'common'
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
  const edit = pendingEdit.value
  pendingEdit.value = null
  const nextText = event.target.value
  const previous = tracked.value
  if (edit !== null && previous !== null && edit.text === previous.text) {
    const insertedLength = nextText.length - (previous.text.length - (edit.end - edit.start))
    if (insertedLength >= EMPTY_COUNT
      && nextText.slice(EMPTY_COUNT, edit.start) === previous.text.slice(EMPTY_COUNT, edit.start)
      && nextText.slice(edit.start + insertedLength) === previous.text.slice(edit.end)) {
      applyReplacement(nextText, edit.start, edit.end, insertedLength)
    } else applyProgrammatic(nextText, 'merged')
  } else applyProgrammatic(nextText, 'merged')
  emit('update', event.target.value)
}

function recordSelection(event: Event): void {
  if (!(event.target instanceof HTMLTextAreaElement)) return
  pendingEdit.value = {
    start: event.target.selectionStart, end: event.target.selectionEnd,
    text: tracked.value?.text ?? event.target.value,
  }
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
        @beforeinput="recordSelection"
        @input="relayInput"
        @scroll="syncScroll"
      />
    </div>
  </section>
</template>
