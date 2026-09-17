<script setup lang="ts">
import GcStatusPill from '@/components/atoms/GcStatusPill.vue'
import { STACK_NODE_VERDICT_LABELS, STACK_NODE_VERDICT_TONES } from '@/constants/stacks'
import type { StackNodePreviewVerdict } from '@/types/generated/bindings'

defineProps<{
  branchName: string
  verdict: StackNodePreviewVerdict
  paused?: boolean
  trailingOid?: string
}>()
</script>

<template>
  <li
    :data-stack-node="branchName"
    :data-stack-paused="String(paused === true)"
    class="flex items-center gap-gc-8 rounded-gc-6 px-gc-8 py-gc-6"
    :class="paused === true ? 'border border-amber bg-running' : 'border border-transparent'"
  >
    <span class="min-w-0 flex-1 truncate font-mono text-gc-12_5 text-tx">{{ branchName }}</span>
    <span v-if="trailingOid !== undefined" :data-stack-after="branchName" class="shrink-0 font-mono text-gc-12 text-tx3">{{ trailingOid }}</span>
    <GcStatusPill :tone="STACK_NODE_VERDICT_TONES[verdict]" :label="STACK_NODE_VERDICT_LABELS[verdict]" />
  </li>
</template>
