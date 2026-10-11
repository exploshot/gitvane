<script setup lang="ts">
import { ref } from 'vue'

defineProps<{ modelValue?: string; value?: string; surface?: 'raised' | 'sunken' }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const element = ref<HTMLTextAreaElement | null>(null)
defineExpose({ focus: () => element.value?.focus(), element, getElement: () => element.value })
</script>

<template>
  <textarea ref="element" :value="modelValue ?? value" :class="{ 'gc-textarea-surface': surface, 'gc-textarea-sunken': surface === 'sunken' }" @input="emit('update:modelValue', ($event.target as HTMLTextAreaElement).value)" />
</template>

<style scoped>
.gc-textarea-surface { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); }
.gc-textarea-sunken { background: var(--gc-bg); }
</style>
