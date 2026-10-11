<script setup lang="ts">
defineProps<{ modelValue?: string }>()
const emit = defineEmits<{ 'update:modelValue': [value: string] }>()
</script>

<template>
  <textarea :value="modelValue" @input="emit('update:modelValue', ($event.target as HTMLTextAreaElement).value)" />
</template>
