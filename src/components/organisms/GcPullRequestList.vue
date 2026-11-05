<script setup lang="ts">
import GcOidToken from '@/components/atoms/GcOidToken.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { storeToRefs } from 'pinia'
import { computed, inject, nextTick, onScopeDispose, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import GcBranchChip from '@/components/molecules/GcBranchChip.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcListRow from '@/components/molecules/GcListRow.vue'
import GcIssueText from '@/components/molecules/GcIssueText.vue'
import { ISSUE_HOVER_CONTEXT } from '@/composables/issueHoverContext'
import type { IssueHoverScope } from '@/composables/useIssueHovercard'
import { useFixedRowVirtualizer } from '@/composables/useFixedRowVirtualizer'
import { useStoreStatusTask } from '@/composables/useBackgroundStatusTask'
import { useClock } from '@/composables/useClock'
import { relativeShort } from '@/composables/useRelativeTime'
import {
  PR_DASHBOARD_COPY,
  PR_DASHBOARD_ROW_HEIGHT_PX,
  PR_FILTER_LABEL,
  PR_LIST_OVERSCAN_ROWS,
  PR_REVIEW_DECISION_COPY,
  PR_REVIEW_DECISION_TONE,
  PR_STATE_COPY,
  PR_STATE_TONE,
  PR_UNKNOWN_AUTHOR_INITIALS,
  PR_UNKNOWN_AUTHOR_LABEL,
} from '@/constants/pullRequestDashboard'
import { INITIALS_LENGTH } from '@/constants/repositoryView'
import { usePullRequestDashboardStore } from '@/stores/pullRequestDashboard'
import { useIssueHoverScopesStore } from '@/stores/issueHoverScopes'
import { useIssueTrackerStore } from '@/stores/issueTracker'
import { useProvidersStore } from '@/stores/providers'
import { useRepositoryStore } from '@/stores/repository'
import { useSettingsStore } from '@/stores/settings'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import type { NormalizedPullRequest } from '@/types/generated/bindings'

const store = usePullRequestDashboardStore()
const { displayItems, selectedIndex, emptyState, repository, viewRows, hasMore, filter } = storeToRefs(store)
const settings = useSettingsStore()
const now = useClock()
const previewId = ref<string | null>(null)
watch(() => [repository.value?.connectionId, repository.value?.remoteId], () => { previewId.value = null })
useStoreStatusTask({ kind: 'component-progress', active: () => store.loadState === 'loading',
  subject: () => PR_DASHBOARD_COPY.loading, identityKey: () => repository.value?.remoteId ?? null,
  failure: () => store.listError, publishMessage: false })

const items = computed(() => displayItems.value)
const rowHeightPx = computed(() => PR_DASHBOARD_ROW_HEIGHT_PX[settings.density])
const selectedPreview = computed(() => items.value.find(item => item.id === previewId.value) ?? null)
const filterLabel = computed(() => PR_FILTER_LABEL[filter.value])
const { containerRef, visibleItems, range, totalHeightPx, onScroll, scrollTo } = useFixedRowVirtualizer(
  items, rowHeightPx, PR_LIST_OVERSCAN_ROWS,
)
const workspace = useWorkspaceStore()
const localRepository = useRepositoryStore()
const providers = useProvidersStore()
const issueTracker = useIssueTrackerStore()
const issueHover = inject(ISSUE_HOVER_CONTEXT, null)
const issueScopes = useIssueHoverScopesStore()
const issueRepositoryPaths = computed(() => [...new Set(workspace.tabs.flatMap(tab =>
  tab.kind === 'repository' && tab.available && tab.repoPath !== null ? [tab.repoPath] : []))])
const savedIssueRows = computed(() => {
  const account = providers.accounts.find(candidate => candidate.providerAccountId === store.activeView?.accountId)
  if (account === undefined) return []
  return visibleItems.value.flatMap(pr => {
    const row = viewRows.value.find(candidate => candidate.pullRequest.id === pr.id)
    return row === undefined ? [] : [{ ...row, connectionId: account.connectionId }]
  })
})
const issueScopeIdentity = computed(() => JSON.stringify([workspace.activeTabId, issueRepositoryPaths.value,
  store.activeView, store.generation, localRepository.loadGeneration, issueTracker.revision,
  providers.accounts.map(account => [account.connectionId, account.providerAccountId]), providers.accountRestorationRevision]))
watch([savedIssueRows, issueScopeIdentity], () => {
  if (issueHover === null) return
  void issueScopes.ensure(savedIssueRows.value, null, issueRepositoryPaths.value, issueScopeIdentity.value, 'repository')
}, { immediate: true, flush: 'sync' })
onScopeDispose(() => issueScopes.clear())

function issueScope(pr: NormalizedPullRequest): IssueHoverScope | null | undefined {
  if (store.activeView === null) return undefined
  const row = savedIssueRows.value.find(candidate => candidate.pullRequest.id === pr.id)
  return row === undefined ? null : issueScopes.provider(row)
}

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

function activityLabel(updatedAt: number | null): string {
  return updatedAt === null ? '' : PR_DASHBOARD_COPY.updated(relativeShort(updatedAt, now.value))
}

function checksLabel(pr: NormalizedPullRequest): string {
  const display = pr.display
  if (display.ciRollup !== null) return display.ciRollup
  if (display.ciSuccessCount !== null && display.ciFailureCount !== null && display.ciPendingCount !== null) {
    return PR_DASHBOARD_COPY.checksSummary(display.ciSuccessCount, display.ciFailureCount, display.ciPendingCount)
  }
  return ''
}

function selectPreview(index: number): void {
  store.selectIndex(index)
  previewId.value = store.selectedItem?.id ?? null
}

function openReview(pr: NormalizedPullRequest): void {
  const repo = repository.value
  if (repo === null) return
  const viewRow = viewRows.value.find(row => row.pullRequest.id === pr.id)
  if (store.activeView !== null && viewRow === undefined) return
  const remoteId = viewRow?.repositoryRemoteId ?? repo.remoteId
  const fullPath = viewRow?.repositoryFullPath ?? repo.fullPath
  useWorkspaceStore().openReviewTab({ connectionId: repo.connectionId, remoteId, fullPath, number: pr.number }, `#${pr.number} ${pr.title}`)
  useShellStore().navigate({ view: 'review', surface: useShellStore().repositorySurface })
}

async function focusSelected(index: number): Promise<void> {
  const container = containerRef.value
  const item = items.value[index]
  if (container === null || item === undefined) return
  const top = index * rowHeightPx.value
  if (top < container.scrollTop) scrollTo(top)
  else if (top + rowHeightPx.value > container.scrollTop + container.clientHeight) scrollTo(top + rowHeightPx.value - container.clientHeight)
  await nextTick()
  container.querySelector<HTMLElement>(`[data-pr-id="${CSS.escape(item.id)}"]`)?.focus()
}

function onKeydown(event: KeyboardEvent): void {
  if (event.key === 'ArrowDown') {
    event.preventDefault()
    store.selectNext()
    previewId.value = store.selectedItem?.id ?? null
    void focusSelected(store.selectedIndex)
  } else if (event.key === 'ArrowUp') {
    event.preventDefault()
    store.selectPrevious()
    previewId.value = store.selectedItem?.id ?? null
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
    <div v-if="emptyState === 'syncUnsupported' || emptyState === 'offline'" />
    <div v-else-if="emptyState === 'syncError'" />
    <div v-else-if="emptyState === 'listError'" />
    <div v-else-if="emptyState === 'loading'" />
    <GcEmptyState v-else-if="emptyState === 'noOpenPrs'" icon="pullRequests" :line="PR_DASHBOARD_COPY.noOpenPrs" :detail="PR_DASHBOARD_COPY.noOpenPrsDetail(filterLabel)">
      <GcButton v-if="filter !== 'all'" class="mt-gc-8" data-ui="pull-request-list.show-all" @click="store.setFilter('all')">{{ PR_DASHBOARD_COPY.showAllStates }}</GcButton>
    </GcEmptyState>
    <GcEmptyState v-else-if="emptyState === 'filteredOut'" icon="search" :line="PR_DASHBOARD_COPY.filteredOut" :detail="PR_DASHBOARD_COPY.filteredOutDetail" />
    <template v-else>
      <div class="flex min-h-0 min-w-0 flex-1 max-md:flex-col">
      <div
        ref="containerRef"
        data-ui="pull-request-scroll"
        data-issue-prefetch-root
        role="listbox"
        class="relative min-w-0 flex-1 overflow-y-auto focus-visible:outline focus-visible:outline-ac"
        tabindex="-1"
        @scroll="onScroll"
        @keydown="onKeydown"
      >
        <div role="presentation" class="relative" :style="{ height: `${totalHeightPx}px` }">
          <GcListRow :full-title="pr.title" as="div"
            v-for="(pr, index) in visibleItems"
            :key="pr.id"
            role="option"
            :data-pr-id="pr.id"
            :selected="pr.id === previewId"
            :aria-setsize="displayItems.length"
            :aria-posinset="range.first + index + 1"
            :tabindex="range.first + index === selectedIndex ? 0 : -1"
            layout="stacked"
            class="absolute inset-x-0 gap-gc-5 overflow-hidden"
            :style="{ top: `${(range.first + index) * rowHeightPx}px`, height: `${rowHeightPx}px` }"
            @click="selectPreview(range.first + index)"
          >
            <span class="flex min-w-0 items-center gap-gc-8">
              <span class="shrink-0 font-mono text-gc-11_5 text-tx3">#{{ pr.number }}</span>
              <span class="min-w-0 flex-1 truncate text-gc-12 font-semibold"><GcIssueText :text="pr.title" :scope="issueScope(pr)" /></span>
              <GcStatusPill v-if="pr.reviewDecision !== null" :tone="PR_REVIEW_DECISION_TONE[pr.reviewDecision]" :label="PR_REVIEW_DECISION_COPY[pr.reviewDecision]" />
              <GcStatusPill :tone="PR_STATE_TONE[pr.state]" :label="PR_STATE_COPY[pr.state]" />
            </span>
            <span class="flex min-w-0 items-center gap-gc-7 text-gc-11 text-tx3">
              <GcUserAvatar :initials="authorInitials(pr.author)" :label="authorLabel(pr.author)" size="row" />
              <span class="max-w-gc-96 truncate text-tx2">{{ authorLabel(pr.author) }}</span>
              <span class="shrink-0">{{ activityLabel(pr.providerUpdatedAt) }}</span>
              <span class="truncate">{{ checksLabel(pr) }}</span>
              <!-- see NGG-228: missing comment counts stay unavailable -->
              <GcStatusPill v-if="pr.display.draft === true" tone="neutral" :label="PR_DASHBOARD_COPY.draft" />
              <span v-if="pr.display.commentCount !== null" class="shrink-0">{{ PR_DASHBOARD_COPY.comments(pr.display.commentCount) }}</span>
            </span>
            <span class="flex min-w-0 items-center gap-gc-8 text-gc-10_5 text-tx3">
              <span class="flex min-w-0 items-center gap-gc-5">
                <GcBranchChip v-if="pr.display.headBranch !== null" :name="pr.display.headBranch" />
                <GcOidToken v-else :oid="pr.headOid" mode="compact" />
                <template v-if="pr.baseOid !== null">
                  <GcBranchChip v-if="pr.display.baseBranch !== null" :name="pr.display.baseBranch" />
                  <GcOidToken v-else :oid="pr.baseOid" mode="compact" />
                </template>
              </span>
              <GcStatusPill v-for="label in pr.labels ?? []" :key="label" tone="neutral" :label="label" class="max-w-gc-96" />
              <span v-if="pr.display.description !== null" class="min-w-0 truncate"><GcIssueText :text="pr.display.description" :scope="issueScope(pr)" /></span>
            </span>
          </GcListRow>
        </div>
      </div>
      <aside v-if="selectedPreview !== null" class="w-2/5 min-w-gc-280 max-w-md overflow-y-auto border-l border-bd bg-panel max-md:max-h-gc-260 max-md:w-full max-md:min-w-0 max-md:border-l-0 max-md:border-t" :aria-label="PR_DASHBOARD_COPY.preview" data-ui="pull-request-preview">
        <header class="flex items-start justify-between gap-gc-8 border-b border-bd p-gc-14">
          <div class="min-w-0"><p class="font-mono text-gc-11 text-tx3">#{{ selectedPreview.number }}</p><h2 class="break-words text-gc-13 font-semibold">{{ selectedPreview.title }}</h2></div>
          <GcButton size="micro" variant="ghost" type="button" class="text-tx3 hover:text-tx" @click="previewId = null">{{ PR_DASHBOARD_COPY.closePreview }}</GcButton>
        </header>
        <div class="flex flex-col gap-gc-14 p-gc-14 text-gc-11_5">
          <div class="flex flex-wrap items-center gap-gc-6"><GcStatusPill :tone="PR_STATE_TONE[selectedPreview.state]" :label="PR_STATE_COPY[selectedPreview.state]" /><span>{{ activityLabel(selectedPreview.providerUpdatedAt) }}</span></div>
          <p>{{ authorLabel(selectedPreview.author) }}</p>
          <section><GcSectionHeader variant="eyebrow" as="h3" :title="PR_DASHBOARD_COPY.description" class="mb-gc-4" /><p class="text-tx3">{{ selectedPreview.display.description ?? '' }}</p></section>
          <section><GcSectionHeader variant="eyebrow" as="h3" :title="PR_DASHBOARD_COPY.checks" class="mb-gc-4" /><p class="text-tx3">{{ checksLabel(selectedPreview) }}</p></section>
          <section><GcSectionHeader variant="eyebrow" as="h3" :title="PR_DASHBOARD_COPY.reviewers" class="mb-gc-4" /><p class="text-tx3">{{ selectedPreview.display.reviewers === null ? '' : selectedPreview.display.reviewers.map(reviewer => reviewer.login).join(', ') || PR_DASHBOARD_COPY.noReviewers }}</p><GcStatusPill v-if="selectedPreview.reviewDecision !== null" class="mt-gc-6" :tone="PR_REVIEW_DECISION_TONE[selectedPreview.reviewDecision]" :label="PR_REVIEW_DECISION_COPY[selectedPreview.reviewDecision]" /></section>
          <GcButton data-ui="pull-request-preview.open-review" @click="openReview(selectedPreview)">{{ PR_DASHBOARD_COPY.openReview }}</GcButton>
        </div>
      </aside>
      </div>
      <GcButton unstyled v-if="hasMore" type="button" class="border-t border-bd px-gc-14 py-gc-10 text-gc-12 text-ac2" @click="store.loadMore()">{{ PR_DASHBOARD_COPY.loadMore }}</GcButton>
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
