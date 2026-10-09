<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { startAgentRun, getAgentAuthorArtifact, getAgentRunStats, readAgentArtifactChunk } from '@/api/agentRuns'
import GcButton from '@/components/atoms/GcButton.vue'
import GcCard from '@/components/atoms/GcCard.vue'
import GcModal from '@/components/atoms/GcModal.vue'
import GcIsland from '@/components/atoms/GcIsland.vue'
import GcEmptyState from '@/components/molecules/GcEmptyState.vue'
import GcAgentRunRow from '@/components/molecules/GcAgentRunRow.vue'
import GcAgentToolingPanel from '@/components/organisms/GcAgentToolingPanel.vue'
import GcAgentBusPanel from '@/components/organisms/GcAgentBusPanel.vue'
import GcAgentMailboxControl from '@/components/organisms/GcAgentMailboxControl.vue'
import GcAgentHistoryPanel from '@/components/organisms/GcAgentHistoryPanel.vue'
import {
  AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES, AGENT_AUTHOR_RUN_ID_PATTERN,
  AGENT_AUTHOR_TASK_PREFIX, AGENT_CONSOLE_TABS, AGENT_DATE_KEY_LENGTH, AGENT_DETAIL_TABS, AGENT_RAIL_GROUPS, AGENT_RUN_COPY,
  AGENT_HISTORY_CHUNK_MAX_BYTES, AGENT_HISTORY_MAX_ARTIFACT_BYTES, AGENT_LOG_ARTIFACT_KIND,
  AGENT_RUN_OUTPUT_ARTIFACT_KIND_PREFIX,
  AGENT_WORKSPACE_COPY, AGENT_WORKSPACE_SURFACES,
  AGENT_WORKBENCH_COPY, AGENT_MAP_NODE_GAP, AGENT_MAP_ZOOM_MAX, agentRunGroup,
  AGENT_MAP_ZOOM_MIN, AGENT_MAP_ZOOM_STEP, AGENT_METRICS_DAY_LIMIT, AGENT_STATS_USD_MICROS,
  AGENT_STATS_USD_FRACTION_DIGITS, AGENT_STATS_PERCENT,
} from '@/constants/agentRuns'
import type { AgentWorkspaceSurface } from '@/constants/agentRuns'
import { AGENT_BUS_COPY } from '@/constants/agentBus'
import { LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH } from '@/constants/localPullRequests'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useAgentRunsStore } from '@/stores/agentRuns'
import { TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useAgentBusStore } from '@/stores/agentBus'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useWorkspaceStore } from '@/stores/workspace'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'
import { commands } from '@/types/generated/bindings'
import type { AgentRun, AgentRunDetail, AgentRunId, BusPrincipalId, RepositoryAgentRunStatsOutcome } from '@/types/generated/bindings'
import type { AgentRunAction } from '@/stores/agentRuns'

const repository = useRepositoryStore()
const agentRuns = useAgentRunsStore()
const backgroundTasks = useBackgroundTasksStore()
const agentBus = useAgentBusStore()
const localPullRequests = useLocalPullRequestsStore()
const navigation = useRepositoryNavigation()
const shell = useShellStore()
const workspace = useWorkspaceStore()
const activeTab = workspace.activeTab
const originTab = activeTab?.kind === 'repository' ? activeTab
  : activeTab?.kind === 'review' && activeTab.repoPath !== null ? workspace.repositoryTabFor(activeTab.repoPath)
    : repository.activeTabId === null ? null : workspace.tabFor(repository.activeTabId)
const originTabId = originTab?.kind === 'repository' ? originTab.id : null
const originSurface = originTabId === null ? null : shell.activeTabId === originTabId
  ? shell.repositorySurface : shell.tabStates[originTabId]?.repositorySurface ?? null
const hadRepository = originTabId !== null || repository.repoPath !== null
const returnAvailable = computed(() => {
  const tab = originTabId === null ? null : workspace.tabFor(originTabId)
  if (tab === null || tab.kind !== 'repository' || !tab.available || originSurface === null) return false
  const state = repository.resolveTab(tab.id)?.state
  if (state === undefined || state.repoPath !== tab.repoPath || state.loadState === 'error') return false
  return state.refreshState !== 'error' || state.refreshError === null
    || !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(state.refreshError.code)
})
const returnUnavailable = computed(() => hadRepository && !returnAvailable.value)
const viewElement = ref<HTMLElement | null>(null)
defineProps<{ busPrincipalId: BusPrincipalId | null }>()
const selectedRunId = ref<AgentRunId | null>(shell.agentRunTarget)
shell.agentRunTarget = null
const surface = ref<AgentWorkspaceSurface>('workbench')
const detailTab = ref<'overview' | 'timeline' | 'events' | 'messages' | 'tools'>('overview')
const consoleTab = ref<'output' | 'comments' | 'raw'>('output')
const runQuery = ref('')
const logQuery = ref('')
const taskModalOpen = ref(false)
const ownershipOpen = ref(false)
const flowDesignerOpen = ref(false)
const worktreeOpenError = ref<string | null>(null)
const mapZoom = ref(1)
const mapX = ref(0)
const mapY = ref(0)
let mapDrag: { x: number; y: number; left: number; top: number } | null = null
const history = ref<{ phase: 'loading' | 'ready' | 'unavailable' | 'error'; detail: AgentRunDetail | null }>({ phase: 'loading', detail: null })
const historyPanel = ref<InstanceType<typeof GcAgentHistoryPanel> | null>(null)
const runStats = ref<RepositoryAgentRunStatsOutcome | null>(null)
const runStatsFailed = ref(false)
let runStatsGeneration = 0
const agentCostFormatter = new Intl.NumberFormat(undefined, {
  style: 'currency', currency: 'USD', maximumFractionDigits: AGENT_STATS_USD_FRACTION_DIGITS,
})

function agentCost(costMicrosUsd: number | null): string {
  return costMicrosUsd === null ? AGENT_WORKBENCH_COPY.costUnavailable
    : agentCostFormatter.format(costMicrosUsd / AGENT_STATS_USD_MICROS)
}
const selectedRun = computed(() => agentRuns.phase !== 'ready' || selectedRunId.value === null || repository.repoPath === null
  || agentRuns.repositoryPath !== repository.repoPath ? null : agentRuns.runs[selectedRunId.value] ?? null)
const selectedRunUnavailable = computed(() => selectedRunId.value !== null
  && agentRuns.phase !== 'loading' && selectedRun.value === null)
const detail = computed(() => history.value.phase === 'ready' && selectedRun.value !== null ? history.value.detail : null)
const partialHistory = computed(() => detail.value !== null
  && (detail.value.nextStepSequence !== null || detail.value.nextArtifactId !== null))
const recordedLog = ref<{ phase: 'loading' | 'ready' | 'unavailable'; text: string }>({ phase: 'loading', text: '' })
let logGeneration = 0
const receipts = computed(() => agentBus.rows.filter(row => row.delivery !== null || row.receipts.length > 0))
const completedSteps = computed(() => detail.value?.steps.filter(step => step.state === 'succeeded').length ?? 0)
const failedSteps = computed(() => detail.value?.steps.filter(step => step.state === 'failed').length ?? 0)
const artifactBytes = computed(() => detail.value?.artifacts.reduce((total, artifact) => total + artifact.sizeBytes, 0) ?? 0)
const runList = computed(() => agentRuns.phase === 'ready'
  ? Object.values(agentRuns.runs).sort((a, b) => b.createdAtMs - a.createdAtMs) : [])
