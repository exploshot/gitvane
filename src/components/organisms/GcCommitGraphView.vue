<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { REPOSITORY_COPY } from '@/constants/copy'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcRepositoryUnavailableState from '@/components/molecules/GcRepositoryUnavailableState.vue'
import { useRepositoryStore } from '@/stores/repository'

const store = useRepositoryStore()
const { loadState, ipcContractState, graphLoadError, commitGraph } = storeToRefs(store)
</script>

<template>
  <div class="flex h-full flex-col text-tx">
    <GcEmptyState v-if="loadState === 'idle'" layout="stage" icon="repository" :line="REPOSITORY_COPY.idle" />
    <div v-else-if="loadState === 'loading'" class="flex flex-1" />
    <div v-else-if="ipcContractState === 'bindings-out-of-date' || graphLoadError !== null || loadState === 'error'" class="flex flex-1 flex-col items-center justify-center gap-gc-8" role="status" data-ui="graph.unavailable">
      <GcRepositoryUnavailableState reason="loadFailure" />
    </div>
    <GcEmptyState v-else-if="commitGraph.length === 0" layout="stage" icon="branch" :line="REPOSITORY_COPY.emptyGraph" />
    <slot v-else />
  </div>
</template>
