<script setup lang="ts">
import GcCountBadge from '@/components/atoms/GcCountBadge.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { PROGRAMME_PRESENTATION_COPY, PROGRAMME_READ_PRESENTATION } from '@/constants/programmePresentation'
import type { ProgrammeReadState } from '@/constants/programmePresentation'

defineProps<{ state: ProgrammeReadState; questionCount: number }>()
</script>

<template>
  <span class="inline-flex items-center gap-gc-6" data-ui="programme.read-mark" :data-state="state">
    <GcStatusPill v-bind="PROGRAMME_READ_PRESENTATION[state]" />
    <GcCountBadge v-if="questionCount > 0" :count="questionCount" tone="accent" :aria-label="PROGRAMME_PRESENTATION_COPY.questionCount(questionCount)" data-ui="programme.question-count" />
  </span>
</template>