const matchingRuns = computed(() => {
  const query = runQuery.value.trim().toLocaleLowerCase()
  return query.length === 0 ? runList.value : runList.value.filter(run =>
    [run.runId, run.kind, run.state, run.worktreePath].some(value => value?.toLocaleLowerCase().includes(query)))
})
const runningCount = computed(() => agentRuns.groupedRuns.running.length)
const queuedCount = computed(() => agentRuns.groupedRuns.queued.length)
const attentionCount = computed(() => agentRuns.groupedRuns.waiting.length + agentRuns.groupedRuns.blocked.length + agentRuns.groupedRuns.failed.length)
const currentStep = computed(() => detail.value?.steps.at(-1) ?? null)
const latestUpdateText = computed(() => {
  const step = currentStep.value
  if (step !== null) return `${step.kind} · ${step.state}`
  return partialHistory.value ? AGENT_WORKBENCH_COPY.noUpdateLoaded : AGENT_WORKBENCH_COPY.noUpdate
})
const consoleLines = computed(() => {
  if (consoleTab.value === 'comments') return AGENT_WORKBENCH_COPY.commentsUnlinked
  if (selectedRunUnavailable.value) return AGENT_WORKBENCH_COPY.logUnavailable
  if (history.value.phase === 'unavailable' || history.value.phase === 'error') return AGENT_WORKBENCH_COPY.logUnavailable
  if (history.value.phase === 'loading') return AGENT_WORKBENCH_COPY.logLoading
  if (recordedLog.value.phase === 'loading') return AGENT_WORKBENCH_COPY.logLoading
  if (recordedLog.value.phase === 'unavailable') return partialHistory.value ? AGENT_WORKBENCH_COPY.logPartial : AGENT_WORKBENCH_COPY.logUnavailable
  if (recordedLog.value.text.length === 0) return partialHistory.value ? AGENT_WORKBENCH_COPY.logPartial : AGENT_WORKBENCH_COPY.noRecordedLines
  const query = logQuery.value.trim().toLocaleLowerCase()
  if (query.length === 0) return recordedLog.value.text
  return recordedLog.value.text.split(/\r?\n/).filter(line => line.toLocaleLowerCase().includes(query)).join('\n') || AGENT_WORKBENCH_COPY.noMatchingLines
})
const mapRuns = computed(() => runList.value.map((run, index) => ({ run, x: AGENT_MAP_NODE_GAP.runX, y: AGENT_MAP_NODE_GAP.top + index * AGENT_MAP_NODE_GAP.row })))
const mapOwners = computed(() => agentRuns.owners.map((owner, index) => ({ owner, x: AGENT_MAP_NODE_GAP.worktreeX, y: AGENT_MAP_NODE_GAP.top + index * AGENT_MAP_NODE_GAP.row })))
const mapEdges = computed(() => {
  const edges: { fromX: number; fromY: number; toX: number; toY: number }[] = []
  for (const entry of mapOwners.value) edges.push({
    fromX: AGENT_MAP_NODE_GAP.repoX + AGENT_MAP_NODE_GAP.nodeWidth,
    fromY: AGENT_MAP_NODE_GAP.top + AGENT_MAP_NODE_GAP.nodeCenterY,
    toX: entry.x, toY: entry.y + AGENT_MAP_NODE_GAP.nodeCenterY,
  })
  for (const entry of mapRuns.value) {
    const owner = mapOwners.value.find(row => row.owner.owner?.runId === entry.run.runId)
    edges.push({
      fromX: owner === undefined ? AGENT_MAP_NODE_GAP.repoX + AGENT_MAP_NODE_GAP.nodeWidth : owner.x + AGENT_MAP_NODE_GAP.nodeWidth,
      fromY: owner === undefined ? AGENT_MAP_NODE_GAP.top + AGENT_MAP_NODE_GAP.nodeCenterY : owner.y + AGENT_MAP_NODE_GAP.nodeCenterY,
      toX: entry.x, toY: entry.y + AGENT_MAP_NODE_GAP.nodeCenterY,
    })
  }
  return edges
})
const metricIsolation = computed(() => {
  const counts = new Map<string, number>()
  for (const run of runList.value) {
    const label = run.actualIsolation ?? AGENT_WORKBENCH_COPY.unknown
    counts.set(label, (counts.get(label) ?? 0) + 1)
  }
  return [...counts].map(([label, count]) => ({ label, count }))
})
const metricThroughput = computed(() => {
  const days = new Map<string, number>()
  for (const run of runList.value) {
    const date = new Date(run.createdAtMs)
    if (!Number.isFinite(date.getTime())) continue
    const day = date.toISOString().slice(0, AGENT_DATE_KEY_LENGTH)
    days.set(day, (days.get(day) ?? 0) + 1)
  }
  return [...days].sort((left, right) => right[0].localeCompare(left[0])).slice(0, AGENT_METRICS_DAY_LIMIT)
})
let firstRepository = true
const instructions = ref('')
const authorTitle = ref('')
const authorPending = ref(false)
const publishPending = ref<AgentRunId | null>(null)
const authorMessage = ref<string | null>(null)
const authorError = ref<string | null>(null)

watch(() => repository.repoPath, path => {
  if (!firstRepository && path !== null) selectRun(null)
  firstRepository = false
  worktreeOpenError.value = null
  authorError.value = null
  authorMessage.value = null
  instructions.value = ''
  authorTitle.value = ''
  if (path === null) void agentRuns.open(null)
  else loadAgentRuns(path)
}, { immediate: true })
watch([surface, () => repository.repoPath, () => agentRuns.phase, () => agentRuns.lastSequence],
  ([selectedSurface, path, phase]) => {
    const generation = ++runStatsGeneration
    runStats.value = null
    runStatsFailed.value = false
    if (selectedSurface !== 'metrics' || path === null || phase !== 'ready') return
    void backgroundTasks.track({ kind: 'agentRuns', repoPath: path, subject: AGENT_WORKBENCH_COPY.typeStatistics }, async () => {
      try {
        const outcome = await getAgentRunStats(path)
        if (generation === runStatsGeneration && repository.repoPath === path) runStats.value = outcome
      } catch {
        if (generation === runStatsGeneration && repository.repoPath === path) {
          runStatsFailed.value = true
        }
      }
    }, { outcome: () => TASK_SETTLED })
  }, { immediate: true })
watch(detail, value => { void loadRecordedLog(value) }, { immediate: true })
watch(runList, runs => {
  const first = runs[0]
  if (selectedRunId.value === null && first !== undefined) selectRun(first.runId)
})
watch(() => shell.agentRunTarget, runId => {
  if (runId === null) return
  selectRun(runId)
  shell.agentRunTarget = null
})
onBeforeUnmount(() => { logGeneration += 1; runStatsGeneration += 1; agentRuns.stop() })

function loadAgentRuns(path: string): void {
  if (agentRuns.repositoryPath === path && (agentRuns.phase === 'loading' || agentRuns.phase === 'ready')) return
  void backgroundTasks.track({ kind: 'agentRuns', repoPath: path, subject: AGENT_RUN_COPY.loading }, () => agentRuns.open(path), {
    outcome: () => agentRuns.phase === 'error' ? taskFailed(AGENT_RUN_COPY.failed) : TASK_SETTLED,
  })
}

function retryAgentRuns(): void {
  const path = repository.repoPath
  if (path !== null) loadAgentRuns(path)
}

