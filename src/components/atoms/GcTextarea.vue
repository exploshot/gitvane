<script setup lang="ts">
import { ref } from 'vue'
defineProps<{ modelValue?: string }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const element = ref<HTMLTextAreaElement | null>(null)
defineExpose({ getElement: () => element.value, focus: () => element.value?.focus() })
</script>

<template>
  <textarea ref="element" :value="modelValue" @input="emit('update:modelValue', ($event.target as HTMLTextAreaElement).value)" />
</template>
