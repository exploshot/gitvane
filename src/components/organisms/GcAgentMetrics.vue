<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import { AGENT_RUN_COPY, AGENT_WORKBENCH_COPY, AGENT_WORKSPACE_COPY, AGENT_STATS_PERCENT } from '@/constants/agentRuns'
import type { AgentRunDetail, AgentRunId, RepositoryAgentRunStatsOutcome } from '@/types/generated/bindings'

defineProps<{
  phase: string
  runStats: RepositoryAgentRunStatsOutcome | null
  runCount: number
  runningCount: number
  queuedCount: number
  attentionCount: number
  metricIsolation: { label: string; count: number }[]
  metricThroughput: [string, number][]
  detail: AgentRunDetail | null
  selectedRunId: AgentRunId | null
  selectedRunUnavailable: boolean
  historyPhase: string
  completedSteps: number
  artifactBytes: number
  agentCost: (costMicrosUsd: number | null) => string
}>()
</script>

<template>
        <div
          
          class="agents-page"
          data-ui="agent-workspace.metrics"
        >
          <div class="agents-panel-head">
            <div>
              <GcSectionHeader variant="panel" as="h3" :title="AGENT_WORKBENCH_COPY.metricsTitle" />
              <p>
                {{ AGENT_WORKSPACE_COPY.title }}
              </p>
            </div>
          </div>
          <div v-if="phase !== 'ready'" />
          <div
            v-else-if="runStats?.state !== 'repositoryUnavailable'"
            class="agents-stats"
            data-ui="agent-workspace.metrics.stats"
          >
            <GcSurface variant="island">
              <small>
                {{ AGENT_WORKBENCH_COPY.runLedger }}
              </small>
              <strong>
                {{ runCount }}
              </strong>
            </GcSurface>
            <GcSurface variant="island">
              <small>
                {{ AGENT_RUN_COPY.groups.running }}
              </small>
              <strong>
                {{ runningCount }}
              </strong>
            </GcSurface>
            <GcSurface variant="island">
              <small>
                {{ AGENT_WORKBENCH_COPY.attention }}
              </small>
              <strong>
                {{ attentionCount }}
              </strong>
            </GcSurface>
            <GcSurface variant="island">
              <small>
                {{ AGENT_RUN_COPY.groups.queued }}
              </small>
              <strong>
                {{ queuedCount }}
              </strong>
            </GcSurface>
          </div>
          <div
            v-if="phase === 'ready'"
            class="agents-metrics-columns"
          >
            <GcSurface variant="island"
              v-if="runStats?.state === 'ready'"
              class="agents-metric-card"
              data-ui="agent-workspace.metrics.types"
            >
              <GcSectionHeader variant="panel" as="h4" :title="AGENT_WORKBENCH_COPY.typeStatistics" class="mb-gc-12" />
              <div
                v-for="entry in runStats.value.byAgentType"
                :key="entry.kind"
                class="agents-meter-row"
              >
                <strong>{{ AGENT_WORKBENCH_COPY.runKinds[entry.kind] }}</strong>
                <span>{{ entry.runCount }} {{ AGENT_WORKBENCH_COPY.runsLabel }}</span>
                <span>{{ AGENT_WORKBENCH_COPY.successRate }}:
                  {{ entry.measuredDurationCount === 0 ? AGENT_WORKBENCH_COPY.unknown : `${Math.round(entry.completedCount / entry.measuredDurationCount * AGENT_STATS_PERCENT)}%` }}
                </span>
                <span>{{ AGENT_WORKBENCH_COPY.averageDuration }}:
                  {{ entry.measuredDurationCount === 0 ? AGENT_WORKBENCH_COPY.unknown : `${Math.round(entry.totalDurationMs / entry.measuredDurationCount)} ${AGENT_WORKSPACE_COPY.milliseconds}` }}
                </span>
                <span>{{ AGENT_WORKBENCH_COPY.inputTokens }}: {{ entry.inputTokens ?? '' }}</span>
                <span>{{ AGENT_WORKBENCH_COPY.outputTokens }}: {{ entry.outputTokens ?? '' }}</span>
                <span>{{ AGENT_WORKBENCH_COPY.cachedInputTokens }}: {{ entry.cachedInputTokens ?? '' }}</span>
                <span>{{ AGENT_WORKBENCH_COPY.cacheCreationInputTokens }}: {{ entry.cacheCreationInputTokens ?? '' }}</span>
                <span>{{ entry.measuredUsageCount }} / {{ entry.runCount }} {{ AGENT_WORKBENCH_COPY.reportedUsageRuns }}</span>
                <span>{{ AGENT_WORKBENCH_COPY.reportedCost }}:
                  {{ agentCost(entry.costMicrosUsd) }}
                  <template v-if="entry.measuredCostCount > 0">({{ entry.measuredCostCount }} / {{ entry.runCount }} {{ AGENT_WORKBENCH_COPY.reportedAmountRuns }})</template>
                </span>
              </div>
              <GcEmptyState v-if="runStats.value.byAgentType.length === 0" icon="agents" :line="AGENT_WORKBENCH_COPY.statsEmpty" />
            </GcSurface>
            <GcSurface variant="island"
              v-else-if="runStats?.state === 'repositoryUnavailable'"
              class="agents-metric-card"
              data-ui="agent-workspace.metrics.types-unavailable"
            ><GcSectionHeader variant="panel" as="h4" :title="AGENT_WORKBENCH_COPY.typeStatistics" class="mb-gc-12" /><GcEmptyState icon="agents" :line="AGENT_WORKBENCH_COPY.statsEmpty" /></GcSurface>
            <GcSurface variant="island" v-if="runStats?.state !== 'repositoryUnavailable'" class="agents-metric-card">
              <GcSectionHeader variant="panel" as="h4" :title="AGENT_WORKBENCH_COPY.whereWorkRan" class="mb-gc-12" />
              <div
                v-for="entry in metricIsolation"
                :key="entry.label"
                class="agents-meter-row"
              >
                <span>
                  {{ entry.label }}
                </span>
                <strong>
                  {{ entry.count }}
                </strong>
                <div class="agents-meter">
                  <span :style="{ width: `${runCount === 0 ? 0 : entry.count / runCount * 100}%` }" />
                </div>
              </div>
              <GcEmptyState v-if="metricIsolation.length === 0" icon="agents" :line="AGENT_WORKBENCH_COPY.noRuns" />
            </GcSurface>
            <GcSurface variant="island" v-if="runStats?.state !== 'repositoryUnavailable'" class="agents-metric-card agents-metric-throughput">
              <GcSectionHeader variant="panel" as="h4" :title="AGENT_WORKBENCH_COPY.throughput" class="mb-gc-12" />
              <p class="agents-muted">
                {{ AGENT_WORKBENCH_COPY.runsStartedPerDay }}
              </p>
              <div
                v-for="entry in metricThroughput"
                :key="entry[0]"
                class="agents-meter-row"
              >
                <span>
                  {{ entry[0] }}
                </span>
                <strong>
                  {{ entry[1] }}
                </strong>
                <div class="agents-meter">
                  <span :style="{ width: `${runCount === 0 ? 0 : entry[1] / runCount * 100}%` }" />
                </div>
              </div>
              <GcEmptyState v-if="metricThroughput.length === 0" icon="agents" :line="AGENT_WORKBENCH_COPY.noRuns" />
            </GcSurface>
          </div>
          <GcSurface variant="island"
            v-if="detail && runStats?.state !== 'repositoryUnavailable'"
            class="agents-metric-card"
            data-ui="agent-workspace.metrics.inspector"
          >
            <GcSectionHeader variant="panel" as="h4" :title="selectedRunId" class="mb-gc-12" />
            <dl
              class="agents-metric-values"
              data-ui="agent-workspace.metrics.values"
            >
              <div>
                <dt>
                  {{ AGENT_WORKSPACE_COPY.lifecycle }}
                </dt>
                <dd>
                  {{ detail.run.state === 'failed' || detail.run.state === 'recoveryBlocked' ? '' : detail.run.state }}
                </dd>
              </div>
              <div>
                <dt>
                  {{ AGENT_WORKSPACE_COPY.stepCount }}
                </dt>
                <dd>
                  {{ detail.steps.length }}
                </dd>
              </div>
              <div>
                <dt>
                  {{ AGENT_WORKSPACE_COPY.completedSteps }}
                </dt>
                <dd>
                  {{ completedSteps }}
                </dd>
              </div>
              <div>
                <dt>
                  {{ AGENT_WORKSPACE_COPY.artifactCount }}
                </dt>
                <dd>
                  {{ detail.artifacts.length }}
                </dd>
              </div>
              <div>
                <dt>
                  {{ AGENT_WORKSPACE_COPY.artifactBytes }}
                </dt>
                <dd>
                  {{ artifactBytes }}
                </dd>
              </div>
              <div>
                <dt>
                  {{ AGENT_WORKSPACE_COPY.recordedSpan }}
                </dt>
                <dd>
                  {{ detail.run.updatedAtMs - detail.run.createdAtMs }} {{ AGENT_WORKSPACE_COPY.milliseconds }}
                </dd>
              </div>
            </dl>
            <p v-if="detail.nextStepSequence !== null || detail.nextArtifactId !== null">
              {{ AGENT_WORKSPACE_COPY.moreRecords }}
            </p>
          </GcSurface>
          <GcSurface variant="island"
            v-else-if="selectedRunId !== null && runStats?.state !== 'repositoryUnavailable'"
            class="agents-metric-card"
            data-ui="agent-workspace.metrics.inspector"
          >
            <GcSectionHeader variant="panel" as="h4" :title="selectedRunId" class="mb-gc-12" />
            <div v-if="selectedRunUnavailable || historyPhase === 'unavailable' || historyPhase === 'error'" />
            <GcEmptyState v-else icon="spinner" :line="AGENT_WORKSPACE_COPY.loading" />
          </GcSurface>
        </div>
