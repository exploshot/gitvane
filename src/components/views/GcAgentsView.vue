<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcAgentRunRow from '@/components/molecules/GcAgentRunRow.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcAgentToolingPanel from '@/components/organisms/GcAgentToolingPanel.vue'
import GcAgentBusPanel from '@/components/organisms/GcAgentBusPanel.vue'
import GcAgentHistoryPanel from '@/components/organisms/GcAgentHistoryPanel.vue'
import { AGENT_RUN_COPY, AGENT_RUN_GROUPS } from '@/constants/agentRuns'
import { AGENT_TOOLING_COPY } from '@/constants/agentTooling'
import { useAgentRunsStore } from '@/stores/agentRuns'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import type { AgentRunId, BusPrincipalId } from '@/types/generated/bindings'
import type { AgentRunAction } from '@/stores/agentRuns'

const repository = useRepositoryStore()
const agentRuns = useAgentRunsStore()
const shell = useShellStore()
defineProps<{ busPrincipalId: BusPrincipalId | null }>()
const selectedRunId = ref<AgentRunId | null>(shell.agentRunTarget)
shell.agentRunTarget = null
let firstRepository = true

watch(() => repository.repoPath, path => {
  if (!firstRepository) selectedRunId.value = null
  firstRepository = false
  void agentRuns.open(path)
}, { immediate: true })
onBeforeUnmount(() => { agentRuns.stop() })

function act(runId: AgentRunId, action: AgentRunAction): void {
  const run = agentRuns.runs[runId]
  if (run !== undefined) void agentRuns.act(run, action)
}
</script>

<template>
  <div class="flex h-full min-h-0 flex-col gap-gc-16 overflow-auto" data-ui="agent-runs.view">
    <h1 class="text-gc-16 font-semibold text-tx1">{{ AGENT_RUN_COPY.title }}</h1>
    <GcAgentBusPanel :principal-id="busPrincipalId ?? null" />
    <GcCard v-if="agentRuns.phase === 'repositoryUnavailable'" data-ui="agent-runs.unavailable">
      <GcEmptyState icon="warning" :line="AGENT_RUN_COPY.unavailable" :detail="AGENT_RUN_COPY.unavailableDetail" />
      <GcButton v-if="repository.repoPath" class="mx-gc-14 mb-gc-12" @click="agentRuns.open(repository.repoPath)">{{ AGENT_RUN_COPY.retry }}</GcButton>
    </GcCard>
    <GcCard v-else-if="agentRuns.phase === 'loading'" data-ui="agent-runs.loading">
      <GcEmptyState icon="spinner" :line="AGENT_RUN_COPY.loading" />
    </GcCard>
    <GcCard v-else-if="agentRuns.phase === 'error'" data-ui="agent-runs.error" class="p-gc-14">
      <p>{{ AGENT_RUN_COPY.failed }}</p>
      <p v-if="agentRuns.error" class="text-gc-11_5 text-tx3">{{ agentRuns.error }}</p>
      <GcButton class="mt-gc-12" @click="agentRuns.open(repository.repoPath)">{{ AGENT_RUN_COPY.retry }}</GcButton>
    </GcCard>
    <template v-else-if="agentRuns.phase === 'ready'">
      <GcCard v-if="Object.keys(agentRuns.runs).length === 0" data-ui="agent-runs.empty">
        <GcEmptyState icon="agents" :line="AGENT_RUN_COPY.empty" />
      </GcCard>
      <template v-else>
        <GcCard v-for="group in AGENT_RUN_GROUPS" :key="group" class="p-gc-14" :data-group="group">
          <h2 class="text-gc-13 font-semibold text-tx2">{{ AGENT_RUN_COPY.groups[group] }} ({{ agentRuns.groupedRuns[group].length }})</h2>
          <ul>
            <template v-for="run in agentRuns.groupedRuns[group]" :key="run.runId">
              <GcAgentRunRow :run="run" :busy="agentRuns.pending[run.runId] === true" @action="act" />
              <li class="pb-gc-8">
                <GcButton size="row" :data-ui="`agent-tooling.select.${run.runId}`" @click="selectedRunId = run.runId">{{ AGENT_TOOLING_COPY.selectRun }}</GcButton>
              </li>
            </template>
          </ul>
        </GcCard>
      </template>
      <GcCard v-if="selectedRunId === null" class="p-gc-14" data-ui="agent-tooling.prompt">{{ AGENT_TOOLING_COPY.noRun }}</GcCard>
      <GcAgentToolingPanel v-else-if="repository.repoPath !== null && agentRuns.runs[selectedRunId] !== undefined"
        :key="selectedRunId" :repository-path="repository.repoPath" :run-id="selectedRunId" />
      <GcCard class="p-gc-14" data-ui="agent-runs.worktrees">
        <h2 class="text-gc-13 font-semibold text-tx2">{{ AGENT_RUN_COPY.worktrees }}</h2>
        <ul>
          <li v-for="row in agentRuns.owners" :key="row.worktree.path" class="py-gc-6 text-gc-12 text-tx2">
            <span>{{ row.worktree.path }}</span>
            <span v-if="row.availability === 'unavailable' || row.worktree.unavailableReason" class="ml-gc-8 text-tx3">{{ AGENT_RUN_COPY.worktreeUnavailable }}</span>
            <GcButton v-else-if="row.owner && agentRuns.runs[row.owner.runId]" size="row"
              :data-ui="`agent-runs.owner.${row.owner.runId}`" @click="selectedRunId = row.owner.runId">{{ row.owner.runId }}</GcButton>
            <span v-else class="ml-gc-8 text-tx3">{{ AGENT_RUN_COPY.noOwner }}</span>
          </li>
        </ul>
      </GcCard>
    </template>
    <GcAgentHistoryPanel v-if="selectedRunId !== null" :key="selectedRunId"
      :run-id="selectedRunId" :revision="agentRuns.runs[selectedRunId]?.revision ?? 0" />
  </div>
</template>
