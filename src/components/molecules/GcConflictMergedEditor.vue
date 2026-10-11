<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import type { ConflictHunkText } from '@/composables/useConflicts'
import {
  CONFLICT_COPY, CONFLICT_LAYOUT, CONFLICT_RESULT_TONES, EMPTY_COUNT, FIRST_LINE_NUMBER, LINE_BREAK,
} from '@/constants/conflict'
import type { ConflictChoiceKind } from '@/constants/conflict'
import { alignEqual, textLines } from '@/utils/conflictAlignment'

type Provenance = keyof typeof CONFLICT_RESULT_TONES

const props = defineProps<{
  text: string
  active: boolean
  choice: ConflictChoiceKind | null
  ancestor: string | null
  ours: string | null
  theirs: string | null
  hunks: ConflictHunkText[]
  hunkIndex: number
  path: string
}>()
const emit = defineEmits<{ choose: []; update: [text: string] }>()
const textarea = ref<HTMLTextAreaElement | null>(null)
const mirror = ref<HTMLElement | null>(null)

const lines = computed(() => props.text.split(LINE_BREAK))
interface Region { start: number; end: number }
interface TrackedResult {
  path: string
  text: string
  tags: Provenance[]
  regions: (Region | null)[]
}

const tracked = ref<TrackedResult | null>(null)
const pendingEdit = ref<{ text: string; start: number; end: number } | null>(null)

function hunkRegions(source: string, comparison: string | null, ancestor: string | null,
  hunks: readonly ConflictHunkText[], side: 'ours' | 'theirs'): (Region | null)[] {
  const sourceLines = textLines(source)
  const aligned = alignEqual(sourceLines, textLines(comparison ?? ''))
  const changed = new Set(sourceLines.map((_, index) => index))
  for (const pair of aligned) changed.delete(pair.left)
  const changedFromBase = new Set(ancestor === null ? [] : sourceLines.map((_, index) => index))
  if (ancestor !== null) {
    for (const pair of alignEqual(sourceLines, textLines(ancestor))) changedFromBase.delete(pair.left)
  }
  const anchors = [...new Set([...changed, ...changedFromBase])].sort((left, right) => left - right)
  let cursor = EMPTY_COUNT
  return hunks.map((hunk) => {
    const fragment = hunk[side]
    if (fragment === null || fragment.length === EMPTY_COUNT) return null
    const fragmentLines = textLines(fragment)
    if (fragmentLines.length === EMPTY_COUNT) return null
    const candidates = new Map<number, number>()
    for (const anchor of anchors) {
      if (anchor < cursor) continue
      for (let offset = EMPTY_COUNT; offset < fragmentLines.length; offset++) {
        const start = anchor - offset
        if (start < cursor || start + fragmentLines.length > sourceLines.length || candidates.has(start)) continue
        if (!fragmentLines.every((line, index) => sourceLines[start + index] === line)) continue
        const score = fragmentLines.reduce((sum, _, index) => sum
          + Number(changed.has(start + index)) + Number(changedFromBase.has(start + index)), EMPTY_COUNT)
        candidates.set(start, score)
      }
    }
    if (candidates.size === EMPTY_COUNT) return null
    const bestScore = Math.max(...candidates.values())
    const best = [...candidates].filter(([, score]) => score === bestScore)
    if (best.length !== FIRST_LINE_NUMBER) return null
    const start = best[EMPTY_COUNT]![EMPTY_COUNT]
    cursor = start + fragmentLines.length
    return { start, end: cursor }
  })
}

function initialize(): void {
  const side = props.choice === 'theirs' || props.ours === null ? 'theirs' : 'ours'
  const source = props[side] ?? props.text
  const comparison = props[side === 'ours' ? 'theirs' : 'ours']
  const regions = hunkRegions(source, comparison, props.ancestor, props.hunks, side)
  const sourceLines = textLines(source)
  const baseLines = props.ancestor === null ? [] : textLines(props.ancestor)
  const fromBase = new Set(alignEqual(sourceLines, baseLines).map(({ left }) => left))
  const tags: Provenance[] = source.split(LINE_BREAK).map((_, index) => {
    if (index >= sourceLines.length) return 'ancestor'
    if (fromBase.has(index)) return 'ancestor'
    if (props.choice === 'merged') return 'manual'
    if (props.choice === null && props.hunks.length === EMPTY_COUNT) return 'unresolved'
    return side
  })
  for (const region of regions) {
    if (region === null) continue
    for (let index = region.start; index < region.end; index++) {
      tags[index] = props.choice === null ? 'unresolved'
        : props.choice === 'merged' ? 'manual' : side
    }
  }
  tracked.value = { path: props.path, text: source, tags, regions }
  applyEdit(props.text)
}

