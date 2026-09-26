<script setup lang="ts">
import { computed } from 'vue'

import GcExplorerRefRow from '@/components/molecules/GcExplorerRefRow.vue'
import type { ExplorerWorktree } from '@/composables/useExplorer'
import { useExplorerListKeyboardNavigation } from '@/composables/useExplorerListKeyboardNavigation'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { EXPLORER_LIST_MAX_HEIGHT_PX, EXPLORER_LIST_OVERSCAN_ROWS, EXPLORER_REF_ROW_HEIGHT_PX } from '@/constants/explorer'
import type { BranchRef } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  branches: readonly BranchRef[]
  treesForBranch?: (name: string) => ExplorerWorktree[]
}>(), { treesForBranch: () => [] })
const emit = defineEmits<{ select: [sha: string]; inspectWorktree: [path: string]; createBranch: [sha: string]; checkoutBranch: [target: string]; createWorktree: [branch: string] }>()

const items = computed(() => props.branches)
const { containerRef, visibleItems, range, totalHeightPx, onScroll } = useFixedRowVirtualizer(
  items, EXPLORER_REF_ROW_HEIGHT_PX, EXPLORER_LIST_OVERSCAN_ROWS,
)

const navigate = useExplorerListKeyboardNavigation(items, containerRef, EXPLORER_REF_ROW_HEIGHT_PX, branch => branch.fullName)
</script>

<template>
  <div
    ref="containerRef"
    data-ui="explorer-ref-list"
    class="overflow-y-auto"
    :style="{ maxHeight: `${EXPLORER_LIST_MAX_HEIGHT_PX}px` }"
    tabindex="0"
    @scroll="onScroll"
    @keydown="navigate"
  >
    <div class="relative" :style="{ height: `${totalHeightPx}px` }">
      <GcExplorerRefRow
        v-for="(branch, index) in visibleItems"
        :key="branch.fullName"
        :branch="branch"
        compact
        :worktrees="treesForBranch(branch.name)"
        class="absolute inset-x-0"
        :style="{ top: `${(range.first + index) * EXPLORER_REF_ROW_HEIGHT_PX}px`, height: `${EXPLORER_REF_ROW_HEIGHT_PX}px` }"
        @select="emit('select', $event)"
        @inspect-worktree="emit('inspectWorktree', $event)"
        @create-branch="emit('createBranch', $event)"
        @checkout-branch="emit('checkoutBranch', $event)"
        @create-worktree="emit('createWorktree', $event)"
      />
    </div>
  </div>
</template>
