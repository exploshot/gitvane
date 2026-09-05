<script setup lang="ts">
import GcDiffLine from '@/components/molecules/GcDiffLine.vue'
import type { DiffHunk } from '@/types/generated/bindings'

defineProps<{ hunk: DiffHunk }>()
</script>

<template>
  <section :aria-label="hunk.header" tabindex="0" class="min-w-0 max-w-full overflow-x-auto focus-visible:outline focus-visible:outline-ac">
    <div class="min-w-max">
      <h3 class="whitespace-pre bg-acbg px-gc-12 py-gc-6 font-mono text-gc-12 text-ac">{{ hunk.header }}</h3>
      <slot name="actions" />
      <GcDiffLine v-for="(line, index) in hunk.lines" :key="index" :line="line" />
    </div>
  </section>
</template>
