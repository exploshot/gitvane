<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from 'vue'
import GcReviewWorkspaceContent from '@/components/organisms/GcReviewWorkspaceContent.vue'
import GcPageTemplate from '@/components/templates/GcPageTemplate.vue'
import { useDependencyInsightsStore } from '@/stores/dependencyInsights'
import { commands, type ReviewAnchor, type ReviewFile, type ReviewNodeId, type ReviewPriority, type ReviewStack, type WorkspaceReview } from '@/types/generated/bindings'
import { isReviewKeyboardTargetEditable, useReviewKeyboard } from '@/composables/useReviewKeyboard'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useCredentialApprovalTask } from '@/composables/useCredentialApprovalTask'
import { reviewComposerOpen } from '@/composables/useReviewLineComments'
import { useProvidersStore } from '@/stores/providers'
import { useReviewTabsStore } from '@/stores/reviewTabs'
import type { ReviewTabSection } from '@/stores/reviewTabs'
import { useReviewDraftsStore } from '@/stores/reviewDrafts'
import { useWorkspaceStore } from '@/stores/workspace'
import { useShellStore } from '@/stores/shell'
import { useReviewMarksStore } from '@/stores/reviewMarks'
import { REVIEW_ANALYSIS_SOURCE, reviewAnalysisFailureMessageKey, useReviewAnalysisStore } from '@/stores/reviewAnalysis'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { providerReviewTaskKey, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { REVIEW_REPOSITORY_LINK_COPY, REVIEW_REPOSITORY_NOT_FOUND } from '@/constants/reviewRepository'
import { REVIEW_DRAFT_COPY } from '@/constants/reviewDrafts'
import { COUPLING_COPY, COUPLING_RENAMED_FILE_KIND } from '@/constants/repositoryCoupling'
import { couplingFilePaths } from '@/utils/repositoryCoupling'
import { PROVIDER_COPY } from '@/constants/providers'
import { CREDENTIAL_STORE_PENDING_CODE, CREDENTIAL_STORE_UNAVAILABLE_CODE } from '@/constants/credentialStore'
import { BACKGROUND_TASK_PERCENT, BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { reviewTaskProgress, reviewProgressTaskDetail } from '@/constants/reviewAnalysis'
import type { ReviewMode } from '@/constants/reviewAnalysis'
import type { ReviewStackScope } from '@/constants/reviewFileTree'
const workspace = useWorkspaceStore()
const providers = useProvidersStore()
const reviews = useReviewTabsStore()
const drafts = useReviewDraftsStore()
const shell = useShellStore()
const analysis = useReviewAnalysisStore()
const localPullRequests = useLocalPullRequestsStore()
const backgroundTasks = useBackgroundTasksStore()
const toasts = useToastStore()
const marks = useReviewMarksStore()
const lastCredentialRetryGeneration = ref<number | null>(null)
const selectedAnchor = ref<ReviewAnchor | null>(null)
const selectedStackId = ref<string | null>(null)
const scopedStackId = ref<string | null>(null)
const recovering = ref(false)
const dependencyPaneOpen = ref(false)
const dependencyReturnFocus = ref<HTMLElement | null>(null)
function openDependencyDetails(anchor: HTMLElement | null): void {
  dependencyReturnFocus.value = anchor
  dependencyPaneOpen.value = true
}
const dependencyInsights = useDependencyInsightsStore()
const detailPaneOpen = ref(false)
const shortcutSheetOpen = ref(false)
const content = ref<InstanceType<typeof GcReviewWorkspaceContent> | null>(null)
const previewOpen = ref(false)
const previewContext = ref<{
  tabId: string
  repositoryPath: string | null
  pullRequestId: string | null
  baseRevision: string | null
  headRevision: string
} | null>(null)
const previewReturnFocus = ref<HTMLElement | null>(null)
const tab = computed(() => workspace.activeTab?.kind === 'review' ? workspace.activeTab : null)
const providerTab = computed(() => tab.value?.reviewSource === 'provider' ? tab.value : null)
const record = computed(() => providerTab.value === null ? null : reviews.records[providerTab.value.id] ?? null)
useCredentialApprovalTask(() => providerTab.value !== null
  && (analysis.active.errorCode === CREDENTIAL_STORE_PENDING_CODE
    || Object.values(analysis.active.pageWaiting).some(Boolean)
    || record.value?.unavailable?.kind === 'credentialPending'),
  () => providerTab.value?.repoPath ?? null,
  () => providerTab.value?.review.connectionId ?? null)
const localTab = computed(() => tab.value?.reviewSource === 'local' ? tab.value : null)
const activeAnalysisOwnerKey = computed(() => providerTab.value === null ? null
  : providerReviewTaskKey(providerTab.value.review, accountFor(providerTab.value.review.connectionId)))
watch(() => [activeAnalysisOwnerKey.value, analysis.active.phase, analysis.active.progress, analysis.active.analyzing] as const,
  ([ownerKey, phase, progress, analyzing]) => {
    if (ownerKey === null) return
    const task = analysis.analysisTask(ownerKey)
    if (task === undefined) return
    backgroundTasks.describe(task.taskId, reviewProgressTaskDetail(phase, progress, analyzing, analysis.active.headRestartCount))
    if (phase !== null) {
      const fraction = reviewTaskProgress(progress, phase)
      backgroundTasks.report(task.taskId, Math.round((fraction ?? 0) * BACKGROUND_TASK_PERCENT),
        fraction === null ? null : BACKGROUND_TASK_PERCENT)
    }
  })
const localReview = computed(() => localTab.value === null ? null : localPullRequests.reviews[localTab.value.id] ?? null)
const providerCouplingPath = ref<string | null>(null)
const providerCouplingPending = ref(false)
useBackgroundStatusTask({ kind: 'component-progress', active: () => providerCouplingPending.value,
  subject: () => COUPLING_COPY.working })
watch(() => [providerTab.value?.id, providerTab.value?.review.connectionId, providerTab.value?.review.remoteId] as const,
  async ([reviewId, connectionId, remoteId], _, onCleanup) => {
    providerCouplingPath.value = null
    providerCouplingPending.value = false
    if (reviewId === undefined || connectionId === undefined || remoteId === undefined) return
    let current = true
    onCleanup(() => { current = false })
    providerCouplingPending.value = true
    try {
      const path = await reviews.resolveCouplingRepositoryPath(connectionId, remoteId, () => current && providerTab.value?.id === reviewId)
      if (current) providerCouplingPath.value = path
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
const canAnalyze = computed(() => !analysis.active.loading
  && !analysis.active.analyzing && !analysis.active.preferencesLoading)
const detailPaneVisible = computed(() => (detailPaneOpen.value || dependencyPaneOpen.value) && mode.value === 'constellation')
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
  void nextTick(() => content.value?.focusPreview())
}
async function closePreview(): Promise<void> {
  await nextTick()
  if (await content.value?.closeComparison()) return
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
async function trackAnalysis(review: WorkspaceReview, headOid: string | null, run: () => Promise<void>, retry: () => void,
  replaceExisting = false): Promise<void> {
  const taskAccount = accountFor(review.connectionId)
  const ownerKey = providerReviewTaskKey(review, taskAccount)
  const existing = analysis.analysisTask(ownerKey)
  if (!replaceExisting && existing?.headOid === headOid) {
    await (existing.ready ?? existing.promise)
    return
  }
  if (existing !== undefined) backgroundTasks.abandon(existing.taskId)
  const taskId = backgroundTasks.begin({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'review-analysis', subject: `${review.fullPath}#${review.number}`,
    identityKey: ownerKey })
  const isCurrentReview = (): boolean => {
    const current = analysis.activeReview
    return current !== null && current.connectionId === review.connectionId && current.remoteId === review.remoteId
      && current.number === review.number && analysis.analysisTask(ownerKey)?.taskId === taskId
      && analysis.activeHeadOid === analysis.analysisTask(ownerKey)?.headOid
  }
  const ready = (async () => {
    let resolveHeadChange!: () => void
    const headChanged = new Promise<void>(resolve => { resolveHeadChange = resolve })
    const stopHeadWatch = watch(() => [analysis.analysisTask(ownerKey)?.headOid,
      analysis.analysisTask(ownerKey)?.taskId] as const,
    ([nextHeadOid, nextTaskId]) => {
      if (nextHeadOid !== headOid || nextTaskId !== taskId) resolveHeadChange()
    }, { flush: 'sync' })
    try {
      await Promise.race([run(), headChanged])
    } finally {
      stopHeadWatch()
    }
  })()
  const promise = (async () => {
    try {
      await ready
      const pending = (): boolean => analysis.active.loading || analysis.active.analyzing || analysis.active.preferencesLoading
      if (isCurrentReview() && pending()) {
        await new Promise<void>((resolve) => {
          const stop = watch(() => [analysis.active.loading, analysis.active.analyzing, analysis.active.preferencesLoading,
            analysis.activeReview, analysis.activeHeadOid] as const,
          () => { if (!isCurrentReview() || !pending()) { stop(); resolve() } }, { flush: 'post' })
          if (!isCurrentReview() || !pending()) { stop(); resolve() }
        })
      }
      if (!isCurrentReview()) { backgroundTasks.abandon(taskId); return }
      if (analysis.active.credentialWaitingSources.size > 0) { backgroundTasks.abandon(taskId); return }
      const failure = analysis.active.failures[REVIEW_ANALYSIS_SOURCE]
      if (failure !== undefined && failure.code !== CREDENTIAL_STORE_PENDING_CODE) backgroundTasks.fail(taskId, failure.message, {
        available: () => activeAnalysisOwnerKey.value === ownerKey,
        run: retry,
      }, false, failure.code, reviewAnalysisFailureMessageKey(review, analysis.activeScopeKey, analysis.activeHeadOid))
      else if (failure === undefined) backgroundTasks.settle(taskId)
      else backgroundTasks.abandon(taskId)
    } finally {
      analysis.removeAnalysisTask(ownerKey, taskId)
      if (backgroundTasks.tasks.some(task => task.id === taskId)) backgroundTasks.abandon(taskId)
    }
  })()
  analysis.registerAnalysisTask(ownerKey, { taskId, headOid, promise, ready })
  await ready
}
function loadAnalysis(): void {
  const current = providerTab.value
  if (current === null) { analysis.deactivate(); return }
  const headOid = record.value?.detail?.request.headOid ?? null
  if (headOid === null) {
    const active = analysis.activeReview
    if (active !== null && (active.connectionId !== current.review.connectionId
      || active.remoteId !== current.review.remoteId || active.number !== current.review.number)) analysis.deactivate()
    return
  }
  if (analysis.activeReview?.connectionId === current.review.connectionId
    && analysis.activeReview.remoteId === current.review.remoteId
    && analysis.activeReview.number === current.review.number
    && (analysis.active.loading || analysis.active.analyzing || analysis.active.preferencesLoading)) {
    if (analysis.activeHeadOid === headOid) return
    void analysis.restartForNewHead(current.review, headOid)
    return
  }
  void trackAnalysis(
    current.review, headOid,
    () => analysis.load(current.review, headOid),
    loadAnalysis,
  )
}
function analyze(): void {
  const current = providerTab.value
  const headOid = record.value?.detail?.request.headOid
  if (current === null || headOid === undefined) return
  if (analysis.active.error !== null || Object.keys(analysis.active.pageErrors).length > 0) {
    void analysis.recoverFailure()
    return
  }
  void trackAnalysis(current.review, headOid, () => analysis.analyze(current.review, headOid), analyze)
}
async function linkRepository(): Promise<boolean> {
  const current = providerTab.value
  if (current === null || shell.repositoryPickerOpen) return false
  const pickerKey = JSON.stringify([REVIEW_REPOSITORY_LINK_COPY.toastKey, current.id, 'picker'])
  let linkKey: string | null = null
  shell.repositoryPickerOpen = true
  try {
    const selected = await reviews.pickRepositoryForReview()
    if (selected.status === 'error') { toasts.show({ key: pickerKey, kind: 'error', message: REVIEW_REPOSITORY_LINK_COPY.pickerFailed }); return false }
    if (selected.data === null) return false
    if (selected.data.kind !== 'local' || selected.data.path.length === 0) {
      toasts.show({ key: pickerKey, kind: 'error', message: REVIEW_REPOSITORY_LINK_COPY.invalidSelection })
      return false
    }
    useMessagesStore().dismissKey(pickerKey)
    const key = JSON.stringify([REVIEW_REPOSITORY_LINK_COPY.toastKey, current.id, 'link', selected.data.path])
    linkKey = key
    const linked = await reviews.linkReviewRepository(
      selected.data.path, current.review.connectionId, current.review.remoteId
    )
    if (linked.status === 'error') {
      toasts.show({ key, kind: linked.error.code === REVIEW_REPOSITORY_NOT_FOUND ? 'warning' : 'error',
        message: linked.error.code === REVIEW_REPOSITORY_NOT_FOUND ? REVIEW_REPOSITORY_LINK_COPY.noMatch : REVIEW_REPOSITORY_LINK_COPY.failed })
      return false
    }
    if (providerTab.value?.id !== current.id) return false
    const hasManifest = analysis.active.manifest !== null
    useMessagesStore().dismissKey(key)
    void drafts.refreshRepository(current.id)
    const headOid = record.value?.detail?.request.headOid ?? null
    shell.repositoryPickerOpen = false
    await trackAnalysis(current.review, headOid,
      () => hasManifest ? analysis.load(current.review, headOid, true) : analysis.analyze(current.review, headOid),
      loadAnalysis, true)
    return true
  } catch {
    toasts.show({ key: linkKey ?? pickerKey, kind: 'error', message: REVIEW_REPOSITORY_LINK_COPY.failed })
    return false
  } finally { shell.repositoryPickerOpen = false }
}
async function recover(deferAnalysis = false): Promise<boolean> {
  const current = providerTab.value
  if (current === null || recovering.value) return false
  recovering.value = true
  try {
    if (!await reviews.sync(current.id)) return false
    if (providerTab.value?.id !== current.id) return false
    if (!await reviews.load(current.id, undefined, { suppressFailureMessage: true })) return false
    if (providerTab.value?.id !== current.id) return false
    const headOid = reviews.records[current.id]?.detail?.request.headOid
    if (headOid === undefined) return false
    if (deferAnalysis) return true
    recovering.value = false
    await trackAnalysis(current.review, headOid, () => analysis.analyze(current.review, headOid), analyze, true)
    return true
  } finally { recovering.value = false }
}
function setSection(next: ReviewTabSection): void { if (record.value) record.value.section = next }
function setSelectedPath(path: string | null): void { if (record.value) record.value.selectedPath = path }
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
  void analysis.focusStack(ordinal)
}
function fileIdForAnchor(anchor: ReviewAnchor): string | null {
  const file = analysis.active.analysis?.files
    .find((candidate) => candidate.path === anchor.filePath || candidate.previousPath === anchor.filePath)
  return file?.id ?? null
}
function selectReviewNode(node: ReviewNodeId): void {
  dependencyPaneOpen.value = false
  dependencyInsights.clearSelection()
  openDetailPane()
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
function openFullDiff(selection: { path: string; anchor: ReviewAnchor | null }): void {
  if (record.value === null) return
  selectedStackId.value = null
  scopedStackId.value = null
  record.value.selectedPath = selection.path
  record.value.section = 'files'
  selectedAnchor.value = selection.anchor
  if (selection.anchor !== null) selectAnchor(selection.anchor)
}
function openDetailPane(): void {
  if (mode.value !== 'constellation') return
  detailPaneOpen.value = true
}
function closeDetailPane(): void {
  if (dependencyPaneOpen.value) dependencyReturnFocus.value?.focus({ preventScroll: true })
  if (detailPaneVisible.value) {
    content.value?.requestClose()
    return
  }
  finishDetailPaneClose()
}
function finishDetailPaneClose(): void {
  dependencyPaneOpen.value = false
  dependencyInsights.clearSelection()
  detailPaneOpen.value = false
}
function toggleDetailPane(): void {
  if (!detailPaneVisible.value) { openDetailPane(); return }
  content.value?.toggleCollapsed()
}
function maximizeDetailPane(): void {
  if (!detailPaneVisible.value) { openDetailPane(); return }
  content.value?.toggleMaximized()
}
useReviewKeyboard({
  constellationActive: () => mode.value === 'constellation',
  setDensity: (density) => content.value?.chooseDensity(density),
  markRead: () => content.value?.markCurrentRead(),
  setMode,
  showComments,
  nextStep: () => content.value?.nextStep(),
  previousStep: () => content.value?.previousStep(),
  nextFile: () => record.value?.section === 'files' && providerTab.value
    ? content.value?.stepFile(1) : content.value?.nextFile(),
  previousFile: () => record.value?.section === 'files' && providerTab.value
    ? content.value?.stepFile(-1) : content.value?.previousFile(),
  nextStack: () => content.value?.nextStack(),
  previousStack: () => content.value?.previousStack(),
  toggleExpandNode: () => content.value?.toggleExpandCurrent(),
  commentOnLine: openDetailPane,
  zoomIn: () => content.value?.zoomIn(),
  zoomOut: () => content.value?.zoomOut(),
  zoomToFit: () => content.value?.zoomToFit(),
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
  analysis.setRecoveryHandlers({ linkLocalRepository: linkRepository, syncAndRetry: recover })
  analysis.publishToastFailure({ kind: 'mount' })
  if (providerTab.value && !providers.accounts.length && !providers.accountsLoading
    && !providers.unavailable.some(account => account.connectionId === providerTab.value?.review.connectionId
      && 'errorCode' in account && account.errorCode === CREDENTIAL_STORE_UNAVAILABLE_CODE && account.credentialStoreReason === 'promptPending')) void providers.loadAccounts()
  if (localTab.value && localReview.value?.record === null) load()
})
onUnmounted(() => {
  analysis.setRecoveryHandlers(null)
  analysis.publishToastFailure({ kind: 'unmount' })
})
watch(() => [tab.value?.id, account.value?.connectionId, providers.accountsLoading], () => {
  if (providers.accountsLoading || !record.value || !providerTab.value) return
  if (account.value === null && (providers.accountsLoaded || providers.error !== null)) return
  if (!record.value.detail && !record.value.busy) load()
}, { immediate: true })
watch(() => [account.value?.connectionId, providers.accountsLoading, providers.accountLoadGeneration,
  analysis.active.errorCode] as const, ([connectionId, loading, generation, errorCode]) => {
  if (connectionId === undefined || loading || errorCode !== CREDENTIAL_STORE_PENDING_CODE
    || lastCredentialRetryGeneration.value === generation) return
  lastCredentialRetryGeneration.value = generation
  loadAnalysis()
})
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
  if (next === 'constellation') return
  dependencyPaneOpen.value = false
  dependencyInsights.clearSelection()
  detailPaneOpen.value = false
  analysis.clearSelectedDiff()
})
</script>
<template>
  <GcPageTemplate class="review-workspace">
    <template #header><h1 class="page-heading">{{ pageTitle }}</h1></template>
    <GcReviewWorkspaceContent ref="content" :tab="tab" :provider-tab="providerTab" :local-tab="localTab"
      :local-review="localReview" :record="record" :account="account" :coupling-repo-path="couplingRepoPath"
      :coupling-paths="couplingPaths" :mode="mode" :draft-notice="draftNotice" :draft-saved-at="draftSavedAt"
      :session-comments-pending="sessionCommentsPending" :can-analyze="canAnalyze"
      :priority-by-path="priorityByPath" :stack-scope="stackScope"
      :selected-anchor="selectedAnchor" :selected-stack-id="selectedStackId" :expansion-keys-by-stack-id="expansionKeysByStackId"
      :detail-pane-visible="detailPaneVisible" :detail-review-node-id="detailReviewNodeId" :dependency-pane-open="dependencyPaneOpen"
      :dependency-return-focus="dependencyReturnFocus"
      :preview-open="previewOpen" :preview-context="previewContext" :shortcut-sheet-open="shortcutSheetOpen"
      @load-analysis="loadAnalysis" @back="back" @load="load" @analyze="analyze" @link-repository="linkRepository"
      @toggle-preview="togglePreview" @select-stack="selectStack"
      @open-dependency-details="openDependencyDetails"
      @open-full-diff="openFullDiff"
      @select-anchor="selectAnchor" @select-file-anchor="selectFileAnchor" @select-review-node="selectReviewNode"
      @request-stack="requestStack" @finish-detail-pane-close="finishDetailPaneClose" @close-detail-pane="closeDetailPane"
      @preview-closed="onPreviewClosed"
      @close-shortcuts="shortcutSheetOpen = false" @section="setSection" @selected-path="setSelectedPath" />
  </GcPageTemplate>
</template>
<style scoped>
.review-workspace { position: relative; display: flex; flex-direction: column; height: 100%; min-height: 0; }
.page-heading { position: absolute; width: var(--gc-size-1); height: var(--gc-size-1); overflow: hidden; clip: rect(0 0 0 0); white-space: nowrap; }
</style>
