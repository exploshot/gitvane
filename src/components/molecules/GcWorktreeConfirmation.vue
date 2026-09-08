<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import type { WorktreeConfirmation } from '@/composables/useWorktrees'
import { WORKTREE_COPY } from '@/constants/worktrees'

defineProps<{ confirmation: WorktreeConfirmation, busy: boolean }>()
const emit = defineEmits<{ cancel: [], confirm: [] }>()
</script>

<template>
  <GcModal
    open
    role="alertdialog"
    :title="confirmation.kind === 'remove' ? WORKTREE_COPY.confirmRemove : WORKTREE_COPY.confirmPrune"
    @close="emit('cancel')"
  >
    <div class="flex flex-col gap-gc-8">
      <template v-if="confirmation.kind === 'prune'">
        <p class="break-all font-mono">{{ confirmation.repoPath }}</p>
        <p>{{ WORKTREE_COPY.pruneScope }}</p>
      </template>
      <ul>
        <li v-for="target in confirmation.paths" :key="target" class="break-all font-mono">{{ target }}</li>
      </ul>
      <div class="flex gap-gc-8">
        <GcButton @click="emit('cancel')">{{ WORKTREE_COPY.cancel }}</GcButton>
        <GcButton :disabled="busy" @click="emit('confirm')">{{ WORKTREE_COPY.confirm }}</GcButton>
      </div>
    </div>
  </GcModal>
</template>
