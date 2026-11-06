<script setup lang="ts">
import { nextTick, ref, watch } from 'vue'

import { listboxOptionId } from '@/composables/listboxNavigation'
import type { ListboxChoice } from '@/composables/listboxNavigation'
import { SELECT_NO_INDEX } from '@/constants/select'

const props = withDefaults(defineProps<{
  id: string
  label?: string
  options: readonly ListboxChoice[]
  selectedIndex?: number
  activeIndex?: number
}>(), { label: undefined, selectedIndex: SELECT_NO_INDEX, activeIndex: SELECT_NO_INDEX })
const emit = defineEmits<{ choose: [index: number]; hover: [index: number] }>()
const root = ref<HTMLElement | null>(null)
let hoveredIndex: number | null = null

function hover(index: number): void {
  hoveredIndex = index === props.activeIndex ? null : index
  emit('hover', index)
}

watch(() => props.activeIndex, async index => {
  const fromPointer = index === hoveredIndex
  hoveredIndex = null
  if (fromPointer) return
  await nextTick()
  const element = root.value?.querySelector<HTMLElement>(`#${CSS.escape(listboxOptionId(props.id, index))}`)
  if (element !== null && element !== undefined && typeof element.scrollIntoView === 'function') element.scrollIntoView({ block: 'nearest' })
}, { immediate: true, flush: 'post' })
</script>

<template>
  <ul :id="id" ref="root" role="listbox" class="gc-listbox" :aria-label="label" @mousedown.prevent>
    <li
      v-for="(option, index) in options" :id="listboxOptionId(id, index)" :key="index" role="option" class="gc-listbox-option"
      :aria-selected="index === selectedIndex" :aria-disabled="option.disabled ? 'true' : undefined" :data-value="option.value"
      :data-active="index === activeIndex ? '' : undefined"
      @click="option.disabled || emit('choose', index)" @mouseenter="option.disabled || hover(index)"
    >{{ option.label }}</li>
  </ul>
</template>

<style scoped>
.gc-listbox { display: flex; flex-direction: column; margin: 0; padding: 0; list-style: none; }
.gc-listbox-option { padding: var(--gc-size-6) var(--gc-size-8); border-radius: var(--gc-size-4); color: var(--gc-tx); font-size: var(--gc-size-12); white-space: nowrap; cursor: pointer; }
.gc-listbox-option[data-active] { background: var(--gc-elev); }
.gc-listbox-option[aria-selected="true"] { background: var(--gc-acbg); color: var(--gc-ac); }
.gc-listbox-option[aria-selected="true"][data-active] { background: var(--gc-elev2); }
.gc-listbox-option[aria-disabled="true"] { cursor: not-allowed; opacity: var(--gc-dimmed); }
</style>
