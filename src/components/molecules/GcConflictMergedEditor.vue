<script setup lang="ts">
import { computed, nextTick, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import type { ConflictHunkText } from '@/composables/useConflicts'
import {
  CONFLICT_COPY, CONFLICT_LAYOUT, CONFLICT_RESULT_TONES, EMPTY_COUNT, FIRST_LINE_NUMBER, LINE_BREAK,
} from '@/constants/conflict'
import type { ConflictChoiceKind } from '@/constants/conflict'

type Provenance = keyof typeof CONFLICT_RESULT_TONES

const props = defineProps<{
  text: string
  active: boolean
  choice: ConflictChoiceKind | null
  ancestor: string | null
  ours: string | null
  theirs: string | null
  hunk: ConflictHunkText | null
  hunkIndex: number
  path: string
}>()
const emit = defineEmits<{ choose: []; update: [text: string] }>()
const textarea = ref<HTMLTextAreaElement | null>(null)
const mirror = ref<HTMLElement | null>(null)

const lines = computed(() => props.text.split(LINE_BREAK))
const sources = computed(() => ({
  ancestor: new Set(props.ancestor?.split(LINE_BREAK) ?? []),
  ours: new Set(props.ours?.split(LINE_BREAK) ?? []),
  theirs: new Set(props.theirs?.split(LINE_BREAK) ?? []),
}))

function hunkPosition(fullText: string, fragment: string | null): number | null {
  if (fragment === null || fragment.length === EMPTY_COUNT) return null
  let position = fullText.indexOf(fragment)
  while (position > EMPTY_COUNT && fullText[position - FIRST_LINE_NUMBER] !== LINE_BREAK) {
    position = fullText.indexOf(fragment, position + FIRST_LINE_NUMBER)
  }
  if (position < EMPTY_COUNT) return null
  return fullText.slice(EMPTY_COUNT, position).split(LINE_BREAK).length - FIRST_LINE_NUMBER
}

const activeRegion = computed(() => {
  if (props.hunk === null) return null
  const candidates = [props.choice === 'theirs' ? props.hunk.theirs : props.hunk.ours,
    props.hunk.ours, props.hunk.theirs, props.hunk.ancestor]
  let start: number | null = null
  let match: string | null = null
  for (const fragment of candidates) {
    const position = hunkPosition(props.text, fragment)
    if (position !== null) {
      start = position
      match = fragment
      break
    }
  }
  if (start === null) {
    start = hunkPosition(props.ours ?? '', props.hunk.ours)
      ?? hunkPosition(props.theirs ?? '', props.hunk.theirs)
      ?? hunkPosition(props.ancestor ?? '', props.hunk.ancestor)
  }
  if (start === null) return null
  const count = match === null ? FIRST_LINE_NUMBER
    : match.replace(/\n$/u, '').split(LINE_BREAK).length
  return { start, end: Math.min(start + count, lines.value.length) }
})

function provenance(line: string, index: number): Provenance {
  const region = activeRegion.value
  if (props.choice === null && region !== null && index >= region.start && index < region.end) return 'unresolved'
  if (sources.value.ancestor.has(line)) return 'ancestor'
  if (props.choice === 'theirs' && sources.value.theirs.has(line)) return 'theirs'
  if (props.choice === 'ours' && sources.value.ours.has(line)) return 'ours'
  if (sources.value.ours.has(line) && !sources.value.theirs.has(line)) return 'ours'
  if (sources.value.theirs.has(line) && !sources.value.ours.has(line)) return 'theirs'
  if (sources.value.ours.has(line) && sources.value.theirs.has(line)) return 'ours'
  return 'manual'
}

function relayInput(event: Event): void {
  if (!(event.target instanceof HTMLTextAreaElement)) return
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
            v-for="(line, index) in lines" :key="index" :data-provenance="provenance(line, index)"
            :data-active-hunk="activeRegion !== null && index === activeRegion.start ? '' : undefined"
            :class="CONFLICT_RESULT_TONES[provenance(line, index)].line"
            class="flex whitespace-pre"
          >
            <span :class="[CONFLICT_LAYOUT.gutter, CONFLICT_RESULT_TONES[provenance(line, index)].marker]" :title="CONFLICT_COPY.provenance[provenance(line, index)]" class="shrink-0 select-none border-l-2 text-center">{{ CONFLICT_COPY.markers[provenance(line, index)] }}</span>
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
        @input="relayInput"
        @scroll="syncScroll"
      />
    </div>
  </section>
</template>
