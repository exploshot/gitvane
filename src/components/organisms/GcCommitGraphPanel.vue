<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import { storeToRefs } from 'pinia'
import { computed, onBeforeUnmount, ref, watch } from 'vue'

import { errorMessage } from '@/utils/ipcError'
import GcButton from '@/components/atoms/GcButton.vue'
import GcIconButton from '@/components/atoms/GcIconButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcCommitGraphHeader from '@/components/molecules/GcCommitGraphHeader.vue'
import GcHistoryCodeSearch from '@/components/organisms/GcHistoryCodeSearch.vue'
import GcDestructiveConfirmation from '@/components/organisms/GcDestructiveConfirmation.vue'
import GcIndexedCommitGraph from '@/components/organisms/GcIndexedCommitGraph.vue'
import type { CommitNode } from '@/types/generated/bindings'
import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import GcCommitGraphView from '@/components/organisms/GcCommitGraphView.vue'
import { useCommitActions } from '@/composables/commitActions'
import { useDestructiveConfirmation } from '@/composables/useDestructiveConfirmation'
import { graphPinFor, reconcileGraphPin, toggleGraphPin } from '@/composables/graphPin'
import {
  COMMIT_ACTION_COPY,
  COMMIT_ACTION_IDS,
  COMMIT_MESSAGE_SEPARATOR,
  COMMIT_PROMPT_BY_ACTION,
} from '@/constants/commitActions'
import type { CommitActionPrompt, CommitActionRequest, CommitPromptKind } from '@/constants/commitActions'
import {
  CONFIRMED_RESET_MODE,
  FIRST_MAINLINE_PARENT_INDEX,
  HISTORY_ACTION_COPY,
  RESET_MODE_BY_ACTION,
} from '@/constants/historyActions'
import type { ResetActionId } from '@/constants/historyActions'
import type { MainlineCandidate } from '@/constants/destructiveConfirmation'
import type { GraphRevealTarget } from '@/composables/useGraphDisplayRows'
import { graphMinimumWidth, useGraphColumns } from '@/composables/useGraphColumns'
import { collectGraphWorktrees } from '@/composables/useGraphWorktrees'
import { graphSeedFilterFor } from '@/composables/graphSeedFilter'
import { useGraphPages } from '@/composables/useGraphPages'
import { resolveGraphRefEntry } from '@/composables/useGraphRefMenu'
import type { GraphRefRequest } from '@/composables/useGraphRefMenu'
import { useRepositoryModes } from '@/composables/useRepositoryModes'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { reorderedHistoryPlan } from '@/composables/historyReorder'
import type { HistoryReorderDrop } from '@/composables/historyReorder'
import { prepareHistoryReorder } from '@/composables/useHistoryReorderPlan'
import type { HistoryReorderReady } from '@/composables/useHistoryReorderPlan'
import { HISTORY_REORDER_COPY } from '@/constants/historyReorder'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import { GRAPH_REF_MENU_COPY } from '@/constants/graphRefMenu'
import { INDEX_COPY } from '@/constants/indexedHistory'
import { GRAPH_INSIGHTS_COPY } from '@/constants/graphInsights'
import { useRemoteConnectionsStore } from '@/stores/remoteConnections'
import { useToastStore } from '@/stores/toasts'
import { useMessagesStore } from '@/stores/messages'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import { useWorkspaceStore } from '@/stores/workspace'
import { useRebaseStore } from '@/stores/rebase'
import { useShellStore } from '@/stores/shell'
import { commitRange, commitSelectionGesture, type CommitSelectionGesture } from '@/utils/commitSelection'

