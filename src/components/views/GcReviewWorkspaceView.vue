<script setup lang="ts">
import { computed, onMounted, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcStackReviewNavigation from '@/components/molecules/GcStackReviewNavigation.vue'
import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import GcLocalReview from '@/components/organisms/GcLocalReview.vue'
import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import GcDependencyDetailPane from '@/components/organisms/GcDependencyDetailPane.vue'
import { useDependencyInsightsStore } from '@/stores/dependencyInsights'
import GcReviewDetailPane from '@/components/organisms/GcReviewDetailPane.vue'
import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import GcReviewShortcutSheet from '@/components/organisms/GcReviewShortcutSheet.vue'
import { useReviewKeyboard } from '@/composables/useReviewKeyboard'
import { reviewComposerOpen } from '@/composables/useReviewLineComments'
import { useProvidersStore } from '@/stores/providers'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useWorkspaceStore } from '@/stores/workspace'
import { useShellStore } from '@/stores/shell'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useToastStore } from '@/stores/toasts'
import { commands } from '@/types/generated/bindings'
import { REVIEW_REPOSITORY_LINK_COPY } from '@/constants/reviewRepository'
import { errorMessage } from '@/utils/ipcError'
import type { DiffFile, ReviewAnchor, ReviewFile, ReviewNodeId, ReviewPriority, ReviewStack } from '@/types/generated/bindings'
import { DEPENDENCY_DETAIL_COPY } from '@/constants/dependencyInsights'
import { PROVIDER_COPY } from '@/constants/providers'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import { REVIEW_TAB_COPY } from '@/constants/reviewTabs'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'
import { REVIEW_WORKSPACE_GRID } from '@/constants/reviewAnalysis'
import type { ReviewMode } from '@/constants/reviewAnalysis'
import type { ReviewStackScope } from '@/constants/reviewFileTree'
const workspace = useWorkspaceStore()
const providers = useProvidersStore()
const reviews = useReviewTabsStore()
const drafts = useReviewDraftsStore()
const shell = useShellStore()
const analysis = useReviewAnalysisStore()
const localPullRequests = useLocalPullRequestsStore()
const toasts = useToastStore()
const marks = useReviewMarksStore()
const selectedAnchor = ref<ReviewAnchor | null>(null)
const selectedStackId = ref<string | null>(null)
const scopedStackId = ref<string | null>(null)
const recovering = ref(false)
const dependencyPaneOpen = ref(false)
const dependencyReturnFocus = ref<HTMLElement | null>(null)
const detailReturnFocus = ref<HTMLElement | null>(null)
const detailAnimationOrigin = ref<{ left: number; top: number; width: number; height: number } | null>(null)
const detailMaximizeOnOpen = ref(false)
const detailDiffOverride = ref<DiffFile | null>(null)
const detailAnchorOverride = ref<ReviewAnchor | null>(null)
function openDependencyDetails(anchor: HTMLElement | null): void {
  dependencyReturnFocus.value = anchor
  dependencyPaneOpen.value = true
}
const dependencyInsights = useDependencyInsightsStore()
const detailPaneOpen = ref(true)
const shortcutSheetOpen = ref(false)
const constellation = ref<InstanceType<typeof GcReviewConstellation> | null>(null)
const detailPane = ref<InstanceType<typeof GcReviewDetailPane> | null>(null)
const showAnalysis = computed(() => analysis.active.analysis !== null || analysis.active.error !== null
  || analysis.active.loading || analysis.active.analyzing)
const tab = computed(() => workspace.activeTab?.kind === 'review' ? workspace.activeTab : null)
const providerTab = computed(() => tab.value?.reviewSource === 'provider' ? tab.value : null)
const localTab = computed(() => tab.value?.reviewSource === 'local' ? tab.value : null)
const record = computed(() => providerTab.value === null ? null : reviews.records[providerTab.value.id] ?? null)
const localReview = computed(() => localTab.value === null ? null : localPullRequests.reviews[localTab.value.id] ?? null)
watch(() => tab.value?.id, () => { dependencyPaneOpen.value = false; dependencyInsights.clearSelection() })
watch(() => [analysis.active.analysis?.scope, providerTab.value?.review] as const, ([scope, review]) => {
  if (scope !== undefined && review !== undefined) void marks.activate(review, scope)
}, { immediate: true })
const detailReviewNodeId = ref<ReviewNodeId | null>(null)
watch(() => analysis.active.analysis?.scope, () => { detailReviewNodeId.value = null })
const account = computed(() => providers.accounts.find(account => account.connectionId === providerTab.value?.review.connectionId))
const draft = computed(() => reviews.draft(tab.value?.id ?? ''))
const pageTitle = computed(() => tab.value?.label ?? PROVIDER_COPY.review)
const sessionCommentsPending = computed(() => (drafts.records[tab.value?.id ?? '']?.sessionDraft?.comments.length ?? 0) > 0)
const draftNotice = computed(() => !drafts.isDurable(tab.value?.id ?? '') ? REVIEW_DRAFT_COPY.unavailable
  : sessionCommentsPending.value ? REVIEW_DRAFT_COPY.sessionComments : REVIEW_DRAFT_COPY.persisted)
