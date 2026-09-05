<script setup lang="ts">
import { computed } from 'vue'

import GcStatusCode from '@/components/atoms/GcStatusCode.vue'
import { fileDiffStats } from '@/composables/useDiffStats'
import { REPOSITORY_COPY } from '@/constants/copy'
import { COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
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
    :class="selected ? 'bg-acbg' : 'hover:bg-elev'"
    :style="{ height: `${COMMIT_ROW_HEIGHT_PX}px` }"
    class="flex w-full items-center gap-gc-9 border-b border-bd2 px-gc-8 text-left text-gc-12"
    @click="emit('select', path)"
  >
    <GcStatusCode :status="file.status" />
    <span :title="path" class="min-w-0 flex-1 truncate font-mono text-gc-11_5 text-tx2">{{ path }}</span>
    <span class="shrink-0 text-gc-11 text-green">{{ REPOSITORY_COPY.additions(stats.additions) }}</span>
    <span class="shrink-0 text-gc-11 text-red">{{ REPOSITORY_COPY.deletions(stats.deletions) }}</span>
  </button>
</template>
