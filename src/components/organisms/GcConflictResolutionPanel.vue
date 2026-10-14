<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcRepositoryUnavailableState from '@/components/molecules/GcRepositoryUnavailableState.vue'
import GcConflictCaseNotice from '@/components/molecules/GcConflictCaseNotice.vue'
import GcConflictFileRow from '@/components/molecules/GcConflictFileRow.vue'
import GcConflictMergedEditor from '@/components/molecules/GcConflictMergedEditor.vue'
import GcConflictSidePane from '@/components/molecules/GcConflictSidePane.vue'
import type { ConflictHunkText } from '@/composables/useConflicts'
import { useBackgroundStatusTask } from '@/composables/useBackgroundStatusTask'
import { useBackgroundProgressTask } from '@/composables/useBackgroundProgressTask'
import {
  CONFLICT_COPY, CONFLICT_LAYOUT, EMPTY_COUNT, FIRST_HUNK_INDEX, HUNK_LABEL_OFFSET, HUNK_STEP,
} from '@/constants/conflict'
import type { ConflictChoiceKind, ConflictHunkProvenance } from '@/constants/conflict'
import { integrationBranchName } from '@/constants/branchIntegration'
import { useConflictStore } from '@/stores/conflict'
import { useMessagesStore } from '@/stores/messages'
import type { BranchIntegrationRequest, RebasePause } from '@/types/generated/bindings'
import { isSchedulerSaturated } from '@/utils/ipcError'
import { isRepositoryPathUnavailableCode } from '@/constants/repositoryUnavailable'

const props = withDefaults(defineProps<{
  repoPath: string | null
  scopeRepoPath?: string | null
  sourceWorktreePath?: string | null
  mergeRequest?: BranchIntegrationRequest | null
  rebaseRequest?: BranchIntegrationRequest | null
  rebasePause?: RebasePause | null
  ourLabel?: string | null
  theirLabel?: string | null
}>(), { scopeRepoPath: null, sourceWorktreePath: null, mergeRequest: null, rebaseRequest: null, rebasePause: null, ourLabel: null, theirLabel: null })

const store = useConflictStore()
const messages = useMessagesStore()
const {
  conflicts, rows, loadState, error, selectedPath, selectedRow, selectedHunkIndex, choices,
  mergedText, resolvedCount, unresolvedCount, ancestorVisible, submitting, submitError, canSubmit,
} = storeToRefs(store)
watch(() => submitError.value?.message, failure => {
  if (failure) messages.add({ key: `${props.repoPath}:${failure}`, severity: 'error', source: CONFLICT_COPY.submitFailed,
    text: failure, detail: submitError.value?.code })
}, { immediate: true })
useBackgroundStatusTask({
  kind: 'component-progress', active: () => loadState.value === 'loading' && props.repoPath !== null,
  repoPath: () => props.repoPath, subject: () => CONFLICT_COPY.loading,
  failure: () => isSchedulerSaturated(error.value) ? null : error.value?.message ?? null,
})
useBackgroundProgressTask({
  kind: 'component-progress',
  active: () => loadState.value === 'ready' && conflicts.value.length > EMPTY_COUNT
    && unresolvedCount.value > EMPTY_COUNT,
  progress: () => ({ completed: resolvedCount.value, total: conflicts.value.length }),
  repoPath: () => props.repoPath,
  subject: () => CONFLICT_COPY.progress,
  identityKey: () => JSON.stringify([props.sourceWorktreePath, props.mergeRequest,
    props.rebaseRequest, props.rebasePause]),
})
watch(() => error.value?.message, failure => {
  const key = `${props.repoPath}:conflicts:${failure}`
  if (failure && !isSchedulerSaturated(error.value) && !messages.items.some(item => item.key === key)) {
    messages.add({ key, severity: 'error',
      source: CONFLICT_COPY.loading, text: failure, detail: error.value?.code })
  }
})

const readyToContinue = computed(() => loadState.value === 'ready' && conflicts.value.length === EMPTY_COUNT
  && (props.rebaseRequest !== null || props.mergeRequest !== null))

