<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { BRANCH_INTEGRATION_COPY } from '@/constants/branchIntegration'
import type { BranchIntegrationSession } from '@/types/generated/bindings'

defineProps<{ sessions: BranchIntegrationSession[] }>()
defineEmits<{ inspect: [index: number] }>()
</script>

<template>
  <div v-if="sessions.length > 0" class="flex flex-wrap gap-gc-8 px-gc-8 py-gc-6">
    <GcButton
      v-for="(session, index) in sessions"
      :key="session.worktreePath"
      unstyled
      type="button"
      class="gc-settings-button"
      data-integration-recovered
      :disabled="session.unavailableReason != null"
      @click="$emit('inspect', index)"
    >
      {{ session.unavailableReason == null
        ? BRANCH_INTEGRATION_COPY.resumeSession(session.request.sourceRef, session.request.targetRef)
        : BRANCH_INTEGRATION_COPY.recoveryWorktreeUnavailable(session.request.sourceRef, session.request.targetRef) }}
    </GcButton>
  </div>
</template>

<style scoped>
button { padding: var(--gc-size-4) var(--gc-size-8); border-radius: var(--gc-size-3); }
button:hover:not(:disabled), button[aria-pressed=true] { background: var(--gc-acbg); color: var(--gc-ac2); }
button:disabled { opacity: .4; cursor: default; }
</style>
