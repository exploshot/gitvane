<script setup lang="ts">
import { ref } from 'vue'

import { REPOSITORY_COPY } from '@/constants/copy'

const emit = defineEmits<{ submit: [repoPath: string] }>()

const repoPath = ref('')

function onSubmit(): void {
  const trimmed = repoPath.value.trim()
  if (trimmed.length === 0) return
  emit('submit', trimmed)
}
</script>

<template>
  <form class="flex gap-2" @submit.prevent="onSubmit">
    <input
      v-model="repoPath"
      type="text"
      :aria-label="REPOSITORY_COPY.loaderAriaLabel"
      :placeholder="REPOSITORY_COPY.loaderPlaceholder"
      class="flex-1 rounded border border-neutral-700 bg-neutral-900 px-3 py-1.5 text-sm text-neutral-100 focus:border-neutral-500 focus:outline-none"
    />
    <button
      type="submit"
      class="rounded bg-neutral-100 px-3 py-1.5 text-sm font-medium text-neutral-900 hover:bg-white"
    >
      {{ REPOSITORY_COPY.loaderSubmit }}
    </button>
  </form>
</template>
