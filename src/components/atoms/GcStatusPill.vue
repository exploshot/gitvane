<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import { STATUS_PILL_SIZES, STATUS_TONES } from '@/constants/shell'
import type { IconName, StatusPillSize, StatusTone } from '@/constants/shell'

withDefaults(defineProps<{ tone: StatusTone; label: string; size?: StatusPillSize; icon?: IconName; dot?: boolean }>(), { size: 'sm', dot: false })
</script>

<template>
  <span data-ui="status-pill" :class="[STATUS_TONES[tone], STATUS_PILL_SIZES[size]]" class="inline-flex max-w-full shrink-0 items-center gap-gc-5 rounded-gc-20 border font-semibold leading-none whitespace-nowrap">
    <span v-if="dot" class="h-gc-6 w-gc-6 shrink-0 rounded-full bg-current" aria-hidden="true" />
    <GcIcon v-if="icon" :name="icon" size="chip" class="shrink-0" aria-hidden="true" />
    <slot name="leading" />
    <span v-if="label" class="min-w-0 truncate">{{ label }}</span>
  </span>
</template>
