<script setup lang="ts">
import { TOAST_COPY } from '@/stores/toasts'

defineProps<{ text: string }>()
</script>

<template>
  <details class="mt-gc-8 text-tx2">
    <summary class="cursor-pointer">{{ TOAST_COPY.details }}</summary>
    <pre data-technical-details class="mt-gc-8 max-h-[40vh] overflow-auto whitespace-pre-wrap font-mono text-gc-11 [overflow-wrap:anywhere]">{{ text }}</pre>
  </details>
</template>