</template>

<style scoped>
.agents-page { display: flex; flex-direction: column; gap: var(--gc-size-16); min-height: 0; height: 100%; overflow-y: auto; padding: var(--gc-size-16); }
.agents-panel-head { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-14) var(--gc-size-16); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.agents-panel-head p { color: var(--gc-tx3); }
.agents-stats { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--gc-size-12); }
.agents-stats > * { display: flex; flex-direction: column; gap: var(--gc-size-6); padding: var(--gc-size-14); }
.agents-stats small { color: var(--gc-tx3); font-size: calc(var(--gc-size-11) + var(--gc-ui-font-offset)); }
.agents-stats strong { font-size: calc(var(--gc-size-22) + var(--gc-ui-font-offset)); font-variant-numeric: tabular-nums; }
.agents-metrics-columns { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--gc-size-12); }
.agents-metric-card { padding: var(--gc-size-16); }
.agents-metric-throughput { grid-column: 1 / -1; }
.agents-meter-row { display: grid; grid-template-columns: 1fr auto; gap: var(--gc-size-4); margin: var(--gc-size-8) 0; }
.agents-meter { width: 100%; height: var(--gc-size-4); background: var(--gc-bd); border-radius: var(--gc-size-4); align-self: end; }
.agents-meter-row .agents-meter { grid-column: 1 / -1; }
.agents-meter span { display: block; height: 100%; background: var(--gc-ac); border-radius: inherit; }
.agents-metric-values { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--gc-size-12); }
.agents-metric-values dt { color: var(--gc-tx3); }
.agents-metric-values dd { font-weight: 650; }
@media (max-width: 900px) { .agents-stats, .agents-metrics-columns, .agents-metric-values { grid-template-columns: repeat(2, minmax(0, 1fr)); } }
</style>
