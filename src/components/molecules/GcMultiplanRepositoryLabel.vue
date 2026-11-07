<script setup lang="ts">
import { multiplanRepositoryLabel, multiplanRepositoryPath } from '@/constants/multiplanRepository'
import type { MultiplanPr } from '@/types/generated/bindings'

defineProps<{ pr: MultiplanPr }>()
</script>

<template>
  <span class="inline-flex min-w-0 flex-wrap items-baseline gap-x-gc-6">
    <span data-ui="multiplan.repository-name">{{ multiplanRepositoryLabel(pr) }}</span>
    <span v-if="multiplanRepositoryPath(pr) !== null" class="min-w-0 truncate font-mono text-tx3" :title="multiplanRepositoryPath(pr) ?? undefined" data-ui="multiplan.repository-path">{{ multiplanRepositoryPath(pr) }}</span>
  </span>
</template>
