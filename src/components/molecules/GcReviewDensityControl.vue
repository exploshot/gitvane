<script setup lang="ts">
import { computed, ref, watch } from 'vue'

import { REVIEW_DENSITY_COPY as copy, REVIEW_DENSITY_OPTIONS } from '@/constants/reviewAnalysis'
import type { ReviewDensity } from '@/types/generated/bindings'

const props = defineProps<{ density: ReviewDensity; shown: number; folded: number; busy: boolean }>()

const emit = defineEmits<{ 'update:density': [density: ReviewDensity] }>()

const group = ref<HTMLDivElement | null>(null)
const selectedIndex = computed(() => REVIEW_DENSITY_OPTIONS.findIndex((option) => option.value === props.density))
const selectedHint = computed(() => REVIEW_DENSITY_OPTIONS[selectedIndex.value]?.hint ?? '')
const countLabel = computed(() => props.folded === 0 ? copy.foldedNone : copy.shownFolded(props.shown, props.folded))

function choose(density: ReviewDensity): void {
  if (props.busy || density === props.density) return
  emit('update:density', density)
}

watch(() => props.density, () => {
  if (!group.value?.contains(document.activeElement)) return
  const target = group.value.children.item(selectedIndex.value)
  if (target instanceof HTMLButtonElement) target.focus()
}, { flush: 'post' })

function moveFocus(delta: 1 | -1): void {
  if (props.busy) return
  const count = REVIEW_DENSITY_OPTIONS.length
  const nextIndex = (selectedIndex.value + delta + count) % count
  const next = REVIEW_DENSITY_OPTIONS[nextIndex]
  if (next === undefined) return
  choose(next.value)
}
</script>

<template>
  <div class="review-density-control">
    <p class="review-density-label">{{ copy.label }}</p>
    <div ref="group" class="review-density-options" role="radiogroup" :aria-label="copy.groupLabel">
      <button
        v-for="option in REVIEW_DENSITY_OPTIONS"
        :key="option.value"
        type="button"
        role="radio"
        class="review-density-option"
        :aria-checked="option.value === density"
        :tabindex="option.value === density ? 0 : -1"
        :title="option.hint"
        :aria-description="option.hint"
        :disabled="busy"
        @click="choose(option.value)"
        @keydown.left.prevent="moveFocus(-1)"
        @keydown.up.prevent="moveFocus(-1)"
        @keydown.right.prevent="moveFocus(1)"
        @keydown.down.prevent="moveFocus(1)"
      >{{ option.label }}</button>
    </div>
    <p class="review-density-hint">{{ selectedHint }}</p>
    <p class="review-density-count" aria-live="polite">{{ countLabel }}</p>
  </div>
</template>

<style scoped>
.review-density-control { display: grid; gap: var(--gc-size-4); padding: var(--gc-size-10); border-top: var(--gc-size-1) solid var(--gc-bd2); }
.review-density-label { color: var(--gc-tx3); font-size: var(--gc-size-10_5); font-weight: 600; letter-spacing: var(--gc-track-badge); text-transform: uppercase; }
.review-density-options { display: grid; grid-template-columns: repeat(3, 1fr); gap: var(--gc-size-3); }
.review-density-option {
  border: var(--gc-size-1) solid var(--gc-bd);
  border-radius: var(--gc-size-6);
  background: var(--gc-panel);
  padding: var(--gc-size-4) var(--gc-size-6);
  color: var(--gc-tx2);
  font-size: var(--gc-size-11);
  font-weight: 600;
}
.review-density-option:hover:not(:disabled) { border-color: var(--gc-ac); }
.review-density-option:focus-visible { outline: var(--gc-size-2) solid var(--gc-ac); outline-offset: var(--gc-size-1); }
.review-density-option[aria-checked='true'] { border-color: var(--gc-ac); background: var(--gc-acbg); color: var(--gc-tx); }
.review-density-option:disabled { opacity: 0.6; }
.review-density-hint { color: var(--gc-tx3); font-size: var(--gc-size-10_5); line-height: var(--gc-line-body); }
.review-density-count { color: var(--gc-tx3); font-size: var(--gc-size-10_5); }
</style>
