<script setup lang="ts">
import { DIFF_COPY, DIFF_ORIGINS } from '@/constants/diff'
import type { DiffLine } from '@/types/generated/bindings'

defineProps<{ line: DiffLine }>()
</script>

<template>
  <div :data-origin="line.origin" :class="DIFF_ORIGINS[line.origin].classes" class="flex min-w-0 font-mono text-gc-12 leading-gc-body">
    <span :aria-label="DIFF_COPY.oldLine" data-old-line class="w-gc-60 shrink-0 select-none px-gc-6 text-right text-tx3">{{ line.oldLineno }}</span>
    <span :aria-label="DIFF_COPY.newLine" data-new-line class="w-gc-60 shrink-0 select-none px-gc-6 text-right text-tx3">{{ line.newLineno }}</span>
    <span :aria-label="DIFF_COPY.origins[line.origin]" data-origin-marker class="w-gc-20 shrink-0 select-none whitespace-pre text-center">{{ DIFF_ORIGINS[line.origin].marker }}</span>
    <code data-content class="min-w-0 flex-1 whitespace-pre-wrap break-words pr-gc-12" style="overflow-wrap: anywhere">{{ line.content }}</code>
  </div>
</template>