async function loadRecordedLog(value: AgentRunDetail | null): Promise<void> {
  const generation = ++logGeneration
  recordedLog.value = { phase: 'loading', text: '' }
  if (value === null) return
  const artifacts = value.artifacts
    .filter(artifact => artifact.kind === AGENT_LOG_ARTIFACT_KIND
      || artifact.kind.startsWith(AGENT_RUN_OUTPUT_ARTIFACT_KIND_PREFIX))
    .sort((left, right) => left.createdAtMs - right.createdAtMs || left.id.localeCompare(right.id))
  if (artifacts.length === 0) {
    recordedLog.value = { phase: 'unavailable', text: '' }
    return
  }
  try {
    const totalBytes = artifacts.reduce((total, artifact) => total + artifact.sizeBytes, 0)
    if (totalBytes > AGENT_HISTORY_MAX_ARTIFACT_BYTES) throw new RangeError(AGENT_WORKBENCH_COPY.logUnavailable)
    const logs: string[] = []
    const decoder = new TextDecoder('utf-8', { fatal: true })
    for (const artifact of artifacts) {
      const bytes: number[] = []
      let offset = 0
      while (offset < artifact.sizeBytes || offset === 0) {
        const chunk = await readAgentArtifactChunk(artifact.id, offset, AGENT_HISTORY_CHUNK_MAX_BYTES)
        if (chunk.bytes.length === 0 && offset < artifact.sizeBytes) throw new RangeError(AGENT_WORKBENCH_COPY.logUnavailable)
        for (const byte of chunk.bytes) bytes.push(byte)
        offset += chunk.bytes.length
        if (offset > artifact.sizeBytes || chunk.eof !== (offset === artifact.sizeBytes)) {
          throw new RangeError(AGENT_WORKBENCH_COPY.logUnavailable)
        }
        if (chunk.eof) break
      }
      logs.push(decoder.decode(new Uint8Array(bytes)))
    }
    if (generation === logGeneration) recordedLog.value = { phase: 'ready', text: logs.join('\n') }
  } catch {
    if (generation === logGeneration) recordedLog.value = { phase: 'unavailable', text: '' }
  }
}

function selectRun(runId: AgentRunId | null): void {
  if (selectedRunId.value === runId) return
  logGeneration += 1
  recordedLog.value = { phase: 'loading', text: '' }
  selectedRunId.value = runId
  detailTab.value = 'overview'
  consoleTab.value = 'output'
  logQuery.value = ''
  history.value = { phase: 'loading', detail: null }
  worktreeOpenError.value = null
  if (runId !== null) void nextTick(() => { if (selectedRunId.value === runId && viewElement.value !== null) viewElement.value.scrollTop = 0 })
}

function loadMoreHistory(): void {
  void historyPanel.value?.loadMore()
}

function openSelectedInWorkbench(): void {
  surface.value = 'workbench'
  detailTab.value = 'overview'
}

function zoomMap(direction: -1 | 1): void {
  mapZoom.value = Math.min(AGENT_MAP_ZOOM_MAX, Math.max(AGENT_MAP_ZOOM_MIN, mapZoom.value + direction * AGENT_MAP_ZOOM_STEP))
}

function startMapDrag(event: PointerEvent): void {
  if (event.button !== 0 || event.target !== event.currentTarget) return
  mapDrag = { x: event.clientX, y: event.clientY, left: mapX.value, top: mapY.value }
  const canvas = event.currentTarget as HTMLElement
  if (typeof canvas.setPointerCapture === 'function') canvas.setPointerCapture(event.pointerId)
}

function moveMap(event: PointerEvent): void {
  if (mapDrag === null) return
  mapX.value = mapDrag.left + event.clientX - mapDrag.x
  mapY.value = mapDrag.top + event.clientY - mapDrag.y
}

function stopMapDrag(): void { mapDrag = null }

function runTitle(run: AgentRun): string {
  return `${AGENT_WORKBENCH_COPY.runKinds[run.kind]} · ${run.runId.slice(0, AGENT_MAP_NODE_GAP.shortId)}`
}

function runGroup(run: AgentRun): string {
  const group = agentRunGroup(run.state)
  return ['waiting', 'failed', 'blocked'].includes(group) ? AGENT_WORKBENCH_COPY.attention : AGENT_RUN_COPY.groups[group]
}

async function openSelectedWorktree(): Promise<void> {
  const run = selectedRun.value
  const repoPath = repository.repoPath
  if (run?.worktreePath === null || run?.worktreePath === undefined || repoPath === null
    || detail.value?.worktreeAvailability !== 'available') return
  worktreeOpenError.value = null
  const error = await navigation.openWorktree(repoPath, run.worktreePath)
  if (error !== null && selectedRunId.value === run.runId && repository.repoPath === repoPath) {
    worktreeOpenError.value = AGENT_WORKBENCH_COPY.worktreeOpenFailed
  }
}

function viewFlowExecution(): void {
  surface.value = 'flows'
  flowDesignerOpen.value = false
}

function resetMap(): void {
  mapZoom.value = 1
  mapX.value = 0
  mapY.value = 0
}

function returnFromWorkspace(): void {
  if (originTabId !== null && originSurface !== null && returnAvailable.value && workspace.activateTab(originTabId)) {
    shell.navigate({ view: 'repository', surface: originSurface })
    return
  }
  shell.navigate({ view: 'home', surface: shell.repositorySurface })
}

function act(runId: AgentRunId, action: AgentRunAction): void {
  const run = agentRuns.runs[runId]
  if (run !== undefined) void agentRuns.act(run, action)
}

async function startAuthor(): Promise<void> {
  const path = repository.repoPath
  const branch = repository.localBranches.find(candidate => candidate.isHead)
  const task = `${instructions.value.trim()}\n\n${AGENT_RUN_COPY.authorCommitInstruction}`
  const title = authorTitle.value.trim()
  if (path === null || branch === undefined || title.length === 0 || instructions.value.trim().length === 0 || authorPending.value) return
  if (new TextEncoder().encode(title).length > LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH) {
    authorError.value = AGENT_RUN_COPY.authorTitleTooLong
    return
  }
  if (new TextEncoder().encode(task).length > AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES) {
    authorError.value = AGENT_RUN_COPY.authorInstructionsTooLong
    return
  }
  authorPending.value = true
  authorError.value = null
  authorMessage.value = null
  try {
    await startAgentRun({
      runId: crypto.randomUUID().replace(AGENT_AUTHOR_RUN_ID_PATTERN, ''),
      repositoryPath: path,
      kind: 'author',
      taskRef: `${AGENT_AUTHOR_TASK_PREFIX}${branch.targetSha}:${title}`,
      requiredIsolation: 'microVm',
      input: { instructions: task, contextRefs: [], providerModel: null, accountPin: null },
    })
    instructions.value = ''
    authorTitle.value = ''
    authorMessage.value = AGENT_RUN_COPY.authorStarted
    taskModalOpen.value = false
  } catch {
    authorError.value = AGENT_RUN_COPY.authorFailed
  } finally {
    authorPending.value = false
  }
}

