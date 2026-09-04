<script setup lang="ts">
import { storeToRefs } from 'pinia'

import CommitGraphList from '@/components/commit-graph/CommitGraphList.vue'
import { REPOSITORY_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'

const store = useRepositoryStore()
const { loadState, error, commitGraph, branchNamesBySha } = storeToRefs(store)
</script>

<template>
  <div class="flex h-full flex-col text-neutral-200">
    <div v-if="loadState === 'idle'" class="flex flex-1 items-center justify-center text-neutral-500">
      {{ REPOSITORY_COPY.idle }}
    </div>
    <div v-else-if="loadState === 'loading'" class="flex flex-1 items-center justify-center text-neutral-500">
      {{ REPOSITORY_COPY.loading }}
    </div>
    <div v-else-if="loadState === 'error'" class="flex flex-1 items-center justify-center text-red-400">
      <div class="text-center">
        <p class="font-medium">{{ REPOSITORY_COPY.errorHeading }}</p>
        <p class="mt-1 text-sm text-red-300">{{ error?.code }}: {{ error?.message }}</p>
      </div>
    </div>
    <div v-else-if="commitGraph.length === 0" class="flex flex-1 items-center justify-center text-neutral-500">
      {{ REPOSITORY_COPY.emptyGraph }}
    </div>
    <CommitGraphList v-else :commits="commitGraph" :ref-names-by-sha="branchNamesBySha" class="flex-1" />
  </div>
</template>
