<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, nextTick } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import {
  PR_DASHBOARD_COPY,
  PR_LIST_OVERSCAN_ROWS,
  PR_REVIEW_DECISION_COPY,
  PR_REVIEW_DECISION_TONE,
  PR_ROW_HEIGHT_PX,
  PR_SHORT_OID_LENGTH,
  PR_UNKNOWN_AUTHOR_INITIALS,
  PR_UNKNOWN_AUTHOR_LABEL,
} from '@/constants/pullRequestDashboard'
import { INITIALS_LENGTH } from '@/constants/repositoryView'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import type { NormalizedPullRequest } from '@/types/generated/bindings'

const store = usePullRequestDashboardStore()
const { displayItems, selectedIndex, emptyState, repository, viewRows, truncated, hasMore, syncState } = storeToRefs(store)
useBackgroundStatusTask({ kind: 'component-progress', active: () => store.loadState === 'loading',
  subject: () => PR_DASHBOARD_COPY.loading, identityKey: () => repository.value?.remoteId ?? null,
  failure: () => store.listError })

const items = computed(() => displayItems.value)
const { containerRef, visibleItems, range, totalHeightPx, onScroll, scrollTo } = useFixedRowVirtualizer(
  items, PR_ROW_HEIGHT_PX, PR_LIST_OVERSCAN_ROWS,
)

function authorInitials(author: string | null): string {
  if (author === null) return PR_UNKNOWN_AUTHOR_INITIALS
  const words = author.trim().split(/\s+/).filter(word => word.length > 0)
  const first = words.at(0)
  if (first === undefined) return PR_UNKNOWN_AUTHOR_INITIALS
  const last = words.length > 1 ? words.at(-1) : undefined
  const letters = last === undefined ? first.slice(0, INITIALS_LENGTH) : `${first.charAt(0)}${last.charAt(0)}`
  return letters.toUpperCase()
}

function authorLabel(author: string | null): string {
  return author ?? PR_UNKNOWN_AUTHOR_LABEL
}

function shortOid(oid: string): string {
  return oid.slice(0, PR_SHORT_OID_LENGTH)
}

function openReview(pr: NormalizedPullRequest): void {
  const repo = repository.value
  if (repo === null) return
  const viewRow = viewRows.value.find(row => row.pullRequest.id === pr.id)
  const remoteId = viewRow?.repositoryRemoteId ?? repo.remoteId
  const fullPath = viewRow?.repositoryFullPath ?? repo.fullPath
  useWorkspaceStore().openReviewTab({ connectionId: repo.connectionId, remoteId, fullPath, number: pr.number }, `#${pr.number} ${pr.title}`)
  useShellStore().navigate({ view: 'review', surface: useShellStore().repositorySurface })
}

async function focusSelected(index: number): Promise<void> {
  const container = containerRef.value
  const item = items.value[index]
  if (container === null || item === undefined) return
  const top = index * PR_ROW_HEIGHT_PX
  if (top < container.scrollTop) scrollTo(top)
  else if (top + PR_ROW_HEIGHT_PX > container.scrollTop + container.clientHeight) scrollTo(top + PR_ROW_HEIGHT_PX - container.clientHeight)
  await nextTick()
  container.querySelector<HTMLButtonElement>(`[data-pr-id="${CSS.escape(item.id)}"]`)?.focus()
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === 'ArrowDown') {
    event.preventDefault()
    store.selectNext()
    void focusSelected(store.selectedIndex)
  } else if (event.key === 'ArrowUp') {
    event.preventDefault()
    store.selectPrevious()
    void focusSelected(store.selectedIndex)
  } else if (event.key === 'Enter') {
    const item = store.selectedItem
    if (item !== null) {
      event.preventDefault()
      openReview(item)
    }
  }
}
</script>

