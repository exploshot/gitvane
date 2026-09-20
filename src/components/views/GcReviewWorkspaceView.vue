<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcStackReviewNavigation from '@/components/molecules/GcStackReviewNavigation.vue'
import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import GcReviewAnalysisDiff from '@/components/organisms/GcReviewAnalysisDiff.vue'
import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import { useReviewKeyboard } from '@/composables/useReviewKeyboard'
import { useProvidersStore } from '@/stores/providers'
import { useReviewTabsStore, REVIEW_TAB_COPY } from '@/stores/reviewTabs'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useWorkspaceStore } from '@/stores/workspace'
import { useShellStore } from '@/stores/shell'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import type { ReviewAnchor, ReviewPriority, ReviewStack } from '@/types/generated/bindings'
import { PROVIDER_COPY } from '@/constants/providers'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import type { ReviewMode } from '@/constants/reviewAnalysis'
const workspace = useWorkspaceStore()
const providers = useProvidersStore()
const reviews = useReviewTabsStore()
const drafts = useReviewDraftsStore()
const shell = useShellStore()
const analysis = useReviewAnalysisStore()
const selectedAnchor = ref<ReviewAnchor | null>(null)
const selectedStackId = ref<string | null>(null)
const recovering = ref(false)
const constellation = ref<InstanceType<typeof GcReviewConstellation> | null>(null)
const showAnalysis = computed(() => analysis.active.analysis !== null || analysis.active.error !== null
  || analysis.active.loading || analysis.active.analyzing)
