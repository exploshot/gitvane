<script setup lang="ts">
import { LINE_SELECTION_COPY } from '@/constants/lineSelection'
import type { DiffLine } from '@/types/generated/bindings'

defineProps<{ line: DiffLine | null; index: number | null; selected: boolean; disabled: boolean }>()
const emit = defineEmits<{ toggle: [index: number] }>()
</script>

<template>
  <span class="line-selector">
    <input v-if="line !== null && line.origin !== 'context' && index !== null" type="checkbox"
      :checked="selected" :disabled="disabled" :data-line-selection="index"
      :aria-label="`${LINE_SELECTION_COPY.select}: ${line.origin} ${line.oldLineno ?? line.newLineno}`"
      @change="emit('toggle', index)">
  </span>
</template>

<style scoped>
.line-selector { width: var(--gc-size-20); flex: none; display: inline-flex; align-items: flex-start; justify-content: center; padding-top: var(--gc-size-4); }
input { width: var(--gc-size-12); height: var(--gc-size-12); accent-color: var(--gc-ac); cursor: pointer; }
input:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-2); }
</style>
