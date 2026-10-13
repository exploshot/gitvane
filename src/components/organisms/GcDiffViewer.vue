<script setup lang="ts">
import GcFormField from '@/components/molecules/GcFormField.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcRepositoryUnavailableState from '@/components/molecules/GcRepositoryUnavailableState.vue'
import GcSelect from '@/components/atoms/GcSelect.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import { isWorkingDiffTarget } from '@/composables/useDiffTarget'
import { hunkControlLabel, hunkDiscardText, hunkStageText, stagingKey } from '@/constants/staging'
import { storeToRefs } from 'pinia'
import { computed, reactive, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcDiffLayoutSetting from '@/components/organisms/GcDiffLayoutSetting.vue'
import GcDependencyDiffInsights from '@/components/organisms/GcDependencyDiffInsights.vue'
import GcDiscardConfirmation from '@/components/molecules/GcDiscardConfirmation.vue'
import GcVirtualDiff from '@/components/organisms/GcVirtualDiff.vue'
import { useDiffContext } from '@/composables/useDiffContext'
import { DIFF_CONTEXT_COPY, expandedContextLines } from '@/constants/diffContext'
import { diffFilePath } from '@/composables/useDiffStats'
import { DIFF_VIEWPORT_COPY } from '@/constants/diffViewport'
import { DIFF_COPY, DIFF_TARGET_KINDS } from '@/constants/diff'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { isRepositoryPathUnavailableCode } from '@/constants/repositoryUnavailable'
import type { DependencyDiffContext } from '@/composables/useDependencyDiffInsights'

defineProps<{ fixedTarget?: boolean }>()

const store = useRepositoryStore()
const messages = useMessagesStore()
const { repoPath, branches, diffTarget, diffFiles, diffFileSummaries, workingDiffPath: selectedPath, diffLoadState, diffError, stagingError, stagingPending, discardConfirmation } = storeToRefs(store)
watch(() => diffError.value?.message, failure => {
  if (failure) messages.add({ key: `${repoPath.value}:${failure}`, severity: 'error', source: DIFF_COPY.heading, text: failure })
})
watch(() => stagingError.value, failure => {
  if (failure !== null) messages.add({ key: `${repoPath.value}:staging:${failure.code}`, severity: 'error', source: DIFF_COPY.heading, text: failure.message })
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
const context = useDiffContext(selectedFile, repoPath, {})
const { gaps, hasExpanded } = context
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
  <GcIsland class="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
    <section :aria-label="DIFF_COPY.heading" :aria-busy="diffLoadState === 'loading'" class="flex min-h-0 min-w-0 flex-1 flex-col text-tx">
      <form v-if="!fixedTarget" @submit.prevent="store.loadDiff()">
      <GcToolbar :label="DIFF_COPY.heading" bordered>
        <template #start>
        <GcSectionHeader variant="eyebrow" :title="DIFF_COPY.heading" />
        </template>
        <template #center>
        <GcFormField inline class="flex min-w-0 items-center gap-gc-6 text-gc-12" :label="DIFF_COPY.target">
          
          <GcSelect :value="diffTarget.kind" surface="raised" class="min-w-0 p-gc-6 text-tx" @change="selectTarget">
            <option v-for="kind in DIFF_TARGET_KINDS" :key="kind" :value="kind">{{ DIFF_COPY[kind] }}</option>
          </GcSelect>
        </GcFormField>
        <template v-if="repoPath !== null && diffTarget.kind === 'treeToTree'">
          <GcFormField inline class="flex min-w-0 items-center gap-gc-4 text-gc-12" :label="DIFF_COPY.oldRef">
            
            <GcSelect data-diff-ref-picker="oldSha" :value="selectedRefName('oldSha')" surface="raised" class="min-w-0 p-gc-6 text-tx" @change="selectRef($event, 'oldSha')">
              <option value="">{{ DIFF_COPY.chooseRef }}</option>
              <option v-for="branch in availableRefs" :key="branch.fullName" :value="branch.fullName">{{ branch.fullName }}</option>
            </GcSelect>
          </GcFormField>
          <GcFormField inline class="flex min-w-0 items-center gap-gc-4 text-gc-12" :label="DIFF_COPY.oldSha">
            
            <GcTextInput :value="diffTarget.oldSha" required surface="raised" class="min-w-0 p-gc-6 font-mono text-tx" @input="updateSha($event, 'oldSha')" />
          </GcFormField>
          <GcFormField inline class="flex min-w-0 items-center gap-gc-4 text-gc-12" :label="DIFF_COPY.newRef">
            
            <GcSelect data-diff-ref-picker="newSha" :value="selectedRefName('newSha')" surface="raised" class="min-w-0 p-gc-6 text-tx" @change="selectRef($event, 'newSha')">
              <option value="">{{ DIFF_COPY.chooseRef }}</option>
              <option v-for="branch in availableRefs" :key="branch.fullName" :value="branch.fullName">{{ branch.fullName }}</option>
            </GcSelect>
          </GcFormField>
          <GcFormField inline class="flex min-w-0 items-center gap-gc-4 text-gc-12" :label="DIFF_COPY.newSha">
            
            <GcTextInput :value="diffTarget.newSha" required surface="raised" class="min-w-0 p-gc-6 font-mono text-tx" @input="updateSha($event, 'newSha')" />
          </GcFormField>
        </template>
        </template>
        <template #end>
        <GcButton :disabled="repoPath === null" @click="store.loadDiff()">{{ DIFF_COPY.load }}</GcButton>
        </template>
      </GcToolbar>
      </form>
      <GcDiscardConfirmation v-if="discardConfirmation" :confirmation="discardConfirmation" @cancel="store.cancelDiscard()" @confirm="store.confirmDiscard()" />
      <div class="min-h-0 min-w-0 flex-1 overflow-y-auto p-gc-12">
        <GcEmptyState v-if="repoPath === null" role="status" data-ui="diff.unavailable" icon="repository" :line="DIFF_COPY.noRepository" />
        <GcEmptyState v-else-if="diffLoadState === 'idle'" icon="fileDiff" :line="DIFF_COPY.idle" />
        <GcRepositoryUnavailableState v-else-if="diffLoadState === 'error' && diffError !== null && isRepositoryPathUnavailableCode(diffError.code)" reason="path" />
        <GcEmptyState v-else-if="diffLoadState === 'error'" icon="fileDiff" :line="DIFF_COPY.idle">
          <GcButton data-diff-retry @click="store.loadDiff()">{{ DIFF_COPY.load }}</GcButton>
        </GcEmptyState>
        <div v-else-if="diffLoadState === 'loading' && diffFileSummaries.length === 0" />
        <GcEmptyState v-else-if="diffFileSummaries.length === 0" data-diff-empty icon="fileDiff" :line="DIFF_COPY.empty" />
        <div v-else class="flex min-w-0 flex-col gap-gc-12">

          <GcToolbar :label="DIFF_VIEWPORT_COPY.file" density="compact" bordered><template #start><GcFormField inline class="flex min-w-0 items-center gap-gc-8 text-gc-12" :label="DIFF_VIEWPORT_COPY.file">
            <GcSelect data-diff-file-select :value="selectedPath" surface="raised" class="min-w-0 flex-1 p-gc-6 font-mono text-tx" @change="selectFile">
              <option v-for="(file, index) in diffFileSummaries" :key="index" :value="diffFilePath(file) ?? ''">{{ diffFilePath(file) }}</option>
            </GcSelect>
            <span class="shrink-0 text-tx3">{{ diffFileSummaries.length }}</span>
          </GcFormField></template><template #end><GcDiffLayoutSetting /></template></GcToolbar>
          <article v-if="selectedFile" class="relative min-w-0 overflow-hidden rounded-gc-6 border border-bd">
            <GcDiffFileHeader :file="selectedFile" />
            <GcButton size="row" variant="ghost" v-if="hasExpanded" @click="context.showLessAll">{{ DIFF_CONTEXT_COPY.less }}</GcButton>
            <GcEmptyState v-if="selectedFile.binary" data-diff-binary icon="fileDiff" :line="DIFF_COPY.binary" />
            <GcEmptyState v-else-if="selectedFile.hunks.length === 0" icon="fileDiff" :line="DIFF_COPY.noHunks" />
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
  </GcIsland>
</template>
