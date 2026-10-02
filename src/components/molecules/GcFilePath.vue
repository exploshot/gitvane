<script setup lang="ts">
import { computed } from 'vue'

const props = defineProps<{ path: string; label?: string }>()
const separator = computed(() => props.path.lastIndexOf('/'))
const basename = computed(() => props.path.slice(separator.value + 1))
const directory = computed(() => props.path.slice(0, separator.value + 1))
</script>

<template>
  <span :title="label ?? path" class="flex min-w-0 items-center gap-gc-6 font-mono text-gc-11_5">
    <span class="sr-only">{{ label ?? path }}</span>
    <span data-file-basename aria-hidden="true" class="min-w-0 truncate text-tx">{{ basename }}</span>
    <span v-if="directory" data-file-directory aria-hidden="true" class="min-w-0 flex-1 truncate text-gc-10_5 text-tx3">{{ directory }}</span>
  </span>
</template>
