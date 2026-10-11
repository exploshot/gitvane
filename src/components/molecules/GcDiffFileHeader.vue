<script setup lang="ts">
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { DIFF_COPY } from '@/constants/diff'
import type { DiffFile } from '@/types/generated/bindings'

defineProps<{ file: DiffFile }>()
</script>

<template>
  <header class="flex flex-wrap items-center gap-gc-8 border-b border-bd bg-elev p-gc-12">
    <GcStatusPill tone="neutral" :label="DIFF_COPY.statuses[file.status]" />
    <span v-if="file.oldPath !== null && file.oldPath !== file.newPath" :aria-label="DIFF_COPY.oldPath" class="min-w-0 break-all font-mono text-gc-12 text-tx2">{{ file.oldPath }}</span>
    <span v-if="file.newPath !== null" :aria-label="DIFF_COPY.newPath" class="min-w-0 break-all font-mono text-gc-12 text-tx">{{ file.newPath }}</span>
    <GcStatusPill v-if="file.binary" tone="neutral" :label="DIFF_COPY.binary" />
  </header>
</template>
