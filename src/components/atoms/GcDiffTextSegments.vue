<script setup lang="ts">
import type { DiffTextSegment } from '@/composables/diffPresentation'
import type { DiffLineOrigin } from '@/types/generated/bindings'

defineProps<{ segments: readonly DiffTextSegment[]; origin?: DiffLineOrigin }>()
</script>

<template>
  <template v-for="(segment, index) in segments" :key="index"><span v-if="segment.syntax !== null || segment.changed" :data-syntax="segment.syntax ?? undefined" :data-word-change="segment.changed ? origin : undefined">{{ segment.text }}</span><template v-else>{{ segment.text }}</template></template>
</template>

<style scoped>
[data-syntax='keyword'] { color: var(--gc-ac2); }
[data-syntax='string'] { color: var(--gc-teal); }
[data-syntax='number'] { color: var(--gc-amber); }
[data-syntax='comment'] { color: var(--gc-tx3); }
[data-word-change] { border-radius: var(--gc-size-2); box-decoration-break: clone; -webkit-box-decoration-break: clone; }
[data-word-change='addition'] { background: color-mix(in srgb, var(--gc-diff-addition) 22%, transparent); box-shadow: inset 0 calc(-1 * var(--gc-size-1)) var(--gc-diff-addition); }
[data-word-change='deletion'] { background: color-mix(in srgb, var(--gc-diff-deletion) 22%, transparent); box-shadow: inset 0 calc(-1 * var(--gc-size-1)) var(--gc-diff-deletion); }
</style>