<template>
  <div class="pr-list" data-ui="pull-request-list">
    <GcEmptyState v-if="emptyState === 'syncUnsupported'" icon="warning" :line="PR_DASHBOARD_COPY.syncUnsupported" :detail="PR_DASHBOARD_COPY.syncUnsupportedDetail" />
    <GcEmptyState v-else-if="emptyState === 'offline'" icon="warning" :line="PR_DASHBOARD_COPY.offline" :detail="PR_DASHBOARD_COPY.offlineDetail" />
    <GcEmptyState v-else-if="emptyState === 'syncError'" icon="failed" :line="repository === null ? PR_DASHBOARD_COPY.syncError : PR_DASHBOARD_COPY.syncErrorFor(repository.fullPath)" :detail="PR_DASHBOARD_COPY.syncErrorDetail">
      <GcButton class="mt-gc-8" data-ui="pull-request-list.retry-sync" :disabled="syncState === 'syncing'" @click="store.refresh()">{{ PR_DASHBOARD_COPY.retrySync }}</GcButton>
    </GcEmptyState>
    <GcEmptyState v-else-if="emptyState === 'listError'" icon="failed" :line="PR_DASHBOARD_COPY.listError" :detail="PR_DASHBOARD_COPY.listErrorDetail" />
    <div v-else-if="emptyState === 'loading'" />
    <GcEmptyState v-else-if="emptyState === 'noOpenPrs'" icon="pullRequests" :line="PR_DASHBOARD_COPY.noOpenPrs" :detail="PR_DASHBOARD_COPY.noOpenPrsDetail" />
    <GcEmptyState v-else-if="emptyState === 'filteredOut'" icon="search" :line="PR_DASHBOARD_COPY.filteredOut" :detail="PR_DASHBOARD_COPY.filteredOutDetail" />
    <template v-else>
      <p v-if="truncated" role="status" class="border-b border-bd px-gc-14 py-gc-8 text-gc-10_5 text-tx3">{{ PR_DASHBOARD_COPY.truncated }}</p>
      <div
        ref="containerRef"
        data-ui="pull-request-scroll"
        role="listbox"
        class="relative flex-1 overflow-y-auto focus-visible:outline focus-visible:outline-ac"
        tabindex="-1"
        @scroll="onScroll"
        @keydown="onKeydown"
      >
        <div role="presentation" class="relative" :style="{ height: `${totalHeightPx}px` }">
          <button
            v-for="(pr, index) in visibleItems"
            :key="pr.id"
            type="button"
            role="option"
            :data-pr-id="pr.id"
            :aria-selected="range.first + index === selectedIndex"
            :aria-setsize="displayItems.length"
            :aria-posinset="range.first + index + 1"
            :tabindex="range.first + index === selectedIndex ? 0 : -1"
            class="absolute inset-x-0 flex items-center gap-gc-10 border-b border-bd px-gc-14 text-left focus-visible:outline focus-visible:outline-ac hover:bg-elev"
            :class="range.first + index === selectedIndex ? 'bg-acbg' : ''"
            :style="{ top: `${(range.first + index) * PR_ROW_HEIGHT_PX}px`, height: `${PR_ROW_HEIGHT_PX}px` }"
            @click="store.selectIndex(range.first + index); openReview(pr)"
          >
            <span class="w-gc-56 shrink-0 font-mono text-gc-11_5 text-tx3">#{{ pr.number }}</span>
            <GcUserAvatar :initials="authorInitials(pr.author)" :label="authorLabel(pr.author)" size="row" />
            <span class="min-w-0 flex-1 truncate text-gc-12" :title="pr.title">{{ pr.title }}</span>
            <!-- see NGG-228: OIDs remain the branch fallback -->
            <span class="flex shrink-0 items-center gap-gc-5">
              <GcBranchChip :name="pr.display.headBranch ?? shortOid(pr.headOid)" />
              <template v-if="pr.display.baseBranch !== null || pr.baseOid !== null">
                <span class="text-tx3">&rarr;</span>
                <GcBranchChip v-if="pr.display.baseBranch !== null" :name="pr.display.baseBranch" />
                <GcBranchChip v-else-if="pr.baseOid !== null" :name="shortOid(pr.baseOid)" />
              </template>
            </span>
            <!-- see NGG-228: missing comment counts stay unavailable -->
            <GcStatusPill v-if="pr.display.draft === true" tone="draft" :label="PR_DASHBOARD_COPY.draft" />
            <span v-if="pr.display.commentCount !== null" class="shrink-0 text-gc-10_5 text-tx3">{{ PR_DASHBOARD_COPY.comments(pr.display.commentCount) }}</span>
            <GcStatusPill
              v-if="pr.reviewDecision !== null"
              class="shrink-0"
              :tone="PR_REVIEW_DECISION_TONE[pr.reviewDecision]"
              :label="PR_REVIEW_DECISION_COPY[pr.reviewDecision]"
            />
          </button>
        </div>
      </div>
      <button v-if="hasMore" type="button" class="border-t border-bd px-gc-14 py-gc-10 text-gc-12 text-ac2" @click="store.loadMore()">{{ PR_DASHBOARD_COPY.loadMore }}</button>
    </template>
  </div>
</template>

<style scoped>
.pr-list {
  display: flex;
  flex-direction: column;
  min-height: 0;
  flex: 1;
}
</style>
