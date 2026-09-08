<script setup lang="ts">
import GcIcon from '@/components/atoms/GcIcon.vue'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { REPOSITORY_COPY } from '@/constants/copy'
import { DIFF_COPY } from '@/constants/diff'
import type { DiffFile } from '@/types/generated/bindings'

defineProps<{ file: DiffFile; path: string }>()
</script>

<template>
  <section class="mx-gc-14 mb-gc-20 mt-gc-6 overflow-hidden rounded-gc-9 bg-diff-surface">
    <header class="flex items-center gap-gc-8 bg-elev px-gc-12 py-gc-8">
      <GcIcon name="file" size="status" class="text-tx3" />
      <span :title="path" class="min-w-0 flex-1 truncate font-mono text-gc-11 text-tx2">{{ path }}</span>
      <span class="shrink-0 text-gc-10 uppercase tracking-gc-column text-tx3">{{ REPOSITORY_COPY.unified }}</span>
    </header>
    <p v-if="file.binary" class="px-gc-12 py-gc-8 text-gc-11 text-tx3">{{ DIFF_COPY.binary }}</p>
    <p v-else-if="file.hunks.length === 0" class="px-gc-12 py-gc-8 text-gc-11 text-tx3">{{ DIFF_COPY.noHunks }}</p>
    <GcVirtualDiff v-else :key="path" :hunks="file.hunks" :context-key="path" bounded />
  </section>
</template>