function retryLoad(): void {
  if (props.repoPath === null) return
  const request = props.rebaseRequest ?? props.mergeRequest
  const admission = props.scopeRepoPath === null || request === null
    ? null : { repoPath: props.scopeRepoPath, sourceWorktreePath: props.sourceWorktreePath, request, pause: props.rebasePause }
  void store.loadConflicts(props.repoPath, null, admission)
}

const oursBranch = computed(() => {
  const request = props.rebaseRequest ?? props.mergeRequest
  return request === null ? props.ourLabel : integrationBranchName(request.targetRef)
})
const theirsBranch = computed(() => {
  const request = props.rebaseRequest ?? props.mergeRequest
  return request === null
    ? props.theirLabel === null ? null : integrationBranchName(props.theirLabel)
    : integrationBranchName(request.sourceRef)
})
const mergingLabel = computed(() => {
  if (oursBranch.value === null) return null
  if (theirsBranch.value === null) return CONFLICT_COPY.mergingInto(oursBranch.value)
  return props.rebaseRequest === null
    ? CONFLICT_COPY.merging(theirsBranch.value, oursBranch.value)
    : CONFLICT_COPY.rebasing(theirsBranch.value, oursBranch.value)
})
const hunkTotal = computed(() => selectedRow.value === null ? EMPTY_COUNT : selectedRow.value.hunks.length)
const hunkStates = ref<ConflictHunkProvenance[]>([])
watch(selectedPath, () => { hunkStates.value = [] }, { flush: 'sync' })
const previousIndex = computed(() => Math.max(FIRST_HUNK_INDEX, selectedHunkIndex.value - HUNK_STEP))
const nextIndex = computed(() => Math.min(hunkTotal.value - HUNK_STEP, selectedHunkIndex.value + HUNK_STEP))
const previousTarget = computed(() => CONFLICT_COPY.hunkTarget(CONFLICT_COPY.previousHunk,
  previousIndex.value + HUNK_LABEL_OFFSET, hunkTotal.value, hunkStates.value[previousIndex.value] ?? 'unresolved'))
const nextTarget = computed(() => CONFLICT_COPY.hunkTarget(CONFLICT_COPY.nextHunk,
  nextIndex.value + HUNK_LABEL_OFFSET, hunkTotal.value, hunkStates.value[nextIndex.value] ?? 'unresolved'))
const hunkLabel = computed(() => hunkTotal.value === EMPTY_COUNT
  ? CONFLICT_COPY.wholeFile
  : CONFLICT_COPY.hunkPosition(selectedHunkIndex.value + HUNK_LABEL_OFFSET, hunkTotal.value))
const paneText = computed<ConflictHunkText>(() => {
  const row = selectedRow.value
  if (row === null) return { ancestor: null, ours: null, theirs: null, oursStart: 0, oursEnd: 0, theirsStart: 0, theirsEnd: 0 }
  return row.hunks[selectedHunkIndex.value] ?? {
    ancestor: row.ancestor, ours: row.ours, theirs: row.theirs,
    oursStart: 0, oursEnd: 0, theirsStart: 0, theirsEnd: 0,
  }
})
const selectedChoice = computed<ConflictChoiceKind | null>(() => selectedPath.value === null
  ? null : choices.value[selectedPath.value] ?? null)
const resultText = computed(() => {
  const row = selectedRow.value
  if (row === null) return ''
  if (selectedChoice.value === 'ours') return row.ours ?? ''
  if (selectedChoice.value === 'theirs') return row.theirs ?? ''
  return mergedFor(row.conflict.path)
})

function updateResult(text: string): void {
  const row = selectedRow.value
  if (row === null) return
  store.updateMergedText(row.conflict.path, text)
  if (selectedChoice.value === 'ours' || selectedChoice.value === 'theirs') {
    store.chooseSide(row.conflict.path, 'merged')
  }
}

function chooseMerged(): void {
  const row = selectedRow.value
  if (row === null || row.editor.kind === 'unavailable') return
  if (selectedChoice.value === 'ours' || selectedChoice.value === 'theirs') {
    store.updateMergedText(row.conflict.path, resultText.value)
  }
  store.chooseSide(row.conflict.path, 'merged')
}

