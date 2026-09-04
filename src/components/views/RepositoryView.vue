<script setup lang="ts">
import CommitGraphView from '@/components/commit-graph/CommitGraphView.vue'
</script>

<template>
  <div class="flex h-full min-h-0 flex-col gap-gc-12">
    <div class="min-h-0 flex-1 overflow-hidden rounded-gc-13 border border-bd">
      <CommitGraphView />
    </div>
  </div>
</template>
