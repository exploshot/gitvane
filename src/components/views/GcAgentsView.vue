<script setup lang="ts">
import GcTextarea from '@/components/atoms/GcTextarea.vue'
import GcTextInput from '@/components/atoms/GcTextInput.vue'
import GcButton from '@/components/atoms/GcButton.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcAgentRunRow from '@/components/molecules/GcAgentRunRow.vue'
import GcAgentToolingPanel from '@/components/organisms/GcAgentToolingPanel.vue'
import GcAgentBusPanel from '@/components/organisms/GcAgentBusPanel.vue'
import GcAgentMailboxControl from '@/components/organisms/GcAgentMailboxControl.vue'
import GcAgentHistoryPanel from '@/components/organisms/GcAgentHistoryPanel.vue'
import GcFlowsView from '@/components/organisms/GcFlowsView.vue'
import GcAgentMap from '@/components/organisms/GcAgentMap.vue'
import GcAgentWorkerConsole from '@/components/organisms/GcAgentWorkerConsole.vue'
import GcAgentRunRail from '@/components/organisms/GcAgentRunRail.vue'
import GcAgentMetrics from '@/components/organisms/GcAgentMetrics.vue'
import { AGENT_DETAIL_TABS, AGENT_RUN_COPY, AGENT_WORKBENCH_COPY, AGENT_WORKSPACE_COPY, AGENT_WORKSPACE_SURFACES } from '@/constants/agentRuns'
import { LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH } from '@/constants/localPullRequests'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'
import type { BusPrincipalId } from '@/types/generated/bindings'
import { useAgentWorkspace } from '@/composables/useAgentWorkspace'

defineProps<{ busPrincipalId: BusPrincipalId | null }>()
const {
  repository, agentRuns, agentBus, viewElement, selectedRunId, surface, showFlowRun,
  selectedFlowExecutionId, flowMapUnavailable, mapFlows, detailTab, runQuery, taskModalOpen,
  ownershipOpen, history, historyPanel, runStats, runStatsFailed, selectedRun,
  selectedRunUnavailable, detail, partialHistory, recordedLog, completedSteps, artifactBytes,
  runList, matchingRuns, runningCount, queuedCount, attentionCount, currentStep,
  latestUpdateText, metricIsolation, metricThroughput, instructions, authorTitle,
  authorPending, publishPending, authorMessage, returnAvailable, returnUnavailable,
  agentCost, isolationLabel, retryAgentRuns, selectRun, loadMoreHistory, openSelectedInWorkbench,
  runTitle, runGroup, openSelectedWorktree, viewFlowExecution, openMapFlowExecution,
  returnFromWorkspace, act, startAuthor, publishAuthor,
} = useAgentWorkspace()
</script>

