<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcWorkspaceToolbar from '@/components/molecules/GcWorkspaceToolbar.vue'
import GcStackReviewNavigation from '@/components/molecules/GcStackReviewNavigation.vue'
import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import { useProvidersStore } from '@/stores/providers'
import { useReviewTabsStore, REVIEW_TAB_COPY } from '@/stores/reviewTabs'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useWorkspaceStore } from '@/stores/workspace'
import { useShellStore } from '@/stores/shell'
import { PROVIDER_COPY } from '@/constants/providers'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
const workspace = useWorkspaceStore()
const providers = useProvidersStore()
const reviews = useReviewTabsStore()
const drafts = useReviewDraftsStore()
const shell = useShellStore()
const tab = computed(() => workspace.activeTab?.kind === 'review' ? workspace.activeTab : null)
const record = computed(() => tab.value === null ? null : reviews.records[tab.value.id] ?? null)
const account = computed(() => providers.accounts.find(account => account.connectionId === tab.value?.review.connectionId))
const draft = computed(() => reviews.draft(tab.value?.id ?? ''))
const draftNotice = computed(() => drafts.isDurable(tab.value?.id ?? '') ? REVIEW_DRAFT_COPY.persisted : REVIEW_DRAFT_COPY.unavailable)
const panel = ref<InstanceType<typeof GcProviderReview> | null>(null)
function back(): void { shell.navigate({ view: 'pullRequests', surface: shell.repositorySurface }) }
function load(): void { if (tab.value) void reviews.load(tab.value.id) }
onMounted(() => { if (!providers.accounts.length && !providers.accountsLoading) void providers.loadAccounts() })
watch(() => [tab.value?.id, account.value?.connectionId, providers.accountsLoading], () => {
  if (providers.accountsLoading || !record.value || !tab.value) return
  if (!account.value || (!record.value.detail && !record.value.busy)) load()
}, { immediate: true })
</script>
<template>
  <div class="review-workspace" v-if="tab && record">
    <GcWorkspaceToolbar><h1>{{ tab.label }}</h1><span v-if="record.detail" class="branches">{{ record.detail.request.sourceBranch }} → {{ record.detail.request.targetBranch }}</span><div class="actions"><GcButton @click="panel?.showSection('checks')">{{ PROVIDER_COPY.checks }}</GcButton><GcButton @click="panel?.showSection('comments')">{{ PROVIDER_COPY.comments }}</GcButton><GcButton @click="panel?.focusReview()">{{ PROVIDER_COPY.review }}</GcButton></div></GcWorkspaceToolbar>
    <div class="review-content">
      <p class="draft-notice" role="note">{{ draftNotice }}</p>
      <GcCard v-if="!account || record.error" class="recovery" role="alert">
        <p>{{ !account ? REVIEW_TAB_COPY.unavailable : record.error }}</p>
        <GcButton @click="back">{{ REVIEW_TAB_COPY.accounts }}</GcButton>
        <GcButton :disabled="record.busy || providers.accountsLoading" @click="load">{{ REVIEW_TAB_COPY.retry }}</GcButton>
      </GcCard>
      <p v-if="record.busy || providers.accountsLoading" role="status">{{ PROVIDER_COPY.loading }}</p>
      <GcProviderReview v-if="record.detail && account" :key="tab.id" ref="panel" :id="tab.id" :detail="record.detail" :kind="account.kind"
        :draft="draft.body" :action="draft.action" :busy="record.busy" :submitting="record.submitting" :receipt="record.receipt"
        :section="record.section" :selected-path="record.selectedPath"
        @section="record.section = $event" @selected-path="record.selectedPath = $event"
        @draft="reviews.setDraft(tab.id, { body: $event })" @action="reviews.setDraft(tab.id, { action: $event })"
        @more="reviews.more(tab.id, $event)" @submit="reviews.submit(tab.id)" @refresh="load" @back="back">
        <template #stack-navigation><GcStackReviewNavigation :id="tab.id" :disabled="record.busy || record.submitting" /></template>
      </GcProviderReview>
    </div>
  </div>
  <GcCard v-else><GcButton @click="back">{{ PROVIDER_COPY.back }}</GcButton></GcCard>
</template>
<style scoped>
.review-workspace { display: flex; flex-direction: column; height: 100%; min-height: 0; gap: var(--gc-island-gap); }
.review-content { min-height: 0; overflow: auto; display: flex; flex-direction: column; gap: var(--gc-island-gap); }
h1 { font-size: 14px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.branches { color: var(--gc-tx2); font-size: var(--gc-size-12); white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.actions { display: flex; gap: 8px; margin-left: auto; }
.draft-notice { padding: 8px 12px; color: var(--gc-tx3); font-size: 12px; }
.recovery { padding: 16px; }
</style>
