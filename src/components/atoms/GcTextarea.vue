<script setup lang="ts">
import { ref } from 'vue'

const props = defineProps<{ modelValue?: string; value?: string }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
const element = ref<HTMLTextAreaElement | null>(null)
defineExpose({ focus: () => element.value?.focus(), element })
</script>

<template>
  <textarea ref="element" :value="props.modelValue ?? props.value" @input="emit('update:modelValue', ($event.target as HTMLTextAreaElement).value)" />
</template>
