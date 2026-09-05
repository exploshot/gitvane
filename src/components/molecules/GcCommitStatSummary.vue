<script setup lang="ts">
import { computed } from 'vue'

import { diffStatBar } from '@/composables/useDiffStats'
import type { DiffStats } from '@/composables/useDiffStats'
import { REPOSITORY_COPY } from '@/constants/copy'
import { DIFF_STAT_BAR_TONES } from '@/constants/repositoryView'

const props = defineProps<{ fileCount: number; stats: DiffStats }>()

const segments = computed(() => diffStatBar(props.stats))
</script>

<template>
  <div class="flex items-center gap-gc-9 border-y border-bd px-gc-16 py-gc-12">
    <span class="text-gc-12 font-semibold text-tx2">{{ REPOSITORY_COPY.files(fileCount) }}</span>
    <span class="text-gc-12 font-semibold text-green">{{ REPOSITORY_COPY.additions(stats.additions) }}</span>
    <span class="text-gc-12 font-semibold text-red">{{ REPOSITORY_COPY.deletions(stats.deletions) }}</span>
    <span class="ml-auto flex items-center gap-gc-2" data-stat-bar>
      <span
        v-for="(origin, index) in segments"
        :key="index"
        :data-segment-origin="origin"
        :class="DIFF_STAT_BAR_TONES[origin]"
        class="h-gc-8 w-gc-11 rounded-gc-1"
      />
    </span>
  </div>
</template>