const tab = computed(() => workspace.activeTab?.kind === 'review' ? workspace.activeTab : null)
const record = computed(() => tab.value === null ? null : reviews.records[tab.value.id] ?? null)
const account = computed(() => providers.accounts.find(account => account.connectionId === tab.value?.review.connectionId))
const draft = computed(() => reviews.draft(tab.value?.id ?? ''))
const pageTitle = computed(() => tab.value?.label ?? PROVIDER_COPY.review)
const draftNotice = computed(() => drafts.isDurable(tab.value?.id ?? '') ? REVIEW_DRAFT_COPY.persisted : REVIEW_DRAFT_COPY.unavailable)
const mode = computed<ReviewMode>(() => record.value?.section === 'constellation' ? 'constellation' : 'files')
const canAnalyze = computed(() => analysis.active.analysis === null && !analysis.active.loading && !analysis.active.analyzing)
const canRecover = computed(() => analysis.active.recovery === 'syncAndRetry')
const priorityByPath = computed<Readonly<Record<string, ReviewPriority>>>(() => {
  const priorities: Record<string, ReviewPriority> = {}
  for (const file of analysis.active.analysis?.files ?? []) {
    priorities[file.path] = file.reviewPriority
    if (file.previousPath !== null) priorities[file.previousPath] = file.reviewPriority
  }
  return priorities
})
function back(): void { shell.navigate({ view: 'pullRequests', surface: shell.repositorySurface }) }
function load(): void { if (tab.value) void reviews.load(tab.value.id) }
function loadAnalysis(): void {
  if (!tab.value) return
  void analysis.load(tab.value.review, record.value?.detail?.request.headOid ?? null)
}
function analyze(): void {
  const review = tab.value?.review
  const headOid = record.value?.detail?.request.headOid
  if (review && headOid) void analysis.analyze(review, headOid)
}
async function recover(): Promise<void> {
  const current = tab.value
  if (current === null || recovering.value) return
  recovering.value = true
  try {
    if (!await reviews.sync(current.id)) return
    await reviews.load(current.id)
    const headOid = reviews.records[current.id]?.detail?.request.headOid
    if (headOid !== undefined) await analysis.analyze(current.review, headOid)
  } finally { recovering.value = false }
}
function setMode(next: ReviewMode): void {
  if (record.value) record.value.section = next
}
function selectStack(stack: ReviewStack): void {
  selectedStackId.value = selectedStackId.value === stack.id ? null : stack.id
}
function selectAnchor(anchor: ReviewAnchor): void {
  if (!record.value) return
  record.value.selectedPath = anchor.filePath
  selectedAnchor.value = anchor
  const file = analysis.active.analysis?.files.find((candidate) => candidate.path === anchor.filePath || candidate.previousPath === anchor.filePath)
  if (file !== undefined) void analysis.selectAnchor(anchor, file.id)
}
function selectFileAnchor(anchor: ReviewAnchor): void {
  if (record.value) record.value.section = 'files'
  selectAnchor(anchor)
}
useReviewKeyboard({
  setMode,
  nextStep: () => constellation.value?.nextStep(),
  previousStep: () => constellation.value?.previousStep(),
  nextFile: () => constellation.value?.nextFile(),
  previousFile: () => constellation.value?.previousFile(),
  enabled: () => record.value !== null,
})
onMounted(() => { if (!providers.accounts.length && !providers.accountsLoading) void providers.loadAccounts() })
watch(() => [tab.value?.id, account.value?.connectionId, providers.accountsLoading], () => {
  if (providers.accountsLoading || !record.value || !tab.value) return
  if (!account.value || (!record.value.detail && !record.value.busy)) load()
}, { immediate: true })
watch(() => [tab.value?.id, record.value?.section, record.value?.detail?.files.nextCursor] as const, ([id, section, cursor]) => {
  if (id !== undefined && section === 'files' && cursor !== null && cursor !== undefined) void reviews.autoPageFiles(id)
}, { immediate: true })
watch(() => [tab.value?.id, record.value?.detail?.request.headOid], loadAnalysis, { immediate: true })
watch(() => record.value?.detail?.request.headOid, () => {
  selectedAnchor.value = null
  selectedStackId.value = null
})
</script>
<template>
  <div class="review-workspace">
    <h1 class="page-heading">{{ pageTitle }}</h1>
    <div v-if="tab && record" class="review-content">
      <GcCard v-if="!account || record.error" class="recovery" role="alert">
        <p>{{ !account ? REVIEW_TAB_COPY.unavailable : record.error }}</p>
        <GcButton @click="back">{{ REVIEW_TAB_COPY.accounts }}</GcButton>
        <GcButton :disabled="record.busy || providers.accountsLoading" @click="load">{{ REVIEW_TAB_COPY.retry }}</GcButton>
      </GcCard>
      <p v-if="record.busy || providers.accountsLoading" role="status">{{ PROVIDER_COPY.loading }}</p>
      <template v-if="record.detail && account">
        <GcReviewHeader :detail="record.detail" :mode="mode"
          :plan-ready="analysis.active.analysis !== null" :working="analysis.active.loading || analysis.active.analyzing"
          :busy="record.busy" :submitting="record.submitting" :draft-notice="draftNotice"
          :can-analyze="canAnalyze" :analyzing="analysis.active.analyzing"
          :can-recover="canRecover" :recovering="recovering"
          @back="back" @refresh="load" @analyze="analyze" @recover="recover" @update:mode="setMode" />
        <div class="review-workspace-main">
          <GcProviderReview :key="tab.id" :id="tab.id" :detail="record.detail" :kind="account.kind"
            :draft="draft.body" :action="draft.action" :busy="record.busy" :submitting="record.submitting" :receipt="record.receipt"
            :section="record.section" :selected-path="record.selectedPath" :selected-anchor="selectedAnchor"
            :local-analysis-mode="analysis.selectedAnchor !== null" :priority-by-path="priorityByPath"
            :files-page-error="record.filesPageError" :files-auto-paging="record.filesAutoPaging"
            @section="record.section = $event" @selected-path="record.selectedPath = $event"
            @draft="reviews.setDraft(tab.id, { body: $event })" @action="reviews.setDraft(tab.id, { action: $event })"
            @more="reviews.more(tab.id, $event)" @submit="reviews.submit(tab.id)" @retry-files-page="reviews.retryFilesAutoPage(tab.id)">
            <template #stack-navigation><GcStackReviewNavigation :id="tab.id" :disabled="record.busy || record.submitting" /></template>
            <template #constellation>
              <GcReviewConstellation ref="constellation"
                :analysis="analysis.active.analysis" :density="analysis.active.density"
                :expanded-nodes="analysis.active.expandedNodes" :error="analysis.active.error"
                :loading="analysis.active.loading" :analyzing="analysis.active.analyzing"
                :can-recover="canRecover" :recovering="recovering"
                :selected-stack-id="selectedStackId"
                @select-anchor="selectAnchor" @set-density="analysis.updateDensity"
                @set-node-expanded="analysis.updateNodeExpanded" @select-stack="selectStack"
                @analyze="analyze" @recover="recover"
              />
            </template>
          </GcProviderReview>
          <GcReviewAnalysisPanel v-if="showAnalysis && mode === 'files'"
            :analysis="analysis.active.analysis" :density="analysis.active.density"
            :expanded-nodes="analysis.active.expandedNodes" :error="analysis.active.error"
            :loading="analysis.active.loading" :analyzing="analysis.active.analyzing"
            :selected-stack-id="selectedStackId" :selected-anchor="analysis.selectedAnchor"
            @analyze="analyze" @select-anchor="selectFileAnchor" @set-density="analysis.updateDensity"
            @set-node-expanded="analysis.updateNodeExpanded" @select-stack="selectStack"
          />
          <GcReviewAnalysisDiff v-if="analysis.selectedAnchor !== null"
            :diff="analysis.selectedDiff" :anchor="analysis.selectedAnchor"
            :loading="analysis.diffLoading" :error="analysis.diffError"
          />
        </div>
      </template>
    </div>
    <GcCard v-else><GcButton @click="back">{{ PROVIDER_COPY.back }}</GcButton></GcCard>
  </div>
</template>
<style scoped>
.review-workspace { display: flex; flex-direction: column; height: 100%; min-height: 0; }
.page-heading { position: absolute; width: var(--gc-size-1); height: var(--gc-size-1); overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
.review-content { min-height: 0; overflow: hidden; display: flex; flex: 1; flex-direction: column; gap: var(--gc-island-gap); }
.review-workspace-main { display: flex; min-width: 0; min-height: 0; flex: 1; gap: var(--gc-island-gap); overflow: hidden; }
.recovery { padding: var(--gc-size-16); }
@media (max-width: 760px) { .review-workspace-main { flex-direction: column; overflow: auto; } }
</style>
