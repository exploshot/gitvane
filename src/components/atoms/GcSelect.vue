<script setup lang="ts">
const props = defineProps<{ modelValue?: string | number; value?: string | number }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
</script>

<template>
  <select :value="props.modelValue ?? props.value" @change="emit('update:modelValue', ($event.target as HTMLSelectElement).value)"><slot /></select>
</template>
