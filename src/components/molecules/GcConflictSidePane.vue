<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import {
  CONFLICT_COPY, CONFLICT_LAYOUT, CONFLICT_SIDE_TONES, FIRST_LINE_NUMBER, LINE_BREAK,
} from '@/constants/conflict'
import type { ConflictSide } from '@/constants/conflict'

const props = withDefaults(defineProps<{
  side: ConflictSide
  text: string | null
  binary: boolean
  action: string | null
  active: boolean
  branch?: string | null
}>(), { branch: null })
const emit = defineEmits<{ choose: [] }>()

const title = computed(() => props.branch === null
  ? CONFLICT_COPY.sides[props.side]
  : CONFLICT_COPY.sideWithBranch(CONFLICT_COPY.sides[props.side], props.branch))
const lines = computed(() => props.text === null ? [] : props.text.split(LINE_BREAK))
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
        <div v-for="(line, index) in lines" :key="index" class="flex">
          <span :aria-label="CONFLICT_COPY.lineNumber" :class="CONFLICT_LAYOUT.gutter" class="shrink-0 select-none px-gc-6 text-right text-tx3">{{ index + FIRST_LINE_NUMBER }}</span>
          <code class="whitespace-pre pr-gc-12">{{ line }}</code>
        </div>
      </div>
    </div>
  </section>
</template>
