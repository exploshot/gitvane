<script setup lang="ts">
import { computed } from 'vue'

import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import type { DiffHunk, DiffLine, ReviewAnchor } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{ hunk: DiffHunk; mode?: DiffMode; selectedAnchor?: ReviewAnchor | null; activeLine?: DiffLine | null; bounded?: boolean }>(), { mode: 'unified', selectedAnchor: null, activeLine: null, bounded: true })
const hunks = computed(() => [props.hunk])
</script>

<template>
  <section :aria-label="hunk.header" tabindex="0" class="min-w-0 max-w-full overflow-x-auto focus-visible:outline focus-visible:outline-ac">
    <GcVirtualDiff :hunks="hunks" :mode="mode" :context-key="hunk.header" :selected-anchor="selectedAnchor" :active-line="activeLine" :bounded="bounded">
      <template #actions><slot name="actions" /></template>
      <template #line-affordance="scope"><slot name="line-affordance" v-bind="scope" /></template>
      <template #line-actions="scope"><slot name="line-actions" v-bind="scope" /></template>
    </GcVirtualDiff>
  </section>
</template>
