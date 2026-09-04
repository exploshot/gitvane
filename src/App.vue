<script setup lang="ts">
import CommitGraphView from '@/components/commit-graph/CommitGraphView.vue'
import RepositoryLoader from '@/components/RepositoryLoader.vue'
import { useRepositoryStore } from '@/stores/repository'

const store = useRepositoryStore()

function onSubmit(repoPath: string): void {
  void store.loadRepository(repoPath)
}
</script>

<template>
  <main class="flex h-screen flex-col gap-3 bg-neutral-950 p-4 text-neutral-100">
    <h1 class="text-2xl font-semibold">NGG</h1>
    <RepositoryLoader @submit="onSubmit" />
    <div class="flex-1 overflow-hidden rounded border border-neutral-800">
      <CommitGraphView />
    </div>
  </main>
</template>