<template>
  <div
    ref="viewElement"
    class="agents-view"
    data-ui="agent-runs.view"
  >
    <h1 class="sr-only">
      {{ AGENT_RUN_COPY.title }}
    </h1>
    <section
      class="agents-workspace"
      data-ui="agent-workspace"
    >
      <header class="agents-header">
        <div class="agents-heading">
          <h2>
            {{ AGENT_RUN_COPY.title }}
          </h2>
          <GcButton
            v-if="repository.repoPath !== null"
            variant="repository"
            size="row"
            class="agents-repository"
            data-ui="agent-workspace.repository"
            :title="repository.repoPath"
            @click="returnFromWorkspace"
          >
            {{ repository.repositoryName }}
          </GcButton>
          <span class="agents-context">
            / {{ AGENT_WORKSPACE_COPY.title }}
          </span>
        </div>
        <div class="agents-header-actions">
          <span
            v-if="agentRuns.phase !== 'loading'"
            class="agents-counts"
            data-ui="agent-workspace.counts"
          >
            {{ agentRuns.phase === 'ready' ? `${runningCount} ${AGENT_WORKBENCH_COPY.runningCount} · ${queuedCount} ${AGENT_WORKBENCH_COPY.queuedCount}` : '' }}
          </span>
          <GcButton
            v-if="selectedRunId !== null"
            size="row"
            data-ui="agent-workspace.return"
            @click="returnFromWorkspace"
          >
            {{ returnAvailable ? AGENT_WORKSPACE_COPY.returnToRepository : AGENT_WORKSPACE_COPY.returnToHome }}
          </GcButton>
          <GcButton
            variant="primary"
            data-ui="agent-workspace.new-task"
            @click="taskModalOpen = true"
          >
            {{ AGENT_WORKBENCH_COPY.newTask }}
          </GcButton>
        </div>
      </header>
      <GcEmptyState
        v-if="returnUnavailable"
        data-ui="agent-workspace.return-unavailable"
        role="status"
        icon="warning"
        :line="''"
      />
      <nav
        class="agents-nav"
        :aria-label="AGENT_WORKSPACE_COPY.title"
      >
        <GcButton unstyled
          v-for="tab in AGENT_WORKSPACE_SURFACES"
          :key="tab"
          type="button"
          :data-ui="`agent-workspace.tab.${tab}`"
          :aria-current="surface === tab ? 'page' : undefined"
          @click="surface = tab; showFlowRun = tab === 'flows'"
        >
          {{ AGENT_WORKSPACE_COPY.surfaces[tab] }}
        </GcButton>
      </nav>
      <div class="agents-content">
        <div
          v-show="surface === 'workbench'"
          class="agents-desk"
          data-ui="agent-workspace.workbench"
        >
          <GcAgentRunRail v-model:run-query="runQuery" v-model:ownership-open="ownershipOpen"
            :agent-runs="agentRuns" :run-list="runList" :matching-runs="matchingRuns"
            :selected-run-id="selectedRunId" :run-title="runTitle" :run-group="runGroup"
            @retry="retryAgentRuns" @select-run="selectRun" @new-task="taskModalOpen = true" />
          <GcIsland
            as="main"
            class="agents-main"
          >
            <div class="agents-detail">
              <template v-if="selectedRunId !== null">
                <div class="agents-detail-title">
                  <span class="agents-avatar large">
                    {{ selectedRun?.kind.slice(0, 2).toUpperCase() ?? 'AG' }}
                  </span>
                  <div class="agents-detail-name">
                    <h3>
                      {{ selectedRun === null ? selectedRunId : runTitle(selectedRun) }}
                    </h3>
                    <p>
                      {{ selectedRunId }}
                    </p>
                  </div>
                  <span
                    v-if="selectedRun"
                    class="agents-state"
                    :data-state="selectedRun.state"
                  >
                    {{ selectedRun.state === 'failed' || selectedRun.state === 'recoveryBlocked' ? '' : selectedRun.state }}
                  </span>
                </div>
                <div
                  v-if="selectedRun"
                  class="agents-facts"
                >
                  <div>
                    <small>
                      {{ AGENT_WORKBENCH_COPY.provider }}
                    </small>
                    <strong>
                      {{ selectedRun.provider ?? '' }}
                    </strong>
                  </div>
                  <div>
                    <small>
                      {{ AGENT_WORKBENCH_COPY.role }}
                    </small>
                    <strong>
                      {{ AGENT_WORKBENCH_COPY.runKinds[selectedRun.kind] }}
                    </strong>
                  </div>
                  <div>
                    <small>
                      {{ partialHistory ? AGENT_WORKBENCH_COPY.currentStepLoaded : AGENT_WORKBENCH_COPY.currentStep }}
                    </small>
                    <strong>
                      {{ currentStep?.kind ?? '' }}
                    </strong>
                  </div>
                </div>
                <div class="agents-detail-actions">
                  <span class="agents-ticket">
                    {{ selectedRun?.ticketRef ?? '' }}
                  </span>
                  <GcButton
                    size="row"
                    :disabled="selectedRun?.worktreePath == null || repository.repoPath === null || detail?.worktreeAvailability !== 'available'"
                    data-ui="agent-workspace.open-worktree"
                    @click="openSelectedWorktree"
                  >
                    {{ selectedRun?.worktreePath ? AGENT_WORKBENCH_COPY.openWorktree : AGENT_WORKBENCH_COPY.noWorktree }}
                  </GcButton>
                  <GcButton
                    size="row"
                    data-ui="agent-workspace.view-flow"
                    :disabled="selectedRun === null"
                    @click="viewFlowExecution"
                  >
                    {{ AGENT_WORKBENCH_COPY.viewFlow }}
                  </GcButton>
                  <GcButton
                    v-if="selectedRun?.kind === 'author' && selectedRun.state === 'completed'"
                    size="row"
                    :disabled="publishPending !== null || repository.repoPath === null"
                    :data-ui="`agent-author.publish.${selectedRun.runId}`"
                    @click="publishAuthor(selectedRun.runId)"
                  >
                    {{ AGENT_RUN_COPY.publish }}
                  </GcButton>
                </div>
                <ul v-if="selectedRun">
                  <GcAgentRunRow
                    :run="selectedRun"
                    :busy="agentRuns.pending[selectedRun.runId] === true"
                    @action="act"
                  />
                </ul>
              </template>
              <GcEmptyState
                v-else
                icon="agents"
                layout="stage"
                :line="AGENT_WORKBENCH_COPY.selectRun"
                class="agents-detail-prompt"
                data-ui="agent-tooling.prompt"
              />
              <nav
                v-if="selectedRunId !== null"
                class="agents-detail-tabs"
                :aria-label="AGENT_WORKBENCH_COPY.workspaceAgents"
              >
                <GcButton unstyled
                  v-for="tab in AGENT_DETAIL_TABS"
                  :key="tab"
                  type="button"
                  :aria-pressed="detailTab === tab"
                  :data-ui="`agent-workspace.detail.${tab}`"
                  @click="detailTab = tab"
                >
                  {{ AGENT_WORKBENCH_COPY.detailTabs[tab] }}
                </GcButton>
              </nav>
              <template v-if="selectedRunId !== null">
                <GcEmptyState
                  v-if="selectedRunUnavailable"
                  data-ui="agent-workspace.run-unavailable"
                  icon="warning"
                  :line="''"
                />
                <GcEmptyState
                  v-else-if="history.phase === 'loading' || selectedRun === null"
                  icon="spinner"
                  :line="AGENT_WORKSPACE_COPY.loading"
                />
                <div v-else-if="history.phase === 'unavailable' || history.phase === 'error'" />
                <template v-else-if="detail">
                  <div
                    v-show="detailTab === 'overview'"
                    class="agents-overview"
                  >
                    <div class="agents-update">
                      <strong>
                        {{ AGENT_WORKBENCH_COPY.latestUpdate }}
                      </strong>
                      <p>
                        {{ latestUpdateText }}
                      </p>
                      <p v-if="partialHistory" data-ui="agent-workspace.update-partial">
                        {{ AGENT_WORKBENCH_COPY.partialSteps(detail.steps.length) }}
                      </p>
                      <GcButton
                        v-if="partialHistory"
                        size="row"
                        :disabled="historyPanel?.loadingMore === true"
                        data-ui="agent-workspace.update-more"
                        @click="loadMoreHistory"
                      >
                        {{ AGENT_RUN_COPY.moreHistory }}
                      </GcButton>
                    </div>
                    <dl class="agents-summary">
                      <div>
                        <dt>
                          {{ AGENT_WORKBENCH_COPY.isolation }}
                        </dt>
                        <dd>
                          {{ isolationLabel(detail.run.actualIsolation) }}
                        </dd>
                      </div>
                      <div>
                        <dt>
                          {{ AGENT_WORKSPACE_COPY.worktree }}
                        </dt>
                        <dd>
                          {{ detail.run.worktreePath === null ? AGENT_WORKSPACE_COPY.noWorktree : visibleRepositoryText(detail.run.worktreePath) }}
                        </dd>
                      </div>
                    </dl>
                    <h4>
                      {{ AGENT_WORKSPACE_COPY.stepTimeline }}
                    </h4>
                    <ol class="agents-timeline">
                      <li
                        v-for="step in detail.steps"
                        :key="step.sequence"
                      >
                        <span class="agents-timeline-dot" />
                        <strong>
                          {{ step.kind }}
                        </strong>
                        <span>
                          {{ step.state === 'failed' ? '' : step.state }}
                        </span>
                      </li>
                    </ol>
                    <GcEmptyState v-if="detail.steps.length === 0" icon="agents" :line="AGENT_RUN_COPY.noSteps" />
                  </div>
                  <div
                    v-show="detailTab === 'timeline'"
                    class="agents-overview"
                  >
                    <h4>
                      {{ AGENT_WORKSPACE_COPY.stepTimeline }}
                    </h4>
                    <ol class="agents-timeline">
                      <li
                        v-for="step in detail.steps"
                        :key="step.sequence"
                      >
                        <span class="agents-timeline-dot" />
                        <strong>
                          {{ step.sequence }} · {{ step.kind }}
                        </strong>
                        <span>
                          {{ step.runState === 'failed' || step.runState === 'recoveryBlocked' ? '' : step.runState }} · {{ step.state === 'failed' ? '' : step.state }}
                        </span>
                      </li>
                    </ol>
                    <GcEmptyState v-if="detail.steps.length === 0" icon="agents" :line="AGENT_RUN_COPY.noSteps" />
                  </div>
                </template>
                <div v-if="selectedRun" v-show="detailTab === 'events'">
                  <GcAgentHistoryPanel
                    ref="historyPanel"
                    :key="selectedRunId"
                    :run-id="selectedRunId"
                    :revision="selectedRun.revision"
                    @state="history = $event"
                  />
                </div>
              </template>
              <div
                v-if="selectedRunId !== null"
                v-show="detailTab === 'messages'"
                data-ui="agent-workspace.messages"
              >
                <GcAgentBusPanel :principal-id="busPrincipalId ?? null" />
                <GcAgentMailboxControl
                  v-if="selectedRun !== null"
                  :key="selectedRun.runId"
                  :run-id="selectedRun.runId"
                  :run-revision="selectedRun.revision"
                />
              </div>
              <div v-else-if="repository.repoPath === null">
                <GcAgentBusPanel :principal-id="null" />
              </div>
              <GcAgentToolingPanel
                v-if="detailTab === 'tools' && selectedRun !== null && selectedRunId !== null && repository.repoPath !== null"
                :key="selectedRunId"
                :repository-path="repository.repoPath"
                :run-id="selectedRunId"
              />
            </div>
            <GcAgentWorkerConsole v-if="selectedRunId !== null" :key="selectedRunId" context="workbench"
              :run-id="selectedRunId" :history-phase="history.phase" :log="recordedLog"
              :partial="partialHistory"
              :loading-more="historyPanel?.loadingMore === true" :run-unavailable="selectedRunUnavailable"
              @load-more="loadMoreHistory" />
          </GcIsland>
        </div>
        <GcAgentMap
          v-if="surface === 'map'"
          :phase="agentRuns.phase"
          :flow-unavailable="flowMapUnavailable"
          :runs="runList"
          :owners="agentRuns.owners"
          :flows="mapFlows"
          :selected-run-id="selectedRunId"
          :selected-run="selectedRun"
          :selected-run-unavailable="selectedRunUnavailable"
          :history-phase="history.phase"
          :detail="detail"
          :recorded-log="recordedLog"
          :partial-history="partialHistory"
          :loading-more="historyPanel?.loadingMore === true"
          @select-run="selectRun"
          @open-workbench="openSelectedInWorkbench"
          @load-more="loadMoreHistory"
          @new-task="taskModalOpen = true"
          @start-flow="surface = 'flows'"
          @open-flow-execution="openMapFlowExecution"
        />
        <GcAgentMetrics v-if="surface === 'metrics'" :phase="agentRuns.phase" :run-stats="runStats"
          :run-stats-failed="runStatsFailed" :run-count="runList.length" :running-count="runningCount"
          :queued-count="queuedCount" :attention-count="attentionCount" :metric-isolation="metricIsolation"
          :metric-throughput="metricThroughput" :detail="detail" :selected-run-id="selectedRunId"
          :selected-run-unavailable="selectedRunUnavailable" :history-phase="history.phase"
          :completed-steps="completedSteps" :artifact-bytes="artifactBytes" :agent-cost="agentCost" />
        <GcFlowsView v-if="surface === 'flows'"
          :run-id="selectedRunId" :run-detail="detail"
          :run-history-phase="selectedRunUnavailable ? 'unavailable' : history.phase"
          :show-run="showFlowRun"
          :bus-principal-id="busPrincipalId" :workspace-receipts="agentBus.rows"
          :workspace-receipts-phase="agentBus.phase"
          :execution-id="selectedFlowExecutionId"
          :repository-path="repository.repoPath" :target-branch="repository.localBranches.find(branch => branch.isHead)?.name ?? null"
          @open-workbench="openSelectedInWorkbench"
          @open-run="selectedRunId = $event; surface = 'workbench'" />
      </div>
      <p
        v-if="authorMessage"
        class="agents-feedback"
        role="status"
      >
        {{ authorMessage }}
      </p>
    </section>
    <GcModal
      :open="taskModalOpen"
      :title="AGENT_WORKBENCH_COPY.newTask"
      @close="taskModalOpen = false"
    >
      <div
        class="agents-task-modal"
        data-ui="agent-author.form"
      >
        <p>
          {{ AGENT_RUN_COPY.authorTitle }}
        </p>
        <p
          v-if="agentRuns.phase !== 'ready' || repository.repoPath === null || !repository.localBranches.some(branch => branch.isHead)"
          role="status"
        >
        </p>
        <template v-else>
          <label>
            {{ AGENT_RUN_COPY.publishTitle }}
            <GcTextInput
              v-model="authorTitle"
              :maxlength="LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH"
              data-ui="agent-author.title" />
          </label>
          <label>
            {{ AGENT_RUN_COPY.authorInstructions }}
            <GcTextarea
              v-model="instructions"
              data-ui="agent-author.instructions"
            />
          </label>
          <GcButton
            variant="primary"
            :disabled="authorPending || authorTitle.trim().length === 0 || instructions.trim().length === 0"
            data-ui="agent-author.start"
            @click="startAuthor"
          >
            {{ AGENT_RUN_COPY.authorStart }}
          </GcButton>
        </template>
      </div>
    </GcModal>
  </div>
