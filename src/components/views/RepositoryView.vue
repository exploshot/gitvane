<script setup lang="ts">
import CommitGraphView from '@/components/commit-graph/CommitGraphView.vue'
import RepositoryLoader from '@/components/RepositoryLoader.vue'
import { useRepositoryStore } from '@/stores/repository'

const repository = useRepositoryStore()

function openRepository(path: string): void {
  void repository.loadRepository(path)
}
</script>

<template>
  <div class="flex h-full min-h-0 flex-col gap-gc-12">
    <RepositoryLoader @submit="openRepository" />
    <div class="min-h-0 flex-1 overflow-hidden rounded-gc-13 border border-bd">
      <CommitGraphView />
    </div>
  </div>
</template>
