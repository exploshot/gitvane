<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import {
  CONFLICT_ALIGNMENT_CELL_BUDGET, CONFLICT_COPY, CONFLICT_LAYOUT, CONFLICT_SIDE_TONES, CONFLICT_WORD_TOKENS,
  EMPTY_COUNT, FIRST_LINE_NUMBER, LINE_BREAK,
} from '@/constants/conflict'
import type { ConflictSide } from '@/constants/conflict'
import { alignEqual, alignEqualWithBudget } from '@/utils/conflictAlignment'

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

function tokens(line: string): string[] {
  return line.match(CONFLICT_WORD_TOKENS) ?? []
}

function lineScore(left: string, right: string): number {
  const leftTokens = tokens(left)
  const rightTokens = tokens(right)
  return alignEqual(leftTokens, rightTokens)
    .filter(({ left: index }) => leftTokens[index]!.trim().length > EMPTY_COUNT).length
}

function pairChangedLines(left: readonly string[], right: readonly string[], leftStart: number, leftEnd: number,
  rightStart: number, rightEnd: number): Map<number, number> | null {
  if ((leftEnd - leftStart + FIRST_LINE_NUMBER) * (rightEnd - rightStart + FIRST_LINE_NUMBER)
    > CONFLICT_ALIGNMENT_CELL_BUDGET) return null
  const scores = Array.from({ length: leftEnd - leftStart + FIRST_LINE_NUMBER },
    () => new Uint32Array(rightEnd - rightStart + FIRST_LINE_NUMBER))
  for (let leftIndex = leftEnd - FIRST_LINE_NUMBER; leftIndex >= leftStart; leftIndex--) {
    for (let rightIndex = rightEnd - FIRST_LINE_NUMBER; rightIndex >= rightStart; rightIndex--) {
      const score = lineScore(left[leftIndex]!, right[rightIndex]!)
      scores[leftIndex - leftStart]![rightIndex - rightStart] = Math.max(
        scores[leftIndex - leftStart + FIRST_LINE_NUMBER]![rightIndex - rightStart]!,
        scores[leftIndex - leftStart]![rightIndex - rightStart + FIRST_LINE_NUMBER]!,
        score + scores[leftIndex - leftStart + FIRST_LINE_NUMBER]![rightIndex - rightStart + FIRST_LINE_NUMBER]!,
      )
    }
  }
  const pairs = new Map<number, number>()
  let leftIndex = leftStart
  let rightIndex = rightStart
  while (leftIndex < leftEnd && rightIndex < rightEnd) {
    const score = lineScore(left[leftIndex]!, right[rightIndex]!)
    const current = scores[leftIndex - leftStart]![rightIndex - rightStart]!
    if (score > EMPTY_COUNT && current === score + scores[leftIndex - leftStart + FIRST_LINE_NUMBER]![rightIndex - rightStart + FIRST_LINE_NUMBER]!) {
      pairs.set(leftIndex++, rightIndex++)
    } else if (scores[leftIndex - leftStart + FIRST_LINE_NUMBER]![rightIndex - rightStart]!
      >= scores[leftIndex - leftStart]![rightIndex - rightStart + FIRST_LINE_NUMBER]!) {
      leftIndex++
    } else {
      rightIndex++
    }
  }
  return pairs
}

const segments = computed(() => {
  const paired = new Map<number, number>()
  let withinBudget = true
  if (props.side !== 'ancestor' && props.compareText !== null) {
    const alignment = alignEqualWithBudget(lines.value, comparedLines.value)
    withinBudget = alignment.complete
    let leftStart = EMPTY_COUNT
    let rightStart = EMPTY_COUNT
    for (const boundary of [...alignment.pairs, { left: lines.value.length, right: comparedLines.value.length }]) {
      const changed = pairChangedLines(lines.value, comparedLines.value,
        leftStart, boundary.left, rightStart, boundary.right)
      if (changed === null) {
        withinBudget = false
        break
      }
      for (const [left, right] of changed) paired.set(left, right)
      paired.set(boundary.left, boundary.right)
      leftStart = boundary.left + FIRST_LINE_NUMBER
      rightStart = boundary.right + FIRST_LINE_NUMBER
    }
  }
  return lines.value.map((line, index) => {
    const current = tokens(line)
    const otherIndex = paired.get(index)
    const other = otherIndex === undefined ? [] : tokens(comparedLines.value[otherIndex]!)
    const tokenAlignment = withinBudget ? alignEqualWithBudget(current, other) : null
    const unchanged = new Set(tokenAlignment?.pairs.map(({ left }) => left) ?? [])
    return current.map((text, tokenIndex) => ({
      text,
      changed: withinBudget && tokenAlignment?.complete === true && props.side !== 'ancestor' && props.compareText !== null
        && !unchanged.has(tokenIndex) && text.trim().length > EMPTY_COUNT,
    }))
  })
})

function emphasis(side: ConflictSide): string | undefined {
  return side === 'ancestor' ? undefined : CONFLICT_SIDE_TONES[side].emphasis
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
          <code class="whitespace-pre pr-gc-12"><span v-for="(segment, segmentIndex) in segments[index]" :key="segmentIndex" :class="segment.changed ? emphasis(side) : undefined" :data-word-change="segment.changed ? '' : undefined">{{ segment.text }}</span></code>
        </div>
      </div>
    </div>
  </section>
</template>
