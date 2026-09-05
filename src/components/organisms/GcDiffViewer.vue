<script setup lang="ts">
import { storeToRefs } from 'pinia'

import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcSectionLabel from '@/components/atoms/GcSectionLabel.vue'
import GcDiffFileHeader from '@/components/molecules/GcDiffFileHeader.vue'
import GcDiffHunk from '@/components/molecules/GcDiffHunk.vue'
import { DIFF_COPY, DIFF_TARGET_KINDS } from '@/constants/diff'
import { useRepositoryStore } from '@/stores/repository'

const store = useRepositoryStore()
const { repoPath, diffTarget, diffFiles, diffLoadState, diffError } = storeToRefs(store)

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
      <div class="min-h-0 min-w-0 flex-1 overflow-y-auto p-gc-12">
        <p v-if="diffLoadState === 'idle'" class="text-gc-13 text-tx3">{{ DIFF_COPY.idle }}</p>
        <p v-else-if="diffLoadState === 'loading'" role="status" class="text-gc-13 text-tx3">{{ DIFF_COPY.loading }}</p>
        <div v-else-if="diffLoadState === 'error'" role="alert" class="text-gc-13 text-red">
          <p>{{ DIFF_COPY.error }}</p>
          <p v-if="diffError">{{ diffError.code }}: {{ diffError.message }}</p>
        </div>
        <p v-else-if="diffFiles.length === 0" data-diff-empty class="text-gc-13 text-tx3">{{ DIFF_COPY.empty }}</p>
        <div v-else class="flex min-w-0 flex-col gap-gc-12">
          <article v-for="(file, index) in diffFiles" :key="index" class="min-w-0 overflow-hidden rounded-gc-6 border border-bd">
            <GcDiffFileHeader :file="file" />
            <p v-if="file.binary" data-diff-binary class="p-gc-12 text-gc-13 text-tx3">{{ DIFF_COPY.binary }}</p>
            <p v-else-if="file.hunks.length === 0" class="p-gc-12 text-gc-13 text-tx3">{{ DIFF_COPY.noHunks }}</p>
            <template v-else>
              <GcDiffHunk v-for="(hunk, hunkIndex) in file.hunks" :key="hunkIndex" :hunk="hunk" />
            </template>
          </article>
        </div>
      </div>
    </section>
  </GcCard>
</template>
