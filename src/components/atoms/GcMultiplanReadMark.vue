<script setup lang="ts">
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { MULTIPLAN_PRESENTATION_COPY, MULTIPLAN_READ_PRESENTATION } from '@/constants/multiplanPresentation'
import type { MultiplanReadState } from '@/constants/multiplanPresentation'

defineProps<{ state: MultiplanReadState; questionCount: number }>()
</script>

<template>
  <span class="inline-flex items-center gap-gc-6" data-ui="multiplan.read-mark" :data-state="state">
    <GcStatusPill v-bind="MULTIPLAN_READ_PRESENTATION[state]" />
    <GcCountBadge v-if="questionCount > 0" :count="questionCount" tone="accent" :aria-label="MULTIPLAN_PRESENTATION_COPY.questionCount(questionCount)" data-ui="multiplan.question-count" />
  </span>
</template>
