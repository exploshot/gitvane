<script setup lang="ts">
import { computed, ref } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcCredentialWaitingState from '@/components/molecules/GcCredentialWaitingState.vue'
import GcStackReviewNavigation from '@/components/organisms/GcStackReviewNavigation.vue'
import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import GcLocalReview from '@/components/organisms/GcLocalReview.vue'
import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import GcDependencyDetailPane from '@/components/organisms/GcDependencyDetailPane.vue'
import GcReviewDetailPane from '@/components/organisms/GcReviewDetailPane.vue'
import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import GcReviewShortcutSheet from '@/components/organisms/GcReviewShortcutSheet.vue'
import GcPreviewComparisonPanel from '@/components/organisms/GcPreviewComparisonPanel.vue'
import GcCouplingWarnings from '@/components/organisms/GcCouplingWarnings.vue'
import { retryCredentialStore } from '@/api/credentialStore'
import { useCredentialStoreFocusRetry } from '@/composables/useCredentialStoreFocusRetry'
import { CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { DEPENDENCY_DETAIL_COPY } from '@/constants/dependencyInsights'
import { REVIEW_TAB_COPY } from '@/constants/reviewTabs'
import { PROVIDER_COPY } from '@/constants/providers'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'
import { PREVIEW_COMPARISON_WIDTH_PX } from '@/constants/preview'
import { REVIEW_WORKSPACE_GRID } from '@/constants/reviewAnalysis'
import type { ReviewMode } from '@/constants/reviewAnalysis'
import type { ReviewStackScope } from '@/constants/reviewFileTree'
import { useProvidersStore } from '@/stores/providers'
import { useShellStore } from '@/stores/shell'
import { useReviewTabsStore, type ReviewTabSection, type ReviewTabState } from '@/stores/reviewTabs'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import type { ProviderReviewWorkspaceTab, LocalReviewWorkspaceTab, ReviewWorkspaceTab } from '@/stores/workspace'
import type { LocalReviewState } from '@/stores/localPullRequests'
import type { DiffFile, ReviewAnchor, ReviewNodeId, ReviewPriority, ReviewStack } from '@/types/generated/bindings'

const props = defineProps<{
  tab: ReviewWorkspaceTab | null
  providerTab: ProviderReviewWorkspaceTab | null
  localTab: LocalReviewWorkspaceTab | null
  localReview: LocalReviewState | null
  record: ReviewTabState | null
  account: ReturnType<typeof useProvidersStore>['accounts'][number] | null
  couplingRepoPath: string | null
  couplingPaths: string[]
  mode: ReviewMode
  draftNotice: string | null
  draftSavedAt: number | null
  sessionCommentsPending: boolean
  canAnalyze: boolean
  canRecover: boolean
  recovering: boolean
  priorityByPath: Readonly<Record<string, ReviewPriority>>
  stackScope: ReviewStackScope | null
  selectedAnchor: ReviewAnchor | null
  selectedStackId: string | null
  expansionKeysByStackId: ReadonlyMap<string, ReadonlySet<string>>
  detailPaneVisible: boolean
  detailReviewNodeId: ReviewNodeId | null
  detailDiffOverride: DiffFile | null
  detailAnchorOverride: ReviewAnchor | null
  dependencyPaneOpen: boolean
  dependencyReturnFocus: HTMLElement | null
  detailReturnFocus: HTMLElement | null
  detailAnimationOrigin: { left: number; top: number; width: number; height: number } | null
  detailMaximizeOnOpen: boolean
  previewOpen: boolean
  previewContext: { tabId: string; repositoryPath: string | null; pullRequestId: string | null; baseRevision: string | null; headRevision: string } | null
  shortcutSheetOpen: boolean
}>()
const emit = defineEmits<{
  loadAnalysis: []; back: []; load: []; analyze: []; linkRepository: []; recover: []; togglePreview: []
  setMode: [mode: ReviewMode]; selectStack: [stack: ReviewStack | null]
  openDependencyDetails: [anchor: HTMLElement | null]
  openDetailFromCanvas: [request: { trigger: HTMLElement; origin: { left: number; top: number; width: number; height: number }; diff: DiffFile; anchor: ReviewAnchor | null }]
  selectAnchor: [anchor: ReviewAnchor]; selectFileAnchor: [anchor: ReviewAnchor]; selectReviewNode: [node: ReviewNodeId]
  requestStack: [ordinal: number]; finishDetailPaneClose: []; closeDetailPane: []; retrySelectedAnchor: []
  previewClosed: []; closeShortcuts: []; section: [section: ReviewTabSection]; selectedPath: [path: string | null]
}>()
const providers = useProvidersStore()
const shell = useShellStore()
const reviews = useReviewTabsStore()
const drafts = useReviewDraftsStore()
const analysis = useReviewAnalysisStore()
const providerCredentialUnavailable = computed(() => providers.accountLoadCode === CREDENTIAL_STORE_UNAVAILABLE_CODE
  || providers.unavailable.some(account => 'errorCode' in account && account.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE))
useCredentialStoreFocusRetry(() => props.providerTab !== null
  && (analysis.active.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE || providerCredentialUnavailable.value),
() => { emit('loadAnalysis') })
const draft = computed(() => reviews.draft(props.tab?.id ?? ''))
const showAnalysis = computed(() => analysis.active.analysis !== null)
const localAnalysisMode = computed(() => analysis.selectedAnchor !== null)
const mainGrid = computed(() => showAnalysis.value && props.mode === 'files' ? REVIEW_WORKSPACE_GRID.withPlan : REVIEW_WORKSPACE_GRID.withoutPlan)
const previewRequest = computed(() => props.previewContext === null ? null : reviews.records[props.previewContext.tabId]?.detail?.request ?? null)
const previewWidth = PREVIEW_COMPARISON_WIDTH_PX
const providerReview = ref<InstanceType<typeof GcProviderReview> | null>(null)
const constellation = ref<InstanceType<typeof GcReviewConstellation> | null>(null)
const detailPane = ref<InstanceType<typeof GcReviewDetailPane> | null>(null)
const previewPane = ref<InstanceType<typeof GcPreviewComparisonPanel> | null>(null)
defineExpose({
  focusReview: () => providerReview.value?.focusReview(),
  requestDiscardReview: () => providerReview.value?.requestDiscardReview(),
  stepFile: (delta: number) => providerReview.value?.stepFile(delta),
  chooseDensity: (density: Parameters<InstanceType<typeof GcReviewConstellation>['chooseDensity']>[0]) => constellation.value?.chooseDensity(density),
  markCurrentRead: () => constellation.value?.markCurrentRead(),
  nextStep: () => constellation.value?.nextStep(), previousStep: () => constellation.value?.previousStep(),
  nextFile: () => constellation.value?.nextFile(), previousFile: () => constellation.value?.previousFile(),
  nextStack: () => constellation.value?.nextStack(), previousStack: () => constellation.value?.previousStack(),
  toggleExpandCurrent: () => constellation.value?.toggleExpandCurrent(),
  zoomIn: () => constellation.value?.zoomIn(), zoomOut: () => constellation.value?.zoomOut(), zoomToFit: () => constellation.value?.zoomToFit(),
  requestClose: () => detailPane.value?.requestClose(), toggleCollapsed: () => detailPane.value?.toggleCollapsed(),
  toggleMaximized: () => detailPane.value?.toggleMaximized(),
  focusPreview: () => previewPane.value?.focus(),
  closeComparison: async () => {
    if (previewPane.value === null) return false
    await previewPane.value.closeComparison()
    return true
  },
})
</script>
<template>
    <div
      v-if="tab"
      class="review-content"
    >
      <GcIsland v-if="providerTab && (analysis.active.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE || providerCredentialUnavailable)" class="flex min-h-0 flex-1 flex-col" data-ui="review.card">
        <GcCredentialWaitingState data-ui="review.credential-store-unavailable" show-account-settings
          @retry="retryCredentialStore(async () => { await providers.loadAccounts(); emit('loadAnalysis') })"
          @open-settings="shell.openSettings('accounts')" />
      </GcIsland>
      <template v-else-if="localTab && localReview">
        <div v-if="localReview.error && localReview.record === null"><GcButton @click="emit('back')">{{ LOCAL_PULL_REQUEST_COPY.back }}</GcButton><GcButton :disabled="localReview.loading" @click="emit('load')">{{ REVIEW_TAB_COPY.retry }}</GcButton></div>
        <template v-if="localReview.record">
          <GcCouplingWarnings :repo-path="couplingRepoPath" :paths="couplingPaths" context="review" />
          <GcReviewHeader
            :local-record="localReview.record"
            :mode="mode"
            :busy="localReview.loading"
            @refresh="emit('load')"
          />
          <div class="review-workspace-main">
            <GcLocalReview :key="localTab.id" :review="localReview" :tab-id="localTab.id" />
          </div>
        </template>
      </template>
      <template v-else-if="record && providerTab">
      <div v-if="record.detail === null && (!account || record.error)" class="flex flex-col gap-gc-12 p-gc-16">
        <div v-if="record.unavailable?.kind === 'rateLimited'" role="status" data-ui="review-unavailable-rate-limit">
          <p>{{ REVIEW_TAB_COPY.rateLimited }}</p>
          <p>{{ record.unavailable.retryAt === null ? REVIEW_TAB_COPY.retryTimeUnknown : REVIEW_TAB_COPY.retryAt(record.unavailable.retryAt) }}</p>
        </div>
        <p v-else-if="record.error" role="status">{{ record.error }}</p>
        <div class="flex gap-gc-8"><GcButton @click="emit('back')">
          {{ REVIEW_TAB_COPY.accounts }}
        </GcButton><GcButton
          :disabled="record.busy || providers.accountsLoading"
          @click="emit('load')"
        >
          {{ REVIEW_TAB_COPY.retry }}
        </GcButton></div></div>
      <template v-if="record.detail">
        <GcCouplingWarnings :repo-path="couplingRepoPath" :paths="couplingPaths" context="review" />
        <GcReviewHeader
          :detail="record.detail"
          :mode="mode"
          :plan-ready="analysis.active.analysis !== null"
          :working="analysis.active.loading || analysis.active.analyzing"
          :busy="record.busy"
          :submitting="record.submitting"
          :draft-notice="draftNotice"
          :draft-saved-at="draftSavedAt"
          :draft-warning="!drafts.isDurable(providerTab.id) || sessionCommentsPending"
          :draft-can-link="drafts.records[providerTab.id]?.localRepositoryId === null"
          :can-analyze="canAnalyze"
          :analyzing="analysis.active.analyzing"
          :can-recover="canRecover"
          :recovering="recovering"
          :has-draft="drafts.isDurable(providerTab.id) || drafts.pendingCount(providerTab.id) > 0"
          :draft-count="drafts.pendingCount(providerTab.id)"
          :can-discard="drafts.records[providerTab.id]?.draft !== null && drafts.records[providerTab.id]?.draft !== undefined"
          :draft-action-disabled="record.busy || drafts.records[providerTab.id]?.syncState === 'unavailable'
            || drafts.records[providerTab.id]?.syncState === 'authorization'
            || drafts.records[providerTab.id]?.draft?.state === 'unconfirmed'
            || drafts.records[providerTab.id]?.draft?.state === 'submitting'"
          @refresh="emit('load')"
          @analyze="emit('analyze')"
          @link-repository="emit('linkRepository')"
          @recover="emit('recover')"
          @preview="emit('togglePreview')"
          @review="providerReview?.focusReview()"
          @discard="providerReview?.requestDiscardReview()"
          @update:mode="emit('setMode', $event)"
        >
          <template #actions>
            <div class="review-stack-menu-section"><GcStackReviewNavigation
              :id="providerTab.id" :disabled="record.busy || record.submitting" /></div>
          </template>
        </GcReviewHeader>

        <div
          class="review-workspace-main"
          :style="{ gridTemplateColumns: mainGrid, paddingRight: previewOpen ? `${previewWidth}px` : undefined }"
        >
          <GcProviderReview
            ref="providerReview"
            :id="providerTab.id"
            :key="providerTab.id"
            :detail="record.detail"
            :kind="account?.kind ?? null"
            :draft="draft.body"
            :action="draft.action"
            :busy="record.busy || account === null"
            :submitting="record.submitting"
            :receipt="record.receipt"
            :section="record.section"
            :selected-path="record.selectedPath"
            :selected-anchor="selectedAnchor"
            :local-analysis-mode="localAnalysisMode"
            :priority-by-path="priorityByPath"
            :files-truncated="record.filesTruncated"
            :files-auto-paging="record.filesAutoPaging"
            :files-page-error="record.filesPageError"
            :linked-repository-path="record.linkedRepositoryPath"
            :linked-merge-base-oid="record.linkedMergeBaseOid"
            :stack-scope="stackScope"
            @section="emit('section', $event)"
            @selected-path="emit('selectedPath', $event)"
            @draft="reviews.setDraft(providerTab.id, { body: $event })"
            @action="reviews.setDraft(providerTab.id, { action: $event })"
            @more="reviews.more(providerTab.id, $event)"
            @submit="reviews.submit(providerTab.id)"
            @clear-stack-scope="emit('selectStack', null)"
          >
            <template #constellation>
              <GcReviewConstellation
                ref="constellation"
                :analysis="analysis.active.analysis"
                :manifest="analysis.active.manifest"
                :page-errors="analysis.active.pageErrors"
                :page-loading="analysis.active.pageLoading"
                :page-recoveries="analysis.active.pageRecoveries"
                :density="analysis.active.density"
                :density-busy="analysis.active.preferencesLoading"
                :expanded-node-keys-by-stack-id="expansionKeysByStackId"
                :error="analysis.active.error"
                :recovery="analysis.active.recovery"
                :repository-unavailable="analysis.active.repositoryUnavailable"
                :can-recover="canRecover"
                :loading="analysis.active.loading"
                :analyzing="analysis.active.analyzing"
                :progress="analysis.active.progress"
                :recovering="recovering"
                :selected-stack-id="selectedStackId"
                :file-diffs="analysis.active.fileDiffs"
                :review-tab-id="providerTab.id"
                :base-oid="record.detail.request.baseOid"
                :head-oid="record.detail.request.headOid"
                :comments="record.detail.comments.items"
                :pr-author="record.detail.request.author"
                :local-analysis-mode="localAnalysisMode"
                @dependency-details="emit('openDependencyDetails', $event)"
                @open-detail="emit('openDetailFromCanvas', $event)"
                @request-file-diffs="analysis.requestVisibleFileDiffs"
                @select-anchor="emit('selectAnchor', $event)"
                @select-node="emit('selectReviewNode', $event)"
                @set-density="analysis.updateDensity"
                @set-node-expanded="analysis.updateNodeExpanded"
                @set-nodes-expanded="analysis.updateNodesExpanded"
                @select-stack="emit('selectStack', $event)"
                @request-ordinal="emit('requestStack', $event)"
                @analyze="emit('analyze')"
                @link-repository="emit('linkRepository')"
                @recover="emit('recover')"
              >
                <template #detail>
                  <GcReviewDetailPane
                    v-if="detailPaneVisible"
                    ref="detailPane"
                    :diff="detailDiffOverride ?? analysis.selectedDiff"
                    :review-node-id="detailReviewNodeId"
                    :analysis="analysis.active.analysis"
                    @select-node="constellation?.selectNode($event)"
                    :anchor="detailDiffOverride === null ? analysis.selectedAnchor : detailAnchorOverride"
                    :loading="detailDiffOverride === null && analysis.diffLoading"
                    :error="detailDiffOverride === null ? analysis.diffError : null"
                    :viewer-key="providerTab.id"
                    :content-title="dependencyPaneOpen ? DEPENDENCY_DETAIL_COPY.title : undefined"
                    :return-focus-to="dependencyPaneOpen ? dependencyReturnFocus : detailReturnFocus"
                    :animation-origin="detailAnimationOrigin"
                    :maximize-on-mount="detailMaximizeOnOpen"
                    :recovery="analysis.active.recovery"
                    :recovering="recovering"
                    :review-tab-id="providerTab.id"
                    :base-oid="record.detail.request.baseOid"
                    :head-oid="record.detail.request.headOid"
                    :comments="record.detail.comments.items"
                    :pr-author="record.detail.request.author"
                    :local-analysis-mode="localAnalysisMode"
                    @close="emit('finishDetailPaneClose')"
                    @retry="emit('retrySelectedAnchor')"
                    @recover="emit('recover')"
                  >
                    <template
                      v-if="dependencyPaneOpen"
                      #content
                    >
                      <GcDependencyDetailPane
                        :return-focus-to="dependencyReturnFocus"
                        @close="emit('closeDetailPane')"
                      />
                    </template>
                  </GcReviewDetailPane>
                </template>
              </GcReviewConstellation>
            </template>
          </GcProviderReview>
          <GcReviewAnalysisPanel
            v-if="showAnalysis && mode === 'files'"
            :repository-path="record?.linkedRepositoryPath"
            :analysis="analysis.active.analysis"
            :manifest="analysis.active.manifest"
            :page-errors="analysis.active.pageErrors"
            :page-loading="analysis.active.pageLoading"
            :page-recoveries="analysis.active.pageRecoveries"
            :density="analysis.active.density"
            :density-busy="analysis.active.preferencesLoading"
            :expanded-node-keys-by-stack-id="expansionKeysByStackId"
            :error="analysis.active.error"
            :recovery="analysis.active.recovery"
            :repository-unavailable="analysis.active.repositoryUnavailable"
            :loading="analysis.active.loading"
            :analyzing="analysis.active.analyzing"
            :selected-stack-id="selectedStackId"
            :selected-anchor="analysis.selectedAnchor"
            @analyze="emit('analyze')"
            @link-repository="emit('linkRepository')"
            @select-anchor="emit('selectFileAnchor', $event)"
            @set-density="analysis.updateDensity"
            @set-node-expanded="analysis.updateNodeExpanded"
            @set-nodes-expanded="analysis.updateNodesExpanded"
            @request-ordinal="emit('requestStack', $event)"
            @select-stack="emit('selectStack', $event)"
          />
        </div>
      </template>
      </template>
    </div>
    <GcIsland v-else>
      <GcButton @click="emit('back')">
        {{ PROVIDER_COPY.back }}
      </GcButton>
    </GcIsland>
    <GcPreviewComparisonPanel
      v-if="previewOpen && previewContext"
      ref="previewPane"
      :key="previewContext.tabId"
      :tab-id="previewContext.tabId"
      :repository-path="previewContext.repositoryPath"
      :pull-request-id="previewContext.pullRequestId"
      :base-revision="previewRequest === null ? previewContext.baseRevision : previewRequest.baseOid"
      :head-revision="previewRequest === null ? previewContext.headRevision : previewRequest.headOid"
      :head-changed-paths="record?.detail?.files.items
        .filter(file => file.kind !== 'removed' && file.kind !== 'deleted')
        .map(file => file.path) ?? []"
      :base-changed-paths="record?.detail?.files.items
        .filter(file => file.kind !== 'added')
        .map(file => file.previousPath ?? file.path) ?? []"
      :changed-paths-complete="record?.detail?.files.nextCursor === null && record?.filesTruncated === 0"
      :selected-path="record?.selectedPath ?? null"
      :base-selected-path="record?.detail?.files.items
        .find(file => file.path === record?.selectedPath)?.previousPath ?? record?.selectedPath ?? null"
      :base-selected-source-absent="record?.detail?.files.items
        .some(file => file.path === record?.selectedPath && file.kind === 'added') ?? false"
      :head-selected-source-absent="record?.detail?.files.items
        .some(file => file.path === record?.selectedPath && (file.kind === 'removed' || file.kind === 'deleted')) ?? false"
      @close="emit('previewClosed')"
    />
    <GcReviewShortcutSheet
      :open="shortcutSheetOpen"
      @close="emit('closeShortcuts')"
    />
</template>
<style scoped>
.review-content { min-height: 0; overflow: hidden; display: flex; flex: 1; flex-direction: column; gap: var(--gc-island-gap); }
.review-workspace-main { position: relative; display: grid; min-width: 0; min-height: 0; flex: 1; gap: var(--gc-island-gap); overflow: hidden; }
.review-stack-menu-section { border-top: var(--gc-size-1) solid var(--gc-bd); margin-top: var(--gc-size-4); padding-top: var(--gc-size-4); }
@media (max-width: 900px) { .review-workspace-main { grid-template-columns: minmax(0, 1fr) !important; overflow: auto; padding-right: 0 !important; } }
</style>
