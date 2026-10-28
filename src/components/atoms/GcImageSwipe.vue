<script setup lang="ts">
import { IMAGE_SWIPE_MAX_PERCENT, IMAGE_SWIPE_MIN_PERCENT } from '@/constants/imageDiff'

defineProps<{ modelValue: number; label: string }>()
const emit = defineEmits<{ 'update:modelValue': [value: number] }>()

function update(event: Event): void {
  if (event.target instanceof HTMLInputElement) emit('update:modelValue', Number(event.target.value))
}
</script>

<template>
  <input type="range" :min="IMAGE_SWIPE_MIN_PERCENT" :max="IMAGE_SWIPE_MAX_PERCENT"
    :value="modelValue" :aria-label="label" class="w-full" @input="update" />
</template>