const mode = computed<ReviewMode>(() => record.value?.section === 'constellation' ? 'constellation' : 'files')
const canAnalyze = computed(() => analysis.active.analysis === null && analysis.active.recovery !== 'linkLocalRepository'
  && !analysis.active.loading && !analysis.active.analyzing)
const canRecover = computed(() => analysis.active.recovery === 'syncAndRetry')
const localAnalysisMode = computed(() => analysis.selectedAnchor !== null)
const detailPaneVisible = computed(() => (detailPaneOpen.value || dependencyPaneOpen.value) && mode.value === 'constellation')
const mainGrid = computed(() => showAnalysis.value && mode.value === 'files'
  ? REVIEW_WORKSPACE_GRID.withPlan
  : REVIEW_WORKSPACE_GRID.withoutPlan)
const priorityByPath = computed<Readonly<Record<string, ReviewPriority>>>(() => {
  const priorities: Record<string, ReviewPriority> = {}
  for (const file of analysis.active.analysis?.files ?? []) {
    priorities[file.path] = file.reviewPriority
    if (file.previousPath !== null) priorities[file.previousPath] = file.reviewPriority
  }
  return priorities
})
function back(): void { shell.navigate({ view: 'pullRequests', surface: shell.repositorySurface }) }
function load(): void {
  if (providerTab.value) void reviews.load(providerTab.value.id)
  else if (localTab.value) void localPullRequests.loadReview(localTab.value.id)
}
function loadAnalysis(): void {
  if (!providerTab.value) return
  void analysis.load(providerTab.value.review, record.value?.detail?.request.headOid ?? null)
}
function analyze(): void {
  const review = providerTab.value?.review
  const headOid = record.value?.detail?.request.headOid
  if (review && headOid) void analysis.analyze(review, headOid)
}
async function linkRepository(): Promise<void> {
  const current = providerTab.value
  if (current === null || shell.repositoryPickerOpen) return
  shell.repositoryPickerOpen = true
  try {
    const selected = await commands.openRepository()
    if (selected.status === 'error') { toasts.show({ key: REVIEW_REPOSITORY_LINK_COPY.toastKey, kind: 'error', message: selected.error.message }); return }
    if (selected.data === null) return
    if (selected.data.kind !== 'local' || selected.data.path.length === 0) {
      toasts.show({ key: REVIEW_REPOSITORY_LINK_COPY.toastKey, kind: 'error', message: REVIEW_REPOSITORY_LINK_COPY.invalidSelection })
      return
    }
    const linked = await commands.resolveRepositoryProviderLink(selected.data.path)
    if (linked.status === 'error') { toasts.show({ key: REVIEW_REPOSITORY_LINK_COPY.toastKey, kind: 'error', message: linked.error.message }); return }
    if (linked.data.resolution.kind !== 'resolved'
      && linked.data.resolution.kind !== 'providerRepositoryAlreadyLinked') {
      toasts.show({ key: REVIEW_REPOSITORY_LINK_COPY.toastKey, kind: 'warning', message: REVIEW_REPOSITORY_LINK_COPY.noMatch })
      return
    }
    const resolved = await commands.resolveReviewTabRepository(current.review.connectionId, current.review.remoteId)
    if (resolved.status === 'error') {
      toasts.show({ key: REVIEW_REPOSITORY_LINK_COPY.toastKey, kind: 'warning', message: REVIEW_REPOSITORY_LINK_COPY.noMatch })
      return
    }
    if (providerTab.value?.id !== current.id) return
    await drafts.refreshRepository(current.id)
    await analysis.load(current.review, record.value?.detail?.request.headOid ?? null, true)
  } catch (reason: unknown) {
    toasts.show({ key: REVIEW_REPOSITORY_LINK_COPY.toastKey, kind: 'error', message: errorMessage(reason, REVIEW_REPOSITORY_LINK_COPY.failed) })
  } finally { shell.repositoryPickerOpen = false }
}
async function recover(): Promise<void> {
  const current = providerTab.value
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
function showComments(): void {
  if (record.value) record.value.section = 'comments'
  else if (localReview.value) localReview.value.section = 'comments'
}
const stackScope = computed<ReviewStackScope | null>(() => {
  const stack = analysis.active.analysis?.stacks.find((candidate) => candidate.id === scopedStackId.value)
  if (stack === undefined) return null
  const paths: string[] = []
  for (const file of stackFiles(stack)) {
    paths.push(file.path)
    if (file.previousPath !== null) paths.push(file.previousPath)
  }
  return { title: stack.title, paths }
})
function stackFiles(stack: ReviewStack): readonly ReviewFile[] {
  const byId = new Map((analysis.active.analysis?.files ?? []).map((file) => [file.id, file]))
  const files: ReviewFile[] = []
  for (const fileId of stack.fileIds) {
    const file = byId.get(fileId)
    if (file !== undefined) files.push(file)
  }
  return files
}
function selectStack(stack: ReviewStack | null): void {
  selectedStackId.value = stack?.id ?? null
  scopedStackId.value = stack?.id ?? null
  if (stack !== null) {
    const ordinal = analysis.active.manifest?.stackIds.indexOf(stack.id) ?? -1
    if (ordinal >= 0) void analysis.focusStack(ordinal)
  }
  if (stack === null || mode.value !== 'files' || record.value === null) return
  record.value.selectedPath = stackFiles(stack)[0]?.path ?? null
}
function requestStack(ordinal: number): void {
  const id = analysis.active.manifest?.stackIds[ordinal]
  if (id === undefined) return
  selectedStackId.value = id
  scopedStackId.value = id
  void analysis.focusStack(ordinal).then(() => analysis.requestPage(ordinal, true))
}
function fileIdForAnchor(anchor: ReviewAnchor): string | null {
  const file = analysis.active.analysis?.files
    .find((candidate) => candidate.path === anchor.filePath || candidate.previousPath === anchor.filePath)
  return file?.id ?? null
}
function selectReviewNode(node: ReviewNodeId): void {
  dependencyPaneOpen.value = false
  dependencyInsights.clearSelection()
  detailMaximizeOnOpen.value = false
  detailAnimationOrigin.value = null
  openDetailPane()
  detailDiffOverride.value = null
  detailAnchorOverride.value = null
  detailReviewNodeId.value = node
  const file = analysis.active.analysis?.files.find(file => file.id === node.fileId)
  const section = node.kind === 'section' ? file?.sectionTree?.sections.find(section => section.id === node.sectionId) : null
  if (section === null || section === undefined || section.changedLineRanges.length === 0) analysis.clearSelectedDiff()
}
function selectAnchor(anchor: ReviewAnchor): void {
  if (!record.value) return
  record.value.selectedPath = anchor.filePath
  selectedAnchor.value = anchor
  const fileId = fileIdForAnchor(anchor)
  if (fileId !== null) void analysis.selectAnchor(anchor, fileId)
}
function selectFileAnchor(anchor: ReviewAnchor): void {
  if (record.value) record.value.section = 'files'
  selectAnchor(anchor)
}
function retrySelectedAnchor(): void {
  const anchor = analysis.selectedAnchor
  if (anchor === null) return
  const fileId = fileIdForAnchor(anchor)
  if (fileId !== null) void analysis.selectAnchor(anchor, fileId)
}
function openDetailPane(): void {
  if (mode.value !== 'constellation') return
  detailPaneOpen.value = true
}
function openDetailFromCanvas(request: { trigger: HTMLElement; origin: { left: number; top: number; width: number; height: number }; diff: DiffFile; anchor: ReviewAnchor | null }): void {
  detailReturnFocus.value = request.trigger
  detailAnimationOrigin.value = request.origin
  detailDiffOverride.value = request.diff
  detailAnchorOverride.value = request.anchor
  detailMaximizeOnOpen.value = true
  openDetailPane()
}
function closeDetailPane(): void {
  if (dependencyPaneOpen.value) dependencyReturnFocus.value?.focus({ preventScroll: true })
  if (detailPaneVisible.value) {
    detailPane.value?.requestClose()
    return
  }
  finishDetailPaneClose()
}
function finishDetailPaneClose(): void {
  dependencyPaneOpen.value = false
  dependencyInsights.clearSelection()
  detailPaneOpen.value = false
  detailReturnFocus.value = null
  detailAnimationOrigin.value = null
  detailMaximizeOnOpen.value = false
  detailDiffOverride.value = null
  detailAnchorOverride.value = null
}
function toggleDetailPane(): void {
  if (!detailPaneVisible.value) { openDetailPane(); return }
  detailPane.value?.toggleCollapsed()
}
function maximizeDetailPane(): void {
  if (!detailPaneVisible.value) { openDetailPane(); return }
  detailPane.value?.toggleMaximized()
}
useReviewKeyboard({
  constellationActive: () => mode.value === 'constellation',
  setDensity: (density) => constellation.value?.chooseDensity(density),
  markRead: () => constellation.value?.markCurrentRead(),
  setMode,
  showComments,
  nextStep: () => constellation.value?.nextStep(),
  previousStep: () => constellation.value?.previousStep(),
  nextFile: () => constellation.value?.nextFile(),
  previousFile: () => constellation.value?.previousFile(),
  nextStack: () => constellation.value?.nextStack(),
  previousStack: () => constellation.value?.previousStack(),
  toggleExpandNode: () => constellation.value?.toggleExpandCurrent(),
  commentOnLine: openDetailPane,
  zoomIn: () => constellation.value?.zoomIn(),
  zoomOut: () => constellation.value?.zoomOut(),
  zoomToFit: () => constellation.value?.zoomToFit(),
  toggleDetailPane,
  maximizeDetailPane,
  openShortcutSheet: () => { shortcutSheetOpen.value = true },
  closePaneOrComposer: () => {
    if (shortcutSheetOpen.value) { shortcutSheetOpen.value = false; return }
    closeDetailPane()
  },
  enabled: () => record.value !== null || localReview.value !== null,
  composerOpen: () => reviewComposerOpen.value,
})
onMounted(() => {
  if (providerTab.value && !providers.accounts.length && !providers.accountsLoading) void providers.loadAccounts()
  if (localTab.value && localReview.value?.record === null) load()
})
watch(() => [tab.value?.id, account.value?.connectionId, providers.accountsLoading], () => {
  if (providers.accountsLoading || !record.value || !providerTab.value) return
  if (!account.value || (!record.value.detail && !record.value.busy)) load()
}, { immediate: true })
watch(() => localTab.value?.id, () => {
  if (localTab.value && localReview.value?.record === null && !localReview.value.loading) load()
}, { immediate: true })
watch(() => providerTab.value?.id, (id) => {
  if (id !== undefined && drafts.records[id]?.syncState === 'unavailable') void drafts.refreshRepository(id)
}, { immediate: true })
watch(() => [tab.value?.id, record.value?.section, record.value?.detail?.files.nextCursor] as const, ([id, section, cursor]) => {
  if (id !== undefined && section === 'files' && cursor !== null && cursor !== undefined) void reviews.autoPageFiles(id)
}, { immediate: true })
watch(() => [providerTab.value?.id, record.value?.detail, record.value?.detail?.files.nextCursor] as const, ([id, detail]) => {
  if (id === undefined || detail === null || detail === undefined
    || detail.request.baseOid === null || detail.files.nextCursor !== null) return
  drafts.syncSessionIdentity(id, detail.request.baseOid, detail.request.headOid, detail.files.items)
}, { immediate: true })
watch([
  () => providerTab.value?.review.connectionId,
  () => providerTab.value?.review.remoteId,
  () => providerTab.value?.review.number,
  () => record.value?.detail?.request.headOid,
], loadAnalysis, { immediate: true })
watch(() => [providerTab.value?.id, drafts.records[providerTab.value?.id ?? '']?.localRepositoryId,
  analysis.active.recovery] as const, ([id, localRepositoryId, recovery]) => {
  if (id === undefined || localRepositoryId === null || localRepositoryId === undefined
    || recovery !== 'linkLocalRepository' || providerTab.value === null) return
  void analysis.load(providerTab.value.review, record.value?.detail?.request.headOid ?? null, true)
})
watch(() => record.value?.detail?.request.headOid, () => {
  dependencyPaneOpen.value = false
  dependencyInsights.clearSelection()
  selectedAnchor.value = null
  selectedStackId.value = null
  scopedStackId.value = null
})
watch(() => analysis.active.manifest?.stackIds, (stackIds) => {
  if (stackIds === undefined || stackIds.length === 0) return
  if (selectedStackId.value !== null && stackIds.includes(selectedStackId.value)) return
  selectedStackId.value = stackIds[0] ?? null
}, { immediate: true })
watch(mode, (next) => {
  if (next === 'constellation') { detailPaneOpen.value = true; return }
  dependencyPaneOpen.value = false
  dependencyInsights.clearSelection()
  detailPaneOpen.value = false
  analysis.clearSelectedDiff()
})
</script>
<template>
  <div class="review-workspace">
    <h1 class="page-heading">
      {{ pageTitle }}
    </h1>
    <div
      v-if="tab"
      class="review-content"
    >
      <template v-if="localTab && localReview">
        <GcCard v-if="localReview.error" class="recovery" role="alert">
          <p>{{ localReview.error }}</p>
          <GcButton @click="back">{{ LOCAL_PULL_REQUEST_COPY.back }}</GcButton>
          <GcButton :disabled="localReview.loading" @click="load">{{ REVIEW_TAB_COPY.retry }}</GcButton>
        </GcCard>
        <p v-if="localReview.loading" role="status">{{ LOCAL_PULL_REQUEST_COPY.loading }}</p>
        <template v-if="localReview.record">
          <GcReviewHeader
            :local-record="localReview.record"
            :mode="mode"
            :busy="localReview.loading"
            @back="back"
            @refresh="load"
          />
          <div class="review-workspace-main">
            <GcLocalReview :review="localReview" :tab-id="localTab.id" />
          </div>
        </template>
      </template>
      <template v-else-if="record && providerTab">
      <GcCard
        v-if="!account || record.error"
        class="recovery"
        role="alert"
      >
        <p>
          {{ !account ? REVIEW_TAB_COPY.unavailable : record.error }}
        </p>
        <GcButton @click="back">
          {{ REVIEW_TAB_COPY.accounts }}
        </GcButton>
        <GcButton
          :disabled="record.busy || providers.accountsLoading"
          @click="load"
        >
          {{ REVIEW_TAB_COPY.retry }}
        </GcButton>
      </GcCard>
      <p
        v-if="record.busy || providers.accountsLoading"
        role="status"
      >
        {{ PROVIDER_COPY.loading }}
      </p>
      <template v-if="record.detail && account">
        <GcReviewHeader
          :detail="record.detail"
          :mode="mode"
          :plan-ready="analysis.active.analysis !== null"
          :working="analysis.active.loading || analysis.active.analyzing"
          :busy="record.busy"
          :submitting="record.submitting"
          :draft-notice="draftNotice"
          :draft-warning="!drafts.isDurable(providerTab.id) || sessionCommentsPending"
          :draft-can-link="drafts.records[providerTab.id]?.localRepositoryId === null"
          :can-analyze="canAnalyze"
          :analyzing="analysis.active.analyzing"
          :can-recover="canRecover"
          :recovering="recovering"
          @back="back"
          @refresh="load"
          @analyze="analyze"
          @link-repository="linkRepository"
          @recover="recover"
          @update:mode="setMode"
        />
        <div
          class="review-workspace-main"
          :style="{ gridTemplateColumns: mainGrid }"
        >
          <GcProviderReview
            :id="providerTab.id"
            :key="providerTab.id"
            :detail="record.detail"
            :kind="account.kind"
            :draft="draft.body"
            :action="draft.action"
            :busy="record.busy"
            :submitting="record.submitting"
            :receipt="record.receipt"
            :section="record.section"
            :selected-path="record.selectedPath"
            :selected-anchor="selectedAnchor"
            :local-analysis-mode="localAnalysisMode"
            :priority-by-path="priorityByPath"
            :files-page-error="record.filesPageError"
            :files-auto-paging="record.filesAutoPaging"
            :stack-scope="stackScope"
            @section="record.section = $event"
            @selected-path="record.selectedPath = $event"
            @draft="reviews.setDraft(providerTab.id, { body: $event })"
            @action="reviews.setDraft(providerTab.id, { action: $event })"
            @more="reviews.more(providerTab.id, $event)"
            @submit="reviews.submit(providerTab.id)"
            @retry-files-page="reviews.retryFilesAutoPage(providerTab.id)"
            @clear-stack-scope="selectStack(null)"
          >
            <template #stack-navigation>
              <GcStackReviewNavigation
                :id="providerTab.id"
                :disabled="record.busy || record.submitting"
              />
            </template>
            <template #constellation>
              <GcReviewConstellation
                ref="constellation"
                :analysis="analysis.active.analysis"
                :manifest="analysis.active.manifest"
                :page-errors="analysis.active.pageErrors"
                :page-recoveries="analysis.active.pageRecoveries"
                :page-loading="analysis.active.pageLoading"
                :density="analysis.active.density"
                :density-busy="analysis.active.preferencesLoading"
                :expanded-nodes="analysis.active.expandedNodes"
                :error="analysis.active.error"
                :recovery="analysis.active.recovery"
                :loading="analysis.active.loading"
                :analyzing="analysis.active.analyzing"
                :phase="analysis.active.phase"
                :can-recover="canRecover"
                :recovering="recovering"
                :selected-stack-id="selectedStackId"
                :file-diffs="analysis.active.fileDiffs"
                :review-tab-id="providerTab.id"
                :base-oid="record.detail.request.baseOid"
                :head-oid="record.detail.request.headOid"
                :comments="record.detail.comments.items"
                :pr-author="record.detail.request.author"
                :local-analysis-mode="localAnalysisMode"
                @dependency-details="openDependencyDetails"
                @open-detail="openDetailFromCanvas"
                @request-file-diffs="analysis.requestVisibleFileDiffs"
                @select-anchor="selectAnchor"
                @select-node="selectReviewNode"
                @set-density="analysis.updateDensity"
                @set-node-expanded="analysis.updateNodeExpanded"
                @select-stack="selectStack"
                @request-ordinal="requestStack"
                @analyze="analyze"
                @link-repository="linkRepository"
                @recover="recover"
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
                    @close="finishDetailPaneClose"
                    @retry="retrySelectedAnchor"
                    @recover="recover"
                  >
                    <template
                      v-if="dependencyPaneOpen"
                      #content
                    >
                      <GcDependencyDetailPane
                        :return-focus-to="dependencyReturnFocus"
                        @close="closeDetailPane"
                      />
                    </template>
                  </GcReviewDetailPane>
                </template>
              </GcReviewConstellation>
            </template>
          </GcProviderReview>
          <GcReviewAnalysisPanel
            v-if="showAnalysis && mode === 'files'"
            :analysis="analysis.active.analysis"
            :manifest="analysis.active.manifest"
            :page-errors="analysis.active.pageErrors"
            :page-recoveries="analysis.active.pageRecoveries"
            :page-loading="analysis.active.pageLoading"
            :density="analysis.active.density"
            :density-busy="analysis.active.preferencesLoading"
            :expanded-nodes="analysis.active.expandedNodes"
            :error="analysis.active.error"
            :recovery="analysis.active.recovery"
            :loading="analysis.active.loading"
            :analyzing="analysis.active.analyzing"
            :phase="analysis.active.phase"
            :selected-stack-id="selectedStackId"
            :selected-anchor="analysis.selectedAnchor"
            @analyze="analyze"
            @link-repository="linkRepository"
            @select-anchor="selectFileAnchor"
            @set-density="analysis.updateDensity"
            @set-node-expanded="analysis.updateNodeExpanded"
            @request-ordinal="requestStack"
            @select-stack="selectStack"
          />
        </div>
      </template>
      </template>
    </div>
    <GcCard v-else>
      <GcButton @click="back">
        {{ PROVIDER_COPY.back }}
      </GcButton>
    </GcCard>
    <GcReviewShortcutSheet
      :open="shortcutSheetOpen"
      @close="shortcutSheetOpen = false"
    />
  </div>
</template>
<style scoped>
.review-workspace { position: relative; display: flex; flex-direction: column; height: 100%; min-height: 0; }
.page-heading { position: absolute; width: var(--gc-size-1); height: var(--gc-size-1); overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
.review-content { min-height: 0; overflow: hidden; display: flex; flex: 1; flex-direction: column; gap: var(--gc-island-gap); }
.review-workspace-main { display: grid; min-width: 0; min-height: 0; flex: 1; gap: var(--gc-island-gap); overflow: hidden; }
.recovery { padding: var(--gc-size-16); }
@media (max-width: 900px) { .review-workspace-main { grid-template-columns: minmax(0, 1fr) !important; overflow: auto; } }
</style>
