<script setup lang="ts">
import { STAGING_COPY, stagingKey } from '@/constants/staging'
import { storeToRefs } from 'pinia'
import { computed, ref, watch } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { useDiffContext } from '@/composables/useDiffContext'
import { DIFF_CONTEXT_COPY } from '@/constants/diffContext'
import { diffFilePath } from '@/composables/useDiffStats'
import { DIFF_VIEWPORT_COPY } from '@/constants/diffViewport'
import { DIFF_COPY, DIFF_TARGET_KINDS } from '@/constants/diff'
import { useRepositoryStore } from '@/stores/repository'

const store = useRepositoryStore()
const { repoPath, diffTarget, diffFiles, diffLoadState, diffError, stagingPending, stagingError, discardConfirmation } = storeToRefs(store)
const selectedPath = ref<string | null>(null)
watch(diffFiles, (files) => {
  if (files.length === 0 || files.some((file) => diffFilePath(file) === selectedPath.value)) return
  selectedPath.value = diffFilePath(files[0]!)
}, { immediate: true })
const selectedFile = computed(() => diffFiles.value.find((file) => diffFilePath(file) === selectedPath.value) ?? null)
const context = useDiffContext(selectedFile, repoPath)
const { gaps, unavailableReason, hasExpanded } = context
const diffContextKey = computed(() => JSON.stringify([repoPath.value, diffTarget.value, selectedPath.value]))

function selectFile(event: Event): void {
  if (!(event.target instanceof HTMLSelectElement)) return
  const path = event.target.value
  if (diffFiles.value.some((file) => diffFilePath(file) === path)) selectedPath.value = path
}

function selectTarget(event: Event): void {
  if (!(event.target instanceof HTMLSelectElement)) return
  const kind = event.target.value
  if (kind === 'workdirToIndex' || kind === 'indexToHead') store.setDiffTarget({ kind })
  else if (kind === 'treeToTree') store.setDiffTarget({ kind, old_sha: '', new_sha: '' })
}

function updateSha(event: Event, field: 'old_sha' | 'new_sha'): void {
  if (!(event.target instanceof HTMLInputElement) || diffTarget.value.kind !== 'treeToTree') return
  store.setDiffTarget({ ...diffTarget.value, [field]: event.target.value })
}
</script>

