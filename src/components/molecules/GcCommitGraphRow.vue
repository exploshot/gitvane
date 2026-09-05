<script setup lang="ts">
import { computed } from 'vue'

import GcIcon from '@/components/atoms/GcIcon.vue'
import GcRefChip from '@/components/atoms/GcRefChip.vue'
import { graphGridTemplate } from '@/composables/useGraphColumns'
import { refLabel, refTone } from '@/composables/useRefTone'
import { relativeShort } from '@/composables/useRelativeTime'
import { signatureLabel } from '@/composables/useSignature'
import { COMMIT_GRAPH_SHORT_SHA_LENGTH, COMMIT_ROW_HEIGHT_PX } from '@/constants/graph'
import { GRAPH_COLUMN_DEFAULTS, GRAPH_REF_PREVIEW_LIMIT, GRAPH_WORKSPACE_COPY } from '@/constants/graphWorkspace'
import type { GraphColumnWidths } from '@/constants/graphWorkspace'
import type { BranchRef, CommitNode } from '@/types/generated/bindings'

const props = withDefaults(defineProps<{
  commit: CommitNode; refs: readonly BranchRef[]; selected: boolean; now: number; widths?: GraphColumnWidths; worktreePaths?: readonly string[]
}>(), { widths: () => ({ ...GRAPH_COLUMN_DEFAULTS }), worktreePaths: () => [] })
const emit = defineEmits<{ select: [sha: string] }>()
const author = computed(() => signatureLabel(props.commit.author))
const when = computed(() => relativeShort(props.commit.author.timestamp, props.now))
const shortSha = computed(() => props.commit.sha.slice(0, COMMIT_GRAPH_SHORT_SHA_LENGTH))
const labels = computed(() => props.refs.map(refLabel).join(', '))
</script>

<template>
  <button type="button" data-commit-row :data-selected="selected" :class="selected ? 'bg-acbg' : 'hover:bg-elev'"
    class="grid w-full items-center border-b border-bd2 text-left text-gc-12 focus-visible:outline focus-visible:outline-ac"
    :style="{ gridTemplateColumns: graphGridTemplate(widths), height: `${COMMIT_ROW_HEIGHT_PX}px` }" @click="emit('select', commit.sha)">
    <span data-ref-column :title="labels" class="flex min-w-0 items-center gap-gc-4 overflow-hidden whitespace-nowrap px-gc-8">
      <span v-if="worktreePaths.length > 0" :title="worktreePaths.join(', ')" data-worktree-marker class="shrink-0 text-teal"><GcIcon name="worktree" size="tiny" /></span>
      <span v-for="branch in refs.slice(0, GRAPH_REF_PREVIEW_LIMIT)" :key="branch.fullName" class="min-w-0 overflow-hidden"><GcRefChip :label="refLabel(branch)" :tone="refTone(branch)" /></span>
      <span v-if="refs.length > GRAPH_REF_PREVIEW_LIMIT" class="shrink-0 text-gc-10 text-tx2">{{ GRAPH_WORKSPACE_COPY.additionalRefs(refs.length - GRAPH_REF_PREVIEW_LIMIT) }}</span>
    </span>
    <span aria-hidden="true" />
    <span :title="commit.summary" :class="selected ? 'font-semibold' : ''" class="min-w-0 truncate px-gc-8 text-tx">{{ commit.summary }}</span>
    <span :title="author" class="min-w-0 truncate px-gc-8 text-gc-11 text-tx2">{{ author }}</span>
    <span class="min-w-0 truncate px-gc-8 text-gc-11 text-tx3">{{ when }}</span>
    <span :title="commit.sha" :class="selected ? 'text-ac2' : 'text-tx3'" class="min-w-0 truncate px-gc-8 font-mono text-gc-10_5">{{ shortSha }}</span>
  </button>
</template>
