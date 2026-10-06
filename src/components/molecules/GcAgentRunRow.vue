<script setup lang="ts">
import GcButton from '@/components/atoms/GcButton.vue'
import { AGENT_RUN_COPY, agentRunUnavailableReason } from '@/constants/agentRuns'
import type { AgentRun, AgentRunId } from '@/types/generated/bindings'

defineProps<{ run: AgentRun; busy: boolean }>()
const emit = defineEmits<{ action: [runId: AgentRunId, action: 'pause' | 'resume' | 'checkInbox' | 'cancel'] }>()
const isIdle = (run: AgentRun): boolean => String(run.state) === 'idle'
</script>

<template>
  <li class="flex items-center justify-between gap-gc-12 border-b border-bd py-gc-12" :data-run-id="run.runId">
    <div class="min-w-0">
      <p class="truncate text-gc-13 text-tx1">{{ run.runId }}</p>
      <p v-if="run.worktreePath" class="truncate text-gc-11_5 text-tx3">{{ run.worktreePath }}</p>
      <p v-if="agentRunUnavailableReason(run.failure)" class="text-gc-11_5 text-tx3" data-ui="agent-runs.unavailable-reason">{{ agentRunUnavailableReason(run.failure) }}</p>
      <p v-if="run.state === 'waitingForAccount' && run.waitingResetAtMs !== null" class="text-gc-11_5 text-tx3" data-ui="agent-runs.waiting-reset">
        {{ AGENT_RUN_COPY.waitingForAccount }} · {{ AGENT_RUN_COPY.resetAt }}: {{ new Date(run.waitingResetAtMs).toLocaleString() }}
      </p>
    </div>
    <div class="flex shrink-0 gap-gc-6">
      <GcButton v-if="run.state === 'running'" size="row" :disabled="busy" @click="emit('action', run.runId, 'pause')">{{ AGENT_RUN_COPY.pause }}</GcButton>
      <GcButton v-if="run.state === 'paused'" size="row" :disabled="busy" @click="emit('action', run.runId, 'resume')">{{ AGENT_RUN_COPY.resume }}</GcButton>
      <GcButton v-if="isIdle(run)" size="row" :disabled="busy" @click="emit('action', run.runId, 'checkInbox')">{{ AGENT_RUN_COPY.checkInbox }}</GcButton>
      <GcButton v-if="['queued', 'waitingForAccount', 'preparing', 'running', 'idle', 'pausing', 'paused'].includes(run.state)" size="row" :disabled="busy" @click="emit('action', run.runId, 'cancel')">{{ AGENT_RUN_COPY.cancel }}</GcButton>
    </div>
  </li>
</template>