const props = withDefaults(defineProps<{ now: number; query?: string; searchOpen?: boolean; selectedWorktree?: string | null; revealTarget?: GraphRevealTarget | null; compareSha?: string | null; selectionShas?: ReadonlySet<string> }>(), { query: '', searchOpen: false, selectedWorktree: null, revealTarget: null, compareSha: null, selectionShas: () => new Set<string>() })
const emit = defineEmits<{ inspectWorktree: [path: string]; select: [sha: string]; reveal: [sha: string]; closeSearch: []; toggleSelection: [sha: string]; selectRange: [selection: { end: string; shas: readonly string[] }]; rangeUnavailable: [] }>()
const insightsEnabled = ref(false)
const insightsStatus = ref<'off' | 'loading' | 'ready' | 'unavailable' | 'error'>('off')
const selectionShas = computed(() => props.selectionShas)
const store = useRepositoryStore()
const backgroundTasks = useBackgroundTasksStore()
const workspace = useWorkspaceStore()
const rebase = useRebaseStore()
const shell = useShellStore()
const remoteConnections = useRemoteConnectionsStore()
const navigation = useRepositoryNavigation()
const modes = useRepositoryModes()
let selectionGesture: CommitSelectionGesture = 'replace'
let selectionEpoch = 0
const indexedGraph = ref<InstanceType<typeof GcIndexedCommitGraph> | null>(null)
const refOperationPending = ref(false)
const refOperationError = ref<string | null>(null)
let refScopeEpoch = 0
const refContextKey = computed(() => JSON.stringify([store.activeTabId, store.repoPath, store.loadGeneration]))
watch(refContextKey, () => { selectionEpoch += 1 })
const reorderReady = ref<HistoryReorderReady | null>(null)
const reorderPreflightReason = ref<string>(HISTORY_REORDER_COPY.checking)
const reorderSubmitting = ref(false)
let reorderEpoch = 0
watch([refContextKey, () => store.branches, () => store.loadState], () => {
  const epoch = ++reorderEpoch
  reorderReady.value = null
  reorderPreflightReason.value = HISTORY_REORDER_COPY.checking
  const path = store.repoPath
  if (path === null || store.loadState !== 'ready') { reorderPreflightReason.value = HISTORY_REORDER_COPY.unavailable; return }
  void prepareHistoryReorder(path, store.currentBranch, store.remoteBranches).then(result => {
    if (epoch !== reorderEpoch) return
    reorderReady.value = result.ready
    reorderPreflightReason.value = result.reason ?? ''
  }).catch((reason: unknown) => {
    if (epoch === reorderEpoch) reorderPreflightReason.value = reason instanceof Error ? reason.message : HISTORY_REORDER_COPY.invalid
  })
}, { immediate: true })
const reorderReason = computed(() => {
  if (reorderSubmitting.value) return HISTORY_REORDER_COPY.checking
  const path = store.repoPath
  if (path !== null) {
    const session = rebase.sessionFor(path)
    if (session.busy || session.recoveryState === 'loading' || session.execution?.pause || session.executionFailed
      || session.recoveries.some(recovery => recovery.phase !== 'aborted')) return HISTORY_REORDER_COPY.recovery
    if (session.plan !== null && session.execution === null) return HISTORY_REORDER_COPY.draft
  }
  return reorderReady.value === null ? reorderPreflightReason.value : null
})
const reorderableShas = computed<ReadonlySet<string>>(() => reorderReason.value === null && reorderReady.value !== null ? reorderReady.value.shas : new Set<string>())
async function reorderCommit(drop: HistoryReorderDrop): Promise<void> {
  const path = store.repoPath
  const epoch = reorderEpoch
  if (path === null || reorderReason.value !== null || reorderSubmitting.value) return
  reorderSubmitting.value = true
  try {
    const checked = await prepareHistoryReorder(path, store.currentBranch, store.remoteBranches)
    if (epoch !== reorderEpoch || store.repoPath !== path) return
    if (checked.ready === null) { commits.error.value = checked.reason; return }
    if (!checked.ready.shas.has(drop.sourceSha) || !checked.ready.shas.has(drop.targetSha)) { commits.error.value = HISTORY_REORDER_COPY.boundary; return }
    const plan = reorderedHistoryPlan(checked.ready.plan, drop)
    if (plan === null) return
    await rebase.loadRecoveries(path)
    if (epoch !== reorderEpoch || store.repoPath !== path) return
    const session = rebase.sessionFor(path)
    if (session.recoveryState !== 'ready' || session.recoveryError !== null || session.recoveries.some(recovery => recovery.phase !== 'aborted')
      || session.busy || session.execution?.pause || session.executionFailed) { commits.error.value = HISTORY_REORDER_COPY.recovery; return }
    if (session.plan !== null && session.execution === null) { commits.error.value = HISTORY_REORDER_COPY.draft; return }
    session.upstreamOid = plan.upstreamOid
    session.headOid = plan.headOid
    session.plan = plan
    session.execution = null
    session.recovery = null
    session.executionFailed = false
    await rebase.executePlan(path, store.activeTabId)
    if (epoch !== reorderEpoch || store.repoPath !== path) return
    const result = rebase.sessionFor(path)
    if (result.error !== null) commits.error.value = result.error.message
    if (result.execution?.pause || result.error !== null) shell.navigate({ view: 'repository', surface: 'rebase' })
  } catch (reason: unknown) {
    if (epoch === reorderEpoch && store.repoPath === path) commits.error.value = reason instanceof Error ? reason.message : HISTORY_REORDER_COPY.failed
  } finally {
    reorderSubmitting.value = false
  }
}
const refWorktrees = computed(() => store.worktreeRows.map(row => ({ path: row.worktree.path, branchName: row.worktree.branchName })))
const refActionPending = computed(() => refOperationPending.value || store.branchCheckoutPending || store.loadState !== 'ready'
  || store.worktreeMutationPending || Object.values(store.stagingPending).some(Boolean))
