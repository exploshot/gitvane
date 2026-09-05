<script setup lang="ts">
import { computed } from 'vue'

import { CONFLICT_COPY, CONFLICT_LAYOUT, EMPTY_COUNT, PROGRESS_MAX, PROGRESS_MIN } from '@/constants/conflict'

const props = defineProps<{ resolved: number; total: number }>()

const percent = computed(() => props.total === EMPTY_COUNT
  ? PROGRESS_MIN
  : Math.round(props.resolved / props.total * PROGRESS_MAX))
const fill = computed(() => ({ width: `${percent.value}%` }))
</script>

<template>
  <div
    role="progressbar"
    :aria-label="CONFLICT_COPY.progress"
    :aria-valuenow="percent"
    :aria-valuemin="PROGRESS_MIN"
    :aria-valuemax="PROGRESS_MAX"
    :class="CONFLICT_LAYOUT.progressTrack"
    data-conflict-progress
    class="shrink-0 overflow-hidden rounded-gc-3 bg-elev2"
  >
    <div :style="fill" data-conflict-progress-fill class="h-full bg-green" />
  </div>
</template>
