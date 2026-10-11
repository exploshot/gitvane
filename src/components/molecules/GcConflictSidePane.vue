<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import {
  CONFLICT_COPY, CONFLICT_LAYOUT, CONFLICT_SIDE_TONES, CONFLICT_WORD_TOKENS, EMPTY_COUNT, FIRST_LINE_NUMBER, LINE_BREAK,
} from '@/constants/conflict'
import type { ConflictSide } from '@/constants/conflict'

const props = withDefaults(defineProps<{
  side: ConflictSide
  text: string | null
  binary: boolean
  action: string | null
  active: boolean
  compareText?: string | null
  branch?: string | null
}>(), { branch: null, compareText: null })
const emit = defineEmits<{ choose: [] }>()

const title = computed(() => props.branch === null
  ? CONFLICT_COPY.sides[props.side]
  : CONFLICT_COPY.sideWithBranch(CONFLICT_COPY.sides[props.side], props.branch))
const lines = computed(() => props.text === null ? [] : props.text.split(LINE_BREAK))
const comparedLines = computed(() => props.compareText?.split(LINE_BREAK) ?? [])

function segments(line: string, index: number): { text: string; changed: boolean }[] {
  if (props.side === 'ancestor' || props.compareText === null) return [{ text: line, changed: false }]
  const current = line.match(CONFLICT_WORD_TOKENS) ?? []
  const other = comparedLines.value[index]?.match(CONFLICT_WORD_TOKENS) ?? []
  let start = EMPTY_COUNT
  while (start < current.length && start < other.length && current[start] === other[start]) start++
  let end = EMPTY_COUNT
  while (end < current.length - start && end < other.length - start
    && current[current.length - end - FIRST_LINE_NUMBER] === other[other.length - end - FIRST_LINE_NUMBER]) end++
  return current.map((text, tokenIndex) => ({
    text,
    changed: tokenIndex >= start && tokenIndex < current.length - end && text.trim().length > EMPTY_COUNT,
  }))
}
</script>

<template>
  <section :data-side="side" :data-active="active" :class="CONFLICT_LAYOUT.sidePane" class="flex min-w-0 flex-col overflow-hidden">
    <header :class="[CONFLICT_LAYOUT.paneHeader, CONFLICT_SIDE_TONES[side].header]" class="flex shrink-0 items-center justify-between gap-gc-8 border-b border-bd px-gc-10">
      <span :title="title" class="truncate text-gc-11 font-semibold uppercase tracking-gc-section">{{ title }}</span>
      <GcButton v-if="action !== null" :variant="active ? 'primary' : 'ghost'" :data-choose="side" @click="emit('choose')">{{ action }}</GcButton>
    </header>
    <div class="min-h-0 min-w-0 flex-1 overflow-auto">
      <p v-if="binary" data-side-binary class="p-gc-12 text-gc-12 text-tx3">{{ CONFLICT_COPY.binaryPane }}</p>
      <p v-else-if="text === null" data-side-absent class="p-gc-12 text-gc-12 text-tx3">{{ CONFLICT_COPY.absent[side] }}</p>
      <div v-else data-side-text class="min-w-max font-mono text-gc-12 leading-gc-body">
        <div v-for="(line, index) in lines" :key="index" :class="CONFLICT_SIDE_TONES[side].line" data-conflict-line class="flex">
          <span :aria-label="CONFLICT_COPY.lineNumber" :class="CONFLICT_LAYOUT.gutter" class="shrink-0 select-none px-gc-6 text-right text-tx3">{{ index + FIRST_LINE_NUMBER }}</span>
          <span :class="[CONFLICT_LAYOUT.provenanceGutter, CONFLICT_SIDE_TONES[side].marker]" :aria-label="CONFLICT_COPY.provenance[side]" class="shrink-0 select-none border-l-2 text-center">{{ CONFLICT_COPY.markers[side] }}</span>
          <code class="whitespace-pre pr-gc-12"><span v-for="(segment, segmentIndex) in segments(line, index)" :key="segmentIndex" :class="segment.changed ? CONFLICT_SIDE_TONES[side].emphasis : undefined" :data-word-change="segment.changed ? '' : undefined">{{ segment.text }}</span></code>
        </div>
      </div>
    </div>
  </section>
</template>