const refActionError = computed(() => refOperationError.value ?? store.branchCheckoutError?.message ?? null)
const commits = useCommitActions(computed(() => store.repoPath), async () => { await store.refreshRepository() })
const messages = useMessagesStore()
watch(commits.notice, notice => {
  if (notice !== null) messages.add({ key: `commit-action:${notice}`, severity: 'info', source: COMMIT_ACTION_COPY.outcomeTitle, text: notice })
})
watch(() => commits.error.value, failure => {
  if (failure) messages.add({ key: `${store.repoPath}:${failure}`, severity: 'error', source: COMMIT_ACTION_COPY.failed, text: failure })
})
const confirmation = useDestructiveConfirmation(computed(() => store.repoPath ?? ''))
const prompt = ref<CommitActionPrompt | null>(null)
const promptCopy = computed(() => prompt.value === null ? null : COMMIT_ACTION_COPY.prompts[prompt.value.kind])
watch([() => store.activeTabId, () => store.repoPath], () => {
  refScopeEpoch += 1
  refOperationPending.value = false
  refOperationError.value = null
  commits.reset()
  confirmation.cancel()
  prompt.value = null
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
      const parentRepoPath = store.repoPath
      if (parentRepoPath === null) { refOperationError.value = GRAPH_REF_MENU_COPY.unavailable; return }
      const failure = await navigation.openWorktree(parentRepoPath, entry.worktreePath)
      if (epoch === refScopeEpoch && failure !== null) refOperationError.value = failure.message
    } else if (action === 'switch' && await store.checkoutBranch(entry.fullName)) {
      if (epoch !== refScopeEpoch || store.currentBranch?.fullName !== entry.fullName) return
      onSelect(store.currentBranch.targetSha)
    }
  } catch (reason: unknown) {
    if (epoch === refScopeEpoch) refOperationError.value = errorMessage(reason, GRAPH_REF_MENU_COPY.failed)
  } finally {
    if (epoch === refScopeEpoch) refOperationPending.value = false
  }
}
async function openGraphWorktree(request: { path: string; repositoryKey: string | null; contextKey: string | null }): Promise<void> {
  const repositoryKey = store.repoPath
  if (refActionPending.value || repositoryKey === null || request.repositoryKey !== repositoryKey || request.contextKey !== refContextKey.value) return
  if (request.path === repositoryKey || !store.worktreeRows.some(row => row.worktree.path === request.path)) return
  const epoch = refScopeEpoch
  const tabId = store.activeTabId
  const ownsOpenTab = () => epoch === refScopeEpoch && tabId !== null && workspace.tabFor(tabId)?.repoPath === repositoryKey
  refOperationPending.value = true
  try {
    const failure = await navigation.openWorktree(repositoryKey, request.path)
    if (failure !== null && ownsOpenTab()) toasts.show({ key: `worktree-open:${repositoryKey}`, kind: 'error', message: failure.message })
  } catch (reason: unknown) {
    if (ownsOpenTab()) toasts.show({ key: `worktree-open:${repositoryKey}`, kind: 'error', message: errorMessage(reason, GRAPH_REF_MENU_COPY.failed) })
  } finally {
    if (epoch === refScopeEpoch) refOperationPending.value = false
  }
}
const graphBySha = computed(() => new Map([...store.commitGraph, ...store.indexedCommits].map(node => [node.sha, node])))
const pinnedRef = computed(() => graphPinFor(store.repoPath))
const pinnedSha = computed(() => {
  const fullName = pinnedRef.value
  if (fullName === null) return null
  for (const [sha, refs] of store.refsBySha) if (refs.some(entry => entry.fullName === fullName)) return sha
  return null
})
watch([() => store.repoPath, () => store.refsBySha, () => store.loadState], ([path, refs, state]) => {
  if (path === null || state !== 'ready') return
  reconcileGraphPin(path, [...refs.values()].flat().map(entry => entry.fullName))
})
function mainlineCandidates(sha: string): MainlineCandidate[] {
  const node = graphBySha.value.get(sha)
  if (node === undefined) return []
  return node.parents.map((oid, offset) => ({
    index: offset + FIRST_MAINLINE_PARENT_INDEX,
    oid,
    summary: graphBySha.value.get(oid)?.summary ?? null,
  }))
}
function commitMessageOf(sha: string): string {
  const node = graphBySha.value.get(sha)
  if (node === undefined) return ''
  return node.body === null ? node.summary : `${node.summary}${COMMIT_MESSAGE_SEPARATOR}${node.body}`
}
function openPrompt(kind: CommitPromptKind, sha: string, text = ''): void {
  commits.dismiss()
  prompt.value = { kind, sha, text, annotation: '' }
}
function compareWithWorkingDirectory(sha: string): void {
  store.selectUncommitted()
  store.setDiffTarget({ kind: 'treeToWorkdir', sha })
  void store.loadDiff()
}
async function resetCurrentBranch(sha: string, action: ResetActionId): Promise<void> {
  const branch = store.currentBranch
  if (branch === undefined) { commits.error.value = HISTORY_ACTION_COPY.refusals.detachedHead; return }
  if (action === COMMIT_ACTION_IDS.resetHard) { confirmation.request({ kind: 'resetHard', branchName: branch.name, targetOid: sha }); return }
  await commits.resetBranchTo(branch.name, sha, RESET_MODE_BY_ACTION[action])
}
async function actOnCommit(request: CommitActionRequest): Promise<void> {
  if (request.repositoryKey !== store.repoPath || request.contextKey !== refContextKey.value) return
  const repo = store.repoPath
  if (repo === null) { commits.error.value = HISTORY_ACTION_COPY.refusals.noRepository; return }
  switch (request.action) {
    case COMMIT_ACTION_IDS.createBranch:
    case COMMIT_ACTION_IDS.createWorktree:
    case COMMIT_ACTION_IDS.applyPatch:
    case COMMIT_ACTION_IDS.tag:
    case COMMIT_ACTION_IDS.annotatedTag: return openPrompt(COMMIT_PROMPT_BY_ACTION[request.action], request.sha)
    case COMMIT_ACTION_IDS.editMessage:
      return openPrompt(COMMIT_PROMPT_BY_ACTION[request.action], request.sha, commitMessageOf(request.sha))
    case COMMIT_ACTION_IDS.resetSoft:
    case COMMIT_ACTION_IDS.resetMixed:
    case COMMIT_ACTION_IDS.resetHard: return resetCurrentBranch(request.sha, request.action)
    case COMMIT_ACTION_IDS.drop: return confirmation.request({ kind: 'dropCommit', commitOid: request.sha })
    case COMMIT_ACTION_IDS.revert: {
      const candidates = mainlineCandidates(request.sha)
      if (candidates.length === 0) { commits.error.value = HISTORY_ACTION_COPY.refusals.commitNotLoaded; return }
      return confirmation.request({ kind: 'revertCommit', commitOid: request.sha, mainlineParentIndex: FIRST_MAINLINE_PARENT_INDEX }, candidates)
    }
    case COMMIT_ACTION_IDS.moveDown: { await commits.moveCommitDown(request.sha); return }
    case COMMIT_ACTION_IDS.rebaseInteractive: return modes.openInteractiveRebase(request.sha)
    case COMMIT_ACTION_IDS.checkoutCommit: { await commits.checkoutCommit(request.sha); return }
    case COMMIT_ACTION_IDS.createPatch: { await commits.copyPatch(request.sha); return }
    case COMMIT_ACTION_IDS.compare: return compareWithWorkingDirectory(request.sha)
    case COMMIT_ACTION_IDS.pin: {
      if (request.fullName === null) { commits.error.value = COMMIT_ACTION_COPY.refusals.pinWithoutRef; return }
      return toggleGraphPin(repo, request.fullName)
    }
  }
}
confirmation.onConfirmed(async (operation) => {
  const succeeded = await (async () => {
    switch (operation.kind) {
      case 'resetHard': return commits.resetBranchTo(operation.branchName, operation.targetOid, CONFIRMED_RESET_MODE)
      case 'dropCommit': return commits.dropCommit(operation.commitOid)
      case 'revertCommit': return commits.revertCommit(operation.commitOid, operation.mainlineParentIndex)
      case 'removeWorktreeWithBranch': throw new Error(COMMIT_ACTION_COPY.refusals.unsupportedOperation)
    }
  })()
  if (!succeeded) throw new Error(commits.error.value ?? COMMIT_ACTION_COPY.failed)
})
function fieldValue(event: Event): string {
  const field = event.target
  if (field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement) return field.value
  return ''
}
function setPromptText(event: Event): void {
  const opened = prompt.value
  if (opened === null) return
  prompt.value = { ...opened, text: fieldValue(event) }
}
function setPromptAnnotation(event: Event): void {
  const opened = prompt.value
  if (opened === null) return
  prompt.value = { ...opened, annotation: fieldValue(event) }
}
async function submitPrompt(): Promise<void> {
  const opened = prompt.value
  if (opened === null) return
  const copy = COMMIT_ACTION_COPY.prompts[opened.kind]
  const text = opened.text.trim()
  const annotation = opened.annotation.trim()
  if (text.length === 0 || (copy.annotationField !== null && annotation.length === 0)) {
    commits.error.value = HISTORY_ACTION_COPY.refusals.incompleteInput
    return
  }
  const succeeded = await (async () => {
    switch (opened.kind) {
      case COMMIT_PROMPT_BY_ACTION[COMMIT_ACTION_IDS.createBranch]: return commits.createBranchAt(text, opened.sha)
      case COMMIT_PROMPT_BY_ACTION[COMMIT_ACTION_IDS.createWorktree]: return commits.createWorktreeAt(text, annotation, opened.sha)
      case COMMIT_PROMPT_BY_ACTION[COMMIT_ACTION_IDS.applyPatch]: return commits.applyPatch(opened.text)
      case COMMIT_PROMPT_BY_ACTION[COMMIT_ACTION_IDS.editMessage]: return commits.rewordCommit(opened.sha, text)
      case COMMIT_PROMPT_BY_ACTION[COMMIT_ACTION_IDS.tag]: return commits.createTagAt(text, opened.sha, null)
      case COMMIT_PROMPT_BY_ACTION[COMMIT_ACTION_IDS.annotatedTag]:
        return commits.createAnnotatedTagAt(text, opened.sha, annotation)
    }
  })()
  if (succeeded) prompt.value = null
}
const pages = useGraphPages()
const toasts = useToastStore()
watch(pages.error, error => {
  if (error !== null) toasts.show({ key: `history-pages:${store.repoPath}`, kind: 'error', message: error })
})
const seedFilter = computed(() => graphSeedFilterFor(store.repoPath))
const { commitGraph, commitGraphLayout, refsBySha, selectedSha, loadState, status, repoPath, worktreeRows, worktreeLoadState, stagingError } = storeToRefs(store)
const pageRefsBySha = computed(() => pages.refsBySha.value ?? refsBySha.value)
const { widths, requiredRail, availableWidth, resize } = useGraphColumns()
const panelRef = ref<HTMLElement | null>(null)
const scrollbarWidth = ref(0)
const stopMeasuring = watch([panelRef, scrollbarWidth], ([panel], _, onCleanup) => {
  if (panel === null) return
  const measure = () => { availableWidth.value = Math.max(0, panel.clientWidth - scrollbarWidth.value) }
  measure()
  if (typeof ResizeObserver !== 'function') return
  let active = true
  let frame: number | null = null
  const observer = new ResizeObserver(() => {
    if (!active || frame !== null) return
    frame = requestAnimationFrame(() => {
      frame = null
      if (active) measure()
    })
  })
  onCleanup(() => {
    active = false
    observer.disconnect()
    if (frame !== null) cancelAnimationFrame(frame)
  })
  observer.observe(panel)
})
onBeforeUnmount(stopMeasuring)
const currentRemoteWorktreePath = computed(() => (
  repoPath.value !== null && isRemoteRepository(repoPath.value)
    ? remoteConnections.recordFor(repoPath.value)?.path ?? null
    : null
))
const worktrees = computed(() => loadState.value === 'ready' ? collectGraphWorktrees(
  worktreeLoadState.value === 'ready' ? worktreeRows.value : [], repoPath.value, stagingError.value === null ? status.value : null,
  currentRemoteWorktreePath.value,
) : [])
function rememberIndexedNode(node: CommitNode): void {
  store.rememberIndexedCommit(node)
  if (props.revealTarget?.kind === 'commit' && props.revealTarget.sha === node.sha
    && (store.selectedSha !== node.sha || store.commitDiffLoadState === 'idle')) void store.selectCommit(node.sha)
}
function onSelectionClick(event: MouseEvent): void {
  selectionGesture = commitSelectionGesture(event)
}
function endSelectionClick(): void {
  selectionGesture = 'replace'
}
async function onSelect(sha: string): Promise<void> {
  const epoch = ++selectionEpoch
  const gesture = selectionGesture
  selectionGesture = 'replace'
  const anchor = store.selectedSha
  if (gesture !== 'replace' && anchor !== null && anchor !== sha) {
    if (gesture === 'range') {
      const context = refContextKey.value
      const result = indexedGraph.value !== null
        ? await indexedGraph.value.resolveCommitRange(anchor, sha)
        : commitRange(commitGraph.value.map(node => node.sha), anchor, sha)
      if (epoch !== selectionEpoch || context !== refContextKey.value || anchor !== store.selectedSha) return
      if (result.status === 'resolved') emit('selectRange', { end: sha, shas: result.shas })
      else {
        emit('rangeUnavailable')
        backgroundTasks.warn({ kind: 'component-progress', repoPath: store.repoPath,
          subject: INDEX_COPY.rangeUnavailable, identityKey: JSON.stringify([anchor, sha]) }, INDEX_COPY.rangeUnavailable)
      }
    }
    else {
      emit('toggleSelection', sha)
    }
    return
  }
  emit('select', sha)
  void store.selectCommit(sha)
}
</script>

