<script setup lang="ts">
import { REVIEW_ANALYSIS_COPY } from '@/constants/reviewAnalysis'

defineProps<{ summary: string; confidence: string | null }>()
</script>

<template>
  <section class="review-analysis-intent">
    <p class="review-analysis-label">{{ REVIEW_ANALYSIS_COPY.intent }}</p>
    <p>{{ summary }}</p>
    <p v-if="confidence !== null" class="review-analysis-confidence">{{ REVIEW_ANALYSIS_COPY.confidence }}: {{ confidence }}</p>
  </section>
</template>

<style scoped>
.review-analysis-intent { border-bottom: var(--gc-size-1) solid var(--gc-bd2); padding: var(--gc-size-10) var(--gc-size-12); }
.review-analysis-label { color: var(--gc-tx3); font-size: var(--gc-size-10); font-weight: 600; letter-spacing: var(--gc-section-tracking); text-transform: uppercase; }
.review-analysis-intent > p { overflow-wrap: break-word; }
.review-analysis-intent > p:not(.review-analysis-label) { margin-top: var(--gc-size-5); color: var(--gc-tx2); font-size: var(--gc-size-11); line-height: var(--gc-line-body); }
.review-analysis-confidence { color: var(--gc-tx3) !important; }
</style>
