<script setup lang="ts">
import { storeToRefs } from 'pinia'

import GcCommitDetailPanel from '@/components/organisms/GcCommitDetailPanel.vue'
import GcCommitGraphPanel from '@/components/organisms/GcCommitGraphPanel.vue'
import GcDiffViewer from '@/components/organisms/GcDiffViewer.vue'
import GcRepositoryStatusPanel from '@/components/organisms/GcRepositoryStatusPanel.vue'
import GcWorkspaceSidebar from '@/components/organisms/GcWorkspaceSidebar.vue'
import { useClock } from '@/composables/useClock'
import { useRepositoryStore } from '@/stores/repository'

const { selectedSha } = storeToRefs(useRepositoryStore())
const now = useClock()
</script>

<template>
  <div class="flex h-full min-h-0 w-full">
    <GcWorkspaceSidebar />
    <GcCommitGraphPanel :now="now" />
    <GcCommitDetailPanel v-if="selectedSha !== null" :now="now" />
    <aside v-else class="flex w-gc-392 shrink-0 flex-col gap-gc-12 overflow-y-auto border-l border-bd bg-panel p-gc-12">
      <GcRepositoryStatusPanel />
      <GcDiffViewer />
    </aside>
  </div>
</template>
