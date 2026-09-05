<script setup lang="ts">
import { storeToRefs } from 'pinia'

import { REPOSITORY_COPY } from '@/constants/copy'
import { useRepositoryStore } from '@/stores/repository'

const store = useRepositoryStore()
const { loadState, error, commitGraph } = storeToRefs(store)
</script>

<template>
  <div class="flex h-full flex-col text-tx">
    <div v-if="loadState === 'idle'" class="flex flex-1 items-center justify-center text-gc-12_5 text-tx3">
      {{ REPOSITORY_COPY.idle }}
    </div>
    <div v-else-if="loadState === 'loading'" class="flex flex-1 items-center justify-center text-gc-12_5 text-tx3">
      {{ REPOSITORY_COPY.loading }}
    </div>
    <div v-else-if="loadState === 'error'" class="flex flex-1 items-center justify-center text-red">
      <div class="text-center">
        <p class="font-medium">{{ REPOSITORY_COPY.errorHeading }}</p>
        <p class="mt-gc-4 text-gc-11_5 text-red">{{ error?.code }}: {{ error?.message }}</p>
      </div>
    </div>
    <div v-else-if="commitGraph.length === 0" class="flex flex-1 items-center justify-center text-gc-12_5 text-tx3">
      {{ REPOSITORY_COPY.emptyGraph }}
    </div>
    <slot v-else />
  </div>
</template>
