<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { retryCredentialStore } from '@/api/credentialStore'
import { CREDENTIAL_STORE_COPY, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import GcStackReviewNavigation from '@/components/organisms/GcStackReviewNavigation.vue'
import GcProviderReview from '@/components/organisms/GcProviderReview.vue'
import GcLocalReview from '@/components/organisms/GcLocalReview.vue'
import GcReviewAnalysisPanel from '@/components/organisms/GcReviewAnalysisPanel.vue'
import GcReviewConstellation from '@/components/organisms/GcReviewConstellation.vue'
import GcDependencyDetailPane from '@/components/organisms/GcDependencyDetailPane.vue'
import { useDependencyInsightsStore } from '@/stores/dependencyInsights'
import GcReviewDetailPane from '@/components/organisms/GcReviewDetailPane.vue'
import GcReviewHeader from '@/components/organisms/GcReviewHeader.vue'
import GcReviewShortcutSheet from '@/components/organisms/GcReviewShortcutSheet.vue'
import GcPreviewComparisonPanel from '@/components/organisms/GcPreviewComparisonPanel.vue'
import GcCouplingWarnings from '@/components/organisms/GcCouplingWarnings.vue'
import { commands, type DiffFile, type ReviewAnchor, type ReviewFile, type ReviewNodeId, type ReviewPriority, type ReviewStack, type WorkspaceReview } from '@/types/generated/bindings'
import { isReviewKeyboardTargetEditable, useReviewKeyboard } from '@/composables/useReviewKeyboard'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { reviewComposerOpen } from '@/composables/useReviewLineComments'
import { useProvidersStore } from '@/stores/providers'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useWorkspaceStore } from '@/stores/workspace'
import { useShellStore } from '@/stores/shell'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { providerReviewTaskKey, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { REVIEW_REPOSITORY_LINK_COPY, REVIEW_REPOSITORY_NOT_FOUND } from '@/constants/reviewRepository'
import { DEPENDENCY_DETAIL_COPY } from '@/constants/dependencyInsights'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import { REVIEW_TAB_COPY } from '@/constants/reviewTabs'
import { COUPLING_COPY, COUPLING_RENAMED_FILE_KIND } from '@/constants/repositoryCoupling'
import { couplingFilePaths } from '@/utils/repositoryCoupling'
import { PROVIDER_COPY } from '@/constants/providers'
import { LOCAL_PULL_REQUEST_COPY } from '@/constants/localPullRequests'
import { BACKGROUND_TASK_PERCENT, BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { PREVIEW_COMPARISON_WIDTH_PX } from '@/constants/preview'
import { reviewProgressFraction, reviewProgressTaskDetail, REVIEW_WORKSPACE_GRID } from '@/constants/reviewAnalysis'
import type { ReviewMode } from '@/constants/reviewAnalysis'
import type { ReviewStackScope } from '@/constants/reviewFileTree'
const workspace = useWorkspaceStore()
const providers = useProvidersStore()
const providerCredentialUnavailable = computed(() => providers.accountLoadCode === CREDENTIAL_STORE_UNAVAILABLE_CODE
  || providers.unavailable.some(account => 'errorCode' in account && account.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE))
const reviews = useReviewTabsStore()
const drafts = useReviewDraftsStore()
const shell = useShellStore()
const analysis = useReviewAnalysisStore()
const localPullRequests = useLocalPullRequestsStore()
const backgroundTasks = useBackgroundTasksStore()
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
const providerReview = ref<InstanceType<typeof GcProviderReview> | null>(null)
const detailPane = ref<InstanceType<typeof GcReviewDetailPane> | null>(null)
const previewPane = ref<InstanceType<typeof GcPreviewComparisonPanel> | null>(null)
const previewOpen = ref(false)
const previewContext = ref<{
  tabId: string
  repositoryPath: string | null
  pullRequestId: string | null
  baseRevision: string | null
  headRevision: string
} | null>(null)
const previewRequest = computed(() => previewContext.value === null ? null
  : reviews.records[previewContext.value.tabId]?.detail?.request ?? null)
const previewWidth = PREVIEW_COMPARISON_WIDTH_PX
const previewReturnFocus = ref<HTMLElement | null>(null)
const showAnalysis = computed(() => analysis.active.analysis !== null)
const tab = computed(() => workspace.activeTab?.kind === 'review' ? workspace.activeTab : null)
const providerTab = computed(() => tab.value?.reviewSource === 'provider' ? tab.value : null)
const localTab = computed(() => tab.value?.reviewSource === 'local' ? tab.value : null)
const record = computed(() => providerTab.value === null ? null : reviews.records[providerTab.value.id] ?? null)
const activeAnalysisOwnerKey = computed(() => providerTab.value === null ? null
  : providerReviewTaskKey(providerTab.value.review, accountFor(providerTab.value.review.connectionId)))
watch(() => [activeAnalysisOwnerKey.value, analysis.active.phase, analysis.active.progress, analysis.active.analyzing] as const,
  ([ownerKey, phase, progress, analyzing]) => {
    if (ownerKey === null) return
    const task = analysis.analysisTask(ownerKey)
    if (task === undefined) return
    backgroundTasks.describe(task.taskId, reviewProgressTaskDetail(phase, progress, analyzing))
    if (phase !== null) backgroundTasks.report(task.taskId,
      Math.round(reviewProgressFraction(progress, phase) * BACKGROUND_TASK_PERCENT), BACKGROUND_TASK_PERCENT)
  })
const localReview = computed(() => localTab.value === null ? null : localPullRequests.reviews[localTab.value.id] ?? null)
const providerCouplingPath = ref<string | null>(null)
const providerCouplingPending = ref(false)
useBackgroundStatusTask({ kind: 'component-progress', active: () => providerCouplingPending.value,
  subject: () => COUPLING_COPY.working })
watch(() => [providerTab.value?.review.connectionId, providerTab.value?.review.remoteId] as const,
  async ([connectionId, remoteId], _, onCleanup) => {
    providerCouplingPath.value = null
    providerCouplingPending.value = false
    if (connectionId === undefined || remoteId === undefined) return
    let current = true
    onCleanup(() => { current = false })
    providerCouplingPending.value = true
    try {
      const result = await commands.resolveReviewTabRepository(connectionId, remoteId)
      if (current && result.status === 'ok') providerCouplingPath.value = result.data.repoPath
    } catch {
      if (current) providerCouplingPath.value = null
    } finally {
      if (current) providerCouplingPending.value = false
    }
  }, { immediate: true })
const couplingRepoPath = computed(() => localTab.value?.repoPath ?? providerCouplingPath.value ?? record.value?.linkedRepositoryPath ?? null)
const couplingPaths = computed(() => {
  if (localTab.value) return couplingFilePaths(localReview.value?.files.map(file => ({
    path: file.newPath ?? file.oldPath,
    previousPath: file.oldPath,
    renamed: file.status === COUPLING_RENAMED_FILE_KIND,
  })) ?? [])
  const detail = record.value?.detail
  if (detail === null || detail === undefined || detail.files.nextCursor !== null
    || detail.request.changedFiles === null || detail.files.items.length !== detail.request.changedFiles) return []
  return couplingFilePaths(detail.files.items.map(file => ({
    path: file.path,
    previousPath: file.previousPath,
    renamed: file.kind === COUPLING_RENAMED_FILE_KIND,
  })))
})
watch(() => tab.value?.id, () => { dependencyPaneOpen.value = false; dependencyInsights.clearSelection() })
watch(() => [analysis.active.analysis, analysis.active.analysis?.files.length, providerTab.value?.review] as const, ([currentAnalysis, , review]) => {
  if (currentAnalysis !== null && review !== undefined) void marks.activate(review, currentAnalysis.scope, currentAnalysis)
}, { immediate: true })
const detailReviewNodeId = ref<ReviewNodeId | null>(null)
watch(() => analysis.active.analysis?.scope, () => { detailReviewNodeId.value = null })
function accountFor(connectionId: string | undefined) {
  if (connectionId === undefined) return null
  return providers.accounts.find(candidate => candidate.connectionId === connectionId) ?? null
}
const account = computed(() => accountFor(providerTab.value?.review.connectionId))
const draft = computed(() => reviews.draft(tab.value?.id ?? ''))
const pageTitle = computed(() => tab.value?.label ?? PROVIDER_COPY.review)
const sessionCommentsPending = computed(() => (drafts.records[tab.value?.id ?? '']?.sessionDraft?.comments.length ?? 0) > 0)
const draftNotice = computed(() => {
  const state = drafts.records[tab.value?.id ?? '']
  if (state === undefined || state.syncState === 'resolving') return null
  if (state.localRepositoryId === null) return REVIEW_DRAFT_COPY.unavailable
  if (state.pullRequestId === null) return REVIEW_DRAFT_COPY.pullRequestUnavailable
  return sessionCommentsPending.value ? REVIEW_DRAFT_COPY.sessionComments : REVIEW_DRAFT_COPY.persisted
})
const draftSavedAt = computed(() => {
  const state = drafts.records[tab.value?.id ?? '']
  return state?.syncState === 'saved' ? state.draft?.updatedAt ?? null : null
})
const mode = computed<ReviewMode>(() => record.value?.section === 'constellation' ? 'constellation' : 'files')
const canAnalyze = computed(() => account.value !== null && analysis.active.analysis === null
  && analysis.active.recovery !== 'linkLocalRepository'
  && !analysis.active.loading && !analysis.active.analyzing)
const canRecover = computed(() => analysis.active.recovery === 'syncAndRetry')
const localAnalysisMode = computed(() => analysis.selectedAnchor !== null)
const detailPaneVisible = computed(() => (detailPaneOpen.value || dependencyPaneOpen.value) && mode.value === 'constellation')
const mainGrid = computed(() => showAnalysis.value && mode.value === 'files'
  ? REVIEW_WORKSPACE_GRID.withPlan
  : REVIEW_WORKSPACE_GRID.withoutPlan)
const priorityByPath = computed<Readonly<Record<string, ReviewPriority>>>(() => {
  const priorities = Object.create(null) as Record<string, ReviewPriority>
  for (const file of analysis.active.analysis?.files ?? []) {
    priorities[file.path] = file.reviewPriority
    if (file.previousPath !== null) priorities[file.previousPath] = file.reviewPriority
  }
  return priorities
})
const expansionKeysByStackId = computed(() => {
  const keysByStackId = new Map<string, ReadonlySet<string>>()
  for (const [ordinal, page] of Object.entries(analysis.active.pages)) {
    const keys = analysis.active.pageExpansions[Number(ordinal)]
    if (keys !== undefined) keysByStackId.set(page.stack.id, keys)
  }
  return keysByStackId
})
function back(): void { shell.navigate({ view: 'pullRequests', surface: shell.repositorySurface }) }
function togglePreview(): void {
  if (previewOpen.value) { closePreview(); return }
  if (providerTab.value === null || record.value?.detail === null || record.value?.detail === undefined) return
  previewContext.value = {
    tabId: providerTab.value.id,
    repositoryPath: drafts.records[providerTab.value.id]?.repoPath ?? null,
    pullRequestId: drafts.records[providerTab.value.id]?.pullRequestId ?? null,
    baseRevision: record.value.detail.request.baseOid,
    headRevision: record.value.detail.request.headOid,
  }
  previewReturnFocus.value = document.activeElement instanceof HTMLElement ? document.activeElement : null
  previewOpen.value = true
  void nextTick(() => previewPane.value?.focus())
}
async function closePreview(): Promise<void> {
  await nextTick()
  if (previewPane.value !== null) {
    await previewPane.value.closeComparison()
    return
  }
  onPreviewClosed()
}
function onPreviewClosed(): void {
  previewOpen.value = false
  previewContext.value = null
  void nextTick(() => previewReturnFocus.value?.isConnected && previewReturnFocus.value.focus({ preventScroll: true }))
}
function load(): void {
  if (providerTab.value) void reviews.load(providerTab.value.id)
  else if (localTab.value) void localPullRequests.loadReview(localTab.value.id)
}
async function trackAnalysis(review: WorkspaceReview, headOid: string | null, run: () => Promise<void>, retry: () => void): Promise<void> {
  const taskAccount = accountFor(review.connectionId)
  const ownerKey = providerReviewTaskKey(review, taskAccount)
  const existing = analysis.analysisTask(ownerKey)
  if (existing?.headOid === headOid) {
    await existing.promise
    return
  }
  if (existing !== undefined) backgroundTasks.abandon(existing.taskId)
  const taskId = backgroundTasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'review-analysis', subject: `${review.fullPath}#${review.number}`,
    identityKey: ownerKey })
  const isCurrentReview = (): boolean => {
    const current = analysis.activeReview
    return current !== null && current.connectionId === review.connectionId && current.remoteId === review.remoteId
      && current.number === review.number && analysis.activeHeadOid === headOid
  }
  const promise = (async () => {
    try {
      await run()
      if (isCurrentReview() && analysis.active.analyzing) {
        await new Promise<void>((resolve) => {
          const stop = watch(() => [analysis.active.analyzing, analysis.activeReview, analysis.activeHeadOid] as const,
            () => { if (!isCurrentReview() || !analysis.active.analyzing) { stop(); resolve() } })
          if (!isCurrentReview() || !analysis.active.analyzing) { stop(); resolve() }
        })
      }
      if (!isCurrentReview()) { backgroundTasks.abandon(taskId); return }
      const message = analysis.active.error
      if (message !== null) backgroundTasks.fail(taskId, message, {
        available: () => activeAnalysisOwnerKey.value === ownerKey,
        run: retry,
      }, false)
      else backgroundTasks.settle(taskId)
    } finally {
      analysis.removeAnalysisTask(ownerKey, taskId)
      if (backgroundTasks.tasks.some(task => task.id === taskId)) backgroundTasks.abandon(taskId)
    }
  })()
  analysis.registerAnalysisTask(ownerKey, { taskId, headOid, promise })
  await promise
}
function loadAnalysis(): void {
  const current = providerTab.value
  if (current === null) { analysis.deactivate(); return }
  const headOid = record.value?.detail?.request.headOid ?? null
  if (analysis.activeReview?.connectionId === current.review.connectionId
    && analysis.activeReview.remoteId === current.review.remoteId
    && analysis.activeReview.number === current.review.number
    && analysis.activeHeadOid === headOid && analysis.active.analyzing) return
  void trackAnalysis(
    current.review, headOid,
    () => analysis.load(current.review, headOid),
    loadAnalysis,
  )
}
function analyze(): void {
  const current = providerTab.value
  const headOid = record.value?.detail?.request.headOid
  if (current === null || headOid === undefined || account.value === null) return
  void trackAnalysis(current.review, headOid, () => analysis.analyze(current.review, headOid), analyze)
}
async function linkRepository(): Promise<void> {
  const current = providerTab.value
  if (current === null || shell.repositoryPickerOpen) return
  shell.repositoryPickerOpen = true
  try {
    const selected = await reviews.pickRepositoryForReview()
    if (selected.status === 'error') { toasts.show({ key: REVIEW_REPOSITORY_LINK_COPY.toastKey, kind: 'error', message: REVIEW_REPOSITORY_LINK_COPY.pickerFailed }); return }
    if (selected.data === null) return
    if (selected.data.kind !== 'local' || selected.data.path.length === 0) {
      toasts.show({ key: REVIEW_REPOSITORY_LINK_COPY.toastKey, kind: 'error', message: REVIEW_REPOSITORY_LINK_COPY.invalidSelection })
      return
    }
    const linked = await reviews.linkReviewRepository(
      selected.data.path, current.review.connectionId, current.review.remoteId
    )
    if (linked.status === 'error') {
      toasts.show({ key: REVIEW_REPOSITORY_LINK_COPY.toastKey, kind: linked.error.code === REVIEW_REPOSITORY_NOT_FOUND ? 'warning' : 'error',
        message: linked.error.code === REVIEW_REPOSITORY_NOT_FOUND ? REVIEW_REPOSITORY_LINK_COPY.noMatch : REVIEW_REPOSITORY_LINK_COPY.failed })
      return
    }
    if (providerTab.value?.id !== current.id) return
    await drafts.refreshRepository(current.id)
    const headOid = record.value?.detail?.request.headOid ?? null
    await trackAnalysis(current.review, headOid, () => analysis.load(current.review, headOid, true), loadAnalysis)
  } catch {
    toasts.show({ key: REVIEW_REPOSITORY_LINK_COPY.toastKey, kind: 'error', message: REVIEW_REPOSITORY_LINK_COPY.failed })
  } finally { shell.repositoryPickerOpen = false }
}
async function recover(): Promise<void> {
  const current = providerTab.value
  if (current === null || recovering.value) return
  recovering.value = true
  try {
    if (!await reviews.sync(current.id)) return
    if (providerTab.value?.id !== current.id) return
    await reviews.load(current.id)
    if (providerTab.value?.id !== current.id) return
    const headOid = reviews.records[current.id]?.detail?.request.headOid
    if (headOid !== undefined) await trackAnalysis(
      current.review, headOid, () => analysis.analyze(current.review, headOid),
      analyze,
    )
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
  const diffState = analysis.active.fileDiffs[node.fileId]
  if (diffState !== undefined && diffState.error !== null) void analysis.ensureFileDiff(node.fileId, true)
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
  nextFile: () => record.value?.section === 'files' && providerTab.value
    ? providerReview.value?.stepFile(1) : constellation.value?.nextFile(),
  previousFile: () => record.value?.section === 'files' && providerTab.value
    ? providerReview.value?.stepFile(-1) : constellation.value?.previousFile(),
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
  composerOpen: (target) => reviewComposerOpen.value && isReviewKeyboardTargetEditable(target),
})
onMounted(() => {
  analysis.updateFailureToast({ kind: 'mount' })
  if (providerTab.value && !providers.accounts.length && !providers.accountsLoading) void providers.loadAccounts()
  if (localTab.value && localReview.value?.record === null) load()
})
onUnmounted(() => analysis.updateFailureToast({ kind: 'unmount' }))
watch(() => [tab.value?.id, account.value?.connectionId, providers.accountsLoading], () => {
  if (providers.accountsLoading || !record.value || !providerTab.value) return
  if (!record.value.detail && !record.value.busy) load()
}, { immediate: true })
watch(() => localTab.value?.id, () => {
  if (localTab.value && localReview.value?.record === null && !localReview.value.loading) load()
}, { immediate: true })
watch(() => tab.value?.id, (id) => {
  if (previewContext.value !== null && previewContext.value.tabId !== id) void closePreview()
})
watch(() => providerTab.value?.id, (id) => {
  if (id !== undefined && ['unavailable', 'authorization'].includes(drafts.records[id]?.syncState ?? '')) void drafts.refreshRepository(id)
}, { immediate: true })
watch(() => [tab.value?.id, record.value?.section, record.value?.detail?.files.nextCursor,
  record.value?.detail?.files.items.length, record.value?.detail?.request.changedFiles, record.value?.busy] as const,
([id, section, cursor, loaded, total, busy]) => {
  if (id !== undefined && section === 'files' && !busy
    && (cursor !== null && cursor !== undefined || total !== null && total !== undefined && loaded !== undefined && loaded < total)) {
    void reviews.autoPageFiles(id)
  }
}, { immediate: true })
watch(() => [providerTab.value?.id, record.value?.detail, record.value?.detail?.files.nextCursor] as const, ([id, detail]) => {
  if (id === undefined || detail === null || detail === undefined
    || detail.request.baseOid === null || detail.files.nextCursor !== null) return
  drafts.syncSessionIdentity(id, detail.request.baseOid, detail.request.headOid, detail.files.items)
}, { immediate: true })
watch(() => [providerTab.value?.id, record.value?.detail?.request.headOid] as const,
  ([id, headOid], [previousId, previousHeadOid]) => {
    const detail = record.value?.detail
    if (id === undefined || id !== previousId || headOid === undefined || previousHeadOid === undefined
      || headOid === previousHeadOid || detail === null || detail === undefined || detail.request.baseOid === null) return
    void drafts.reconcileOnHeadMove(id, detail.request.baseOid, headOid)
  })