function applyEdit(nextText: string, selection: { text: string; start: number; end: number } | null = null): void {
  const previous = tracked.value
  if (previous === null || previous.text === nextText) return
  const oldLines = previous.text.split(LINE_BREAK)
  const newLines = nextText.split(LINE_BREAK)
  let prefix = EMPTY_COUNT
  let suffix = EMPTY_COUNT
  const newSelectionEnd = selection === null ? EMPTY_COUNT
    : nextText.length - (previous.text.length - selection.end)
  const anchored = selection !== null && selection.text === previous.text && newSelectionEnd >= selection.start
    && nextText.slice(EMPTY_COUNT, selection.start) === previous.text.slice(EMPTY_COUNT, selection.start)
    && nextText.slice(newSelectionEnd) === previous.text.slice(selection.end)
  if (anchored && selection !== null) {
    prefix = previous.text.slice(EMPTY_COUNT, selection.start).split(LINE_BREAK).length - FIRST_LINE_NUMBER
    const suffixText = previous.text.slice(selection.end)
    suffix = suffixText.length === EMPTY_COUNT ? EMPTY_COUNT : suffixText.split(LINE_BREAK).length
    const oldBoundary = selection.end === EMPTY_COUNT
      || previous.text[selection.end - FIRST_LINE_NUMBER] === LINE_BREAK
    const newBoundary = newSelectionEnd === EMPTY_COUNT
      || nextText[newSelectionEnd - FIRST_LINE_NUMBER] === LINE_BREAK
    if ((!oldBoundary || !newBoundary) && suffix > EMPTY_COUNT) suffix--
  } else {
    while (prefix < oldLines.length && prefix < newLines.length && oldLines[prefix] === newLines[prefix]) prefix++
    while (suffix < oldLines.length - prefix && suffix < newLines.length - prefix
      && oldLines[oldLines.length - suffix - FIRST_LINE_NUMBER] === newLines[newLines.length - suffix - FIRST_LINE_NUMBER]) suffix++
  }
  const oldEnd = oldLines.length - suffix
  const newEnd = newLines.length - suffix
  const shift = newEnd - oldEnd
  const tags = [
    ...previous.tags.slice(EMPTY_COUNT, prefix),
    ...newLines.slice(prefix, newEnd).map((): Provenance => 'manual'),
    ...previous.tags.slice(oldEnd),
  ]
  let regions = previous.regions.map((region): Region | null => {
    if (region === null) return null
    if (region.end <= prefix) return region
    if (region.start >= oldEnd) return { start: region.start + shift, end: region.end + shift }
    return null
  })
  if (!anchored && oldEnd === prefix && newEnd > prefix) {
    for (const adjacent of [prefix - FIRST_LINE_NUMBER, newEnd]) {
      if (adjacent < EMPTY_COUNT || adjacent >= newLines.length) continue
      if (!newLines.slice(prefix, newEnd).includes(newLines[adjacent]!)) continue
      tags[adjacent] = 'manual'
      regions = regions.map((region) => region !== null && adjacent >= region.start && adjacent < region.end ? null : region)
    }
  }
  tracked.value = { ...previous, text: nextText, tags, regions }
}

watch(() => [props.path, props.choice, props.ours, props.theirs, props.text] as const,
  ([path, choice]) => {
    if (tracked.value === null || tracked.value.path !== path || choice === 'ours' || choice === 'theirs') {
      initialize()
    } else {
      applyEdit(props.text)
    }
  }, { immediate: true })

const activeRegion = computed(() => tracked.value?.regions[props.hunkIndex] ?? null)

function provenance(index: number): Provenance {
  return tracked.value?.tags[index] ?? 'manual'
}

function relayInput(event: Event): void {
  if (!(event.target instanceof HTMLTextAreaElement)) return
  applyEdit(event.target.value, pendingEdit.value)
  pendingEdit.value = null
  emit('update', event.target.value)
}

function captureEdit(event: Event): void {
  if (!(event.target instanceof HTMLTextAreaElement)) return
  pendingEdit.value = {
    text: event.target.value,
    start: event.target.selectionStart,
    end: event.target.selectionEnd,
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
            v-for="(line, index) in lines" :key="index" :data-provenance="provenance(index)"
            :data-active-hunk="activeRegion !== null && index === activeRegion.start ? '' : undefined"
            :class="CONFLICT_RESULT_TONES[provenance(index)].line"
            class="flex whitespace-pre"
          >
            <span :class="[CONFLICT_LAYOUT.gutter, CONFLICT_RESULT_TONES[provenance(index)].marker]" :title="CONFLICT_COPY.provenance[provenance(index)]" class="shrink-0 select-none border-l-2 text-center">{{ CONFLICT_COPY.markers[provenance(index)] }}</span>
            <code class="whitespace-pre pr-gc-12 font-mono text-gc-12">{{ line }}</code>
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
        @beforeinput="captureEdit"
        @input="relayInput"
        @scroll="syncScroll"
      />
    </div>
  </section>
</template>
