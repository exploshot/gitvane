<script setup lang="ts">
import GcSectionHeader from '@/components/molecules/GcSectionHeader.vue'
import { computed } from 'vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcSurface from '@/components/atoms/GcSurface.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcAgentInspector from '@/components/organisms/GcAgentInspector.vue'
import GcAgentWorkerConsole from '@/components/organisms/GcAgentWorkerConsole.vue'
import { deriveAgentMap } from '@/composables/useAgentMap'
import type { AgentMapFlowExecution } from '@/composables/useAgentMap'
import { AGENT_MAP_COPY, AGENT_MAP_LAYOUT, AGENT_WORKBENCH_COPY } from '@/constants/agentRuns'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'
import type { AgentRecordedLogPhase } from '@/constants/agentRuns'
import type { AgentRunsPhase } from '@/stores/agentRuns'
import type { AgentRun, AgentRunDetail, AgentRunId, AgentWorktreeOwnership } from '@/types/generated/bindings'
import type { NodeCanvasGraph } from '@/types/nodeCanvas'

const props = defineProps<{
  phase: AgentRunsPhase
  flowUnavailable?: boolean
  runs: readonly AgentRun[]
  owners: readonly AgentWorktreeOwnership[]
  flows: readonly AgentMapFlowExecution[]
  selectedRunId: AgentRunId | null
  selectedRun: AgentRun | null
  selectedRunUnavailable: boolean
  historyPhase: 'loading' | 'ready' | 'unavailable' | 'error'
  detail: AgentRunDetail | null
  recordedLog: { phase: AgentRecordedLogPhase; text: string }
  partialHistory: boolean
  loadingMore: boolean
}>()
const emit = defineEmits<{
  selectRun: [runId: AgentRunId | null]
  openWorkbench: []
  newTask: []
  startFlow: []
  openFlowExecution: [id: string]
  loadMore: []
}>()
defineSlots<{
  canvas?: (props: { graph: NodeCanvasGraph; selectedId: string | null; select: (id: string) => void }) => unknown
}>()

const graph = computed(() => deriveAgentMap(props.runs, props.flows, props.owners))
const selectedId = computed(() => props.selectedRunId === null ? null : `${AGENT_MAP_LAYOUT.runPrefix}${props.selectedRunId}`)
const groupedNodes = computed(() => {
  const runs = graph.value.nodes.filter(node => node.id.startsWith(AGENT_MAP_LAYOUT.runPrefix))
  return [
    { id: 'running', label: AGENT_MAP_COPY.running, nodes: runs.filter(node => node.state === 'running') },
    { id: 'review', label: AGENT_MAP_COPY.awaitingReview,
      nodes: runs.filter(node => node.state === 'waiting' || node.state === 'attention' || node.state === 'failed' || node.state === 'done') },
    { id: 'queued', label: AGENT_MAP_COPY.queued,
      nodes: runs.filter(node => node.state === 'queued' || node.state === 'idle') },
  ]
})
const flowNodes = computed(() => graph.value.nodes.filter(node => node.id.startsWith(AGENT_MAP_LAYOUT.flowPrefix)))

function selectNode(id: string): void {
  if (id === AGENT_MAP_LAYOUT.rootId) {
    emit('selectRun', null)
    return
  }
  const flow = props.flows.find(entry => id === `${AGENT_MAP_LAYOUT.flowPrefix}${entry.id}`)
  if (flow !== undefined) {
    emit('openFlowExecution', flow.id)
    return
  }
  const run = props.runs.find(entry => id === `${AGENT_MAP_LAYOUT.runPrefix}${entry.runId}`)
  if (run !== undefined) emit('selectRun', run.runId)
}
</script>

