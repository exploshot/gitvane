<script setup lang="ts">
import { useReviewConstellationContext } from '@/composables/reviewConstellationContext'
const { groupLabels, layoutMode } = useReviewConstellationContext()
</script>

<template>
  <div v-for="group in groupLabels" :key="group.id" class="review-stack-label"
    :class="{ source: layoutMode === 'source' }"
    :style="{ left: `${group.left}px`, top: `${group.top}px`, width: `${group.width}px` }">{{ group.title }}</div>
</template>

<style scoped>
.review-stack-label {
  position: absolute; padding-top: var(--gc-size-8); overflow: hidden;
  border-top: var(--gc-size-1) solid var(--gc-bd);
  color: var(--gc-tx2); font-size: var(--gc-size-11); text-overflow: ellipsis; white-space: nowrap;
}
.review-stack-label.source { transform: translateY(-100%); border-top: 0; padding-bottom: var(--gc-size-8); }
</style>
