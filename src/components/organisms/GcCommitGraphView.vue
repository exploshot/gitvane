<script setup lang="ts">
import { storeToRefs } from 'pinia'
import { watch } from 'vue'

import { REPOSITORY_COPY } from '@/constants/copy'
import { IPC_CONTRACT_COPY } from '@/constants/ipcContract'
import { useRepositoryStore } from '@/stores/repository'
import { useMessagesStore } from '@/stores/messages'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'

const store = useRepositoryStore()
const { loadState, ipcContractState, error, branchLoadError, graphLoadError, commitGraph } = storeToRefs(store)
const messages = useMessagesStore()
watch(() => graphLoadError.value, failure => {
  if (failure !== null && !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(failure.code)) {
    messages.add({ key: `graph-view:${store.repoPath}:${failure.message}`, severity: 'error', source: REPOSITORY_COPY.errorHeading, text: failure.message })
  }
})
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
    <div v-else-if="ipcContractState === 'bindings-out-of-date' || graphLoadError !== null || loadState === 'error' && branchLoadError === null" role="alert" class="flex flex-1 items-center justify-center text-red">
      <div class="max-w-full px-gc-8 text-center">
        <p class="font-medium">{{ ipcContractState === 'bindings-out-of-date' ? IPC_CONTRACT_COPY.heading : graphLoadError === null ? REPOSITORY_COPY.errorHeading : REPOSITORY_COPY.graphErrorHeading }}</p>
        <p class="mt-gc-4 break-words text-gc-11_5 text-red">{{ ipcContractState === 'bindings-out-of-date' ? IPC_CONTRACT_COPY.recovery : (graphLoadError ?? error)?.message }}</p>
        <button v-if="store.repoPath !== null && ipcContractState === 'current'" data-ui="graph.retry" class="mt-gc-6 underline" @click="retry">{{ REPOSITORY_COPY.retry }}</button>
      </div>
    </div>
    <div v-else-if="commitGraph.length === 0" class="flex flex-1 items-center justify-center text-gc-12_5 text-tx3">
      {{ REPOSITORY_COPY.emptyGraph }}
    </div>
    <slot v-else />
  </div>
</template>
