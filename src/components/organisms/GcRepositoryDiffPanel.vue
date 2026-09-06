<script setup lang="ts">
import { computed, ref, toRef } from 'vue'

import GcTooltip from '@/components/atoms/GcTooltip.vue'
import { useDiffContext } from '@/composables/useDiffContext'
import { DIFF_CONTEXT_COPY } from '@/constants/diffContext'
import GcVirtualDiff from '@/components/molecules/GcVirtualDiff.vue'
import { DIFF_COPY } from '@/constants/diff'
import { WORKBENCH_COPY as copy } from '@/constants/repositoryWorkbench'
import type { DiffMode } from '@/constants/repositoryWorkbench'
import type { DiffFile, DiffHunk, HunkSelection } from '@/types/generated/bindings'

const props = defineProps<{ file: DiffFile; path: string; comparison: string; focused: boolean; contextKey?: string; repoPath?: string | null; selectable?: boolean; selectionDisabled?: boolean }>()
const diffContextKey = computed(() => JSON.stringify([props.contextKey ?? props.comparison, props.path]))
const emit = defineEmits<{ close: []; focus: [] }>()
const mode = ref<DiffMode>('unified')
const context = useDiffContext(toRef(props, 'file'), computed(() => props.repoPath ?? null))
const { gaps, hasExpanded, unavailableReason } = context
defineSlots<{ actions(props: { hunk: DiffHunk; selection: HunkSelection | null; selectedCount: number }): unknown }>()
</script>

<template>
  <section class="repo-diff" data-ui="repo.diff" :aria-label="path">
    <header>
      <button data-ui="repo.diff.close" :aria-label="copy.closeDiff" @click="emit('close')">×</button>
      <span class="path" :title="path">{{ path }}</span>
      <button :aria-pressed="mode === 'unified'" @click="mode = 'unified'">{{ copy.unified }}</button>
      <button :aria-pressed="mode === 'split'" @click="mode = 'split'">{{ copy.split }}</button>
    </header>
    <div class="comparison"><span>{{ comparison }}</span><div class="diff-actions">
      <GcTooltip v-if="hasExpanded" :text="DIFF_CONTEXT_COPY.less" v-slot="{ describedBy }">
        <button data-ui="repo.diff.less-context" :aria-describedby="describedBy" @click="context.showLessAll">{{ DIFF_CONTEXT_COPY.less }}</button>
      </GcTooltip><button @click="emit('focus')">{{ focused ? copy.restoreDiff : copy.focusDiff }}</button></div></div>
    <p v-if="unavailableReason" class="context-unavailable">{{ unavailableReason }}</p>
    <div class="code-scroll">
      <p v-if="file.binary" class="p-gc-12 text-tx3">{{ DIFF_COPY.binary }}</p>
      <p v-else-if="file.hunks.length === 0" class="p-gc-12 text-tx3">{{ DIFF_COPY.noHunks }}</p>
      <GcVirtualDiff v-else :key="path" :hunks="file.hunks" :mode="mode" :context-key="diffContextKey" :gaps="gaps" :selectable="selectable" :selection-disabled="selectionDisabled" @expand-context="context.expand" @less-context="context.showLess"><template #actions="{ hunk, selection, selectedCount }"><slot name="actions" :hunk="hunk" :selection="selection" :selected-count="selectedCount" /></template></GcVirtualDiff>
    </div>
  </section>
</template>

<style scoped>
.repo-diff { min-width: 0; display: flex; flex-direction: column; min-height: 0; height: 100%; background: var(--gc-bg); font-size: var(--gc-size-12); }
header, .comparison { flex: none; display: flex; align-items: center; gap: var(--gc-size-8); padding: var(--gc-size-5) var(--gc-size-10); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
header { background: var(--gc-elev2); }
button { padding: var(--gc-size-3) var(--gc-size-7); border-radius: var(--gc-size-3); white-space: nowrap; }
button:hover, button[aria-pressed=true] { background: var(--gc-acbg); }
.path { flex: 1; min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-family: monospace; }
.comparison { color: var(--gc-tx2); font-size: var(--gc-size-11); justify-content: space-between; }
.comparison span { min-width: 0; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.context-unavailable { flex: none; padding: var(--gc-size-4) var(--gc-size-10); color: var(--gc-tx3); font-size: var(--gc-size-11); }
.diff-actions { display: flex; align-items: center; flex: none; gap: var(--gc-size-8); }
.code-scroll { min-width: 0; min-height: 0; flex: 1; overflow: hidden; }
</style>
