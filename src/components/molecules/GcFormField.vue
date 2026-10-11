<script setup lang="ts">
defineProps<{ label: string; hint?: string }>()
</script>

<template>
  <label class="form-field"><span>{{ label }}</span><slot /><small v-if="hint">{{ hint }}</small></label>
</template>

<style scoped>
.form-field { display: grid; align-content: start; gap: var(--gc-size-4); min-width: 0; }
.form-field small { color: var(--gc-tx3); }
</style>
