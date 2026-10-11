<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcMenuButton from '@/components/molecules/GcMenuButton.vue'
import { PROVIDER_COPY } from '@/constants/providers'
import { PREVIEW_COPY } from '@/constants/preview'
import { REVIEW_DIFF_COPY } from '@/constants/reviewDiff'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'

defineProps<{
  provider: boolean
  busy: boolean
  submitting: boolean
  hasDraft: boolean
  draftCount: number
  canDiscard: boolean
  draftActionDisabled: boolean
}>()
const emit = defineEmits<{ preview: []; review: []; discard: [] }>()
defineSlots<{ menu(): unknown }>()
</script>

<template>
  <div class="review-header-actions" role="group" :aria-label="PROVIDER_COPY.review">
    <GcButton v-if="provider" data-ui="preview.action" @click="emit('preview')">{{ PREVIEW_COPY.action }}</GcButton>
    <GcButton v-if="provider" data-ui="review.action" variant="primary"
      :disabled="hasDraft ? draftActionDisabled : busy || submitting" @click="emit('review')">
      {{ hasDraft ? REVIEW_DRAFT_COPY.finishReview : PROVIDER_COPY.review }}<template v-if="hasDraft && draftCount > 0"> ({{ draftCount }})</template>
    </GcButton>
    <GcButton v-if="provider && canDiscard" data-ui="review.discard" :disabled="draftActionDisabled" @click="emit('discard')">{{ REVIEW_DRAFT_COPY.discardReview }}</GcButton>
    <GcMenuButton :label="REVIEW_DIFF_COPY.actions" :disabled="busy || submitting"
      trigger-class="rounded-gc-4 border border-bd p-gc-6 text-tx3 hover:bg-elev hover:text-tx">
      <GcIcon name="moreHorizontal" />
      <template #panel><slot name="menu" /></template>
    </GcMenuButton>
  </div>
</template>

<style scoped>
.review-header-actions { display: flex; flex-wrap: wrap; align-items: center; justify-content: flex-end; gap: var(--gc-size-6); margin-left: auto; }
@media (max-width: 700px) { .review-header-actions { justify-content: flex-start; margin-left: 0; } }
</style>
