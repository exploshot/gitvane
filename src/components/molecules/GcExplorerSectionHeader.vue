<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import type { ExplorerTreeItemAttrs } from '@/composables/explorerTree'
import { EXPLORER_COPY } from '@/constants/explorer'
import { SECTION_LABEL_CLASSES } from '@/constants/shell'

withDefaults(defineProps<{ label: string; count: number | null; expanded: boolean; toggleUi: string; treeItem?: ExplorerTreeItemAttrs | null }>(), { treeItem: null })
const emit = defineEmits<{ toggle: [] }>()
</script>

<template>
  <div data-ui="explorer-section" class="flex h-full items-center gap-gc-2 bg-panel pr-gc-4">
    <GcButton unstyled
      type="button"
      v-bind="treeItem ?? {}"
      :aria-expanded="expanded"
      :data-ui="toggleUi"
      :class="[SECTION_LABEL_CLASSES, count === 0 ? 'opacity-dimmed' : '']"
      class="flex h-full min-w-0 flex-1 items-center gap-gc-6 rounded-gc-4 pl-gc-8 pr-gc-8 text-left focus-visible:outline focus-visible:outline-ac"
      data-tree-focus
      @click="emit('toggle')"
    >
      <GcIcon name="chevron" size="branch" :class="expanded ? '' : '-rotate-90'" class="shrink-0" />
      <span class="min-w-0 truncate">{{ label }}</span>
      <span data-ui="explorer-section.count" class="ml-auto shrink-0 tracking-normal">{{ count === null ? EXPLORER_COPY.countUnknown : count }}</span>
    </GcButton>
    <span v-if="$slots.actions" class="flex shrink-0 items-center gap-gc-2">
      <slot name="actions" />
    </span>
  </div>
</template>