<template>
  <section ref="panelRef" class="flex min-w-0 flex-1 flex-col overflow-x-auto bg-bg" @click.capture="onSelectionClick" @click="endSelectionClick">
    <GcHistoryCodeSearch v-if="searchOpen" :repo-path="repoPath" :available="loadState === 'ready' && store.graphLoadError === null" @reveal="emit('reveal', $event)" @close="emit('closeSearch')" />
    <div class="flex min-h-0 flex-1 flex-col" :style="{ minWidth: `${graphMinimumWidth(widths) + scrollbarWidth}px` }">
      <GcCommitGraphHeader :widths="widths" :required-rail="requiredRail" :style="{ marginRight: `${scrollbarWidth}px` }" @resize="resize">
        <template #trailing>
          <template v-if="repoPath !== null && !query.trim() && store.graphLoadError === null">
            <GcIconButton data-ui="graph-insights.toggle" icon="scanSearch"
              :label="insightsEnabled ? GRAPH_INSIGHTS_COPY.hide : GRAPH_INSIGHTS_COPY.show"
              :aria-pressed="insightsEnabled" @click="insightsEnabled = !insightsEnabled" />
            <span v-if="insightsEnabled && insightsStatus === 'unavailable'" data-ui="graph-insights.unavailable" />
          </template>
        </template>
      </GcCommitGraphHeader>
      <GcCommitGraphView v-if="store.graphLoadError !== null" class="min-h-0 flex-1" />
      <GcIndexedCommitGraph v-else-if="repoPath !== null && !query.trim()" ref="indexedGraph" v-model:enabled="insightsEnabled" :repository-key="repoPath" :context-key="refContextKey" :seed-filter="seedFilter" :reveal-target="revealTarget" :layout="commitGraphLayout"
        :commits="commitGraph" :refs-by-sha="refsBySha" :selected-sha="selectedSha" :compare-sha="compareSha" :selection-shas="selectionShas" :now="now" :widths="widths" :worktrees="worktrees" :selected-worktree="selectedWorktree"
        :worktree-branches="refWorktrees" :ref-action-pending="refActionPending" :ref-action-error="refActionError" :pinned-ref="pinnedRef" :pinned-sha="pinnedSha" :reorderable-shas="reorderableShas" :reorder-reason="reorderReason" @reorder="reorderCommit"
        @hydrate="rememberIndexedNode" @select="onSelect" @inspect-worktree="emit('inspectWorktree', $event)" @switch-ref="actOnRef($event, 'switch')" @open-worktree="openGraphWorktree" @open-ref-worktree="actOnRef($event, 'openWorktree')" @commit-action="actOnCommit" @rail-width="requiredRail = $event" @scrollbar-width="scrollbarWidth = $event" @insights-status="insightsStatus = $event" />
      <GcCommitGraphView v-else class="min-h-0 flex-1">
        <GcCommitGraphList :can-load-more="pages.more.value && pages.error.value === null && loadState === 'ready'" :loading-more="pages.busy.value" :search-complete="pages.initialized.value && !pages.more.value && !pages.truncated.value && pages.error.value === null" @load-more="pages.loadMore()" :commits="commitGraph" :layout="commitGraphLayout" :refs-by-sha="pageRefsBySha" :selected-sha="selectedSha" :compare-sha="compareSha" :selection-shas="selectionShas" :now="now" :query="query"
          :repository-key="repoPath" :context-key="refContextKey" :worktree-branches="refWorktrees" :ref-action-pending="refActionPending" :ref-action-error="refActionError" :reorderable-shas="reorderableShas" :reorder-reason="reorderReason" @reorder="reorderCommit"
          @switch-ref="actOnRef($event, 'switch')" @open-worktree="openGraphWorktree" @open-ref-worktree="actOnRef($event, 'openWorktree')"
          :pinned-ref="pinnedRef" @commit-action="actOnCommit"
          :reveal-target="revealTarget" :worktrees="worktrees" :selected-worktree="selectedWorktree" :widths="widths" class="min-h-0 flex-1"
          @select="onSelect" @inspect-worktree="emit('inspectWorktree', $event)" @rail-width="requiredRail = $event" @scrollbar-width="scrollbarWidth = $event" />
      </GcCommitGraphView>
      <div v-if="query.trim() && pages.error.value !== null" class="flex shrink-0 justify-center border-t border-bd p-gc-8">
        <GcButton data-ui="history-pages.retry" :disabled="pages.busy.value" @click="pages.loadMore()">{{ INDEX_COPY.retry }}</GcButton>
      </div>
    </div>
    <GcModal v-if="promptCopy !== null" open :title="promptCopy.title" @close="prompt = null">
      <div class="flex flex-col gap-gc-8">
        <GcFormField class="flex flex-col gap-gc-4 text-gc-12 text-tx2" :label="promptCopy.field">
          <GcTextarea v-if="promptCopy?.multiline === true" :value="prompt?.text" data-ui="commit-prompt.text" rows="4" class="w-full rounded border border-bd bg-bg px-gc-6 py-gc-4 text-gc-13 text-tx" @input="setPromptText" />
          <GcTextInput v-else :value="prompt?.text" data-ui="commit-prompt.text" class="w-full rounded border border-bd bg-bg px-gc-6 py-gc-4 text-gc-13 text-tx" @input="setPromptText" />
        </GcFormField>
        <GcFormField v-if="(promptCopy?.annotationField ?? null) !== null" class="flex flex-col gap-gc-4 text-gc-12 text-tx2" :label="promptCopy?.annotationField ?? ''">
          
          <GcTextarea :value="prompt?.annotation" data-ui="commit-prompt.annotation" rows="3" class="w-full rounded border border-bd bg-bg px-gc-6 py-gc-4 text-gc-13 text-tx" @input="setPromptAnnotation" />
        </GcFormField>
        
      </div>
      <template #actions>
        <GcButton data-ui="commit-prompt.cancel" @click="prompt = null">{{ HISTORY_ACTION_COPY.cancel }}</GcButton>
        <GcButton variant="primary" data-ui="commit-prompt.submit" :disabled="commits.pending.value" @click="submitPrompt">{{ promptCopy?.submit }}</GcButton>
      </template>
    </GcModal>
    <GcDestructiveConfirmation
      v-if="confirmation.state.value !== null"
      :operation="confirmation.state.value.operation"
      :consequence="confirmation.state.value.consequence"
      :mainline-candidates="confirmation.state.value.mainlineCandidates"
      :selected-mainline-index="confirmation.state.value.selectedMainlineIndex"
      :error="confirmation.state.value.error"
      :pending="confirmation.state.value.pending"
      @cancel="confirmation.cancel()"
      @update:selected-mainline-index="confirmation.selectMainline($event)"
      @confirm="confirmation.confirm()"
    />
  </section>
</template>
