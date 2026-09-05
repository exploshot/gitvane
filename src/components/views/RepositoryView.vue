<script setup lang="ts">
import { storeToRefs } from 'pinia'

import GcCommitGraphList from '@/components/organisms/GcCommitGraphList.vue'
import GcCommitGraphView from '@/components/organisms/GcCommitGraphView.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRebasePanel from '@/components/organisms/GcRebasePanel.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcWorktreeManager from '@/components/organisms/GcWorktreeManager.vue'
import { useRepositoryStore } from '@/stores/repository'

const { commitGraph, branchNamesBySha } = storeToRefs(useRepositoryStore())
</script>

<template>
  <div class="flex h-full min-h-0 flex-col gap-gc-12 lg:flex-row">
    <div class="flex min-h-0 min-w-0 flex-1 flex-col gap-gc-12 overflow-y-auto">
      <GcRebasePanel />
      <div class="min-h-gc-300 flex-1 shrink-0 overflow-hidden rounded-gc-13 border border-bd">
        <GcCommitGraphView>
          <GcCommitGraphList :commits="commitGraph" :ref-names-by-sha="branchNamesBySha" class="min-h-0 flex-1" />
        </GcCommitGraphView>
      </div>
    </div>
    <GcDiffViewer />
    <div class="flex min-h-0 flex-1 flex-col gap-gc-12 overflow-y-auto lg:w-gc-300 lg:flex-none">
      <GcRepositoryStatusPanel />
      <GcWorktreeManager />
    </div>
  </div>
</template>
