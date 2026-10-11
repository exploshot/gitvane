<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import { STACK_COPY } from '@/constants/stacks'

defineProps<{ count: number }>()
defineEmits<{ review: [] }>()
</script>

<template>
  <div v-if="count > 0" role="status" data-ui="stacks.recovery-banner" class="flex items-center gap-gc-8 border-b border-bd bg-panel px-gc-12 py-gc-8">
    <GcIcon name="clock" size="control" class="text-tx3" />
    <div class="min-w-0 flex-1">
      <p class="text-gc-12_5 text-tx">{{ STACK_COPY.recoveryBannerHeading }}</p>
      <p data-stack-recovery-count class="text-gc-11_5 text-tx2">{{ STACK_COPY.recoveryBannerBody(count) }}</p>
    </div>
    <GcButton data-stack-review-recovery @click="$emit('review')">{{ STACK_COPY.recoveryBannerAction }}</GcButton>
  </div>
</template>
