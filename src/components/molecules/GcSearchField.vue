<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import { SHELL_COPY } from '@/constants/copy'
</script>

<template>
  <div :title="SHELL_COPY.searchUnavailable" aria-disabled="true" class="flex h-gc-34 w-gc-300 items-center gap-gc-9 rounded-gc-9 border border-bd bg-panel px-gc-12 text-tx3">
    <GcIcon name="search" size="control" />
    <span class="text-gc-12_5">{{ SHELL_COPY.search }}</span>
    <kbd class="ml-auto font-mono text-gc-11">{{ SHELL_COPY.shortcut }}</kbd>
  </div>
</template>
