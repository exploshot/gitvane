<script setup lang="ts">
import { DIFF_COPY, DIFF_ORIGINS } from '@/constants/diff'
import { DIFF_GUTTER_TONES, DIFF_ORIGIN_TONES } from '@/constants/repositoryView'
import type { DiffLine } from '@/types/generated/bindings'

defineProps<{ line: DiffLine }>()
</script>

<template>
  <div
    :data-origin="line.origin"
    :class="DIFF_ORIGIN_TONES[line.origin]"
    class="whitespace-pre px-gc-12 font-mono text-gc-11 leading-gc-diff"
  >
    <span
      :aria-label="DIFF_COPY.origins[line.origin]"
      data-origin-marker
      :class="DIFF_GUTTER_TONES[line.origin]"
      class="inline-block w-gc-26 select-none"
    >{{ DIFF_ORIGINS[line.origin].marker }}</span><span data-content>{{ line.content }}</span>
  </div>
</template>
