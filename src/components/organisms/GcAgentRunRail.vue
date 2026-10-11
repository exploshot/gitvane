<script setup lang="ts">
import GcSearchInput from '@/components/atoms/GcSearchInput.vue'
import GcToolbar from '@/components/molecules/GcToolbar.vue'
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { AGENT_RAIL_GROUPS, AGENT_RUN_COPY, AGENT_WORKBENCH_COPY, AGENT_WORKSPACE_COPY } from '@/constants/agentRuns'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'
import type { AgentRun, AgentRunId } from '@/types/generated/bindings'
import type { useAgentRunsStore } from '@/stores/agentRuns'

defineProps<{
  agentRuns: ReturnType<typeof useAgentRunsStore>
  runList: AgentRun[]
  matchingRuns: AgentRun[]
  selectedRunId: AgentRunId | null
  runQuery: string
  ownershipOpen: boolean
  runTitle: (run: AgentRun) => string
  runGroup: (run: AgentRun) => string
}>()
defineEmits<{
  'update:runQuery': [value: string]
  'update:ownershipOpen': [value: boolean]
  retry: []
  'select-run': [runId: AgentRunId]
  'new-task': []
}>()
</script>

<template>
          <GcIsland
            as="aside"
            class="agents-rail"
            :aria-label="AGENT_WORKBENCH_COPY.workspaceAgents"
          >
            <div class="agents-rail-header">
              <GcSectionHeader variant="panel" as="h3" :title="AGENT_WORKBENCH_COPY.workspaceAgents" :count="runList.length" class="mb-gc-8" />
              <GcToolbar :label="AGENT_WORKBENCH_COPY.searchRuns" density="compact" bordered><template #start><GcSearchInput
                :model-value="runQuery" @update:model-value="$emit('update:runQuery', $event)"
                :label="AGENT_WORKBENCH_COPY.searchRuns"
                :placeholder="AGENT_WORKBENCH_COPY.searchRuns"
                data-ui="agent-workspace.search" /></template></GcToolbar>
            </div>
            <div class="agents-rail-list" :class="{ 'agents-rail-list--empty': agentRuns.phase === 'ready' && runList.length === 0 }">
              <div v-if="agentRuns.phase === 'repositoryUnavailable'" data-ui="agent-runs.unavailable" />
              <div v-else-if="agentRuns.phase === 'authorization'" data-ui="agent-runs.authorization" />
              <div
                v-else-if="agentRuns.phase === 'loading'"
                data-ui="agent-runs.loading"
              />
              <div
                v-else-if="agentRuns.phase === 'error'"
                class="agents-rail-state"
                data-ui="agent-runs.error"
              >
                <GcButton
                  size="row"
                  @click="$emit('retry')"
                >
                  {{ AGENT_RUN_COPY.retry }}
                </GcButton>
              </div>
              <GcEmptyState
                v-else-if="agentRuns.phase === 'ready' && runList.length === 0"
                data-ui="agent-runs.empty"
                icon="agents"
                :line="AGENT_RUN_COPY.empty"
                layout="stage"
              >
                <GcButton variant="primary" size="row" data-ui="agent-runs.new-task" @click="$emit('new-task')">{{ AGENT_WORKBENCH_COPY.newTask }}</GcButton>
              </GcEmptyState>
              <GcEmptyState
                v-else-if="matchingRuns.length === 0"
                icon="search"
                :line="AGENT_WORKBENCH_COPY.noMatches"
              />
              <template
                v-for="group in AGENT_RAIL_GROUPS"
                :key="group"
              >
                <section
                  v-if="matchingRuns.some(run => agentRuns.groupedRuns[group].some(row => row.runId === run.runId))"
                  class="agents-run-group"
                  :data-group="group"
                >
                  <GcSectionHeader variant="eyebrow" as="h4" class="px-gc-4 pt-gc-12 pb-gc-6"
                    :title="group === 'failed' || group === 'blocked' ? '' : AGENT_RUN_COPY.groups[group]"
                    :count="matchingRuns.filter(run => agentRuns.groupedRuns[group].some(row => row.runId === run.runId)).length" />
                  <GcButton unstyled
                    v-for="run in matchingRuns.filter(row => agentRuns.groupedRuns[group].some(item => item.runId === row.runId))"
                    :key="run.runId"
                    type="button"
                    class="agents-run-card"
                    :class="{ selected: selectedRunId === run.runId }"
                    :aria-pressed="selectedRunId === run.runId"
                    :data-ui="`agent-workspace.run.${run.runId}`"
                    @click="$emit('select-run', run.runId)"
                  >
                    <span class="agents-run-top">
                      <span class="agents-avatar">
                        {{ run.kind.slice(0, 2).toUpperCase() }}
                      </span>
                      <strong>
                        {{ runTitle(run) }}
                      </strong>
                    </span>
                    <span class="agents-run-meta">
                      {{ run.runId }} · {{ runGroup(run) }}
                    </span>
                    <span class="agents-run-bottom">
                      <span
                        class="agents-state"
                        :data-state="run.state"
                      >
                        {{ run.state === 'failed' || run.state === 'recoveryBlocked' ? '' : run.state }}
                      </span>
                      <span>
                        {{ run.worktreePath === null ? AGENT_WORKSPACE_COPY.noWorktree : visibleRepositoryText(run.worktreePath) }}
                      </span>
                    </span>
                  </GcButton>
                </section>
              </template>
            </div>
            <div v-if="agentRuns.phase === 'ready'" class="agents-rail-footer">
              <GcButton size="control" variant="ghost"
                type="button"
                class="w-full justify-between"
                :aria-expanded="ownershipOpen"
                data-ui="agent-workspace.ownership.toggle"
                @click="$emit('update:ownershipOpen', !ownershipOpen)"
              >
                {{ AGENT_WORKBENCH_COPY.ownership }}
                <span>
                  {{ agentRuns.owners.length }} {{ ownershipOpen ? '⌄' : '›' }}
                </span>
              </GcButton>
              <GcIsland
                v-show="ownershipOpen"
                class="agents-ownership"
                data-ui="agent-runs.worktrees"
              >
                <GcEmptyState v-if="agentRuns.owners.length === 0" icon="folder" :line="AGENT_WORKBENCH_COPY.ownershipEmpty" />
                <ul v-else>
                  <li
                    v-for="row in agentRuns.owners"
                    :key="row.worktree.path"
                  >
                    <span>
                      {{ visibleRepositoryText(row.worktree.path) }}
                    </span>
                    <span
                      v-if="row.availability === 'unavailable' || row.worktree.unavailableReason"
                      class="agents-muted"
                    />
                    <GcButton
                      v-else-if="row.owner && agentRuns.runs[row.owner.runId]"
                      size="row"
                      :data-ui="`agent-runs.owner.${row.owner.runId}`"
                      @click="$emit('select-run', row.owner.runId)"
                    >
                      {{ row.owner.runId }}
                    </GcButton>
                    <span
                      v-else
                      class="agents-muted"
                    >
                      {{ AGENT_RUN_COPY.noOwner }}
                    </span>
                  </li>
                </ul>
              </GcIsland>
            </div>
          </GcIsland>
</template>
