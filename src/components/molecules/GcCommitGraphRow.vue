<script setup lang="ts">
import { COMMIT_GRAPH_SHORT_SHA_LENGTH } from '@/constants/graph'
import type { CommitNode } from '@/types/generated/bindings'

defineProps<{ commit: CommitNode; refNames: readonly string[] }>()
</script>

<template>
  <div class="flex h-full items-center gap-3 truncate px-2 text-sm text-neutral-200">
    <span class="shrink-0 font-mono text-neutral-500">{{ commit.sha.slice(0, COMMIT_GRAPH_SHORT_SHA_LENGTH) }}</span>
    <span
      v-for="refName in refNames"
      :key="refName"
      class="shrink-0 rounded bg-neutral-800 px-1.5 py-0.5 text-xs font-medium text-emerald-400"
    >
      {{ refName }}
    </span>
    <span class="truncate">{{ commit.summary }}</span>
    <span class="ml-auto shrink-0 truncate text-neutral-500">{{ commit.author.name }}</span>
  </div>
</template>
