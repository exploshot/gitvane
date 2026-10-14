<script setup lang="ts">
import type { DependencyDecorations, DependencyTokenInteraction } from '@/constants/dependencyInsights'
import { computed } from 'vue'

import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import type { DiffHunk, DiffLine, ReviewAnchor } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{ hunk: DiffHunk; decorations?: DependencyDecorations; mode?: DiffMode; selectedAnchor?: ReviewAnchor | null; activeLine?: DiffLine | null; bounded?: boolean; scrollContainer?: HTMLElement | null }>(), { selectedAnchor: null, activeLine: null, bounded: true, scrollContainer: null })
const emit = defineEmits<{ dependencyInteraction: [interaction: DependencyTokenInteraction] }>()
const hunks = computed(() => [props.hunk])
</script>

<template>
  <section
    :aria-label="hunk.header"
    tabindex="0"
    class="min-w-0 max-w-full overflow-x-auto focus-visible:outline focus-visible:outline-ac"
  >
    <GcVirtualDiff
      :hunks="hunks"
      :decorations="decorations"
      :mode="mode"
      :context-key="hunk.header"
      :selected-anchor="selectedAnchor"
      :active-line="activeLine"
      :bounded="bounded"
      :scroll-container="scrollContainer"
      @dependency-interaction="emit('dependencyInteraction', $event)"
    >
      <template #actions>
        <slot name="actions" />
      </template>
      <template #line-affordance="scope">
        <slot
          name="line-affordance"
          v-bind="scope"
        />
      </template>
      <template #line-actions="scope">
        <slot
          name="line-actions"
          v-bind="scope"
        />
      </template>
    </GcVirtualDiff>
  </section>
</template>
