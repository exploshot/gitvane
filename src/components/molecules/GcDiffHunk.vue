<script setup lang="ts">
import { computed } from 'vue'

import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import type { DiffHunk, ReviewAnchor } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{ hunk: DiffHunk; mode?: DiffMode; selectedAnchor?: ReviewAnchor | null }>(), { mode: 'unified', selectedAnchor: null })
const hunks = computed(() => [props.hunk])
</script>

<template>
  <section :aria-label="hunk.header" tabindex="0" class="min-w-0 max-w-full overflow-x-auto focus-visible:outline focus-visible:outline-ac">
    <GcVirtualDiff :hunks="hunks" :mode="mode" :context-key="hunk.header" :selected-anchor="selectedAnchor" bounded>
      <template #actions><slot name="actions" /></template>
      <template #line-actions="scope"><slot name="line-actions" v-bind="scope" /></template>
    </GcVirtualDiff>
  </section>
</template>
