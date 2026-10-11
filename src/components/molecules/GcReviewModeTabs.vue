<script setup lang="ts">
import { REVIEW_MODES, REVIEW_MODE_COPY, REVIEW_MODE_TABS_COPY } from '@/constants/reviewAnalysis'
import GcTabs from '@/components/molecules/GcTabs.vue'
import { computed } from 'vue'
import type { ReviewMode } from '@/constants/reviewAnalysis'

const props = withDefaults(defineProps<{ mode: ReviewMode; planReady?: boolean; working?: boolean }>(), {
  planReady: false,
  working: false,
})
const emit = defineEmits<{ 'update:mode': [mode: ReviewMode] }>()

const tabs = computed(() => REVIEW_MODES.map(option => ({
  id: option, label: REVIEW_MODE_COPY[option], attributes: { 'data-review-mode': option },
  ariaLabel: REVIEW_MODE_TABS_COPY.select(REVIEW_MODE_COPY[option]),
  hint: option === 'constellation' ? (props.working ? REVIEW_MODE_TABS_COPY.working : props.planReady ? REVIEW_MODE_TABS_COPY.offer : null) : null,
})))
</script>

<template>
  <GcTabs class="review-mode-tabs" :tabs="tabs" :model-value="mode" :label="REVIEW_MODE_TABS_COPY.label"
    @update:model-value="emit('update:mode', $event)" />
</template>

<style scoped>
.review-mode-tabs { background: var(--gc-elev2); border-radius: var(--gc-size-10); }
</style>
