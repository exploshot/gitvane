<script setup lang="ts">
import GcReviewFoldCard from '@/components/molecules/GcReviewFoldCard.vue'
import type { ReviewFoldGroup } from '@/composables/useReviewDensity'

defineProps<{ group: ReviewFoldGroup; previewTitle: string | null }>()
const emit = defineEmits<{ unfold: [group: ReviewFoldGroup] }>()
</script>

<template>
  <GcReviewFoldCard :group="group" :preview-title="previewTitle" @unfold="emit('unfold', $event)" />
</template>
