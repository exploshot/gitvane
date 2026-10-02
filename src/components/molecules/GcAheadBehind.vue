<script setup lang="ts">
import { SHELL_COPY } from '@/constants/copy'

defineProps<{ ahead?: number; behind?: number; changes?: number }>()
</script>

<template>
  <span class="inline-flex items-center gap-gc-6 font-mono text-gc-11">
    <template v-if="(ahead !== undefined && ahead > 0) || (behind !== undefined && behind > 0)">
      <span v-if="ahead !== undefined" class="text-green">{{ SHELL_COPY.ahead }}{{ ahead }}</span>
      <span v-if="behind !== undefined" class="text-blue">{{ SHELL_COPY.behind }}{{ behind }}</span>
    </template>
    <span v-else-if="changes !== undefined" :class="changes === 0 ? 'text-green' : 'text-amber'">
      {{ changes === 0 ? SHELL_COPY.clean : SHELL_COPY.changes(changes) }}
    </span>
  </span>
</template>
