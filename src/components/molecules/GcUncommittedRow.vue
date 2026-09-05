<script setup lang="ts">
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import { REPOSITORY_COPY, SHELL_COPY } from '@/constants/copy'
import { GRAPH_COLUMNS } from '@/constants/repositoryView'

defineProps<{ changeCount: number; selected: boolean }>()
const emit = defineEmits<{ select: [] }>()
</script>

<template>
  <button
    type="button"
    data-uncommitted-row
    :data-selected="selected"
    :class="selected ? 'bg-acbg' : ''"
    class="flex h-gc-44 w-full shrink-0 items-center gap-gc-8 border-b border-bd2 pl-gc-4 pr-gc-14 text-left text-gc-13"
    @click="emit('select')"
  >
    <span :class="GRAPH_COLUMNS.rail" />
    <span :class="GRAPH_COLUMNS.commit" class="flex items-center gap-gc-9">
      <GcRefChip :label="REPOSITORY_COPY.uncommitted" tone="pending" />
      <span class="min-w-0 truncate font-medium text-tx2">{{ SHELL_COPY.changes(changeCount) }}</span>
    </span>
    <span :class="GRAPH_COLUMNS.author" class="text-tx3">{{ REPOSITORY_COPY.noAuthor }}</span>
    <span :class="GRAPH_COLUMNS.when" class="text-tx3">{{ REPOSITORY_COPY.now }}</span>
    <span :class="GRAPH_COLUMNS.sha" />
  </button>
</template>