watch([
  () => providerTab.value?.review.connectionId,
  () => providerTab.value?.review.remoteId,
  () => providerTab.value?.review.number,
  () => record.value?.detail?.request.headOid,
], loadAnalysis, { immediate: true })
watch(() => [providerTab.value?.id, drafts.records[providerTab.value?.id ?? '']?.localRepositoryId] as const, ([id, localRepositoryId]) => {
  if (id === undefined || localRepositoryId === null || localRepositoryId === undefined
    || analysis.active.recovery !== 'linkLocalRepository' || providerTab.value === null) return
  const current = providerTab.value
  const headOid = record.value?.detail?.request.headOid ?? null
  void trackAnalysis(current.review, headOid, () => analysis.load(current.review, headOid, true), loadAnalysis)
})
watch(() => [tab.value?.id, record.value?.detail?.request.headOid] as const, () => {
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
      <GcEmptyState v-if="providerTab && (analysis.active.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE || providerCredentialUnavailable)" data-ui="review.credential-store-unavailable" icon="warning" :line="CREDENTIAL_STORE_COPY.unavailable" :detail="CREDENTIAL_STORE_COPY.detail">
        <GcButton @click="retryCredentialStore(async () => { await providers.loadAccounts(); loadAnalysis() })">{{ CREDENTIAL_STORE_COPY.retry }}</GcButton>
      </GcEmptyState>
      <template v-else-if="localTab && localReview">
        <div v-if="localReview.error && localReview.record === null"><GcButton @click="back">{{ LOCAL_PULL_REQUEST_COPY.back }}</GcButton><GcButton :disabled="localReview.loading" @click="load">{{ REVIEW_TAB_COPY.retry }}</GcButton></div>
        <template v-if="localReview.record">
          <GcCouplingWarnings :repo-path="couplingRepoPath" :paths="couplingPaths" context="review" />
          <GcReviewHeader
            :local-record="localReview.record"
            :mode="mode"
            :busy="localReview.loading"
            @refresh="load"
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
        <div class="flex gap-gc-8"><GcButton @click="back">
          {{ REVIEW_TAB_COPY.accounts }}
        </GcButton><GcButton
          :disabled="record.busy || providers.accountsLoading"
          @click="load"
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
          @refresh="load"
          @analyze="analyze"
          @link-repository="linkRepository"
          @recover="recover"
          @preview="togglePreview"
          @review="providerReview?.focusReview()"
          @discard="providerReview?.requestDiscardReview()"
          @update:mode="setMode"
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
            @section="record.section = $event"
            @selected-path="record.selectedPath = $event"
            @draft="reviews.setDraft(providerTab.id, { body: $event })"
            @action="reviews.setDraft(providerTab.id, { action: $event })"
            @more="reviews.more(providerTab.id, $event)"
            @submit="reviews.submit(providerTab.id)"
            @clear-stack-scope="selectStack(null)"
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
                @dependency-details="openDependencyDetails"
                @open-detail="openDetailFromCanvas"
                @request-file-diffs="analysis.requestVisibleFileDiffs"
                @select-anchor="selectAnchor"
                @select-node="selectReviewNode"
                @set-density="analysis.updateDensity"
                @set-node-expanded="analysis.updateNodeExpanded"
                @set-nodes-expanded="analysis.updateNodesExpanded"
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
            @analyze="analyze"
            @link-repository="linkRepository"
            @select-anchor="selectFileAnchor"
            @set-density="analysis.updateDensity"
            @set-node-expanded="analysis.updateNodeExpanded"
            @set-nodes-expanded="analysis.updateNodesExpanded"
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
      @close="onPreviewClosed"
    />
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
.review-workspace-main { position: relative; display: grid; min-width: 0; min-height: 0; flex: 1; gap: var(--gc-island-gap); overflow: hidden; }
.review-stack-menu-section { border-top: var(--gc-size-1) solid var(--gc-bd); margin-top: var(--gc-size-4); padding-top: var(--gc-size-4); }
.recovery { padding: var(--gc-size-16); }
@media (max-width: 900px) { .review-workspace-main { grid-template-columns: minmax(0, 1fr) !important; overflow: auto; padding-right: 0 !important; } }
</style>
