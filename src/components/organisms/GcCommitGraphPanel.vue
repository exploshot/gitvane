<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, onBeforeUnmount, ref, watch } from 'vue'

import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import GcCommitGraphView from '@/components/organisms/GcCommitGraphView.vue'
import type { GraphRevealTarget } from '@/composables/useGraphDisplayRows'
import { graphMinimumWidth, useGraphColumns } from '@/composables/useGraphColumns'
import { collectGraphWorktrees } from '@/composables/useGraphWorktrees'
import { useRepositoryStore } from '@/stores/repository'

withDefaults(defineProps<{ now: number; query?: string; selectedWorktree?: string | null; revealTarget?: GraphRevealTarget | null }>(), { query: '', selectedWorktree: null, revealTarget: null })
const emit = defineEmits<{ inspectWorktree: [path: string]; select: [sha: string] }>()
const store = useRepositoryStore()
const { commitGraph, refsBySha, selectedSha, loadState, status, repoPath, worktreeRows, worktreeLoadState, stagingError } = storeToRefs(store)
const { widths, requiredRail, availableWidth, resize } = useGraphColumns()
const panelRef = ref<HTMLElement | null>(null)
let resizeObserver: ResizeObserver | null = null
const scrollbarWidth = ref(0)
watch([panelRef, scrollbarWidth], ([panel]) => {
  resizeObserver?.disconnect()
  resizeObserver = null
  if (panel === null) return
  const measure = () => { availableWidth.value = Math.max(0, panel.clientWidth - scrollbarWidth.value) }
  measure()
  if (typeof ResizeObserver !== 'function') return
  resizeObserver = new ResizeObserver(measure)
  resizeObserver.observe(panel)
})
onBeforeUnmount(() => { resizeObserver?.disconnect() })
const worktrees = computed(() => loadState.value === 'ready' ? collectGraphWorktrees(
  worktreeLoadState.value === 'ready' ? worktreeRows.value : [], repoPath.value, stagingError.value === null ? status.value : null,
) : [])
function onSelect(sha: string): void {
  emit('select', sha)
  void store.selectCommit(sha)
}
</script>

<template>
  <section ref="panelRef" class="flex min-w-0 flex-1 flex-col overflow-x-auto bg-bg">
    <div class="flex h-full min-h-0 flex-col" :style="{ minWidth: `${graphMinimumWidth(widths) + scrollbarWidth}px` }">
      <GcCommitGraphHeader :widths="widths" :required-rail="requiredRail" :style="{ marginRight: `${scrollbarWidth}px` }" @resize="resize" />
      <GcCommitGraphView class="min-h-0 flex-1">
        <GcCommitGraphList :commits="commitGraph" :refs-by-sha="refsBySha" :selected-sha="selectedSha" :now="now" :query="query"
          :reveal-target="revealTarget" :worktrees="worktrees" :selected-worktree="selectedWorktree" :widths="widths" class="min-h-0 flex-1"
          @select="onSelect" @inspect-worktree="emit('inspectWorktree', $event)" @rail-width="requiredRail = $event" @scrollbar-width="scrollbarWidth = $event" />
      </GcCommitGraphView>
    </div>
  </section>
</template>
