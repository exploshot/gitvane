<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { storeToRefs } from 'pinia'
import { REPOSITORY_COPY } from '@/constants/copy'
import { INDEX_COPY } from '@/constants/indexedHistory'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { useRepositoryStore } from '@/stores/repository'

const store = useRepositoryStore()
const { loadState, ipcContractState, branchLoadError, graphLoadError, commitGraph } = storeToRefs(store)
function retry(): void {
  if (store.repoPath !== null) void store.loadRepository(store.repoPath)
}
</script>

<template>
  <div class="flex h-full flex-col text-tx">
    <div v-if="loadState === 'idle'" class="flex flex-1 items-center justify-center text-gc-12_5 text-tx3">
      {{ REPOSITORY_COPY.idle }}
    </div>
    <div v-else-if="loadState === 'loading'" class="flex flex-1" />
    <div v-else-if="ipcContractState === 'bindings-out-of-date' || graphLoadError !== null || loadState === 'error' && branchLoadError === null" class="flex flex-1 flex-col items-center justify-center gap-gc-8" role="status" data-ui="graph.unavailable">
      <GcEmptyState icon="repository" :line="INDEX_COPY.indexUnavailable" :detail="INDEX_COPY.historyLoadFailed" />
      <GcButton size="text" variant="link" v-if="store.repoPath !== null && ipcContractState === 'current'" data-ui="graph.retry" class="underline" @click="retry">{{ REPOSITORY_COPY.retry }}</GcButton>
    </div>
    <div v-else-if="commitGraph.length === 0" class="flex flex-1 items-center justify-center text-gc-12_5 text-tx3">
      {{ REPOSITORY_COPY.emptyGraph }}
    </div>
    <slot v-else />
  </div>
</template>
