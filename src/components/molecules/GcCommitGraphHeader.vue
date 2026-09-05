<script setup lang="ts">
import { REPOSITORY_COPY } from '@/constants/copy'
import { GRAPH_COLUMNS } from '@/constants/repositoryView'
</script>

<template>
  <div
    role="row"
    class="flex h-gc-36 shrink-0 items-center border-b border-bd pl-gc-4 pr-gc-14 text-gc-11 font-semibold uppercase tracking-gc-column text-tx3"
  >
    <span :class="GRAPH_COLUMNS.rail" class="pl-gc-12">{{ REPOSITORY_COPY.columnGraph }}</span>
    <span :class="GRAPH_COLUMNS.commit">{{ REPOSITORY_COPY.columnCommit }}</span>
    <span :class="GRAPH_COLUMNS.author">{{ REPOSITORY_COPY.columnAuthor }}</span>
    <span :class="GRAPH_COLUMNS.when">{{ REPOSITORY_COPY.columnWhen }}</span>
    <span :class="GRAPH_COLUMNS.sha">{{ REPOSITORY_COPY.columnSha }}</span>
  </div>
</template>
