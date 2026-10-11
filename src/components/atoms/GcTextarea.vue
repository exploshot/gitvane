<script setup lang="ts">
import { ref } from 'vue'

defineProps<{ modelValue?: string; value?: string }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const element = ref<HTMLTextAreaElement | null>(null)
defineExpose({ focus: () => element.value?.focus(), element, getElement: () => element.value })
</script>

<template>
  <textarea ref="element" :value="modelValue ?? value" @input="emit('update:modelValue', ($event.target as HTMLTextAreaElement).value)" />
</template>
