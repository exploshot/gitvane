<script setup lang="ts">
import { ref } from 'vue'
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const props = defineProps<{
  modelValue?: string | number
  value?: string | number
  modelModifiers?: { trim?: boolean; number?: boolean }
}>()
const element = ref<HTMLInputElement | null>(null)
defineExpose({ focus: () => element.value?.focus() })
</script>

<template>
  <input ref="element" :value="props.modelValue ?? props.value" @input="emit('update:modelValue', ($event.target as HTMLInputElement).value)">
</template>