function chooseSide(side: 'ours' | 'theirs'): void {
  const row = selectedRow.value
  if (row === null) return
  hunkStates.value = row.hunks.map(() => side)
  store.chooseSide(row.conflict.path, side)
}

function isResolved(path: string): boolean {
  return Object.hasOwn(choices.value, path)
}

function isChosen(path: string, kind: ConflictChoiceKind): boolean {
  return choices.value[path] === kind
}

function mergedFor(path: string): string {
  const text = mergedText.value[path]
  return text === undefined ? '' : text
}

watch(() => [props.repoPath, props.scopeRepoPath, props.sourceWorktreePath, props.mergeRequest, props.rebaseRequest, props.rebasePause] as const,
  ([repoPath, scopeRepoPath, sourceWorktreePath, mergeRequest, rebaseRequest, rebasePause]) => {
    if (repoPath === null) {
      store.reset()
      return
    }
    const request = rebaseRequest ?? mergeRequest
    const admission = scopeRepoPath === null || request === null
      ? null : { repoPath: scopeRepoPath, sourceWorktreePath, request, pause: rebasePause }
    void store.loadConflicts(repoPath, null, admission)
  }, { immediate: true })
</script>

<template>
  <section :aria-label="CONFLICT_COPY.heading" :aria-busy="loadState === 'loading'" class="flex min-h-0 min-w-0 flex-1 flex-col bg-bg text-tx">
    <header :class="CONFLICT_LAYOUT.bar" class="flex shrink-0 items-center gap-gc-12 border-b border-bd bg-topbar px-gc-16">
      <GcIcon name="warning" size="utility" class="text-amber" />
      <h1 class="shrink-0 text-gc-15 font-semibold tracking-gc-heading text-tx">{{ CONFLICT_COPY.heading }}</h1>
      <p v-if="mergingLabel !== null" data-merging class="min-w-0 truncate font-mono text-gc-12 text-tx2">{{ mergingLabel }}</p>
      <div v-if="!readyToContinue" class="ml-auto flex shrink-0 items-center gap-gc-8">
        <span data-resolved-count class="text-gc-12 text-tx2">{{ CONFLICT_COPY.resolvedOf(resolvedCount, conflicts.length) }}</span>
      </div>
    </header>
    <slot name="agent" />
    <div class="flex min-h-0 min-w-0 flex-1">
      <aside v-if="!readyToContinue" :class="CONFLICT_LAYOUT.sidebar" :aria-label="CONFLICT_COPY.files" class="flex min-h-0 shrink-0 flex-col border-r border-bd bg-panel">
        <div class="shrink-0 px-gc-12 py-gc-10">
          <GcSectionHeader variant="eyebrow" :title="CONFLICT_COPY.files" />
        </div>
        <div class="min-h-0 flex-1 overflow-y-auto">
          <GcConflictFileRow
            v-for="row in rows" :key="row.conflict.path" :row="row"
            :selected="row.conflict.path === selectedPath" :resolved="isResolved(row.conflict.path)"
            @select="store.selectPath"
          />
        </div>
      </aside>
      <div class="flex min-h-0 min-w-0 flex-1 flex-col">
        <GcEmptyState v-if="loadState === 'idle'" data-conflict-idle icon="fileDiff" :line="CONFLICT_COPY.idle" />
        <GcRepositoryUnavailableState v-else-if="loadState === 'error' && error !== null && isRepositoryPathUnavailableCode(error.code)" reason="path" />
        <GcEmptyState v-else-if="loadState === 'error'" icon="fileDiff" :line="CONFLICT_COPY.idle">
          <GcButton data-conflict-retry @click="retryLoad">{{ CONFLICT_COPY.retryLoad }}</GcButton>
        </GcEmptyState>
        <div v-else-if="loadState === 'loading'" />
        <p v-else-if="readyToContinue" role="status" data-conflict-ready class="p-gc-12 text-gc-13 text-green">
          {{ rebaseRequest !== null ? CONFLICT_COPY.readyRebase : CONFLICT_COPY.readyMerge }}
        </p>
        <GcEmptyState v-else-if="conflicts.length === EMPTY_COUNT" icon="check" :line="CONFLICT_COPY.empty" data-conflict-empty />
        <GcEmptyState v-else-if="selectedRow === null" data-conflict-unselected icon="fileDiff" :line="CONFLICT_COPY.noSelection" layout="stage" />
        <template v-else>
          <GcConflictCaseNotice :kind="selectedRow.kind" :ancestor-present="selectedRow.conflict.ancestor !== null" :binary="selectedRow.binary" />
          <div class="flex shrink-0 flex-wrap items-center gap-gc-8 border-b border-bd px-gc-12 py-gc-8">
            <span :title="selectedRow.conflict.path" class="min-w-0 truncate font-mono text-gc-12 text-tx2">{{ selectedRow.conflict.path }}</span>
            <span data-hunk-position class="shrink-0 text-gc-12 text-tx3">{{ hunkLabel }}</span>
            <GcButton class="ml-auto" data-toggle-ancestor @click="store.toggleAncestor()">
              {{ ancestorVisible ? CONFLICT_COPY.hideAncestor : CONFLICT_COPY.showAncestor }}
            </GcButton>
          </div>
          <div class="flex min-h-0 min-w-0 flex-1">
            <GcConflictSidePane
              v-if="ancestorVisible" side="ancestor" :text="paneText.ancestor"
              :binary="selectedRow.binary" :action="null" :active="false"
            />
            <GcConflictSidePane
              side="ours" :branch="oursBranch" :text="paneText.ours" :binary="selectedRow.binary"
              :compare-text="paneText.theirs"
              :action="CONFLICT_COPY.choices.ours" :active="isChosen(selectedRow.conflict.path, 'ours')"
              @choose="chooseSide('ours')"
            />
            <GcConflictMergedEditor
              v-if="!selectedRow.binary && selectedRow.editor.kind === 'ready'" :text="resultText" :choice="selectedChoice"
              :editor="selectedRow.editor"
              :hunks="selectedRow.hunks" :hunk-index="selectedHunkIndex"
              :path="selectedRow.conflict.path"
              :active="isChosen(selectedRow.conflict.path, 'merged')"
              @choose="chooseMerged"
              @update="updateResult"
              @provenance="hunkStates = $event"
            />
            <p v-else-if="!selectedRow.binary" data-merged-unavailable :class="CONFLICT_LAYOUT.resultPane" class="border-x border-bd p-gc-12 text-gc-12 text-tx3">
              {{ CONFLICT_COPY.resultUnavailable }}
            </p>
            <GcConflictSidePane
              side="theirs" :branch="theirsBranch" :text="paneText.theirs" :binary="selectedRow.binary"
              :compare-text="paneText.ours"
              :action="CONFLICT_COPY.choices.theirs" :active="isChosen(selectedRow.conflict.path, 'theirs')"
              @choose="chooseSide('theirs')"
            />
          </div>
          <footer :class="CONFLICT_LAYOUT.bar" class="flex shrink-0 items-center gap-gc-8 border-t border-bd bg-panel px-gc-16">
            <GcButton :disabled="selectedHunkIndex <= FIRST_HUNK_INDEX" :aria-label="previousTarget" data-previous-hunk @click="store.previousHunk()">{{ CONFLICT_COPY.previousHunk }}</GcButton>
            <GcButton :disabled="selectedHunkIndex >= hunkTotal - HUNK_STEP" :aria-label="nextTarget" data-next-hunk @click="store.nextHunk()">{{ CONFLICT_COPY.nextHunk }}</GcButton>
            <span data-remaining class="ml-auto text-gc-12 text-tx2">{{ CONFLICT_COPY.remaining(unresolvedCount) }}</span>
            <GcButton :disabled="!canSubmit" variant="primary" data-submit @click="store.submit()">
              {{ submitting ? CONFLICT_COPY.submitting : CONFLICT_COPY.submit }}
            </GcButton>
          </footer>
        </template>
      </div>
    </div>
  </section>
</template>