<template>
  <GcSurface variant="island" class="agents-map" data-ui="agent-workspace.map">
    <div class="agents-panel-head">
      <div>
        <GcSectionHeader variant="panel" as="h3" :title="AGENT_WORKBENCH_COPY.mapTitle" />
      </div>
    </div>
    <div v-if="phase === 'repositoryUnavailable' || phase === 'authorization' || phase === 'error' || flowUnavailable" />
    <div v-else-if="phase === 'ready'" class="agents-map-main">
      <div class="agents-map-surface" data-ui="agent-workspace.map.nodes">
        <slot name="canvas" :graph="graph" :selected-id="selectedId" :select="selectNode">
          <div class="agents-map-list">
            <ul :aria-label="AGENT_WORKBENCH_COPY.mapTitle">
              <li>
                <GcButton unstyled type="button" class="agents-map-node root" :aria-pressed="selectedRunId === null"
                  :data-node-id="AGENT_MAP_LAYOUT.rootId" @click="selectNode(AGENT_MAP_LAYOUT.rootId)">
                  <strong>{{ graph.nodes[0]?.label }}</strong>
                  <span>{{ graph.nodes[0]?.subtitle }}</span>
                </GcButton>
              </li>
              <li v-if="flowNodes.length > 0">
                <GcSectionHeader variant="eyebrow" as="h4" :title="AGENT_MAP_COPY.flowExecution" class="mb-gc-8" />
                <ul>
                  <li v-for="node in flowNodes" :key="node.id">
                    <GcButton unstyled type="button" class="agents-map-node flow" :data-node-id="node.id"
                      :data-flow-execution="node.id.slice(AGENT_MAP_LAYOUT.flowPrefix.length)"
                      :data-state="node.state" @click="selectNode(node.id)">
                      <strong>{{ node.label }}</strong>
                      <span>{{ node.subtitle }}</span>
                    </GcButton>
                  </li>
                </ul>
              </li>
              <template v-for="group in groupedNodes" :key="group.id">
                <li v-if="group.nodes.length > 0">
                  <GcSectionHeader variant="eyebrow" as="h4" :title="group.label" class="mb-gc-8" />
                  <ul>
                    <li v-for="node in group.nodes" :key="node.id">
                      <GcButton unstyled type="button" class="agents-map-node run" :data-node-id="node.id"
                        :data-state="node.state" :aria-pressed="selectedId === node.id" @click="selectNode(node.id)">
                        <strong>{{ node.label }}</strong>
                        <span>{{ node.subtitle }}</span>
                      </GcButton>
                    </li>
                  </ul>
                </li>
              </template>
              <li v-if="owners.length > 0" class="agents-map-worktrees"
                :class="{ 'agents-map-worktrees-direct': runs.length === 0 && flowNodes.length === 0 }">
                <GcSectionHeader variant="eyebrow" as="h4" :title="AGENT_MAP_COPY.worktree" class="mb-gc-8" />
                <ul>
                  <li v-for="owner in owners" :key="owner.worktree.path">
                    <div class="agents-map-node worktree">
                      <strong>{{ owner.worktree.branchName === null ? '' : visibleRepositoryText(owner.worktree.branchName) }}</strong>
                      <span>{{ owner.owner?.runId.slice(0, AGENT_MAP_LAYOUT.shortId) ?? '' }}</span>
                    </div>
                  </li>
                </ul>
              </li>
              <li v-if="flows.some(flow => flow.targetBranch !== undefined)">
                <GcSectionHeader variant="eyebrow" as="h4" :title="AGENT_MAP_COPY.target" class="mb-gc-8" />
                <ul>
                  <li v-for="flow in flows.filter(entry => entry.targetBranch !== undefined)" :key="flow.id">
                    <div class="agents-map-node target">
                      <strong>{{ flow.targetBranch }}</strong>
                    </div>
                  </li>
                </ul>
              </li>
            </ul>
          </div>
        </slot>
        <GcEmptyState v-if="runs.length === 0 && owners.length === 0 && flows.length === 0" data-ui="agent-workspace.map.empty" layout="stage" icon="agents" :line="AGENT_MAP_COPY.emptyTitle" :detail="AGENT_MAP_COPY.emptyDetail">
          <GcButton variant="primary" @click="emit('newTask')">{{ AGENT_WORKBENCH_COPY.newTask }}</GcButton>
          <GcButton @click="emit('startFlow')">{{ AGENT_MAP_COPY.startFlow }}</GcButton>
        </GcEmptyState>
      </div>
      <GcAgentInspector :run="selectedRun" :detail="detail" :history-phase="historyPhase"
        :run-unavailable="selectedRunUnavailable" :owners="owners" @open-workbench="emit('openWorkbench')" />
    </div>
    <GcAgentWorkerConsole v-if="phase === 'ready' && selectedRunId !== null" :key="selectedRunId" context="map"
      :run-id="selectedRunId" :history-phase="historyPhase" :log="recordedLog"
      :partial-artifacts="detail !== null && detail.nextArtifactId !== null"
      :loading-more="loadingMore" :run-unavailable="selectedRunUnavailable" @load-more="emit('loadMore')" />
  </GcSurface>
</template>

<style scoped>
.agents-map { display: flex; flex-direction: column; height: 100%; min-height: 0; overflow: hidden; }
.agents-panel-head { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-14) var(--gc-size-16); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.agents-map-main { display: flex; flex: 1; min-height: 0; }
.agents-map-surface { position: relative; flex: 1; min-width: 0; overflow: auto; background-image: radial-gradient(var(--gc-bd) var(--gc-size-1), transparent var(--gc-size-1)); background-size: var(--gc-size-16) var(--gc-size-16); }
.agents-map-list { padding: var(--gc-size-24); }
.agents-map-list > ul { display: grid; grid-template-columns: repeat(6, minmax(var(--gc-size-168), 1fr)); gap: var(--gc-size-24); align-items: flex-start; min-width: max-content; }
.agents-map-list li { list-style: none; }
.agents-map-list ul ul { display: grid; gap: var(--gc-size-8); }
.agents-map-node { position: relative; display: grid; gap: var(--gc-size-4); width: 100%; padding: var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); text-align: left; pointer-events: auto; }
.agents-map-node strong, .agents-map-node span { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.agents-map-node span { color: var(--gc-tx3); }
.agents-map-node[aria-pressed="true"] { border-color: var(--gc-ac); box-shadow: 0 0 0 var(--gc-size-2) var(--gc-ac); }
.agents-map-node[data-state="running"], .agents-map-node[data-state="waiting"] { border-left: var(--gc-size-4) solid var(--gc-amber); }
.agents-map-node.flow { border-color: var(--gc-ac); }
.agents-map-node[data-state="done"] { border-left: var(--gc-size-4) solid var(--gc-green); }
.agents-map-node[data-state="failed"], .agents-map-node[data-state="attention"] { border-left: var(--gc-size-4) solid var(--gc-red); }
.agents-map-worktrees { position: relative; border-left: var(--gc-size-2) solid var(--gc-ac); padding-left: var(--gc-size-12); }
.agents-map-worktrees-direct::before { content: ""; position: absolute; right: 100%; top: var(--gc-size-36); width: var(--gc-size-24); border-top: var(--gc-size-2) solid var(--gc-ac); }
.agents-map-worktrees .agents-map-node::before { content: ""; position: absolute; right: 100%; top: 50%; width: var(--gc-size-12); border-top: var(--gc-size-2) solid var(--gc-ac); }
</style>
