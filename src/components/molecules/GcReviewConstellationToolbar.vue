<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcTabs from '@/components/molecules/GcTabs.vue'
import { useReviewConstellationContext } from '@/composables/reviewConstellationContext'
import { REVIEW_CONSTELLATION_DESIGN_COPY as designCopy } from '@/constants/reviewConstellation'
import { REVIEW_CONSTELLATION_COPY as copy } from '@/constants/reviewAnalysis'
const { props, stacks, layoutMode, setLayoutMode, olderSections, changedSections, showOlderSection } = useReviewConstellationContext()
const layoutTabs = [{ id: 'tree', label: copy.treeView }, { id: 'source', label: designCopy.sourceOrder }] as const
</script>

<template>
  <GcToolbar class="review-canvas-toolbar" :label="designCopy.layout" density="compact" bordered>
    <template #start><span>{{ props.density === '0.1x' ? designCopy.wholeReview : stacks.find(stack => stack.id === props.selectedStackId)?.title ?? designCopy.wholeReview }}</span></template>
    <template #end>
      <GcTabs class="review-constellation-view" :label="designCopy.layout" :model-value="layoutMode"
        :tabs="layoutTabs" size="compact" @update:model-value="setLayoutMode" />
    </template>
  </GcToolbar>
  <div v-if="olderSections.length > 0" class="review-rereview-banner" role="status">
    <span>{{ changedSections.length > 0 ? designCopy.changedHead(changedSections.length) : designCopy.olderHead(olderSections.length) }}</span>
    <GcButton size="content" variant="ghost" type="button" @click="showOlderSection">{{ changedSections.length > 0 ? designCopy.showChangedSection : designCopy.showOlderSection }}</GcButton>
  </div>
</template>

<style scoped>
.review-canvas-toolbar {
  width: 100%; background: var(--gc-panel);
  font-size: var(--gc-size-12); pointer-events: auto;
}
.review-rereview-banner {
  position: absolute; top: var(--gc-size-48); left: var(--gc-size-16);
  display: flex; gap: var(--gc-size-12); max-width: calc(100% - var(--gc-size-96));
  padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-amber);
  border-radius: var(--gc-size-8); background: var(--gc-panel); color: var(--gc-amber);
  font-size: var(--gc-size-12); pointer-events: auto;
}
</style>
