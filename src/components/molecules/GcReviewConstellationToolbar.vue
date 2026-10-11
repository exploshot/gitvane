<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import { useReviewConstellationContext } from '@/composables/reviewConstellationContext'
import { REVIEW_CONSTELLATION_DESIGN_COPY as designCopy } from '@/constants/reviewConstellation'
import { REVIEW_CONSTELLATION_COPY as copy } from '@/constants/reviewAnalysis'
const { props, stacks, layoutMode, setLayoutMode, olderSections, changedSections, showOlderSection } = useReviewConstellationContext()
</script>

<template>
  <GcToolbar class="review-canvas-toolbar" :label="designCopy.layout" density="compact" bordered>
    <template #start><span>{{ props.density === '0.1x' ? designCopy.wholeReview : stacks.find(stack => stack.id === props.selectedStackId)?.title ?? designCopy.wholeReview }}</span></template>
    <template #end>
      <div class="review-constellation-view" role="group" :aria-label="designCopy.layout">
        <GcButton size="content" variant="ghost" type="button" :aria-pressed="layoutMode === 'tree'" @click="setLayoutMode('tree')">{{ copy.treeView }}</GcButton>
        <GcButton size="content" variant="ghost" type="button" :aria-pressed="layoutMode === 'source'" @click="setLayoutMode('source')">{{ designCopy.sourceOrder }}</GcButton>
      </div>
    </template>
  </GcToolbar>
  <div v-if="olderSections.length > 0" class="review-rereview-banner" role="status">
    <span>{{ changedSections.length > 0 ? designCopy.changedHead(changedSections.length) : designCopy.olderHead(olderSections.length) }}</span>
    <GcButton size="content" variant="ghost" type="button" @click="showOlderSection">{{ changedSections.length > 0 ? designCopy.showChangedSection : designCopy.showOlderSection }}</GcButton>
  </div>
</template>

<style scoped>
.review-constellation-view { display: inline-flex; gap: var(--gc-size-2); }
.review-constellation-view button {
  border-radius: var(--gc-size-6);
  padding: var(--gc-size-2) var(--gc-size-8);
  color: var(--gc-tx2);
  font-size: var(--gc-size-10_5);
}
.review-constellation-view button[aria-pressed='true'] { background: var(--gc-acbg); color: var(--gc-ac2); font-weight: 600; }
.review-constellation-view button:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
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
