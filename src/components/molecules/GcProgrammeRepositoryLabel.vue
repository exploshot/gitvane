<script setup lang="ts">
import { programmeRepositoryLabel, programmeRepositoryPath } from '@/constants/programmeRepository'
import type { ProgrammePr } from '@/types/generated/bindings'

defineProps<{ pr: ProgrammePr }>()
</script>

<template>
  <span class="inline-flex min-w-0 flex-wrap items-baseline gap-x-gc-6">
    <span data-ui="programme.repository-name">{{ programmeRepositoryLabel(pr) }}</span>
    <span v-if="programmeRepositoryPath(pr) !== null" class="min-w-0 truncate font-mono text-tx3" :title="programmeRepositoryPath(pr) ?? undefined" data-ui="programme.repository-path">{{ programmeRepositoryPath(pr) }}</span>
  </span>
</template>