async function publishAuthor(runId: AgentRunId): Promise<void> {
  const path = repository.repoPath
  if (path === null || publishPending.value !== null) return
  publishPending.value = runId
  authorError.value = null
  authorMessage.value = null
  try {
    const artifact = await getAgentAuthorArtifact(runId)
    if (repository.repoPath !== path) return
    if (artifact.kind === 'Unavailable') {
      authorMessage.value = AGENT_RUN_COPY.publishUnavailable
      return
    }
    const existing = await commands.openLocalPullRequest({ repository_path: path, id: artifact.data.id })
    if (existing.status === 'error' || existing.data.kind === 'Refused') {
      authorError.value = AGENT_RUN_COPY.publishFailed
      return
    }
    const current = existing.data.kind === 'Found' ? existing.data.data.record : null
    if (current !== null && current.head_oid === artifact.data.head_oid
      && (artifact.kind === 'Revision' || current.base_oid === artifact.data.base_oid)) {
      workspace.openLocalReviewTab({ repoPath: path, localPullRequestId: current.id }, current.title)
      shell.navigate({ view: 'review', surface: shell.repositorySurface })
      authorMessage.value = AGENT_RUN_COPY.publishSucceeded
      return
    }
    const result = artifact.kind === 'New'
      ? await commands.createLocalPullRequest({
        repository_path: path,
        id: artifact.data.id,
        title: artifact.data.title,
        base: { kind: 'Commit', data: { oid: artifact.data.base_oid } },
        head: { kind: 'Commit', data: { oid: artifact.data.head_oid } },
      })
      : await commands.advanceLocalPullRequest({
        repository_path: path,
        id: artifact.data.id,
        expected_revision_oid: artifact.data.expected_revision_oid,
        head: { kind: 'Commit', data: { oid: artifact.data.head_oid } },
      })
    if (result.status === 'ok' && result.data.kind === 'Refused'
      && artifact.kind === 'New' && result.data.data.reason.kind === 'AlreadyExists') {
      const reopened = await commands.openLocalPullRequest({ repository_path: path, id: artifact.data.id })
      if (repository.repoPath !== path) return
      if (reopened.status === 'ok' && reopened.data.kind === 'Found'
        && reopened.data.data.record.id === artifact.data.id
        && reopened.data.data.record.base_oid === artifact.data.base_oid
        && reopened.data.data.record.head_oid === artifact.data.head_oid) {
        const record = reopened.data.data.record
        await localPullRequests.load(path)
        if (repository.repoPath !== path) return
        workspace.openLocalReviewTab({ repoPath: path, localPullRequestId: record.id }, record.title)
        shell.navigate({ view: 'review', surface: shell.repositorySurface })
        authorMessage.value = AGENT_RUN_COPY.publishSucceeded
        return
      }
    }
    if (result.status === 'error' || result.data.kind === 'Refused') {
      authorError.value = AGENT_RUN_COPY.publishFailed
      return
    }
    if (repository.repoPath !== path) return
    const record = result.data.data.record
    await localPullRequests.load(path)
    if (repository.repoPath !== path) return
    workspace.openLocalReviewTab({ repoPath: path, localPullRequestId: record.id }, record.title)
    shell.navigate({ view: 'review', surface: shell.repositorySurface })
    authorMessage.value = AGENT_RUN_COPY.publishSucceeded
  } catch {
    authorError.value = AGENT_RUN_COPY.publishFailed
  } finally {
    publishPending.value = null
  }
}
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
          <span
            class="agents-repository"
            :title="repository.repoPath ?? AGENT_RUN_COPY.unavailable"
          >
            {{ repository.repoPath === null ? AGENT_RUN_COPY.unavailable : visibleRepositoryText(repository.repoPath) }}
          </span>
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
            {{ agentRuns.phase === 'ready' ? `${runningCount} ${AGENT_WORKBENCH_COPY.runningCount} · ${queuedCount} ${AGENT_WORKBENCH_COPY.queuedCount}` : AGENT_RUN_COPY.unavailable }}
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
        :line="AGENT_WORKSPACE_COPY.repositoryUnavailable"
      />
      <nav
        class="agents-nav"
        :aria-label="AGENT_WORKSPACE_COPY.title"
      >
        <button
          v-for="tab in AGENT_WORKSPACE_SURFACES"
          :key="tab"
          type="button"
          :data-ui="`agent-workspace.tab.${tab}`"
          :aria-current="surface === tab ? 'page' : undefined"
          @click="surface = tab"
        >
          {{ AGENT_WORKSPACE_COPY.surfaces[tab] }}
        </button>
      </nav>
      <div class="agents-content">
        <div
          v-show="surface === 'workbench'"
          class="agents-desk"
          data-ui="agent-workspace.workbench"
        >
          <GcIsland
            as="aside"
            class="agents-rail"
            :aria-label="AGENT_WORKBENCH_COPY.workspaceAgents"
          >
            <div class="agents-rail-header">
              <h3>
                {{ AGENT_WORKBENCH_COPY.workspaceAgents }}
                <span>
                  {{ runList.length }}
                </span>
              </h3>
              <input
                v-model="runQuery"
                type="search"
                :aria-label="AGENT_WORKBENCH_COPY.searchRuns"
                :placeholder="AGENT_WORKBENCH_COPY.searchRuns"
                data-ui="agent-workspace.search"
              >
            </div>
            <div class="agents-rail-list">
              <GcEmptyState
                v-if="agentRuns.phase === 'repositoryUnavailable'"
                data-ui="agent-runs.unavailable"
                icon="warning"
                :line="AGENT_RUN_COPY.unavailable"
                :detail="AGENT_RUN_COPY.unavailableDetail"
              />
              <div
                v-else-if="agentRuns.phase === 'loading'"
                data-ui="agent-runs.loading"
              />
              <div
                v-else-if="agentRuns.phase === 'error'"
                class="agents-rail-state"
                data-ui="agent-runs.error"
              >
                <p>
                  {{ AGENT_RUN_COPY.failed }}
                </p>
                <GcButton
                  size="row"
                  @click="retryAgentRuns"
                >
                  {{ AGENT_RUN_COPY.retry }}
                </GcButton>
              </div>
              <GcEmptyState
                v-else-if="agentRuns.phase === 'ready' && runList.length === 0"
                data-ui="agent-runs.empty"
                icon="agents"
                :line="AGENT_RUN_COPY.empty"
              />
              <p
                v-else-if="matchingRuns.length === 0"
                class="agents-rail-state"
              >
                {{ AGENT_WORKBENCH_COPY.noMatches }}
              </p>
              <template
                v-for="group in AGENT_RAIL_GROUPS"
                :key="group"
              >
                <section
                  v-if="matchingRuns.some(run => agentRuns.groupedRuns[group].some(row => row.runId === run.runId))"
                  class="agents-run-group"
                  :data-group="group"
                >
                  <h4>
                    {{ ['waiting', 'failed', 'blocked'].includes(group) ? `${AGENT_WORKBENCH_COPY.attention} · ${AGENT_RUN_COPY.groups[group]}` : AGENT_RUN_COPY.groups[group] }}
                    <span>
                      {{ matchingRuns.filter(run => agentRuns.groupedRuns[group].some(row => row.runId === run.runId)).length }}
                    </span>
                  </h4>
                  <button
                    v-for="run in matchingRuns.filter(row => agentRuns.groupedRuns[group].some(item => item.runId === row.runId))"
                    :key="run.runId"
                    type="button"
                    class="agents-run-card"
                    :class="{ selected: selectedRunId === run.runId }"
                    :aria-pressed="selectedRunId === run.runId"
                    :data-ui="`agent-workspace.run.${run.runId}`"
                    @click="selectRun(run.runId)"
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
                        {{ run.state }}
                      </span>
                      <span>
                        {{ run.worktreePath === null ? AGENT_WORKSPACE_COPY.noWorktree : visibleRepositoryText(run.worktreePath) }}
                      </span>
                    </span>
                  </button>
                </section>
              </template>
            </div>
            <div v-if="agentRuns.phase === 'ready'" class="agents-rail-footer">
              <button
                type="button"
                class="agents-ownership-toggle"
                :aria-expanded="ownershipOpen"
                data-ui="agent-workspace.ownership.toggle"
                @click="ownershipOpen = !ownershipOpen"
              >
                {{ AGENT_WORKBENCH_COPY.ownership }}
                <span>
                  {{ agentRuns.owners.length }} {{ ownershipOpen ? '⌄' : '›' }}
                </span>
              </button>
              <GcCard
                v-show="ownershipOpen"
                class="agents-ownership"
                data-ui="agent-runs.worktrees"
              >
                <p v-if="agentRuns.owners.length === 0">
                  {{ AGENT_WORKBENCH_COPY.ownershipEmpty }}
                </p>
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
                    >
                      {{ AGENT_RUN_COPY.worktreeUnavailable }}
                    </span>
                    <GcButton
                      v-else-if="row.owner && agentRuns.runs[row.owner.runId]"
                      size="row"
                      :data-ui="`agent-runs.owner.${row.owner.runId}`"
                      @click="selectRun(row.owner.runId)"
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
              </GcCard>
            </div>
          </GcIsland>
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
                    {{ selectedRun.state }}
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
                      {{ AGENT_WORKBENCH_COPY.unknown }}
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
                      {{ AGENT_WORKBENCH_COPY.autopilot }}
                    </small>
                    <strong>
                      {{ AGENT_WORKBENCH_COPY.unknown }}
                    </strong>
                  </div>
                  <div>
                    <small>
                      {{ partialHistory ? AGENT_WORKBENCH_COPY.currentStepLoaded : AGENT_WORKBENCH_COPY.currentStep }}
                    </small>
                    <strong>
                      {{ currentStep?.kind ?? AGENT_WORKBENCH_COPY.unknown }}
                    </strong>
                  </div>
                </div>
                <div class="agents-detail-actions">
                  <span class="agents-ticket">
                    {{ AGENT_WORKBENCH_COPY.ticketUnavailable }}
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
                <p
                  v-if="worktreeOpenError"
                  role="alert"
                >
                  {{ worktreeOpenError }}
                </p>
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
                :line="AGENT_WORKBENCH_COPY.selectRun"
                data-ui="agent-tooling.prompt"
              />
              <nav
                v-if="selectedRunId !== null"
                class="agents-detail-tabs"
                :aria-label="AGENT_WORKBENCH_COPY.workspaceAgents"
              >
                <button
                  v-for="tab in AGENT_DETAIL_TABS"
                  :key="tab"
                  type="button"
                  :aria-pressed="detailTab === tab"
                  :data-ui="`agent-workspace.detail.${tab}`"
                  @click="detailTab = tab"
                >
                  {{ AGENT_WORKBENCH_COPY.detailTabs[tab] }}
                </button>
              </nav>
              <template v-if="selectedRunId !== null">
                <GcEmptyState
                  v-if="selectedRunUnavailable"
                  data-ui="agent-workspace.run-unavailable"
                  icon="warning"
                  :line="AGENT_WORKSPACE_COPY.selectedRunUnavailable"
                />
                <GcEmptyState
                  v-else-if="history.phase === 'loading' || selectedRun === null"
                  icon="spinner"
                  :line="AGENT_WORKSPACE_COPY.loading"
                />
                <GcEmptyState
                  v-else-if="history.phase === 'unavailable'"
                  icon="warning"
                  :line="AGENT_WORKSPACE_COPY.unavailable"
                />
                <GcEmptyState
                  v-else-if="history.phase === 'error'"
                  icon="warning"
                  :line="AGENT_WORKSPACE_COPY.failed"
                />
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
                          {{ detail.run.actualIsolation ?? AGENT_WORKBENCH_COPY.unknown }}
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
                          {{ step.state }}
                        </span>
                      </li>
                    </ol>
                    <p
                      v-if="detail.steps.length === 0"
                      class="agents-muted"
                    >
                      {{ AGENT_RUN_COPY.noSteps }}
                    </p>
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
                          {{ step.runState }} · {{ step.state }}
                        </span>
                      </li>
                    </ol>
                    <p v-if="detail.steps.length === 0">
                      {{ AGENT_RUN_COPY.noSteps }}
                    </p>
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
            <section
              v-if="selectedRunId !== null"
              class="agents-console"
              :aria-label="AGENT_WORKBENCH_COPY.source"
            >
              <div class="agents-console-tabs">
                <button
                  v-for="tab in AGENT_CONSOLE_TABS"
                  :key="tab"
                  type="button"
                  :aria-pressed="consoleTab === tab"
                  :data-ui="`agent-workspace.console.${tab}`"
                  @click="consoleTab = tab"
                >
                  {{ AGENT_WORKBENCH_COPY.consoleTabs[tab] }}
                </button>
                <span>
                  {{ AGENT_WORKBENCH_COPY.sourceScope }}
                </span>
              </div>
              <div class="agents-console-filter">
                <input
                  v-model="logQuery"
                  type="search"
                  :aria-label="AGENT_WORKBENCH_COPY.filterLog"
                  :placeholder="AGENT_WORKBENCH_COPY.filterLog"
                  data-ui="agent-workspace.log-filter"
                >
                <small>
                  {{ selectedRunId }}
                </small>
              </div>
              <div
                v-if="partialHistory && consoleTab !== 'comments'"
                class="agents-console-filter"
                data-ui="agent-workspace.log-partial"
              >
                <span>{{ AGENT_WORKBENCH_COPY.partialArtifacts(detail?.artifacts.length ?? 0) }}</span>
                <GcButton
                  size="row"
                  :disabled="historyPanel?.loadingMore === true"
                  data-ui="agent-workspace.log-more"
                  @click="loadMoreHistory"
                >
                  {{ AGENT_RUN_COPY.moreHistory }}
                </GcButton>
              </div>
              <pre data-ui="agent-workspace.console.lines">{{ consoleLines }}</pre>
            </section>
          </GcIsland>
        </div>
        <GcIsland
          v-if="surface === 'map'"
          class="agents-map"
          data-ui="agent-workspace.map"
        >
          <div class="agents-panel-head">
            <div>
              <h3>
                {{ AGENT_WORKBENCH_COPY.mapTitle }}
              </h3>
              <p>
                {{ AGENT_WORKBENCH_COPY.mapInstructions }}
              </p>
            </div>
            <div class="agents-map-tools">
              <button
                type="button"
                :aria-label="AGENT_WORKBENCH_COPY.zoomOut"
                @click="zoomMap(-1)"
              >
                −
              </button>
              <span>
                {{ Math.round(mapZoom * 100) }}%
              </span>
              <button
                type="button"
                :aria-label="AGENT_WORKBENCH_COPY.zoomIn"
                @click="zoomMap(1)"
              >
                +
              </button>
              <button
                type="button"
                :aria-label="AGENT_WORKBENCH_COPY.resetMap"
                @click="resetMap"
              >
                ⌑
              </button>
            </div>
          </div>
          <GcEmptyState
            v-if="agentRuns.phase === 'repositoryUnavailable' || agentRuns.phase === 'error'"
            icon="warning"
            :line="AGENT_RUN_COPY.unavailable"
          />
          <div
            v-else
            class="agents-map-layout"
          >
            <div
              class="agents-map-canvas"
              data-ui="agent-workspace.map.nodes"
              @pointerdown="startMapDrag"
              @pointermove="moveMap"
              @pointerup="stopMapDrag"
              @pointercancel="stopMapDrag"
            >
              <div
                class="agents-map-plane"
                :style="{ transform: `translate(${mapX}px, ${mapY}px) scale(${mapZoom})` }"
              >
                <svg
                  class="agents-map-wires"
                  :width="AGENT_MAP_NODE_GAP.canvasWidth"
                  :height="AGENT_MAP_NODE_GAP.top + (Math.max(mapRuns.length, mapOwners.length) + 1) * AGENT_MAP_NODE_GAP.row"
                  aria-hidden="true"
                >
                  <path
                    v-for="(edge, index) in mapEdges"
                    :key="index"
                    :d="`M ${edge.fromX} ${edge.fromY} C ${(edge.fromX + edge.toX) / 2} ${edge.fromY}, ${(edge.fromX + edge.toX) / 2} ${edge.toY}, ${edge.toX} ${edge.toY}`"
                  />
                </svg>
                <div
                  class="agents-map-node repo"
                  :style="{ top: `${AGENT_MAP_NODE_GAP.top}px` }"
                >
                  <small>
                    {{ AGENT_WORKSPACE_COPY.repository }}
                  </small>
                  <strong>
                    {{ repository.repoPath === null ? AGENT_WORKBENCH_COPY.unknown : visibleRepositoryText(repository.repoPath) }}
                  </strong>
                </div>
                <div
                  v-for="entry in mapOwners"
                  :key="entry.owner.worktree.path"
                  class="agents-map-node worktree"
                  :style="{ left: `${entry.x}px`, top: `${entry.y}px` }"
                >
                  <small>
                    {{ AGENT_WORKSPACE_COPY.worktree }} · {{ entry.owner.availability }}
                  </small>
                  <strong>
                    {{ visibleRepositoryText(entry.owner.worktree.path) }}
                  </strong>
                </div>
                <button
                  v-for="entry in mapRuns"
                  :key="entry.run.runId"
                  type="button"
                  class="agents-map-node run"
                  :class="{ selected: selectedRunId === entry.run.runId }"
                  :style="{ left: `${entry.x}px`, top: `${entry.y}px` }"
                  @click="selectRun(entry.run.runId)"
                >
                  <small>
                    {{ AGENT_WORKSPACE_COPY.run }} · {{ entry.run.state }}
                  </small>
                  <strong>
                    {{ runTitle(entry.run) }}
                  </strong>
                  <span>
                    {{ entry.run.runId }}
                  </span>
                </button>
              </div>
            </div>
            <aside class="agents-map-inspector">
              <h4>
                {{ AGENT_WORKBENCH_COPY.mapInspector }}
              </h4>
              <template v-if="selectedRun">
                <span
                  class="agents-state"
                  :data-state="selectedRun.state"
                >
                  {{ selectedRun.state }}
                </span>
                <h3>
                  {{ runTitle(selectedRun) }}
                </h3>
                <p>
                  {{ selectedRun.runId }}
                </p>
                <p>
                  {{ selectedRun.worktreePath === null ? AGENT_WORKSPACE_COPY.noWorktree : visibleRepositoryText(selectedRun.worktreePath) }}
                </p>
                <GcEmptyState
                  v-if="history.phase === 'loading'"
                  icon="spinner"
                  :line="AGENT_WORKSPACE_COPY.loading"
                />
                <GcEmptyState
                  v-else-if="history.phase === 'unavailable'"
                  icon="warning"
                  :line="AGENT_WORKSPACE_COPY.unavailable"
                />
                <GcEmptyState
                  v-else-if="history.phase === 'error'"
                  icon="warning"
                  :line="AGENT_WORKSPACE_COPY.failed"
                />
                <p v-else-if="detail && detail.worktreeAvailability !== 'available' && detail.worktreeAvailability !== 'none'">
                  {{ AGENT_WORKSPACE_COPY.worktreeAvailability[detail.worktreeAvailability] }}
                </p>
                <GcButton
                  size="row"
                  @click="openSelectedInWorkbench"
                >
                  {{ AGENT_WORKBENCH_COPY.openWorkbench }}
                </GcButton>
              </template>
              <GcEmptyState
                v-else-if="selectedRunUnavailable"
                icon="warning"
                :line="AGENT_WORKSPACE_COPY.selectedRunUnavailable"
              />
              <GcEmptyState
                v-else-if="selectedRunId !== null"
                icon="spinner"
                :line="AGENT_WORKSPACE_COPY.loading"
              />
              <p v-else>{{ AGENT_WORKBENCH_COPY.selectRun }}</p>
            </aside>
          </div>
        </GcIsland>
        <div
          v-if="surface === 'metrics'"
          class="agents-page"
          data-ui="agent-workspace.metrics"
        >
          <div class="agents-panel-head">
            <div>
              <h3>
                {{ AGENT_WORKBENCH_COPY.metricsTitle }}
              </h3>
              <p>
                {{ AGENT_WORKSPACE_COPY.title }}
              </p>
            </div>
          </div>
          <GcEmptyState
            v-if="agentRuns.phase !== 'ready'"
            icon="warning"
            :line="AGENT_RUN_COPY.unavailable"
          />
          <div
            v-else-if="runStats?.state !== 'repositoryUnavailable'"
            class="agents-stats"
          >
            <GcCard>
              <small>
                {{ AGENT_WORKBENCH_COPY.runLedger }}
              </small>
              <strong>
                {{ runList.length }}
              </strong>
            </GcCard>
            <GcCard>
              <small>
                {{ AGENT_RUN_COPY.groups.running }}
              </small>
              <strong>
                {{ runningCount }}
              </strong>
            </GcCard>
            <GcCard>
              <small>
                {{ AGENT_WORKBENCH_COPY.attention }}
              </small>
              <strong>
                {{ attentionCount }}
              </strong>
            </GcCard>
            <GcCard>
              <small>
                {{ AGENT_RUN_COPY.groups.queued }}
              </small>
              <strong>
                {{ queuedCount }}
              </strong>
            </GcCard>
          </div>
          <div
            v-if="agentRuns.phase === 'ready'"
            class="agents-metrics-columns"
          >
            <GcCard
              v-if="runStats?.state === 'ready'"
              class="agents-metric-card"
              data-ui="agent-workspace.metrics.types"
            >
              <h4>{{ AGENT_WORKBENCH_COPY.typeStatistics }}</h4>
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
                <span>{{ AGENT_WORKBENCH_COPY.inputTokens }}: {{ entry.inputTokens ?? AGENT_WORKBENCH_COPY.tokensUnavailable }}</span>
                <span>{{ AGENT_WORKBENCH_COPY.outputTokens }}: {{ entry.outputTokens ?? AGENT_WORKBENCH_COPY.tokensUnavailable }}</span>
                <span>{{ AGENT_WORKBENCH_COPY.cachedInputTokens }}: {{ entry.cachedInputTokens ?? AGENT_WORKBENCH_COPY.tokensUnavailable }}</span>
                <span>{{ AGENT_WORKBENCH_COPY.cacheCreationInputTokens }}: {{ entry.cacheCreationInputTokens ?? AGENT_WORKBENCH_COPY.tokensUnavailable }}</span>
                <span>{{ entry.measuredUsageCount }} / {{ entry.runCount }} {{ AGENT_WORKBENCH_COPY.reportedUsageRuns }}</span>
                <span>{{ AGENT_WORKBENCH_COPY.reportedCost }}:
                  {{ agentCost(entry.costMicrosUsd) }}
                  <template v-if="entry.measuredCostCount > 0">({{ entry.measuredCostCount }} / {{ entry.runCount }} {{ AGENT_WORKBENCH_COPY.reportedAmountRuns }})</template>
                </span>
              </div>
              <p v-if="runStats.value.byAgentType.length === 0">{{ AGENT_WORKBENCH_COPY.statsEmpty }}</p>
            </GcCard>
            <GcCard
              v-else-if="runStats?.state === 'repositoryUnavailable'"
              class="agents-metric-card"
              data-ui="agent-workspace.metrics.types-unavailable"
            >
              {{ AGENT_WORKBENCH_COPY.statsUnavailable }}
            </GcCard>
            <GcCard
              v-else-if="runStatsFailed"
              class="agents-metric-card"
              data-ui="agent-workspace.metrics.types-error"
            >
              {{ AGENT_WORKBENCH_COPY.statsFailed }}
            </GcCard>
            <GcCard v-if="runStats?.state !== 'repositoryUnavailable'" class="agents-metric-card">
              <h4>
                {{ AGENT_WORKBENCH_COPY.whereWorkRan }}
              </h4>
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
                  <span :style="{ width: `${runList.length === 0 ? 0 : entry.count / runList.length * 100}%` }" />
                </div>
              </div>
              <p v-if="metricIsolation.length === 0">
                {{ AGENT_WORKBENCH_COPY.noRuns }}
              </p>
            </GcCard>
            <GcCard v-if="runStats?.state !== 'repositoryUnavailable'" class="agents-metric-card">
              <h4>
                {{ AGENT_WORKBENCH_COPY.throughput }}
              </h4>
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
                  <span :style="{ width: `${runList.length === 0 ? 0 : entry[1] / runList.length * 100}%` }" />
                </div>
              </div>
              <p v-if="metricThroughput.length === 0">
                {{ AGENT_WORKBENCH_COPY.noRuns }}
              </p>
            </GcCard>
          </div>
          <GcCard
            v-if="detail && runStats?.state !== 'repositoryUnavailable'"
            class="agents-metric-card"
            data-ui="agent-workspace.metrics.inspector"
          >
            <h4>
              {{ selectedRunId }}
            </h4>
            <dl
              class="agents-metric-values"
              data-ui="agent-workspace.metrics.values"
            >
              <div>
                <dt>
                  {{ AGENT_WORKSPACE_COPY.lifecycle }}
                </dt>
                <dd>
                  {{ detail.run.state }}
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
                  {{ AGENT_WORKSPACE_COPY.failedSteps }}
                </dt>
                <dd>
                  {{ failedSteps }}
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
          </GcCard>
          <GcCard
            v-else-if="selectedRunId !== null && runStats?.state !== 'repositoryUnavailable'"
            class="agents-metric-card"
            data-ui="agent-workspace.metrics.inspector"
          >
            <h4>{{ selectedRunId }}</h4>
            <GcEmptyState
              v-if="selectedRunUnavailable || history.phase === 'unavailable'"
              icon="warning"
              :line="selectedRunUnavailable ? AGENT_WORKSPACE_COPY.selectedRunUnavailable : AGENT_WORKSPACE_COPY.unavailable"
            />
            <GcEmptyState
              v-else-if="history.phase === 'error'"
              icon="warning"
              :line="AGENT_WORKSPACE_COPY.failed"
            />
            <GcEmptyState v-else icon="spinner" :line="AGENT_WORKSPACE_COPY.loading" />
          </GcCard>
        </div>
        <GcIsland
          v-if="surface === 'flows'"
          class="agents-flows"
          data-ui="agent-workspace.flows"
        >
          <div class="agents-panel-head">
            <div>
              <h3>
                {{ AGENT_WORKBENCH_COPY.flowExecutions }}
              </h3>
              <p>
                {{ AGENT_WORKBENCH_COPY.definitionsUnavailable }}
              </p>
            </div>
            <nav class="agents-flow-tabs">
              <button
                type="button"
                :aria-pressed="!flowDesignerOpen"
                data-ui="agent-workspace.flow.execution"
                @click="flowDesignerOpen = false"
              >
                {{ AGENT_WORKBENCH_COPY.execution }}
              </button>
              <button
                type="button"
                :aria-pressed="flowDesignerOpen"
                data-ui="agent-workspace.flow.designer"
                @click="flowDesignerOpen = true"
              >
                {{ AGENT_WORKBENCH_COPY.designer }}
              </button>
            </nav>
          </div>
          <div
            class="agents-flows-body"
          >
            <aside class="agents-flow-list">
              <h4>
                {{ AGENT_WORKBENCH_COPY.runLedger }}
              </h4>
              <button
                v-for="run in runList"
                :key="run.runId"
                type="button"
                :class="{ selected: selectedRunId === run.runId }"
                @click="selectRun(run.runId)"
              >
                {{ runTitle(run) }}
                <small>
                  {{ run.runId }}
                </small>
              </button>
              <p v-if="runList.length === 0">
                {{ agentRuns.phase === 'ready' ? AGENT_WORKBENCH_COPY.noRuns : AGENT_RUN_COPY.unavailable }}
              </p>
            </aside>
            <div class="agents-flow-main">
              <h4>
                {{ flowDesignerOpen ? AGENT_WORKBENCH_COPY.designer : AGENT_WORKBENCH_COPY.recordedPath }}
              </h4>
              <GcButton
                v-if="selectedRun"
                size="row"
                data-ui="agent-workspace.flows.open-workbench"
                @click="openSelectedInWorkbench"
              >
                {{ AGENT_WORKBENCH_COPY.openWorkbench }}
              </GcButton>
              <GcEmptyState
                v-if="flowDesignerOpen"
                data-ui="agent-workspace.flows.definitions-unavailable"
                icon="warning"
                :line="AGENT_WORKBENCH_COPY.definitionsUnavailable"
              />
              <template v-else-if="detail">
                <ol
                  v-if="detail.steps.length > 0"
                  class="agents-flow-steps"
                  data-ui="agent-workspace.flows.steps"
                >
                  <li
                    v-for="step in detail.steps"
                    :key="step.sequence"
                  >
                    <span>
                      {{ step.sequence }}
                    </span>
                    <div>
                      <strong>
                        {{ step.kind }}
                      </strong>
                      <small>
                        {{ step.kind }} · {{ step.runState }} · {{ step.state }}
                      </small>
                    </div>
                  </li>
                </ol>
                <p v-else>
                  {{ AGENT_WORKSPACE_COPY.noFlow }}
                </p>
                <p v-if="detail.nextStepSequence !== null">
                  {{ AGENT_WORKSPACE_COPY.moreRecords }}
                </p>
              </template>
              <GcEmptyState
                v-else-if="selectedRunUnavailable || history.phase === 'unavailable'"
                icon="warning"
                :line="selectedRunUnavailable ? AGENT_WORKSPACE_COPY.selectedRunUnavailable : AGENT_WORKSPACE_COPY.unavailable"
              />
              <GcEmptyState
                v-else-if="history.phase === 'error'"
                icon="warning"
                :line="AGENT_WORKSPACE_COPY.failed"
              />
              <GcEmptyState
                v-else-if="selectedRunId !== null"
                icon="spinner"
                :line="AGENT_WORKSPACE_COPY.loading"
              />
              <p v-else>{{ AGENT_WORKBENCH_COPY.selectRun }}</p>
              <section
                v-if="!flowDesignerOpen"
                class="agents-receipts"
              >
                <h4>
                  {{ AGENT_WORKSPACE_COPY.workspaceReceipts }}
                </h4>
                <p>
                  {{ AGENT_WORKSPACE_COPY.workspaceReceiptsScope }}
                </p>
                <p v-if="agentBus.phase === 'loading'">
                  {{ AGENT_WORKSPACE_COPY.receiptsLoading }}
                </p>
                <p v-else-if="agentBus.phase !== 'ready'">
                  {{ AGENT_WORKSPACE_COPY.receiptsUnavailable }}
                </p>
                <p v-else-if="receipts.length === 0">
                  {{ AGENT_WORKSPACE_COPY.noReceipts }}
                </p>
                <ul
                  v-else
                  data-ui="agent-workspace.flows.receipts"
                >
                  <li
                    v-for="entry in receipts"
                    :key="entry.message.id"
                  >
                    {{ entry.message.threadId }} · {{ entry.message.kind }}
                    <span v-if="entry.delivery">
                      · {{ entry.delivery.recipient }} · {{ AGENT_BUS_COPY.deliveryState[entry.delivery.state] }}
                    </span>
                    <span
                      v-for="receipt in entry.receipts"
                      :key="receipt.id"
                    >
                      · {{ receipt.recipient }} · {{ AGENT_BUS_COPY.deliveryState[receipt.state] }}
                    </span>
                  </li>
                </ul>
              </section>
            </div>
          </div>
        </GcIsland>
      </div>
      <p
        v-if="authorMessage"
        class="agents-feedback"
        role="status"
      >
        {{ authorMessage }}
      </p>
      <p
        v-if="authorError && !taskModalOpen"
        class="agents-feedback"
        role="alert"
      >
        {{ authorError }}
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
          {{ AGENT_RUN_COPY.authorUnavailable }}
        </p>
        <template v-else>
          <label>
            {{ AGENT_RUN_COPY.publishTitle }}
            <input
              v-model="authorTitle"
              :maxlength="LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH"
              data-ui="agent-author.title"
            >
          </label>
          <label>
            {{ AGENT_RUN_COPY.authorInstructions }}
            <textarea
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
        <p
          v-if="authorError"
          role="alert"
        >
          {{ authorError }}
        </p>
      </div>
    </GcModal>
  </div>
