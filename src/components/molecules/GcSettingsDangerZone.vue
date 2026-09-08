<script setup lang="ts">
defineProps<{ title: string; description: string; actionLabel: string; disabled?: boolean; disabledReason?: string }>()
const emit = defineEmits<{ action: [] }>()
</script>

<template>
  <section class="gc-settings-danger-zone" :aria-label="title">
    <h3>{{ title }}</h3>
    <p>{{ description }}</p>
    <p v-if="disabled && disabledReason">{{ disabledReason }}</p>
    <button type="button" :disabled="disabled" :aria-description="disabled ? disabledReason : undefined" @click="emit('action')">{{ actionLabel }}</button>
  </section>
</template>

<style scoped>
.gc-settings-danger-zone { padding: var(--gc-size-13) var(--gc-size-16); border: var(--gc-size-1) solid var(--gc-red); border-radius: var(--gc-size-12); background: var(--gc-failed); }
h3 { color: var(--gc-red); font-size: var(--gc-size-13); font-weight: 600; }
p { margin-top: var(--gc-size-4); color: var(--gc-tx3); font-size: var(--gc-size-11_5); line-height: var(--gc-line-description); }
button { margin-top: var(--gc-size-12); min-height: var(--gc-size-30); padding: 0 var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-red); border-radius: var(--gc-size-8); color: var(--gc-red); font-size: var(--gc-size-12_5); }
button:disabled { opacity: var(--gc-dimmed); cursor: not-allowed; }
button:focus-visible { outline: var(--gc-size-2) solid var(--gc-red); outline-offset: var(--gc-size-2); }
</style>
