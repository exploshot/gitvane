<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import {
  CONFLICT_WORD_DIFF_TOKEN_BUDGET, CONFLICT_COPY, CONFLICT_LAYOUT, CONFLICT_SIDE_TONES, CONFLICT_WORD_TOKENS,
  CONFLICT_WORD_DIFF_DISTANCE_LIMIT, CONFLICT_HUNK_WORD_DIFF_WORK_BUDGET,
  CONFLICT_LINE_PAIR_CELL_BUDGET, CONFLICT_LINE_PAIR_WORD_LIMIT, CONFLICT_LINE_WORDS,
  EMPTY_COUNT, FIRST_LINE_NUMBER, LINE_BREAK,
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

function lineScore(left: string, right: string): number {
  if (left === right) return FIRST_LINE_NUMBER + FIRST_LINE_NUMBER
  const words = new Set((left.match(CONFLICT_LINE_WORDS) ?? []).slice(EMPTY_COUNT, CONFLICT_LINE_PAIR_WORD_LIMIT))
  return (right.match(CONFLICT_LINE_WORDS) ?? [])
    .slice(EMPTY_COUNT, CONFLICT_LINE_PAIR_WORD_LIMIT).some((word) => words.has(word))
    ? FIRST_LINE_NUMBER : EMPTY_COUNT
}

function alignedLines(left: string[], right: string[]): (string | undefined)[] {
  const paired = Array.from({ length: left.length }, (): string | undefined => undefined)
  if ((left.length + FIRST_LINE_NUMBER) * (right.length + FIRST_LINE_NUMBER) > CONFLICT_LINE_PAIR_CELL_BUDGET) {
    return paired
  }
  const counts = Array.from({ length: left.length + FIRST_LINE_NUMBER },
    () => new Uint16Array(right.length + FIRST_LINE_NUMBER))
  const scores = left.map((line) => right.map((comparison) => lineScore(line, comparison)))
  for (let i = left.length - FIRST_LINE_NUMBER; i >= EMPTY_COUNT; i--) {
    for (let j = right.length - FIRST_LINE_NUMBER; j >= EMPTY_COUNT; j--) {
      const pairedScore = scores[i]?.[j] ?? EMPTY_COUNT
      counts[i]![j] = pairedScore > EMPTY_COUNT
        ? Math.max(pairedScore + counts[i + FIRST_LINE_NUMBER]![j + FIRST_LINE_NUMBER]!,
          counts[i + FIRST_LINE_NUMBER]![j]!, counts[i]![j + FIRST_LINE_NUMBER]!)
        : Math.max(counts[i + FIRST_LINE_NUMBER]![j]!, counts[i]![j + FIRST_LINE_NUMBER]!)
    }
  }
  let i = EMPTY_COUNT
  let j = EMPTY_COUNT
  let gapStart = EMPTY_COUNT
  let gapComparison = EMPTY_COUNT
  while (i < left.length && j < right.length) {
    const score = scores[i]?.[j] ?? EMPTY_COUNT
    if (score > EMPTY_COUNT && counts[i]![j] === score + counts[i + FIRST_LINE_NUMBER]![j + FIRST_LINE_NUMBER]!) {
      if (i - gapStart === j - gapComparison) {
        for (let offset = EMPTY_COUNT; offset < i - gapStart; offset++) {
          paired[gapStart + offset] = right[gapComparison + offset]
        }
      }
      paired[i] = right[j]
      i++
      j++
      gapStart = i
      gapComparison = j
    } else if (counts[i + FIRST_LINE_NUMBER]![j]! >= counts[i]![j + FIRST_LINE_NUMBER]!) i++
    else j++
  }
  if (left.length - gapStart === right.length - gapComparison) {
    for (let offset = EMPTY_COUNT; offset < left.length - gapStart; offset++) {
      paired[gapStart + offset] = right[gapComparison + offset]
    }
  }
  return paired
}

function tokenCount(line: string): number {
  let count = EMPTY_COUNT
  const matches = line.matchAll(CONFLICT_WORD_TOKENS)
  while (!matches.next().done) {
    count++
    if (count > CONFLICT_WORD_DIFF_TOKEN_BUDGET) break
  }
  return count
}

function wordSegments(line: string, comparison: string | undefined,
  work: { remaining: number }): { text: string; changed: boolean }[] {
  if (comparison === undefined || comparison === line) return [{ text: line, changed: false }]
  if (work.remaining === EMPTY_COUNT) return [{ text: line, changed: true }]
  const leftCount = tokenCount(line)
  if (leftCount > CONFLICT_WORD_DIFF_TOKEN_BUDGET) return [{ text: line, changed: false }]
  const rightCount = tokenCount(comparison)
  if (rightCount > CONFLICT_WORD_DIFF_TOKEN_BUDGET) return [{ text: line, changed: false }]
  const left = line.match(CONFLICT_WORD_TOKENS) ?? []
  const right = comparison.match(CONFLICT_WORD_TOKENS) ?? []
  const maxDistance = Math.min(left.length + right.length, CONFLICT_WORD_DIFF_DISTANCE_LIMIT)
  const offset = maxDistance + FIRST_LINE_NUMBER
  const frontier = new Int32Array(offset * 2 + FIRST_LINE_NUMBER)
  const trace: Int32Array[] = []
  let distance = EMPTY_COUNT
  let complete = false
  for (; distance <= maxDistance && !complete; distance++) {
    trace.push(frontier.slice())
    for (let diagonal = -distance; diagonal <= distance; diagonal += FIRST_LINE_NUMBER + FIRST_LINE_NUMBER) {
      if (work.remaining === EMPTY_COUNT) return [{ text: line, changed: true }]
      work.remaining--
      let x = diagonal === -distance || diagonal !== distance
        && frontier[offset + diagonal - FIRST_LINE_NUMBER]! < frontier[offset + diagonal + FIRST_LINE_NUMBER]!
        ? frontier[offset + diagonal + FIRST_LINE_NUMBER]!
        : frontier[offset + diagonal - FIRST_LINE_NUMBER]! + FIRST_LINE_NUMBER
      let y = x - diagonal
      while (x < left.length && y < right.length && left[x] === right[y]) {
        if (work.remaining === EMPTY_COUNT) return [{ text: line, changed: true }]
        work.remaining--
        x++
        y++
      }
      frontier[offset + diagonal] = x
      if (x === left.length && y === right.length) {
        complete = true
        break
      }
    }
  }
  if (!complete) return [{ text: line, changed: true }]
  const same = new Set<number>()
  let x = left.length
  let y = right.length
  for (let step = trace.length - FIRST_LINE_NUMBER; step >= EMPTY_COUNT; step--) {
    const previous = trace[step]!
    const diagonal = x - y
    const priorDiagonal = diagonal === -step || diagonal !== step
      && previous[offset + diagonal - FIRST_LINE_NUMBER]! < previous[offset + diagonal + FIRST_LINE_NUMBER]!
      ? diagonal + FIRST_LINE_NUMBER : diagonal - FIRST_LINE_NUMBER
    const priorX = previous[offset + priorDiagonal]!
    const priorY = priorX - priorDiagonal
    while (x > priorX && y > priorY) {
      same.add(x - FIRST_LINE_NUMBER)
      x--
      y--
    }
    x = priorX
    y = priorY
  }
  return left.map((text, index) => ({ text, changed: !same.has(index) && text.trim().length > EMPTY_COUNT }))
}

const pairedLines = computed(() => props.side === 'ancestor' || props.compareText === null
  ? [] : alignedLines(lines.value, comparedLines.value))
const segments = computed(() => {
  const work = { remaining: CONFLICT_HUNK_WORD_DIFF_WORK_BUDGET }
  return lines.value.map((line, index) => wordSegments(line, pairedLines.value[index], work))
})

function emphasis(side: ConflictSide): string | undefined {
  return side === 'ancestor' ? undefined : CONFLICT_SIDE_TONES[side].emphasis
}
</script>

<template>
  <section :data-side="side" :data-active="active" :class="CONFLICT_LAYOUT.sidePane" class="flex min-w-0 flex-col overflow-hidden">
    <header :class="[CONFLICT_LAYOUT.paneHeader, CONFLICT_SIDE_TONES[side].header]" class="flex shrink-0 items-center justify-between gap-gc-8 border-b border-bd px-gc-10">
      <GcSectionHeader variant="eyebrow" as="span" :title="title" :tooltip="title" />
      <GcButton v-if="action !== null" :variant="active ? 'primary' : 'ghost'" :data-choose="side" @click="emit('choose')">{{ action }}</GcButton>
    </header>
    <div class="min-h-0 min-w-0 flex-1 overflow-auto">
      <GcEmptyState v-if="binary" data-side-binary icon="fileDiff" :line="CONFLICT_COPY.binaryPane" />
      <GcEmptyState v-else-if="text === null" data-side-absent icon="fileDiff" :line="CONFLICT_COPY.absent[side]" />
      <div v-else data-side-text class="min-w-max font-mono text-gc-12 leading-gc-body">
        <div v-for="(line, index) in lines" :key="index" :class="CONFLICT_SIDE_TONES[side].line" data-conflict-line class="flex">
          <span :aria-label="CONFLICT_COPY.lineNumber" :class="CONFLICT_LAYOUT.gutter" class="shrink-0 select-none px-gc-6 text-right text-tx3">{{ index + FIRST_LINE_NUMBER }}</span>
          <span :class="[CONFLICT_LAYOUT.provenanceGutter, CONFLICT_SIDE_TONES[side].marker]" :aria-label="CONFLICT_COPY.provenance[side]" class="shrink-0 select-none border-l-2 text-center">{{ CONFLICT_COPY.markers[side] }}</span>
          <code class="whitespace-pre pr-gc-12"><span v-for="(segment, segmentIndex) in segments[index]" :key="segmentIndex" :class="segment.changed ? emphasis(side) : undefined" :data-word-change="segment.changed ? '' : undefined">{{ segment.text }}</span></code>
        </div>
      </div>
    </div>
  </section>
</template>
