<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { computed } from 'vue'

import GcTooltip from '@/components/atoms/GcTooltip.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcCommitDiffPreview from '@/components/molecules/GcCommitDiffPreview.vue'
import GcCommitFileRow from '@/components/molecules/GcCommitFileRow.vue'
import GcCommitHash from '@/components/molecules/GcCommitHash.vue'
import GcCommitIdentity from '@/components/molecules/GcCommitIdentity.vue'
import GcCommitStatSummary from '@/components/molecules/GcCommitStatSummary.vue'
import { diffFilePath, totalDiffStats } from '@/composables/useDiffStats'
import { REPOSITORY_COPY } from '@/constants/copy'
import { COMMIT_HASH_COPY } from '@/constants/commitHash'
import { DIFF_COPY } from '@/constants/diff'
import { useRepositoryStore } from '@/stores/repository'

withDefaults(defineProps<{ now: number; inlineDiff?: boolean }>(), { inlineDiff: true })

const emit = defineEmits<{ navigate: [sha: string] }>()

const store = useRepositoryStore()
const {
  selectedCommit, selectedPath, selectedDiffFile,
  commitDiffFiles, commitDiffLoadState, commitDiffError,
} = storeToRefs(store)

const pathedFiles = computed(() => commitDiffFiles.value.flatMap((file) => {
  const path = diffFilePath(file)
  return path === null ? [] : [{ file, path }]
}))
const stats = computed(() => totalDiffStats(pathedFiles.value.map((entry) => entry.file)))
const selectedFilePath = computed(() => {
  const file = selectedDiffFile.value
  return file === undefined ? null : diffFilePath(file)
})
</script>

<template>
  <aside class="flex w-gc-392 shrink-0 flex-col overflow-y-auto border-l border-bd bg-panel">
    <GcEmptyState v-if="selectedCommit === undefined" icon="clock" :line="REPOSITORY_COPY.noSelection" />
    <template v-else>
      <div class="px-gc-16 pt-gc-16">
        <h2 class="text-gc-14_5 font-semibold leading-gc-subject text-tx">{{ selectedCommit.summary }}</h2>
        <GcCommitIdentity class="mt-gc-12" :signature="selectedCommit.author" :now="now" />
        <dl class="mt-gc-12 flex flex-col gap-gc-4 font-mono text-gc-11_5">
          <div class="flex items-center gap-gc-8">
            <dt class="w-gc-44 shrink-0 text-tx3">{{ REPOSITORY_COPY.commitLabel }}</dt>
            <dd data-commit-sha><GcCommitHash :sha="selectedCommit.sha" @navigate="emit('navigate', $event)" /></dd>
          </div>
          <div v-for="(parent, index) in selectedCommit.parents" :key="parent" class="flex items-center gap-gc-8">
            <dt class="shrink-0 text-tx3">
              <GcTooltip :text="index === 0 ? COMMIT_HASH_COPY.previousHint : COMMIT_HASH_COPY.mergedHint">
                <span class="cursor-help underline decoration-dotted underline-offset-2">{{ index === 0 ? COMMIT_HASH_COPY.previous : COMMIT_HASH_COPY.merged }}</span>
              </GcTooltip>
            </dt>
            <dd data-parent-sha><GcCommitHash :sha="parent" :explanation="index === 0 ? COMMIT_HASH_COPY.previousHint : COMMIT_HASH_COPY.mergedHint" @navigate="emit('navigate', $event)" /></dd>
          </div>
          <div v-if="selectedCommit.parents.length === 0" class="flex items-center gap-gc-8">
            <dt class="w-gc-44 shrink-0 text-tx3">{{ REPOSITORY_COPY.parentLabel }}</dt>
            <dd data-parent-sha class="text-tx2">{{ REPOSITORY_COPY.rootCommit }}</dd>
          </div>
        </dl>
        <p v-if="selectedCommit.parents.length > 1" class="mt-gc-8 text-gc-11_5 text-tx2">
          {{ COMMIT_HASH_COPY.mergeExplanation }}
        </p>
        <p class="my-gc-12 whitespace-pre-wrap text-gc-12_5 leading-gc-commit-body text-tx2">
          {{ selectedCommit.body ?? REPOSITORY_COPY.noBody }}
        </p>
      </div>

      <p v-if="commitDiffLoadState === 'loading'" class="px-gc-16 py-gc-12 text-gc-12 text-tx3">
        {{ DIFF_COPY.loading }}
      </p>
      <p v-else-if="commitDiffError !== null" class="px-gc-16 py-gc-12 text-gc-12 text-red">
        {{ commitDiffError.code }}: {{ commitDiffError.message }}
      </p>
      <GcEmptyState
        v-else-if="pathedFiles.length === 0"
        icon="file"
        :line="REPOSITORY_COPY.noFiles"
      />
      <template v-else>
        <GcCommitStatSummary :file-count="pathedFiles.length" :stats="stats" />
        <div class="py-gc-6">
          <GcCommitFileRow
            v-for="entry in pathedFiles"
            :key="entry.path"
            :file="entry.file"
            :path="entry.path"
            :selected="entry.path === selectedPath"
            @select="store.selectPath($event)"
          />
        </div>
        <GcCommitDiffPreview
          v-if="inlineDiff && selectedDiffFile !== undefined && selectedFilePath !== null"
          :file="selectedDiffFile"
          :path="selectedFilePath"
        />
        <GcEmptyState v-else-if="inlineDiff" icon="file" :line="REPOSITORY_COPY.noFileSelection" />
      </template>
    </template>
  </aside>
</template>
