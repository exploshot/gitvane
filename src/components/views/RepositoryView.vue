<script setup lang="ts">
import { storeToRefs } from 'pinia'

import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import GcCommitGraphView from '@/components/organisms/GcCommitGraphView.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcWorktreeManager from '@/components/organisms/GcWorktreeManager.vue'
import { useRepositoryStore } from '@/stores/repository'

const { commitGraph, branchNamesBySha } = storeToRefs(useRepositoryStore())
</script>

<template>
  <div class="flex h-full min-h-0 flex-col gap-gc-12 lg:flex-row">
    <div class="min-h-0 min-w-0 flex-1 overflow-hidden rounded-gc-13 border border-bd">
      <GcCommitGraphView>
        <GcCommitGraphList :commits="commitGraph" :ref-names-by-sha="branchNamesBySha" class="min-h-0 flex-1" />
      </GcCommitGraphView>
    </div>
    <GcDiffViewer />
    <div class="flex min-h-0 flex-1 flex-col gap-gc-12 overflow-y-auto lg:w-gc-300 lg:flex-none">
      <GcRepositoryStatusPanel />
      <GcWorktreeManager />
    </div>
  </div>
</template>
