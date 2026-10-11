<script setup lang="ts">
defineProps<{ name?: string; value: string | number | boolean; checked: boolean; label?: string; disabled?: boolean }>()
const emit = defineEmits<{ change: [] }>()
</script>

<template>
  <input type="radio" :name="name" :value="String(value)" :checked="checked" :aria-label="label" :disabled="disabled" @change="emit('change')">
</template>
