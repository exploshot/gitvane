<script setup lang="ts">
import { STATUS_TONES } from '@/constants/shell'
import type { StatusTone } from '@/constants/shell'

defineProps<{ tone: StatusTone; label: string }>()
</script>

<template>
  <span :class="STATUS_TONES[tone]" class="inline-flex items-center gap-gc-6 rounded-gc-20 px-gc-9 py-gc-3 text-gc-11_5">
    <slot />
    {{ label }}
  </span>
</template>
