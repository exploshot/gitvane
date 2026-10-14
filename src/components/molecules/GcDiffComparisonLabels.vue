<script setup lang="ts">
import { computed } from 'vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcOidToken from '@/components/atoms/GcOidToken.vue'

import { DIFF_COMPARISON_COPY, diffComparisonLabels } from '@/constants/diffComparison'
import type { DiffTarget } from '@/types/generated/bindings'

const props = defineProps<{ target: DiffTarget | null }>()
const labels = computed(() => diffComparisonLabels(props.target))
</script>

<template>
  <div class="diff-comparison-labels" data-diff-comparison-labels>
    <div v-for="side in ['before', 'after'] as const" :key="side" :data-diff-side="side">
      <span>{{ DIFF_COMPARISON_COPY[side] }}</span>
      <GcTooltip v-if="labels !== null" :text="labels[side].title"><code :data-diff-label-side="side" :aria-label="labels[side].title"><GcOidToken v-if="labels[side].oid !== null" :oid="labels[side].oid!" mode="short" :tooltip="false" /><template v-else>{{ labels[side].text }}</template></code></GcTooltip>
    </div>
  </div>
</template>

<style scoped>
.diff-comparison-labels { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); flex: none; background: var(--gc-panel); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.diff-comparison-labels > div { display: flex; align-items: baseline; gap: var(--gc-size-8); min-width: 0; padding: var(--gc-size-6) var(--gc-size-12); font-size: var(--gc-size-11); color: var(--gc-tx2); }
.diff-comparison-labels > div:first-child { border-right: var(--gc-size-1) solid var(--gc-bd); }
.diff-comparison-labels > div > span:first-child { flex: none; font-weight: 600; }
.diff-comparison-labels > div > span:not(:first-child) { min-width: 0; }
.diff-comparison-labels code { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: var(--gc-font-mono); }
</style>
