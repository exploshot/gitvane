<script setup lang="ts">
import { computed, nextTick } from 'vue'

import GcExplorerRefRow from '@/components/molecules/GcExplorerRefRow.vue'
import type { ExplorerWorktree } from '@/composables/useExplorer'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { EXPLORER_LIST_MAX_HEIGHT_PX, EXPLORER_LIST_OVERSCAN_ROWS, EXPLORER_REF_ROW_HEIGHT_PX } from '@/constants/explorer'
import type { BranchRef } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  branches: readonly BranchRef[]
  treesForBranch?: (name: string) => ExplorerWorktree[]
  repositoryKey?: string | null
}>(), { treesForBranch: () => [] })
const emit = defineEmits<{ select: [sha: string]; inspectWorktree: [path: string]; createBranch: [sha: string]; checkoutBranch: [target: string]; createWorktree: [branch: string] }>()

const items = computed(() => props.branches)
const { containerRef, visibleItems, range, totalHeightPx, onScroll } = useFixedRowVirtualizer(
  items, EXPLORER_REF_ROW_HEIGHT_PX, EXPLORER_LIST_OVERSCAN_ROWS,
)

async function navigate(event: KeyboardEvent): Promise<void> {
  if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return
  const target = event.target instanceof Element ? event.target.closest<HTMLElement>('[data-ref]') : null
  const current = props.branches.findIndex(branch => branch.fullName === target?.dataset.ref)
  const index = event.key === 'Home' ? 0 : event.key === 'End' ? props.branches.length - 1
    : Math.max(0, Math.min(props.branches.length - 1, current + (event.key === 'ArrowDown' ? 1 : -1)))
  const container = containerRef.value
  if (container === null || index < 0) return
  event.preventDefault()
  const top = index * EXPLORER_REF_ROW_HEIGHT_PX
  if (top < container.scrollTop) container.scrollTop = top
  else if (top + EXPLORER_REF_ROW_HEIGHT_PX > container.scrollTop + container.clientHeight) container.scrollTop = top + EXPLORER_REF_ROW_HEIGHT_PX - container.clientHeight
  container.dispatchEvent(new Event('scroll'))
  await nextTick()
  const ref = props.branches[index]?.fullName
  const row = [...container.querySelectorAll<HTMLElement>('[data-ref]')].find(row => row.dataset.ref === ref)
  row?.querySelector<HTMLButtonElement>('[data-ui="explorer-select-ref"]')?.focus()
}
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
        :branch="branch" :repository-key="repositoryKey"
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
