<script setup lang="ts">
import { computed, ref } from 'vue'

import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { DIFF_COPY } from '@/constants/diff'
import { WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import type { DiffFile, DiffHunk } from '@/types/generated/bindings'

const props = defineProps<{ file: DiffFile; path: string; comparison: string; focused: boolean; contextKey?: string }>()
const diffContextKey = computed(() => JSON.stringify([props.contextKey ?? props.comparison, props.path]))
const emit = defineEmits<{ close: []; focus: [] }>()
const mode = ref<DiffMode>('unified')
defineSlots<{ actions(props: { hunk: DiffHunk }): unknown }>()
</script>

<template>
  <section class="repo-diff" data-ui="repo.diff" :aria-label="path">
    <header>
      <button data-ui="repo.diff.close" :aria-label="copy.closeDiff" @click="emit('close')">×</button>
      <span class="path" :title="path">{{ path }}</span>
      <button :aria-pressed="mode === 'unified'" @click="mode = 'unified'">{{ copy.unified }}</button>
      <button :aria-pressed="mode === 'split'" @click="mode = 'split'">{{ copy.split }}</button>
    </header>
    <div class="comparison"><span>{{ comparison }}</span><button @click="emit('focus')">{{ focused ? copy.restoreDiff : copy.focusDiff }}</button></div>
    <div class="code-scroll">
      <p v-if="file.binary" class="p-gc-12 text-tx3">{{ DIFF_COPY.binary }}</p>
      <p v-else-if="file.hunks.length === 0" class="p-gc-12 text-tx3">{{ DIFF_COPY.noHunks }}</p>
      <GcVirtualDiff v-else :key="path" :hunks="file.hunks" :mode="mode" :context-key="diffContextKey"><template #actions="{ hunk }"><slot name="actions" :hunk="hunk" /></template></GcVirtualDiff>
    </div>
  </section>
</template>

<style scoped>
.repo-diff { display: flex; flex-direction: column; min-height: 0; height: 100%; background: #0e1117; font-size: 12px; }
header, .comparison { flex: none; display: flex; align-items: center; gap: 8px; padding: 5px 10px; border-bottom: 1px solid #2a2f3a; }
header { background: #191d27; }
button { padding: 3px 7px; border-radius: 3px; white-space: nowrap; }
button:hover, button[aria-pressed=true] { background: #332d50; }
.path { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: monospace; }
.comparison { color: #a8aebb; font-size: 11px; justify-content: space-between; }
.comparison span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.code-scroll { min-height: 0; flex: 1; overflow: hidden; }
</style>
