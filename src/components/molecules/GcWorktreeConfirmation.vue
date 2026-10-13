<script setup lang="ts">
import { computed } from 'vue'

import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import type { WorktreeConfirmation } from '@/composables/useWorktrees'
import { AGENT_LEASE_COPY } from '@/constants/agentWorktreeLease'
import { WORKTREE_COPY } from '@/constants/worktrees'

const props = defineProps<{ confirmation: WorktreeConfirmation, busy: boolean }>()
const emit = defineEmits<{ cancel: [], confirm: [] }>()

const title = computed(() => {
  if (props.confirmation.kind === 'remove') return WORKTREE_COPY.confirmRemove
  if (props.confirmation.kind === 'removeRegistration') return WORKTREE_COPY.confirmRemoveRegistration
  if (props.confirmation.kind === 'breakLease') return AGENT_LEASE_COPY.confirmBreakLease
  return WORKTREE_COPY.confirmPrune
})
</script>

<template>
  <GcModal
    open
    role="alertdialog"
    :title="title"
    @close="emit('cancel')"
  >
    <div class="flex flex-col gap-gc-8">
      <template v-if="confirmation.kind === 'prune'">
        <p class="break-all font-mono">{{ confirmation.repoPath }}</p>
        <p>{{ WORKTREE_COPY.pruneScope }}</p>
      </template>
      <template v-if="confirmation.kind === 'breakLease'">
        <p data-ui="worktree-confirmation.break-lease-body">{{ AGENT_LEASE_COPY.confirmBreakLeaseBody }}</p>
        <p>{{ AGENT_LEASE_COPY.owner(confirmation.owner) }}</p>
        <p>{{ AGENT_LEASE_COPY.task(confirmation.taskId) }}</p>
      </template>
      <ul>
        <li v-for="target in confirmation.paths" :key="target" class="break-all font-mono">{{ target }}</li>
      </ul>
    </div>
    <template #actions>
      <GcButton @click="emit('cancel')">{{ WORKTREE_COPY.cancel }}</GcButton>
      <GcButton variant="primary" :disabled="busy" @click="emit('confirm')">{{ WORKTREE_COPY.confirm }}</GcButton>
    </template>
  </GcModal>
</template>
