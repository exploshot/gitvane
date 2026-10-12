<script setup lang="ts">
defineProps<{ label: string; accept: string; multiple?: boolean; disabled?: boolean }>()
const emit = defineEmits<{ change: [files: File[]] }>()

function onChange(event: Event): void {
  const input = event.target
  if (!(input instanceof HTMLInputElement)) return
  emit('change', Array.from(input.files ?? []))
  input.value = ''
}
</script>

<template>
  <input type="file" :aria-label="label" :accept="accept" :multiple="multiple" :disabled="disabled" @change="onChange">
</template>