</template>

<style scoped>
.agents-view { height: 100%; min-height: 0; font-size: calc(var(--gc-size-12) + var(--gc-ui-font-offset)); color: var(--gc-tx); }
.agents-workspace { display: flex; flex-direction: column; height: 100%; min-height: 0; gap: var(--gc-island-gap); }
.agents-header { display: flex; align-items: center; justify-content: space-between; gap: var(--gc-size-12); min-height: var(--gc-size-48); }
.agents-heading, .agents-header-actions { display: flex; align-items: center; gap: var(--gc-size-12); min-width: 0; }
.agents-heading h2 { font-size: calc(var(--gc-size-16) + var(--gc-ui-font-offset)); font-weight: 650; }
.agents-repository { max-width: var(--gc-size-260); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); padding: var(--gc-size-3) var(--gc-size-8); color: var(--gc-ac2); }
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
.agents-rail-header input, .agents-console-filter input, .agents-task-modal input, .agents-task-modal textarea { width: 100%; min-width: 0; border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); background: var(--gc-elev); color: var(--gc-tx); padding: var(--gc-size-6) var(--gc-size-8); }
.agents-rail-list { flex: 1; min-height: 0; overflow: auto; padding: var(--gc-size-8); }
.agents-rail-state { padding: var(--gc-size-12); color: var(--gc-tx2); }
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
.agents-ownership-toggle { width: 100%; display: flex; justify-content: space-between; padding: var(--gc-size-4); }
.agents-ownership { padding: var(--gc-size-8); overflow-wrap: anywhere; }
.agents-ownership li { display: grid; gap: var(--gc-size-4); border-top: var(--gc-size-1) solid var(--gc-bd); padding: var(--gc-size-8) 0; }
.agents-main { display: flex; flex: 1; flex-direction: column; min-width: 0; min-height: 0; overflow: hidden; }
.agents-detail { flex: 1; min-height: 0; overflow: auto; padding: var(--gc-size-16); }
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
.agents-meter-row { display: grid; grid-template-columns: 1fr auto; gap: var(--gc-size-4); margin: var(--gc-size-8) 0; }
.agents-meter { width: 100%; height: var(--gc-size-4); background: var(--gc-bd); border-radius: var(--gc-size-4); align-self: end; }
.agents-meter-row .agents-meter { grid-column: 1 / -1; }
.agents-meter span { display: block; height: 100%; background: var(--gc-ac); border-radius: inherit; }
.agents-metric-values { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: var(--gc-size-12); }
.agents-metric-values dt { color: var(--gc-tx3); }
.agents-metric-values dd { font-weight: 650; }
.agents-flow-list { width: var(--gc-size-260); padding: var(--gc-size-12); border-right: var(--gc-size-1) solid var(--gc-bd); overflow: auto; }
.agents-flow-list button { display: grid; gap: var(--gc-size-4); width: 100%; text-align: left; padding: var(--gc-size-8); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-4); margin-bottom: var(--gc-size-6); }
.agents-flow-list button.selected { border-color: var(--gc-ac); background: var(--gc-acbg); }
.agents-flow-list small { color: var(--gc-tx3); }
.agents-flow-main { flex: 1; min-width: 0; padding: var(--gc-size-16); overflow: auto; }
.agents-flow-steps { display: flex; align-items: stretch; gap: var(--gc-size-12); overflow: auto; padding-bottom: var(--gc-size-12); }
.agents-flow-steps li { position: relative; display: flex; align-items: center; gap: var(--gc-size-8); min-width: var(--gc-size-180); border: var(--gc-size-1) solid var(--gc-bd); border-radius: var(--gc-size-8); background: var(--gc-elev); padding: var(--gc-size-12); }
.agents-flow-steps li:not(:last-child)::after { position: absolute; content: ''; width: var(--gc-size-12); height: var(--gc-size-2); right: calc(-1 * var(--gc-size-13)); top: 50%; background: var(--gc-ac); }
.agents-flow-steps li > span { display: grid; place-items: center; width: var(--gc-size-24); height: var(--gc-size-24); border-radius: 50%; background: var(--gc-acbg); color: var(--gc-ac2); }
.agents-flow-steps small { display: block; color: var(--gc-tx3); }
.agents-receipts { border-top: var(--gc-size-1) solid var(--gc-bd); padding-top: var(--gc-size-16); }
.agents-receipts p, .agents-receipts li { margin: var(--gc-size-6) 0; color: var(--gc-tx2); }
.agents-task-modal { display: grid; gap: var(--gc-size-12); min-width: var(--gc-size-392); }
.agents-task-modal label { display: grid; gap: var(--gc-size-4); }
.agents-task-modal textarea { min-height: var(--gc-size-140); }
.agents-feedback { color: var(--gc-tx2); }
@media (max-width: 900px) { .agents-rail { flex-basis: var(--gc-size-210); } .agents-header { align-items: flex-start; flex-direction: column; } .agents-facts, .agents-stats, .agents-metric-values { grid-template-columns: repeat(2, minmax(0, 1fr)); } .agents-metrics-columns { grid-template-columns: 1fr; } }
</style>
