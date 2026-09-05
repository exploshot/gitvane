<script setup lang="ts">
import { computed } from 'vue'

import { fileDiffStats } from '@/composables/useDiffStats'
import { REPOSITORY_COPY } from '@/constants/copy'
import { DIFF_STATUS_LETTERS, DIFF_STATUS_TONES } from '@/constants/repositoryView'
import type { DiffFile } from '@/types/generated/bindings'

const props = defineProps<{ file: DiffFile; path: string; selected: boolean }>()

const emit = defineEmits<{ select: [path: string] }>()

const stats = computed(() => fileDiffStats(props.file))
</script>

<template>
  <button
    type="button"
    data-commit-file-row
    :data-selected="selected"
    :class="selected ? 'bg-acbg' : ''"
    class="flex w-full items-center gap-gc-9 px-gc-16 py-gc-6 text-left"
    @click="emit('select', path)"
  >
    <span
      :class="DIFF_STATUS_TONES[file.status]"
      class="w-gc-15 shrink-0 font-mono text-gc-11 font-bold"
    >{{ DIFF_STATUS_LETTERS[file.status] }}</span>
    <span :title="path" class="min-w-0 flex-1 truncate font-mono text-gc-11_5 text-tx2">{{ path }}</span>
    <span class="shrink-0 text-gc-11 text-green">{{ REPOSITORY_COPY.additions(stats.additions) }}</span>
    <span class="shrink-0 text-gc-11 text-red">{{ REPOSITORY_COPY.deletions(stats.deletions) }}</span>
  </button>
</template>