<template>
  <GcCard class="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
    <section :aria-label="DIFF_COPY.heading" :aria-busy="diffLoadState === 'loading'" class="flex min-h-0 min-w-0 flex-1 flex-col text-tx">
      <form class="flex flex-wrap items-center gap-gc-8 border-b border-bd p-gc-12" @submit.prevent="store.loadDiff()">
        <GcSectionLabel :label="DIFF_COPY.heading" />
        <label class="flex min-w-0 items-center gap-gc-6 text-gc-12">
          {{ DIFF_COPY.target }}
          <select :value="diffTarget.kind" class="min-w-0 rounded-gc-6 border border-bd bg-elev p-gc-6 text-tx" @change="selectTarget">
            <option v-for="kind in DIFF_TARGET_KINDS" :key="kind" :value="kind">{{ DIFF_COPY[kind] }}</option>
          </select>
        </label>
        <template v-if="diffTarget.kind === 'treeToTree'">
          <label class="flex min-w-0 flex-col gap-gc-4 text-gc-12">
            {{ DIFF_COPY.oldSha }}
            <input :value="diffTarget.old_sha" required class="min-w-0 rounded-gc-6 border border-bd bg-elev p-gc-6 font-mono text-tx" @input="updateSha($event, 'old_sha')">
          </label>
          <label class="flex min-w-0 flex-col gap-gc-4 text-gc-12">
            {{ DIFF_COPY.newSha }}
            <input :value="diffTarget.new_sha" required class="min-w-0 rounded-gc-6 border border-bd bg-elev p-gc-6 font-mono text-tx" @input="updateSha($event, 'new_sha')">
          </label>
        </template>
        <GcButton :disabled="repoPath === null" @click="store.loadDiff()">{{ DIFF_COPY.load }}</GcButton>
      </form>
      <p v-if="stagingError" role="alert" class="p-gc-12 text-gc-13 text-red">{{ stagingError.code }}: {{ stagingError.message }}</p>
      <GcCard v-if="discardConfirmation" role="alertdialog" :aria-label="STAGING_COPY.discard" class="p-gc-12">
        <p class="text-gc-13 text-tx">{{ discardConfirmation.path }} — {{ discardConfirmation.header }}</p>
        <p class="text-gc-13 text-red">{{ STAGING_COPY.warning }}</p>
        <div class="flex gap-gc-8" @keydown.esc="store.cancelDiscard()">
          <GcButton autofocus variant="primary" data-cancel-discard @click="store.cancelDiscard()">{{ STAGING_COPY.cancel }}</GcButton>
          <GcButton data-confirm-discard @click="store.confirmDiscard()">{{ STAGING_COPY.confirm }}</GcButton>
        </div>
      </GcCard>
      <div class="min-h-0 min-w-0 flex-1 overflow-y-auto p-gc-12">
        <p v-if="diffLoadState === 'idle'" class="text-gc-13 text-tx3">{{ DIFF_COPY.idle }}</p>
        <p v-else-if="diffLoadState === 'loading' && diffFiles.length === 0" role="status" class="text-gc-13 text-tx3">{{ DIFF_COPY.loading }}</p>
        <div v-else-if="diffLoadState === 'error' && diffFiles.length === 0" role="alert" class="text-gc-13 text-red">
          <p>{{ DIFF_COPY.error }}</p>
          <p v-if="diffError">{{ diffError.code }}: {{ diffError.message }}</p>
        </div>
        <p v-else-if="diffFiles.length === 0" data-diff-empty class="text-gc-13 text-tx3">{{ DIFF_COPY.empty }}</p>
        <div v-else class="flex min-w-0 flex-col gap-gc-12">
          <p v-if="diffLoadState === 'loading'" role="status" class="text-gc-13 text-tx3">{{ DIFF_COPY.loading }}</p>
          <p v-if="diffLoadState === 'error' && diffError" role="alert" class="text-gc-13 text-red">{{ diffError.code }}: {{ diffError.message }}</p>
          <label class="flex min-w-0 items-center gap-gc-8 text-gc-12">
            {{ DIFF_VIEWPORT_COPY.file }}
            <select data-diff-file-select :value="selectedPath" class="min-w-0 flex-1 rounded-gc-6 border border-bd bg-elev p-gc-6 font-mono text-tx" @change="selectFile">
              <option v-for="(file, index) in diffFiles" :key="index" :value="diffFilePath(file) ?? ''">{{ diffFilePath(file) }}</option>
            </select>
            <span class="shrink-0 text-tx3">{{ diffFiles.length }}</span>
          </label>
          <article v-if="selectedFile" class="min-w-0 overflow-hidden rounded-gc-6 border border-bd">
            <GcDiffFileHeader :file="selectedFile" />
            <p v-if="unavailableReason" class="p-gc-6 text-gc-11 text-tx3">{{ unavailableReason }}</p>
            <button v-if="hasExpanded" class="p-gc-6 text-gc-11 text-tx2" @click="context.showLessAll">{{ DIFF_CONTEXT_COPY.less }}</button>
            <p v-if="selectedFile.binary" data-diff-binary class="p-gc-12 text-gc-13 text-tx3">{{ DIFF_COPY.binary }}</p>
            <p v-else-if="selectedFile.hunks.length === 0" class="p-gc-12 text-gc-13 text-tx3">{{ DIFF_COPY.noHunks }}</p>
            <GcVirtualDiff v-else :key="selectedPath ?? ''" :hunks="selectedFile.hunks" :context-key="diffContextKey" :gaps="gaps" bounded @expand-context="context.expand" @less-context="context.showLess">
                <template #actions="{ hunk }">
                  <div v-if="hunk.selection !== null && diffTarget.kind !== 'treeToTree'" class="flex gap-gc-8 p-gc-6">
                    <GcButton :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', hunk.selection.id)]" :data-staging-verb="diffTarget.kind === 'indexToHead' ? 'unstage' : 'stage'" @click="hunk.selection !== null && store.mutateHunk(hunk.selection.id, diffTarget.kind === 'indexToHead' ? 'unstage' : 'stage')">
                      {{ diffTarget.kind === 'indexToHead' ? STAGING_COPY.unstage : STAGING_COPY.stage }}
                    </GcButton>
                    <GcButton v-if="diffTarget.kind === 'workdirToIndex'" :disabled="diffLoadState !== 'ready' || stagingPending[stagingKey('hunk', hunk.selection.id)]" data-staging-verb="discard" @click="hunk.selection !== null && store.requestDiscard(hunk.selection.id)">{{ STAGING_COPY.discard }}</GcButton>
                  </div>
                </template>
            </GcVirtualDiff>
          </article>
        </div>
      </div>
    </section>
  </GcCard>
</template>
