<script setup lang="ts">
import { isWorkingDiffTarget } from '@/composables/useDiffTarget'
import { hunkControlLabel, hunkDiscardText, hunkStageText, stagingKey } from '@/constants/staging'
import { storeToRefs } from 'pinia'
import { computed, reactive, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcDependencyDiffInsights from '@/components/molecules/GcDependencyDiffInsights.vue'
import GcDiscardConfirmation from '@/components/molecules/GcDiscardConfirmation.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { useDiffContext } from '@/composables/useDiffContext'
import { DIFF_CONTEXT_COPY, expandedContextLines } from '@/constants/diffContext'
import { diffFilePath } from '@/composables/useDiffStats'
import { DIFF_VIEWPORT_COPY } from '@/constants/diffViewport'
import { DIFF_COPY, DIFF_TARGET_KINDS } from '@/constants/diff'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import type { DependencyDiffContext } from '@/composables/useDependencyDiffInsights'

defineProps<{ fixedTarget?: boolean }>()

const store = useRepositoryStore()
const messages = useMessagesStore()
const { repoPath, branches, diffTarget, diffFiles, diffFileSummaries, workingDiffPath: selectedPath, diffLoadState, diffError, stagingPending, stagingError, discardConfirmation } = storeToRefs(store)
watch(() => stagingError.value?.message, failure => {
  if (failure) messages.add({ key: `${repoPath.value}:${failure}`, severity: 'error', source: DIFF_COPY.heading, text: failure,
    detail: stagingError.value?.code })
})
const availableRefs = computed(() => repoPath.value === null ? [] : branches.value)
const selectedRefs = reactive({ oldSha: '', newSha: '' })
watch([() => store.activeTabId, repoPath], () => {
  selectedRefs.oldSha = ''
  selectedRefs.newSha = ''
})
const selectedFile = computed(() => diffFiles.value.find((file) => diffFilePath(file) === selectedPath.value) ?? null)
const dependencyContext = computed<DependencyDiffContext | null>(() => {
  const file = selectedFile.value
  if (file === null) return null
  const target = file.context?.target ?? diffTarget.value
  const path = diffFilePath(file)
  if ((target.kind !== 'treeToTree' && target.kind !== 'emptyTreeToTree') || path === null) return null
  return {
    repoPath: repoPath.value, reviewTabId: null, headRevision: target.newSha,
    baseRevision: target.kind === 'treeToTree' ? target.oldSha : null,
    path, hunks: file.hunks, expandedLines: expandedContextLines(gaps.value), surface: 'history',
  }
})
const context = useDiffContext(selectedFile, repoPath)
const { gaps, unavailableReason, hasExpanded } = context
const diffContextKey = computed(() => JSON.stringify([repoPath.value, diffTarget.value, selectedPath.value]))

function selectFile(event: Event): void {
  if (!(event.target instanceof HTMLSelectElement)) return
  const path = event.target.value
  void store.selectDiffPath(path)
}

function selectTarget(event: Event): void {
  if (!(event.target instanceof HTMLSelectElement)) return
  const kind = event.target.value
  if (kind === 'workdirToIndex' || kind === 'indexToHead') store.setDiffTarget({ kind })
  else if (kind === 'treeToTree') store.setDiffTarget({ kind, oldSha: '', newSha: '' })
}

function updateSha(event: Event, field: 'oldSha' | 'newSha'): void {
  if (!(event.target instanceof HTMLInputElement) || diffTarget.value.kind !== 'treeToTree') return
  selectedRefs[field] = ''
  store.setDiffTarget({ ...diffTarget.value, [field]: event.target.value })
}

function selectRef(event: Event, field: 'oldSha' | 'newSha'): void {
  if (!(event.target instanceof HTMLSelectElement) || diffTarget.value.kind !== 'treeToTree') return
  const fullName = event.target.value
  const branch = availableRefs.value.find(entry => entry.fullName === fullName)
  if (fullName !== '' && branch === undefined) return
  selectedRefs[field] = fullName
  store.setDiffTarget({ ...diffTarget.value, [field]: branch?.targetSha ?? '' })
}

function selectedRefName(field: 'oldSha' | 'newSha'): string {
  const target = diffTarget.value
  if (target.kind !== 'treeToTree') return ''
  const fullName = selectedRefs[field]
  return availableRefs.value.some(branch => branch.fullName === fullName && branch.targetSha === target[field]) ? fullName : ''
}
</script>

<template>
  <GcCard class="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
    <section :aria-label="DIFF_COPY.heading" :aria-busy="diffLoadState === 'loading'" class="flex min-h-0 min-w-0 flex-1 flex-col text-tx">
      <form v-if="!fixedTarget" class="flex flex-wrap items-center gap-gc-8 border-b border-bd p-gc-12" @submit.prevent="store.loadDiff()">
        <GcSectionLabel :label="DIFF_COPY.heading" />
        <label class="flex min-w-0 items-center gap-gc-6 text-gc-12">
          <span>{{ DIFF_COPY.target }}</span>
          <select :value="diffTarget.kind" class="min-w-0 rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx" @change="selectTarget">
            <option v-for="kind in DIFF_TARGET_KINDS" :key="kind" :value="kind">{{ DIFF_COPY[kind] }}</option>
          </select>
        </label>
        <template v-if="repoPath !== null && diffTarget.kind === 'treeToTree'">
          <label class="flex min-w-0 flex-col gap-gc-4 text-gc-12">
            {{ DIFF_COPY.oldRef }}
            <select data-diff-ref-picker="oldSha" :value="selectedRefName('oldSha')" class="min-w-0 rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx" @change="selectRef($event, 'oldSha')">
              <option value="">{{ DIFF_COPY.chooseRef }}</option>
              <option v-for="branch in availableRefs" :key="branch.fullName" :value="branch.fullName">{{ branch.fullName }}</option>
            </select>
          </label>
          <label class="flex min-w-0 flex-col gap-gc-4 text-gc-12">
            {{ DIFF_COPY.oldSha }}
            <input :value="diffTarget.oldSha" required class="min-w-0 rounded-gc-6 border border-bd bg-elev p-gc-6 font-mono text-tx" @input="updateSha($event, 'oldSha')">
          </label>
          <label class="flex min-w-0 flex-col gap-gc-4 text-gc-12">
            {{ DIFF_COPY.newRef }}
            <select data-diff-ref-picker="newSha" :value="selectedRefName('newSha')" class="min-w-0 rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx" @change="selectRef($event, 'newSha')">
              <option value="">{{ DIFF_COPY.chooseRef }}</option>
              <option v-for="branch in availableRefs" :key="branch.fullName" :value="branch.fullName">{{ branch.fullName }}</option>
            </select>
          </label>
          <label class="flex min-w-0 flex-col gap-gc-4 text-gc-12">
            {{ DIFF_COPY.newSha }}
            <input :value="diffTarget.newSha" required class="min-w-0 rounded-gc-6 border border-bd bg-elev p-gc-6 font-mono text-tx" @input="updateSha($event, 'newSha')">
          </label>
        </template>
        <GcButton :disabled="repoPath === null" @click="store.loadDiff()">{{ DIFF_COPY.load }}</GcButton>
      </form>
      <GcDiscardConfirmation v-if="discardConfirmation" :confirmation="discardConfirmation" @cancel="store.cancelDiscard()" @confirm="store.confirmDiscard()" />
      <div class="min-h-0 min-w-0 flex-1 overflow-y-auto p-gc-12">
        <p v-if="repoPath === null" role="status" data-ui="diff.unavailable" class="text-gc-13 text-tx3">{{ DIFF_COPY.noRepository }}</p>
        <p v-else-if="diffLoadState === 'idle'" class="text-gc-13 text-tx3">{{ DIFF_COPY.idle }}</p>
        <div v-else-if="diffLoadState === 'error' && diffFileSummaries.length === 0" role="alert" class="text-gc-13 text-red">
          <p>{{ DIFF_COPY.error }}</p>
          <p v-if="diffError">{{ diffError.code }}: {{ diffError.message }}</p>
        </div>
        <div v-else-if="diffLoadState === 'loading' && diffFileSummaries.length === 0" />
        <p v-else-if="diffFileSummaries.length === 0" data-diff-empty class="text-gc-13 text-tx3">{{ DIFF_COPY.empty }}</p>
        <div v-else class="flex min-w-0 flex-col gap-gc-12">
          <p v-if="diffLoadState === 'error' && diffError" role="alert" class="text-gc-13 text-red">{{ diffError.code }}: {{ diffError.message }}</p>
          <label class="flex min-w-0 items-center gap-gc-8 text-gc-12">
            {{ DIFF_VIEWPORT_COPY.file }}
            <select data-diff-file-select :value="selectedPath" class="min-w-0 flex-1 rounded-gc-6 border border-bd bg-elev p-gc-6 font-mono text-tx" @change="selectFile">
              <option v-for="(file, index) in diffFileSummaries" :key="index" :value="diffFilePath(file) ?? ''">{{ diffFilePath(file) }}</option>
            </select>
            <span class="shrink-0 text-tx3">{{ diffFileSummaries.length }}</span>
          </label>
          <article v-if="selectedFile" class="relative min-w-0 overflow-hidden rounded-gc-6 border border-bd">
            <GcDiffFileHeader :file="selectedFile" />
            <p v-if="unavailableReason" class="p-gc-6 text-gc-11 text-tx3">{{ unavailableReason }}</p>
            <button v-if="hasExpanded" class="p-gc-6 text-gc-11 text-tx2" @click="context.showLessAll">{{ DIFF_CONTEXT_COPY.less }}</button>
            <p v-if="selectedFile.binary" data-diff-binary class="p-gc-12 text-gc-13 text-tx3">{{ DIFF_COPY.binary }}</p>
            <p v-else-if="selectedFile.hunks.length === 0" class="p-gc-12 text-gc-13 text-tx3">{{ DIFF_COPY.noHunks }}</p>
            <GcDependencyDiffInsights v-else-if="dependencyContext !== null && repoPath !== null" :context="dependencyContext">
              <template #default="{ decorations, interact }">
                <GcVirtualDiff :key="selectedPath ?? ''" :file-path="selectedPath ?? ''" :hunks="selectedFile.hunks" :decorations="decorations" :context-key="diffContextKey" :gaps="gaps" bounded @dependency-interaction="interact" @expand-context="context.expand" @less-context="context.showLess" />
              </template>
            </GcDependencyDiffInsights>
            <GcVirtualDiff v-else :key="selectedPath ?? ''" :file-path="selectedPath ?? ''" :hunks="selectedFile.hunks" :context-key="diffContextKey" :gaps="gaps" :selectable="isWorkingDiffTarget(diffTarget)" :selection-disabled="diffLoadState !== 'ready' || Object.values(stagingPending).some(Boolean)" bounded @expand-context="context.expand" @less-context="context.showLess">
                <template #actions="{ hunk, selection, selectedCount }">
                  <div v-if="selection !== null && isWorkingDiffTarget(diffTarget)" class="flex gap-gc-8 p-gc-6">
                    <GcButton :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', selection.id)]" :data-staging-verb="diffTarget.kind === 'indexToHead' ? 'unstage' : 'stage'" :aria-label="hunkControlLabel(hunkStageText(diffTarget.kind === 'indexToHead', selectedCount), selectedPath ?? '', hunk)" @click="store.mutateHunk(selection.id, diffTarget.kind === 'indexToHead' ? 'unstage' : 'stage', null, selection.lines)">
                      {{ hunkStageText(diffTarget.kind === 'indexToHead', selectedCount) }}
                    </GcButton>
                    <GcButton v-if="diffTarget.kind === 'workdirToIndex'" :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', selection.id)]" data-staging-verb="discard" :aria-label="hunkControlLabel(hunkDiscardText(selectedCount), selectedPath ?? '', hunk)" @click="store.requestDiscard(selection.id, null, selection.lines)">{{ hunkDiscardText(selectedCount) }}</GcButton>
                  </div>
                </template>
            </GcVirtualDiff>
          </article>
        </div>
      </div>
    </section>
  </GcCard>
</template>
