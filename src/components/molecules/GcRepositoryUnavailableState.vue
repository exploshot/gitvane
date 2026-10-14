<script setup lang="ts">
import { REPOSITORY_UNAVAILABLE_COPY } from '@/constants/repositoryUnavailable'
import type { RepositoryUnavailableReason } from '@/constants/repositoryUnavailable'

defineProps<{ reason: RepositoryUnavailableReason }>()
</script>

<template>
  <div role="status" data-repository-unavailable class="flex flex-col gap-gc-4 p-gc-12 text-gc-12 text-tx2">
    <strong>{{ REPOSITORY_UNAVAILABLE_COPY[reason].title }}</strong>
    <span>{{ REPOSITORY_UNAVAILABLE_COPY[reason].recovery }}</span>
  </div>
</template>
