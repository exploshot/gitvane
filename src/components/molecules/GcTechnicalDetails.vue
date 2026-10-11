<script setup lang="ts">
import { TOAST_COPY } from '@/constants/toasts'
import GcIcon from '@/components/atoms/GcIcon.vue'

defineProps<{ text: string }>()
</script>

<template>
  <details class="mt-gc-8 text-tx2">
    <summary class="flex cursor-pointer list-none items-center gap-gc-4"><GcIcon name="chevronRight" size="tiny" aria-hidden="true" />{{ TOAST_COPY.details }}</summary>
    <pre data-technical-details class="mt-gc-8 max-h-[40vh] overflow-auto whitespace-pre-wrap font-mono text-gc-11 [overflow-wrap:anywhere]">{{ text }}</pre>
  </details>
</template>
