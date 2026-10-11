<script setup lang="ts">
import { ref } from 'vue'
const emit = defineEmits<{ 'update:modelValue': [value: string]; 'update:checked': [value: boolean] }>()
const props = defineProps<{ modelValue?: string | number; value?: string | number; checked?: boolean }>()
const element = ref<HTMLInputElement | null>(null)
defineExpose({ focus: () => element.value?.focus() })
</script>

<template>
  <input ref="element" :value="props.modelValue ?? props.value" :checked="props.checked"
    @input="emit('update:modelValue', ($event.target as HTMLInputElement).value)"
    @change="emit('update:checked', ($event.target as HTMLInputElement).checked)">
</template>
