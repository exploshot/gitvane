<script setup lang="ts">
import { computed } from 'vue'

import GcStatusCode from '@/components/atoms/GcStatusCode.vue'
import GcFilePath from '@/components/molecules/GcFilePath.vue'
import { fileDiffStats } from '@/composables/useDiffStats'
import { REPOSITORY_COPY } from '@/constants/copy'
import { DIFF_FILE_STATS } from '@/constants/diffFileStats'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import type { PathDiffFileStats } from '@/composables/useDiffFileStats'
import type { DiffFile, DiffFileSummary } from '@/types/generated/bindings'

const props = defineProps<{ file: DiffFile | DiffFileSummary; path: string; selected: boolean; stats?: PathDiffFileStats; updating?: boolean }>()

const emit = defineEmits<{ select: [path: string] }>()

const counts = computed(() => 'hunks' in props.file ? fileDiffStats(props.file) : props.stats?.kind === 'ready' ? props.stats : null)
const binary = computed(() => 'hunks' in props.file ? props.file.binary : props.stats?.kind === 'ready' && props.stats.binary)
</script>

<template>
  <button
    type="button"
    data-commit-file-row
    :data-commit-file-path="path"
    :data-selected="selected"
    :aria-current="selected ? 'true' : undefined"
    :class="selected ? 'bg-acbg' : 'hover:bg-elev'"
    :style="{ height: `${COMMIT_ROW_HEIGHT_PX}px` }"
    class="flex w-full items-center gap-gc-9 border-b border-bd2 px-gc-8 text-left text-gc-12"
    @click="emit('select', path)"
  >
    <GcStatusCode :status="file.status" />
    <GcFilePath :path="path" class="flex-1" />
    <span v-if="updating && counts" data-diff-counts-updating class="shrink-0 text-gc-11 text-tx3" :title="DIFF_FILE_STATS.updating" :aria-label="DIFF_FILE_STATS.updating">{{ DIFF_FILE_STATS.unknown }}</span>
    <span v-if="counts && !binary" data-diff-additions class="shrink-0 text-gc-11 text-green">{{ REPOSITORY_COPY.additions(counts.additions) }}</span>
    <span v-if="counts && !binary" data-diff-deletions class="shrink-0 text-gc-11 text-red">{{ REPOSITORY_COPY.deletions(counts.deletions) }}</span>
    <span v-if="binary" class="shrink-0 text-gc-11 text-tx3">{{ DIFF_FILE_STATS.binary }}</span>
    <span v-else-if="!counts" class="shrink-0 text-gc-11 text-tx3" :title="stats?.kind === 'unavailable' ? stats.reason : DIFF_FILE_STATS.pending" :aria-label="stats?.kind === 'unavailable' ? stats.reason : DIFF_FILE_STATS.pending">{{ stats?.kind === 'unavailable' ? DIFF_FILE_STATS.unavailable : DIFF_FILE_STATS.unknown }}</span>
  </button>
</template>