</template>

<style>
.agents-view { height: 100%; min-height: 0; font-size: calc(var(--gc-size-12) + var(--gc-ui-font-offset)); color: var(--gc-tx); }
.agents-workspace { display: flex; flex-direction: column; height: 100%; min-height: 0; gap: var(--gc-island-gap); }
.agents-header { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); min-height: var(--gc-size-48); }
.agents-heading, .agents-header-actions { display: flex; align-items: center; gap: var(--gc-size-12); min-width: 0; }
.agents-heading h2 { font-size: calc(var(--gc-size-16) + var(--gc-ui-font-offset)); font-weight: 650; }
.agents-repository { max-width: var(--gc-size-260); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.agents-context, .agents-counts, .agents-muted { color: var(--gc-tx3); }
.agents-nav, .agents-detail-tabs, .agents-console-tabs, .agents-flow-tabs { display: flex; align-items: center; gap: var(--gc-size-4); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.agents-nav button, .agents-detail-tabs button, .agents-console-tabs button, .agents-flow-tabs button { padding: var(--gc-size-8) var(--gc-size-12); color: var(--gc-tx2); border-bottom: var(--gc-size-2) solid transparent; white-space: nowrap; }
.agents-nav button[aria-current="page"], .agents-detail-tabs button[aria-pressed="true"], .agents-console-tabs button[aria-pressed="true"], .agents-flow-tabs button[aria-pressed="true"] { color: var(--gc-tx); border-bottom-color: var(--gc-ac); }
.agents-content { min-height: 0; flex: 1; }
.agents-desk { display: flex; gap: var(--gc-island-gap); height: 100%; min-height: 0; }
.agents-rail { display: flex; flex: 0 0 var(--gc-size-280); flex-direction: column; min-height: 0; overflow: hidden; }
.agents-rail-header { padding: var(--gc-size-12); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.agents-rail-header h3 { font-size: calc(var(--gc-size-13) + var(--gc-ui-font-offset)); font-weight: 650; display: flex; justify-content: space-between; margin-bottom: var(--gc-size-8); }
.agents-rail-header h3 span { color: var(--gc-tx3); }
.agents-rail-header input, .agents-task-modal input, .agents-task-modal textarea { width: 100%; min-width: 0; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-elev); color: var(--gc-tx); padding: var(--gc-size-6) var(--gc-size-8); }
.agents-rail-list { flex: 1; min-height: 0; overflow: auto; padding: var(--gc-size-8); }
.agents-rail-state { padding: var(--gc-size-12); color: var(--gc-tx2); }
.agents-rail-list--empty { display: flex; flex-direction: column; }
.agents-run-group h4 { display: flex; justify-content: space-between; padding: var(--gc-size-12) var(--gc-size-4) var(--gc-size-6); text-transform: uppercase; letter-spacing: .04em; font-size: calc(var(--gc-size-10) + var(--gc-ui-font-offset)); color: var(--gc-tx3); }
.agents-run-card { display: flex; flex-direction: column; align-items: stretch; gap: var(--gc-size-6); width: 100%; text-align: left; padding: var(--gc-size-10); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); background: var(--gc-elev); margin-bottom: var(--gc-size-6); }
.agents-run-card.selected { border-color: var(--gc-ac); background: var(--gc-acbg); box-shadow: inset var(--gc-size-2) 0 var(--gc-ac); }
.agents-run-top, .agents-run-bottom { display: flex; align-items: center; gap: var(--gc-size-8); min-width: 0; }
.agents-run-top strong { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.agents-avatar { display: grid; flex: none; place-items: center; width: var(--gc-size-28); height: var(--gc-size-28); border-radius: var(--gc-size-6); background: var(--gc-agent-feature); font-size: calc(var(--gc-size-10) + var(--gc-ui-font-offset)); color: var(--gc-on-accent); }
.agents-avatar.large { width: var(--gc-size-36); height: var(--gc-size-36); }
.agents-run-meta, .agents-run-bottom { font-size: calc(var(--gc-size-11) + var(--gc-ui-font-offset)); color: var(--gc-tx3); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.agents-run-bottom > span:last-child { overflow: hidden; text-overflow: ellipsis; }
.agents-state { display: inline-flex; flex: none; border-radius: var(--gc-size-4); padding: var(--gc-size-2) var(--gc-size-6); background: var(--gc-acbg); color: var(--gc-ac2); font-size: calc(var(--gc-size-11) + var(--gc-ui-font-offset)); }
.agents-state[data-state="running"], .agents-state[data-state="completed"] { color: var(--gc-green); background: var(--gc-passed); }
.agents-state[data-state="failed"], .agents-state[data-state="recoveryBlocked"] { color: var(--gc-red); background: var(--gc-failed); }
.agents-state[data-state="waitingForAccount"], .agents-state[data-state="queued"] { color: var(--gc-amber); background: var(--gc-running); }
.agents-rail-footer { border-top: var(--gc-size-1) solid var(--gc-bd); padding: var(--gc-size-8); max-height: 36%; overflow: auto; }
.agents-ownership { padding: var(--gc-size-8); overflow-wrap: anywhere; }
.agents-ownership li { display: grid; gap: var(--gc-size-4); border-top: var(--gc-size-1) solid var(--gc-bd); padding: var(--gc-size-8) 0; }
.agents-main { display: flex; flex: 1; flex-direction: column; min-width: 0; min-height: 0; overflow: hidden; }
.agents-detail { flex: 1; min-height: 0; overflow: auto; padding: var(--gc-size-16); }
.agents-detail > .agents-detail-prompt { min-height: 100%; max-width: none; }
.agents-detail-title { display: flex; align-items: center; gap: var(--gc-size-10); }
.agents-detail-name { flex: 1; min-width: 0; }
.agents-detail-name h3 { font-size: calc(var(--gc-size-16) + var(--gc-ui-font-offset)); font-weight: 650; }
.agents-detail-name p { color: var(--gc-tx3); }
.agents-facts { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--gc-size-8); margin: var(--gc-size-16) 0; }
.agents-facts > div, .agents-stats > *, .agents-metric-card { padding: var(--gc-size-12); background: var(--gc-elev); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-6); }
.agents-facts small, .agents-stats small { display: block; color: var(--gc-tx3); margin-bottom: var(--gc-size-4); }
.agents-facts strong { display: block; font-weight: 550; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.agents-detail-actions { display: flex; align-items: center; gap: var(--gc-size-8); flex-wrap: wrap; margin-bottom: var(--gc-size-8); }
.agents-ticket { color: var(--gc-tx3); }
.agents-detail-tabs { margin: var(--gc-size-14) calc(-1 * var(--gc-size-16)) var(--gc-size-12); padding: 0 var(--gc-size-12); }
.agents-update { background: var(--gc-acbg); border-left: var(--gc-size-2) solid var(--gc-ac); border-radius: var(--gc-size-4); padding: var(--gc-size-12); margin-bottom: var(--gc-size-14); }
.agents-update p { color: var(--gc-tx2); margin-top: var(--gc-size-4); }
.agents-summary { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--gc-size-12); margin-bottom: var(--gc-size-16); }
.agents-summary dt { color: var(--gc-tx3); }
.agents-summary dd { overflow-wrap: anywhere; }
.agents-overview h4 { font-weight: 650; margin-bottom: var(--gc-size-8); }
.agents-timeline { border-left: var(--gc-size-1) solid var(--gc-bd); margin-left: var(--gc-size-6); }
.agents-timeline li { display: flex; align-items: center; gap: var(--gc-size-12); padding: var(--gc-size-8); }
.agents-timeline-dot { width: var(--gc-size-8); height: var(--gc-size-8); border-radius: 50%; background: var(--gc-ac); margin-left: calc(-1 * var(--gc-size-13)); }
.agents-timeline li span:last-child { color: var(--gc-tx3); }
.agents-console { flex: 0 0 var(--gc-size-210); min-height: 0; border-top: var(--gc-size-1) solid var(--gc-bd); background: var(--gc-diff-surface); display: flex; flex-direction: column; }
.agents-console-tabs { padding: 0 var(--gc-size-8); }
.agents-console-tabs span { margin-left: auto; color: var(--gc-tx3); }
.agents-console-filter { display: flex; align-items: center; gap: var(--gc-size-12); padding: var(--gc-size-8) var(--gc-size-12); }
.agents-console-filter input { max-width: var(--gc-size-260); }
.agents-console-filter small { color: var(--gc-tx3); }
.agents-console pre { overflow: auto; flex: 1; min-height: 0; padding: var(--gc-size-8) var(--gc-size-12); color: var(--gc-tx2); font-size: calc(var(--gc-size-11) + var(--gc-ui-font-offset)); white-space: pre-wrap; }
.agents-map, .agents-flows { display: flex; flex-direction: column; height: 100%; min-height: 0; overflow: hidden; }
.agents-panel-head { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); padding: var(--gc-size-14) var(--gc-size-16); border-bottom: var(--gc-size-1) solid var(--gc-bd); }
.agents-panel-head h3 { font-size: calc(var(--gc-size-15) + var(--gc-ui-font-offset)); font-weight: 650; }
.agents-panel-head p { color: var(--gc-tx3); }
.agents-map-tools { display: flex; align-items: center; gap: var(--gc-size-8); }
.agents-map-tools button { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); padding: var(--gc-size-4) var(--gc-size-8); }
.agents-map-layout, .agents-flows-body { display: flex; flex: 1; min-height: 0; }
.agents-map-canvas { position: relative; flex: 1; min-width: 0; overflow: hidden; cursor: grab; background-image: radial-gradient(var(--gc-bd) var(--gc-size-1), transparent var(--gc-size-1)); background-size: var(--gc-size-16) var(--gc-size-16); }
.agents-map-plane { position: absolute; inset: 0; transform-origin: top left; pointer-events: none; }
.agents-map-wires { position: absolute; inset: 0; fill: none; stroke: var(--gc-bd); stroke-width: var(--gc-size-2); }
.agents-map-node { position: absolute; display: grid; gap: var(--gc-size-4); width: var(--gc-size-260); padding: var(--gc-size-12); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); text-align: left; pointer-events: auto; }
.agents-map-node small, .agents-map-node span { color: var(--gc-tx3); }
.agents-map-node.repo { left: var(--gc-size-32); border-color: var(--gc-ac); }
.agents-map-node.run.selected { border-color: var(--gc-ac); background: var(--gc-acbg); }
.agents-map-inspector { width: var(--gc-size-260); padding: var(--gc-size-16); border-left: var(--gc-size-1) solid var(--gc-bd); overflow: auto; }
.agents-map-inspector h4, .agents-flow-list h4, .agents-flow-main h4, .agents-metric-card h4 { font-size: calc(var(--gc-size-13) + var(--gc-ui-font-offset)); font-weight: 650; margin-bottom: var(--gc-size-12); }
.agents-map-inspector h3 { margin: var(--gc-size-12) 0; }
.agents-map-inspector p { overflow-wrap: anywhere; color: var(--gc-tx3); margin: var(--gc-size-8) 0; }
.agents-page { height: 100%; overflow: auto; display: grid; align-content: start; gap: var(--gc-island-gap); }
.agents-page > .agents-panel-head { border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-island-radius); background: var(--gc-island-background); }
.agents-stats { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--gc-island-gap); }
.agents-stats > * { display: grid; gap: var(--gc-size-6); }
.agents-stats strong { font-size: calc(var(--gc-size-18) + var(--gc-ui-font-offset)); }
.agents-metrics-columns { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: var(--gc-island-gap); }
.agents-metric-throughput { grid-column: 1 / -1; }
.agents-meter-row { display: grid; grid-template-columns: 1fr auto; gap: var(--gc-size-4); margin: var(--gc-size-8) 0; }
.agents-meter { width: 100%; height: var(--gc-size-4); background: var(--gc-bd); border-radius: var(--gc-size-4); align-self: end; }
.agents-meter-row .agents-meter { grid-column: 1 / -1; }
.agents-meter span { display: block; height: 100%; background: var(--gc-ac); border-radius: inherit; }
.agents-metric-values { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--gc-size-12); }
.agents-metric-values dt { color: var(--gc-tx3); }
.agents-metric-values dd { font-weight: 650; }
.agents-task-modal { display: grid; gap: var(--gc-size-12); min-width: var(--gc-size-392); }
.agents-task-modal label { display: grid; gap: var(--gc-size-4); }
.agents-task-modal textarea { min-height: var(--gc-size-140); }
.agents-feedback { color: var(--gc-tx2); }
@media (max-width: 900px) { .agents-rail { flex-basis: var(--gc-size-210); } .agents-header { align-items: flex-start; flex-direction: column; } .agents-facts, .agents-stats, .agents-metric-values { grid-template-columns: repeat(2, minmax(0, 1fr)); } .agents-metrics-columns { grid-template-columns: 1fr; } }
</style>
