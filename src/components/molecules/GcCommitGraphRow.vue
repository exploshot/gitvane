<script setup lang="ts">
import { computed } from 'vue'

import GcRefChip from '@/components/atoms/GcRefChip.vue'
import GcUserAvatar from '@/components/atoms/GcUserAvatar.vue'
import { refLabel, refTone } from '@/composables/useRefTone'
import { relativeShort } from '@/composables/useRelativeTime'
import { signatureInitials, signatureLabel } from '@/composables/useSignature'
import { COMMIT_GRAPH_SHORT_SHA_LENGTH } from '@/constants/graph'
import { GRAPH_COLUMNS } from '@/constants/repositoryView'
import type { BranchRef, CommitNode } from '@/types/generated/bindings'

const props = defineProps<{
  commit: CommitNode
  refs: readonly BranchRef[]
  selected: boolean
  now: number
}>()

const emit = defineEmits<{ select: [sha: string] }>()

const author = computed(() => signatureLabel(props.commit.author))
const initials = computed(() => signatureInitials(props.commit.author))
const when = computed(() => relativeShort(props.commit.author.timestamp, props.now))
const shortSha = computed(() => props.commit.sha.slice(0, COMMIT_GRAPH_SHORT_SHA_LENGTH))
</script>

<template>
  <button
    type="button"
    data-commit-row
    :data-selected="selected"
    :class="selected ? 'bg-acbg' : ''"
    class="flex h-gc-44 w-full shrink-0 items-center gap-gc-8 border-b border-bd2 pl-gc-4 pr-gc-14 text-left text-gc-13"
    @click="emit('select', commit.sha)"
  >
    <span :class="GRAPH_COLUMNS.commit" class="flex items-center gap-gc-8">
      <GcRefChip v-for="branch in refs" :key="branch.fullName" :label="refLabel(branch)" :tone="refTone(branch)" />
      <span :class="selected ? 'font-semibold' : ''" class="min-w-0 truncate text-tx">{{ commit.summary }}</span>
    </span>
    <span :class="GRAPH_COLUMNS.author" class="flex items-center gap-gc-7">
      <GcUserAvatar :initials="initials" :label="author" size="row" />
      <span :class="selected ? 'text-tx' : 'text-tx2'" class="min-w-0 truncate">{{ author }}</span>
    </span>
    <span :class="GRAPH_COLUMNS.when" class="text-tx3">{{ when }}</span>
    <span :class="[GRAPH_COLUMNS.sha, selected ? 'text-ac2' : 'text-tx3']" class="font-mono">{{ shortSha }}</span>
  </button>
</template>
