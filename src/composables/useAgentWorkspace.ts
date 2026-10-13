import type GcAgentHistoryPanel from '@/components/organisms/GcAgentHistoryPanel.vue'
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { startAgentRun, getAgentAuthorArtifact, getAgentRunDetail, getAgentRunStats, readAgentArtifactChunk } from '@/api/agentRuns'
import { getFlowExecutionForRun } from '@/api/flows'
import type { AgentMapFlowExecution } from '@/composables/useAgentMap'
import type { NodeCanvasState } from '@/types/nodeCanvas'
import {
  AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES, AGENT_AUTHOR_RUN_ID_PATTERN,
  AGENT_AUTHOR_TASK_PREFIX, AGENT_DATE_KEY_LENGTH, AGENT_RUN_COPY,
  AGENT_HISTORY_CHUNK_MAX_BYTES, AGENT_HISTORY_MAX_ARTIFACT_BYTES, AGENT_LOG_ARTIFACT_KIND,
  AGENT_RUN_OUTPUT_ARTIFACT_KIND_PREFIX,
  AGENT_EGRESS_DENIAL_ARTIFACT_KIND, AGENT_EGRESS_DENIAL_COPY,
  AGENT_EGRESS_DENIAL_MAX_BYTES, AGENT_EGRESS_HOST_PATTERN,
  AGENT_RUN_SHORT_ID_LENGTH,
  AGENT_WORKSPACE_COPY,
  AGENT_WORKBENCH_COPY, agentRunGroup, AGENT_METRICS_DAY_LIMIT,
  AGENT_STATS_USD_MICROS, AGENT_STATS_USD_FRACTION_DIGITS,
  AGENT_MAP_LINK_LIMIT,
} from '@/constants/agentRuns'
import type { AgentWorkspaceSurface } from '@/constants/agentRuns'
import { LOCAL_PULL_REQUEST_OPEN_JOB_PREFIX, LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH } from '@/constants/localPullRequests'
import { ephemeralJobId } from '@/utils/jobId'
import { REPOSITORY_UNAVAILABLE_ERROR_CODES } from '@/constants/repositoryRefresh'
import { useLocalPullRequestsStore } from '@/stores/localPullRequests'
import { useRepositoryNavigation } from '@/composables/useRepositoryNavigation'
import { useAgentRunsStore } from '@/stores/agentRuns'
import { useAgentBusStore } from '@/stores/agentBus'
import { TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { errorMessage } from '@/utils/ipcError'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { useRepositoryStore } from '@/stores/repository'
import { useShellStore } from '@/stores/shell'
import { useIssueFlowDraftStore } from '@/stores/issueFlowDraft'
import { useWorkspaceStore } from '@/stores/workspace'
import { visibleRepositoryText } from '@/utils/visibleRepositoryText'
import { errorMessage } from '@/utils/ipcError'
import { commands } from '@/api/ipcCommands'
import type { AgentRunAction } from '@/stores/agentRuns'

import type { AgentRun, AgentRunDetail, AgentRunId, FlowExecution, RepositoryAgentRunStatsOutcome } from '@/types/generated/bindings'

export function useAgentWorkspace() {
const repository = useRepositoryStore()
const agentRuns = useAgentRunsStore()
const agentBus = useAgentBusStore()
const backgroundTasks = useBackgroundTasksStore()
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
const originRepositoryPath = originTab?.kind === 'repository' ? originTab.repoPath : repository.repoPath
const returnAvailable = computed(() => {
  const tab = originTabId === null ? null : workspace.tabFor(originTabId)
  if (tab === null || tab.kind !== 'repository' || !tab.available || originSurface === null) return false
  const state = repository.resolveTab(tab.id)?.state
  if (state === undefined || state.repoPath !== tab.repoPath || state.loadState === 'error') return false
  return state.refreshState !== 'error' || state.refreshError === null
    || !REPOSITORY_UNAVAILABLE_ERROR_CODES.has(state.refreshError.code)
})
const returnUnavailable = computed(() => hadRepository && !returnAvailable.value)
watch(returnUnavailable, unavailable => {
  if (unavailable && originRepositoryPath !== null) backgroundTasks.warn({ kind: 'agentRuns', repoPath: originRepositoryPath,
    subject: AGENT_WORKSPACE_COPY.title, identityKey: 'return' }, AGENT_WORKSPACE_COPY.repositoryUnavailable(visibleRepositoryText(originRepositoryPath)))
}, { immediate: true })
watch(() => agentRuns.phase, phase => {
  if (phase === 'repositoryUnavailable') backgroundTasks.warn({ kind: 'agentRuns',
    repoPath: repository.repoPath, subject: AGENT_RUN_COPY.title, identityKey: 'load' }, AGENT_RUN_COPY.unavailable)
  if (phase === 'authorization') backgroundTasks.warn({ kind: 'agentRuns',
    repoPath: repository.repoPath, subject: AGENT_RUN_COPY.title, identityKey: 'load' }, AGENT_RUN_COPY.authorization)
}, { immediate: true })
const viewElement = ref<HTMLElement | null>(null)
const selectedRunId = ref<AgentRunId | null>(shell.agentRunTarget)
shell.agentRunTarget = null
const issueFlowDraft = useIssueFlowDraftStore()
const surface = ref<AgentWorkspaceSurface>(issueFlowDraft.draft === null ? 'workbench' : 'flows')
watch(() => issueFlowDraft.draft, value => { if (value !== null) surface.value = 'flows' })
const showFlowRun = ref(false)
const selectedFlowExecutionId = ref<string | null>(null)
const flowLinks = ref<Record<string, FlowExecution>>({})
const flowMapUnavailable = ref(false)
let flowMapGeneration = 0
const detailTab = ref<'overview' | 'timeline' | 'events' | 'messages' | 'tools'>('overview')
const runQuery = ref('')
const taskModalOpen = ref(false)
const ownershipOpen = ref(false)
const worktreeOpenError = ref<string | null>(null)
const mapFlows = computed<AgentMapFlowExecution[]>(() => {
  const executions = new Map<string, FlowExecution>()
  for (const execution of Object.values(flowLinks.value)) executions.set(execution.id, execution)
  return [...executions.values()].map(execution => {
    const state: NodeCanvasState = execution.state === 'running' ? 'running'
      : execution.state.startsWith('waiting_') ? 'waiting'
        : execution.state === 'completed' ? 'done'
          : execution.state === 'unavailable' || execution.state === 'rejected' ? 'failed' : 'attention'
    return {
      id: execution.id,
      label: visibleRepositoryText(execution.definition.name),
      state,
      runIds: execution.nodes.flatMap(node => node.agentRunIds),
      targetBranch: visibleRepositoryText(execution.package.targetBranch),
    }
  })
})
const history = ref<{ phase: 'loading' | 'ready' | 'unavailable' | 'error'; detail: AgentRunDetail | null }>({ phase: 'loading', detail: null })
const historyPanel = ref<InstanceType<typeof GcAgentHistoryPanel> | null>(null)
const runStats = ref<RepositoryAgentRunStatsOutcome | null>(null)
let runStatsGeneration = 0
const agentCostFormatter = new Intl.NumberFormat(undefined, {
  style: 'currency', currency: 'USD', maximumFractionDigits: AGENT_STATS_USD_FRACTION_DIGITS,
})

function agentCost(costMicrosUsd: number | null): string {
  return costMicrosUsd === null ? ''
    : agentCostFormatter.format(costMicrosUsd / AGENT_STATS_USD_MICROS)
}
const selectedRun = computed(() => agentRuns.phase !== 'ready' || selectedRunId.value === null || repository.repoPath === null
  || agentRuns.repositoryPath !== repository.repoPath ? null : agentRuns.runs[selectedRunId.value] ?? null)
const selectedRunUnavailable = computed(() => selectedRunId.value !== null
  && agentRuns.phase !== 'loading' && selectedRun.value === null)
const detail = computed(() => history.value.phase === 'ready' && selectedRun.value !== null ? history.value.detail : null)
let egressGeneration = 0
const partialHistory = computed(() => detail.value !== null
  && (detail.value.nextStepSequence !== null || detail.value.nextArtifactId !== null))
const recordedLog = ref<{ phase: 'loading' | 'ready' | 'unavailable'; text: string }>({ phase: 'loading', text: '' })
watch([selectedRunId, () => recordedLog.value.phase, partialHistory], ([runId, phase, partial]) => {
  if (runId === null) return
  if (phase === 'unavailable') backgroundTasks.recordFailure({ kind: 'agentRuns', repoPath: repository.repoPath,
    subject: AGENT_WORKBENCH_COPY.source, identityKey: `${runId}:log` }, AGENT_WORKBENCH_COPY.logUnavailable, null)
  if (partial) backgroundTasks.warn({ kind: 'agentRuns', repoPath: repository.repoPath,
    subject: AGENT_WORKBENCH_COPY.source, identityKey: `${runId}:partial` }, AGENT_WORKBENCH_COPY.logPartial)
})
let logGeneration = 0
const completedSteps = computed(() => detail.value?.steps.filter(step => step.state === 'succeeded').length ?? 0)
const artifactBytes = computed(() => detail.value?.artifacts.reduce((total, artifact) => total + artifact.sizeBytes, 0) ?? 0)
const runList = computed(() => agentRuns.phase === 'ready'
  ? Object.values(agentRuns.runs).sort((a, b) => b.createdAtMs - a.createdAtMs) : [])
const matchingRuns = computed(() => {
  const query = runQuery.value.trim().toLocaleLowerCase()
  return query.length === 0 ? runList.value : runList.value.filter(run =>
    [runTitle(run), run.runId, run.kind, run.state, run.worktreePath, run.provider, run.ticketRef]
      .some(value => value?.toLocaleLowerCase().includes(query)))
})
const runningCount = computed(() => agentRuns.groupedRuns.running.length)
const queuedCount = computed(() => agentRuns.groupedRuns.queued.length)
const attentionCount = computed(() => agentRuns.groupedRuns.waiting.length + agentRuns.groupedRuns.blocked.length + agentRuns.groupedRuns.failed.length)
function isolationLabel(isolation: AgentRun['actualIsolation']): string {
  return isolation === 'osSandbox' ? AGENT_WORKBENCH_COPY.osSandboxIsolation
    : isolation ?? ''
}
const currentStep = computed(() => detail.value?.steps.at(-1) ?? null)
const latestUpdateText = computed(() => {
  const step = currentStep.value
  if (step !== null) return `${step.kind} · ${step.state}`
  return partialHistory.value ? AGENT_WORKBENCH_COPY.noUpdateLoaded : AGENT_WORKBENCH_COPY.noUpdate
})
watch(() => [surface.value, repository.repoPath, runList.value.map(run => run.runId).join('|')], async () => {
  const generation = ++flowMapGeneration
  flowLinks.value = {}
  flowMapUnavailable.value = false
  if (surface.value !== 'map' || repository.repoPath === null || agentRuns.phase !== 'ready') return
  if (runList.value.length > AGENT_MAP_LINK_LIMIT) {
    flowMapUnavailable.value = true
    return
  }
  try {
    const linked = await Promise.all(runList.value.map(async run => ({ runId: run.runId, execution: await getFlowExecutionForRun(run.runId) })))
    if (generation !== flowMapGeneration) return
    flowLinks.value = Object.fromEntries(linked.filter(item => item.execution !== null)
      .map(item => [item.runId, item.execution as FlowExecution]))
  } catch {
    if (generation === flowMapGeneration) flowMapUnavailable.value = true
  }
}, { immediate: true })
const metricIsolation = computed(() => {
  const counts = new Map<string, number>()
  for (const run of runList.value) {
    const label = isolationLabel(run.actualIsolation ?? run.requiredIsolation)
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
const osSandboxOptIn = ref(false)
watch(osSandboxOptIn, enabled => {
  if (enabled) backgroundTasks.warn({ kind: 'component-progress', repoPath: repository.repoPath,
    subject: AGENT_RUN_COPY.publishTitle, identityKey: 'os-sandbox' }, AGENT_RUN_COPY.osSandboxFallbackWarning)
})
const publishPending = ref<AgentRunId | null>(null)
const authorMessage = ref<string | null>(null)

async function loadOsSandboxOptIn(path: string): Promise<void> {
  try {
    const result = await commands.getRepositorySettings(path)
    if (repository.repoPath === path && result.status === 'ok') {
      osSandboxOptIn.value = result.data.osSandboxAgentsEnabled
    }
  } catch {
    if (repository.repoPath === path) osSandboxOptIn.value = false
  }
}

watch(() => repository.repoPath, path => {
  osSandboxOptIn.value = false
  if (path !== null) void loadOsSandboxOptIn(path)
  if (!firstRepository && path !== null) selectRun(null)
  firstRepository = false
  worktreeOpenError.value = null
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
    if (selectedSurface !== 'metrics' || path === null || phase !== 'ready') return
    void backgroundTasks.track({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'agentRuns', repoPath: path, subject: AGENT_WORKBENCH_COPY.typeStatistics }, async () => {
      try {
        const outcome = await getAgentRunStats(path)
        if (generation === runStatsGeneration && repository.repoPath === path) runStats.value = outcome
      } catch {
        if (generation === runStatsGeneration && repository.repoPath === path) {
          backgroundTasks.recordFailure({ kind: 'agentRuns', repoPath: path,
            subject: AGENT_WORKBENCH_COPY.typeStatistics, identityKey: AGENT_WORKBENCH_COPY.typeStatistics }, AGENT_WORKBENCH_COPY.statsFailed, null)
        }
      }
    }, { outcome: () => TASK_SETTLED })
  }, { immediate: true })
watch(detail, value => {
  void loadRecordedLog(value)
  void loadEgressDenials(value)
}, { immediate: true })
watch(runList, runs => {
  const first = runs[0]
  if (selectedRunId.value === null && first !== undefined) selectRun(first.runId)
})
watch(() => shell.agentRunTarget, runId => {
  if (runId === null) return
  selectRun(runId)
  shell.agentRunTarget = null
})
onBeforeUnmount(() => { logGeneration += 1; egressGeneration += 1; runStatsGeneration += 1; agentRuns.stop() })

async function loadEgressDenials(value: AgentRunDetail | null): Promise<void> {
  const generation = ++egressGeneration
  if (value === null) return
  const runId = value.run.runId
  for (const denial of value.egressDenials ?? []) {
    backgroundTasks.warn({ kind: 'agentRuns', repoPath: repository.repoPath, subject: AGENT_EGRESS_DENIAL_COPY.title,
      identityKey: `${runId}:${denial.host}:${denial.port}:${denial.reason}`,
      detail: `${denial.host}${denial.port === null ? '' : `:${denial.port}`}` },
    AGENT_EGRESS_DENIAL_COPY.reasons[denial.reason])
  }
  if ((value.egressDenialOverflow ?? 0) > 0) backgroundTasks.warn({ kind: 'agentRuns', repoPath: repository.repoPath,
    subject: AGENT_EGRESS_DENIAL_COPY.title, identityKey: `${runId}:overflow` },
  AGENT_EGRESS_DENIAL_COPY.overflow(value.egressDenialOverflow ?? 0))
  let page = value
  let afterStepSequence = page.nextStepSequence ?? page.steps.at(-1)?.sequence ?? null
  while (true) {
    const artifacts = page.artifacts.filter(artifact => artifact.kind === AGENT_EGRESS_DENIAL_ARTIFACT_KIND)
    for (const artifact of artifacts) {
      try {
        if (artifact.sizeBytes > AGENT_EGRESS_DENIAL_MAX_BYTES) throw new RangeError(AGENT_EGRESS_DENIAL_COPY.unavailable)
        const chunk = await readAgentArtifactChunk(artifact.id, 0, AGENT_EGRESS_DENIAL_MAX_BYTES)
        if (!chunk.eof || chunk.bytes.length !== artifact.sizeBytes) throw new RangeError(AGENT_EGRESS_DENIAL_COPY.unavailable)
        const record: unknown = JSON.parse(new TextDecoder('utf-8', { fatal: true }).decode(new Uint8Array(chunk.bytes)))
        if (typeof record !== 'object' || record === null || Array.isArray(record)) throw new RangeError(AGENT_EGRESS_DENIAL_COPY.unavailable)
        const host = (record as Record<string, unknown>).host
        const reason = (record as Record<string, unknown>).reason
        if (typeof host !== 'string' || !AGENT_EGRESS_HOST_PATTERN.test(host)
          || typeof reason !== 'string' || !Object.hasOwn(AGENT_EGRESS_DENIAL_COPY.reasons, reason)) {
          throw new RangeError(AGENT_EGRESS_DENIAL_COPY.unavailable)
        }
        if (generation !== egressGeneration) return
        backgroundTasks.warn({ kind: 'agentRuns', repoPath: repository.repoPath,
          subject: AGENT_EGRESS_DENIAL_COPY.title, identityKey: `${runId}:${host}:artifact:${reason}`,
          detail: host }, AGENT_EGRESS_DENIAL_COPY.reasons[reason as keyof typeof AGENT_EGRESS_DENIAL_COPY.reasons])
      } catch {
        if (generation !== egressGeneration) return
        backgroundTasks.warn({ kind: 'agentRuns', repoPath: repository.repoPath,
          subject: AGENT_EGRESS_DENIAL_COPY.title, identityKey: `${runId}:unavailable` }, AGENT_EGRESS_DENIAL_COPY.unavailable)
      }
    }
    const cursor = page.nextArtifactId
    if (cursor === null) return
    try {
      page = await getAgentRunDetail(value.run.runId, afterStepSequence, cursor)
      if (generation !== egressGeneration) return
      if (page.nextArtifactId !== null && (page.artifacts.length === 0 || page.nextArtifactId <= cursor)) {
        throw new RangeError(AGENT_EGRESS_DENIAL_COPY.unavailable)
      }
      afterStepSequence = page.nextStepSequence ?? afterStepSequence
    } catch {
      if (generation !== egressGeneration) return
      backgroundTasks.warn({ kind: 'agentRuns', repoPath: repository.repoPath,
        subject: AGENT_EGRESS_DENIAL_COPY.title, identityKey: `${runId}:unavailable` }, AGENT_EGRESS_DENIAL_COPY.unavailable)
      return
    }
  }
}

function loadAgentRuns(path: string): void {
  if (agentRuns.repositoryPath === path && (agentRuns.phase === 'loading' || agentRuns.phase === 'ready')) return
  void backgroundTasks.track({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'agentRuns', repoPath: path, subject: AGENT_RUN_COPY.loading }, () => agentRuns.open(path), {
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
  showFlowRun.value = false
  logGeneration += 1
  recordedLog.value = { phase: 'loading', text: '' }
  selectedRunId.value = runId
  detailTab.value = 'overview'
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

function runTitle(run: AgentRun): string {
  return run.displayName ?? AGENT_WORKBENCH_COPY.runTitle(
    AGENT_WORKBENCH_COPY.runKinds[run.kind], run.runId.slice(0, AGENT_RUN_SHORT_ID_LENGTH))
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
  showFlowRun.value = true
  selectedFlowExecutionId.value = null
  surface.value = 'flows'
}

function openMapFlowExecution(id: string): void {
  selectedFlowExecutionId.value = id
  showFlowRun.value = false
  surface.value = 'flows'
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
    backgroundTasks.recordFailure({ kind: 'agentRuns', repoPath: path,
      subject: AGENT_RUN_COPY.authorTitle, identityKey: 'title' }, AGENT_RUN_COPY.authorTitleTooLong, null)
    return
  }
  if (new TextEncoder().encode(task).length > AGENT_AUTHOR_INSTRUCTIONS_MAX_BYTES) {
    backgroundTasks.recordFailure({ kind: 'agentRuns', repoPath: path,
      subject: AGENT_RUN_COPY.authorTitle, identityKey: 'instructions' }, AGENT_RUN_COPY.authorInstructionsTooLong, null)
    return
  }
  authorPending.value = true
  authorMessage.value = null
  try {
    const status = await commands.getAgentSettingsStatus()
    if (status.status === 'error') throw status.error
    const isolation = status.data.effectiveBackend
    if (isolation === null) {
      backgroundTasks.warn({ kind: 'agentRuns', repoPath: path,
        subject: AGENT_RUN_COPY.authorTitle, identityKey: 'isolation' }, AGENT_RUN_COPY.authorIsolationUnavailable)
      return
    }
    await startAgentRun({
      runId: crypto.randomUUID().replace(AGENT_AUTHOR_RUN_ID_PATTERN, ''),
      repositoryPath: path,
      kind: 'author',
      taskRef: `${AGENT_AUTHOR_TASK_PREFIX}${branch.targetSha}:${title}`,
      displayName: null,
      provider: null,
      ticketRef: null,
      requiredIsolation: isolation,
      input: { instructions: task, contextRefs: [], providerModel: null, accountPin: null },
    })
    instructions.value = ''
    authorTitle.value = ''
    authorMessage.value = AGENT_RUN_COPY.authorStarted
    taskModalOpen.value = false
  } catch (error) {
    backgroundTasks.recordFailure({ kind: 'agentRuns', repoPath: path,
      subject: AGENT_RUN_COPY.authorTitle, identityKey: 'start',
      detail: errorMessage(error, AGENT_RUN_COPY.authorFailed) }, AGENT_RUN_COPY.authorFailed, {
      available: () => repository.repoPath === path && repository.localBranches.some(candidate => candidate.isHead)
        && authorTitle.value.trim().length > 0 && instructions.value.trim().length > 0 && !authorPending.value,
      run: () => { void startAuthor() },
    })
  } finally {
    authorPending.value = false
  }
}

async function publishAuthor(runId: AgentRunId): Promise<void> {
  const path = repository.repoPath
  if (path === null || publishPending.value !== null) return
  publishPending.value = runId
  authorMessage.value = null
  try {
    const artifact = await getAgentAuthorArtifact(runId)
    if (repository.repoPath !== path) return
    if (artifact.kind === 'Unavailable') {
      backgroundTasks.warn({ kind: 'agentRuns', repoPath: path,
        subject: AGENT_RUN_COPY.authorTitle, identityKey: `publish:${runId}` }, AGENT_RUN_COPY.publishUnavailable)
      return
    }
    const existingRequest = { repository_path: path, id: artifact.data.id }
    const existing = await commands.openLocalPullRequest(existingRequest,
      await ephemeralJobId(LOCAL_PULL_REQUEST_OPEN_JOB_PREFIX, [existingRequest]))
    if (existing.status === 'error' || existing.data.kind === 'Refused') {
      backgroundTasks.recordFailure({ kind: 'agentRuns', repoPath: path,
        subject: AGENT_RUN_COPY.authorTitle, identityKey: `publish:${runId}` }, AGENT_RUN_COPY.publishFailed, null)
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
      const reopened = await commands.openLocalPullRequest(existingRequest,
        await ephemeralJobId(LOCAL_PULL_REQUEST_OPEN_JOB_PREFIX, [existingRequest]))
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
      backgroundTasks.recordFailure({ kind: 'agentRuns', repoPath: path,
        subject: AGENT_RUN_COPY.authorTitle, identityKey: `publish:${runId}` }, AGENT_RUN_COPY.publishFailed, null)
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
    backgroundTasks.recordFailure({ kind: 'agentRuns', repoPath: path,
      subject: AGENT_RUN_COPY.authorTitle, identityKey: `publish:${runId}` }, AGENT_RUN_COPY.publishFailed, null)
  } finally {
    publishPending.value = null
  }
}

return {
  repository, agentRuns, agentBus, backgroundTasks, shell, workspace, viewElement,
  selectedRunId, surface, showFlowRun, selectedFlowExecutionId, flowMapUnavailable, mapFlows,
  detailTab, runQuery, taskModalOpen, ownershipOpen, history, historyPanel, runStats,
  selectedRun, selectedRunUnavailable, detail, partialHistory, recordedLog,
  completedSteps, artifactBytes, runList, matchingRuns, runningCount, queuedCount, attentionCount,
  currentStep, latestUpdateText, metricIsolation, metricThroughput, instructions, authorTitle,
  authorPending, publishPending, authorMessage, returnAvailable,
  agentCost, isolationLabel, retryAgentRuns, selectRun, loadMoreHistory, openSelectedInWorkbench,
  runTitle, runGroup, openSelectedWorktree, viewFlowExecution, openMapFlowExecution,
  returnFromWorkspace, act, startAuthor, publishAuthor,
}
}
