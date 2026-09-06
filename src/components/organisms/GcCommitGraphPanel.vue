<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, onBeforeUnmount, ref, watch } from 'vue'

import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { COMMIT_GRAPH_OVERFLOW_COPY } from '@/constants/graph'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import GcCommitGraphView from '@/components/organisms/GcCommitGraphView.vue'
import type { GraphRevealTarget } from '@/composables/useGraphDisplayRows'
import { graphMinimumWidth, useGraphColumns } from '@/composables/useGraphColumns'
import { collectGraphWorktrees } from '@/composables/useGraphWorktrees'
import { useGraphPages } from '@/composables/useGraphPages'
import { resolveGraphRefEntry } from '@/composables/useGraphRefMenu'
import type { GraphRefRequest } from '@/composables/useGraphRefMenu'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { GRAPH_REF_MENU_COPY } from '@/constants/graphRefMenu'
import { GRAPH_PAGES } from '@/constants/graphPages'
import { useRepositoryStore } from '@/stores/repository'

const props = withDefaults(defineProps<{ now: number; query?: string; selectedWorktree?: string | null; revealTarget?: GraphRevealTarget | null }>(), { query: '', selectedWorktree: null, revealTarget: null })
const emit = defineEmits<{ inspectWorktree: [path: string]; select: [sha: string] }>()
const store = useRepositoryStore()
const navigation = useRepositoryNavigation()
const refOperationPending = ref(false)
const refOperationError = ref<string | null>(null)
let refScopeEpoch = 0
const refContextKey = computed(() => JSON.stringify([store.activeTabId, store.repoPath, store.loadGeneration]))
const refWorktrees = computed(() => store.worktreeRows.map(row => ({ path: row.worktree.path, branchName: row.worktree.branchName })))
const refActionPending = computed(() => refOperationPending.value || store.branchCheckoutPending || store.loadState !== 'ready'
  || store.worktreeMutationPending || Object.values(store.stagingPending).some(Boolean))
const refActionError = computed(() => refOperationError.value ?? store.branchCheckoutError?.message ?? null)
watch([() => store.activeTabId, () => store.repoPath], () => {
  refScopeEpoch += 1
  refOperationPending.value = false
  refOperationError.value = null
})
async function actOnRef(request: GraphRefRequest, action: 'switch' | 'openWorktree'): Promise<void> {
  if (refActionPending.value) return
  if (request.repositoryKey !== store.repoPath || request.contextKey !== refContextKey.value) return
  if (store.worktreeLoadState !== 'ready') { refOperationError.value = GRAPH_REF_MENU_COPY.worktreesLoading; return }
  const entry = resolveGraphRefEntry(request, store.refsBySha.get(request.sha) ?? [], refWorktrees.value)
  if (entry === null || entry.action !== action) { refOperationError.value = GRAPH_REF_MENU_COPY.unavailable; return }
  const epoch = refScopeEpoch
  refOperationPending.value = true
  refOperationError.value = null
  try {
    if (action === 'openWorktree' && entry.worktreePath !== null) {
      await navigation.openPath(entry.worktreePath)
    } else if (action === 'switch' && await store.checkoutBranch(entry.fullName)) {
      if (epoch !== refScopeEpoch || store.currentBranch?.fullName !== entry.fullName) return
      onSelect(store.currentBranch.targetSha)
    }
  } catch (reason: unknown) {
    if (epoch === refScopeEpoch) refOperationError.value = reason instanceof Error ? reason.message : GRAPH_REF_MENU_COPY.failed
  } finally {
    if (epoch === refScopeEpoch) refOperationPending.value = false
  }
}
const pages = useGraphPages()
const missingReveal = computed(() => {
  const target = props.revealTarget
  return target?.kind === 'commit' && !store.commitGraph.some(node => node.sha === target.sha) ? target.sha : null
})
async function locate(): Promise<void> {
  const target = missingReveal.value
  if (target !== null && await pages.loadMore(target)) {
    if (props.revealTarget?.kind === 'commit' && props.revealTarget.sha === target) void store.selectCommit(target)
  }
}
const { commitGraph, refsBySha, selectedSha, loadState, status, repoPath, worktreeRows, worktreeLoadState, stagingError } = storeToRefs(store)
const { widths, requiredRail, availableWidth, resize } = useGraphColumns()
const panelRef = ref<HTMLElement | null>(null)
let resizeObserver: ResizeObserver | null = null
const scrollbarWidth = ref(0)
const overflowLanes = ref(0)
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
    <div class="flex shrink-0 items-center gap-gc-8 border-b border-bd px-gc-8 text-gc-12">
      <button v-if="pages.more.value" :disabled="pages.busy.value || loadState !== 'ready'" @click="pages.loadMore()">{{ GRAPH_PAGES.more }}</button>
      <button v-if="pages.busy.value" @click="pages.cancel()">{{ GRAPH_PAGES.cancel }}</button>
      <button v-if="missingReveal !== null" :disabled="pages.busy.value || loadState !== 'ready'" @click="locate">{{ GRAPH_PAGES.locate }}</button>
      <GcTooltip v-if="overflowLanes > 0" v-slot="{ describedBy }" :text="COMMIT_GRAPH_OVERFLOW_COPY.explanation">
        <span tabindex="0" data-graph-overflow-summary :aria-describedby="describedBy" class="whitespace-nowrap text-amber">◇ {{ COMMIT_GRAPH_OVERFLOW_COPY.count(overflowLanes) }}</span>
      </GcTooltip>
      <span v-if="pages.message.value" role="status">{{ pages.message.value }}</span>
      <button v-if="pages.error.value" :disabled="pages.busy.value || loadState !== 'ready'" @click="pages.restart">{{ GRAPH_PAGES.restart }}</button>
      <span v-if="pages.error.value" role="alert" class="text-red">{{ pages.error.value }}</span>
    </div>
    <div class="flex min-h-0 flex-1 flex-col" :style="{ minWidth: `${graphMinimumWidth(widths) + scrollbarWidth}px` }">
      <GcCommitGraphHeader :widths="widths" :required-rail="requiredRail" :style="{ marginRight: `${scrollbarWidth}px` }" @resize="resize" />
      <GcCommitGraphView class="min-h-0 flex-1">
        <GcCommitGraphList :commits="commitGraph" :refs-by-sha="refsBySha" :selected-sha="selectedSha" :now="now" :query="query"
          :repository-key="repoPath" :context-key="refContextKey" :worktree-branches="refWorktrees" :ref-action-pending="refActionPending" :ref-action-error="refActionError"
          @switch-ref="actOnRef($event, 'switch')" @open-ref-worktree="actOnRef($event, 'openWorktree')"
          :reveal-target="revealTarget" :worktrees="worktrees" :selected-worktree="selectedWorktree" :widths="widths" class="min-h-0 flex-1"
          @select="onSelect" @inspect-worktree="emit('inspectWorktree', $event)" @rail-width="requiredRail = $event" @scrollbar-width="scrollbarWidth = $event" @overflow-lanes="overflowLanes = $event" />
      </GcCommitGraphView>
    </div>
  </section>
</template>
