import { computed, ref } from 'vue'
import { defineStore } from 'pinia'

import {
  AgentRunApiError, cancelAgentRun, getAgentRun, getAgentRunDetail, getAgentRunReplay, getModelPoolObservability, listAgentRuns,
  listAgentWorktreeOwners, pauseAgentRun, resumeAgentRun, subscribeAgentRuns,
} from '@/api/agentRuns'
import { AGENT_RUN_ALREADY_ADMITTED_CODE, AGENT_RUN_COPY, AGENT_RUN_GROUPS, AGENT_RUN_MESSAGE_IDENTITY, AGENT_RUN_PAGE_LIMIT, agentRunFailureCode, agentRunFailureText, agentRunGroup } from '@/constants/agentRuns'
import { FLOW_COPY } from '@/constants/flows'
import { TASK_SETTLED, taskFailed, useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import { errorMessage, ipcErrorCode, isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'
import { isRepositoryUnavailableCode, REPOSITORY_SESSION_ERROR_CODE } from '@/constants/repositoryRefresh'
import type { AgentRunGroup } from '@/constants/agentRuns'
import type { AgentRun, AgentRunDetail, AgentRunEvent, AgentRunId, AgentWorktreeOwnership, ModelPoolObservability } from '@/types/generated/bindings'

export type AgentRunsPhase = 'idle' | 'loading' | 'ready' | 'repositoryUnavailable' | 'authorization' | 'error'
export type AgentRunAction = 'pause' | 'resume' | 'checkInbox' | 'cancel'

function publishRunFailure(run: AgentRun): void {
  const message = agentRunFailureText(run.failure, run.state)
  const messages = useMessagesStore()
  messages.dismissIdentity({ kind: 'agent-run', subject: run.runId }, { kind: 'agent-run' })
  if (message === null) {
    return
  }
  messages.add({ key: `agent-run:${run.runId}`,
    identity: { kind: 'agent-run', subject: run.runId }, severity: 'error',
    failure: { kind: 'agent-run', code: agentRunFailureCode(run.failure) ?? AGENT_RUN_COPY.runFailed },
    source: AGENT_RUN_COPY.runFailed, text: message })
}

export const useAgentRunsStore = defineStore('agentRuns', () => {
  const repositoryPath = ref<string | null>(null)
  const phase = ref<AgentRunsPhase>('idle')
  const message = ref<string | null>(null)
  const runs = ref<Record<string, AgentRun>>({})
  const owners = ref<AgentWorktreeOwnership[]>([])
  const lastSequence = ref(0)
  const pending = ref<Record<string, boolean>>({})
  const groupedRuns = computed<Record<AgentRunGroup, AgentRun[]>>(() => {
    const groups: Record<AgentRunGroup, AgentRun[]> = {
      queued: [], waiting: [], running: [], idle: [], paused: [], completed: [], failed: [], cancelled: [], blocked: [],
    }
    if (phase.value === 'repositoryUnavailable') return groups
    for (const run of Object.values(runs.value)) groups[agentRunGroup(run.state)].push(run)
    for (const group of AGENT_RUN_GROUPS) groups[group].sort((a, b) => b.createdAtMs - a.createdAtMs)
    return groups
  })
  let generation = 0
  let ownerRequest = 0
  let unsubscribe: (() => void) | null = null
  let queue: Promise<void> = Promise.resolve()
  const reportedMissingRuns = new Set<AgentRunId>()
  const failureTransitions = new Map<AgentRunId, string>()

  function reconcileRunFailure(run: AgentRun, announce: boolean): void {
    const previous = failureTransitions.get(run.runId)
    if (run.failure === null) {
      if (previous === undefined) return
      failureTransitions.delete(run.runId)
      publishRunFailure(run)
      return
    }
    const transition = JSON.stringify([run.state, run.failure])
    if (previous === transition) return
    failureTransitions.set(run.runId, transition)
    if (announce || previous !== undefined) publishRunFailure(run)
  }

  function currentPhase(): AgentRunsPhase {
    return phase.value
  }

  function reportArtifactDownloadFailure(runId: string, artifactId: string): void {
    useMessagesStore().add({ key: `${runId}:artifact:${artifactId}`, severity: 'error',
      source: AGENT_RUN_COPY.history, text: AGENT_RUN_COPY.downloadFailed })
  }

  async function loadModelPool(runId: AgentRunId, isCurrent: () => boolean,
    retry: () => void, retryAvailable: () => boolean): Promise<ModelPoolObservability> {
    try {
      const pool = await getModelPoolObservability(runId)
      if (isCurrent()) useMessagesStore().dismissKey(AGENT_RUN_MESSAGE_IDENTITY.pool(runId))
      return pool
    } catch (reason: unknown) {
      if (isCurrent() && !isNonFailureOperation(reason) && !isTransientBusy(reason)) {
        const identity = AGENT_RUN_MESSAGE_IDENTITY.pool(runId)
        useMessagesStore().add({ key: identity,
          identity: { kind: 'agent-run', subject: identity },
          failure: { kind: 'agent-run', code: ipcErrorCode(reason) }, severity: 'error',
          source: AGENT_RUN_COPY.poolLoading, text: errorMessage(reason, AGENT_RUN_COPY.poolUnavailable),
          action: { label: AGENT_RUN_COPY.poolRetry, disabled: () => !retryAvailable(),
            run: async () => { if (retryAvailable()) retry() } } })
      }
      throw reason
    }
  }

  function publishMissingRun(path: string, runId: AgentRunId): void {
    if (reportedMissingRuns.has(runId)) return
    reportedMissingRuns.add(runId)
    useMessagesStore().add({ key: AGENT_RUN_MESSAGE_IDENTITY.history(path, runId, FLOW_COPY.runUnavailable),
      severity: 'error', source: AGENT_RUN_COPY.history, text: FLOW_COPY.runUnavailable })
  }

  function reconcileSelectedRun(path: string | null, runId: AgentRunId | null): void {
    if (path === null || runId === null || repositoryPath.value !== path || phase.value !== 'ready') return
    if (runs.value[runId] !== undefined) {
      reportedMissingRuns.delete(runId)
      return
    }
    publishMissingRun(path, runId)
  }

  async function loadRunHistory(runId: AgentRunId, afterStepSequence: number | null,
    afterArtifactId: string | null, isCurrent: () => boolean,
    retry: () => Promise<void>): Promise<AgentRunDetail> {
    const repository = repositoryPath.value
    const epoch = generation
    const currentRead = () => isCurrent() && repositoryPath.value === repository && generation === epoch
    try {
      const detail = await getAgentRunDetail(runId, afterStepSequence, afterArtifactId)
      if (currentRead()) useMessagesStore().dismissKey(AGENT_RUN_MESSAGE_IDENTITY.historyLoad(repository, runId))
      if (currentRead() && (detail.worktreeAvailability === 'removed'
        || detail.worktreeAvailability === 'missing' || detail.worktreeAvailability === 'unavailable')) {
        const key = AGENT_RUN_MESSAGE_IDENTITY.worktree(runId)
        const text = detail.worktreeAvailability === 'removed' ? AGENT_RUN_COPY.worktreeRemoved : AGENT_RUN_COPY.worktreeMissing
        const messages = useMessagesStore()
        if (!messages.items.some(item => item.key === key && item.text === text)) {
          messages.add({ key, identity: { kind: 'agent-run', subject: key },
            severity: 'warning', source: AGENT_RUN_COPY.history, text })
        }
      }
      return detail
    } catch (reason: unknown) {
      if (currentRead() && !isNonFailureOperation(reason) && !isTransientBusy(reason)) {
        const missing = typeof reason === 'object' && reason !== null && 'ipcError' in reason
          && typeof reason.ipcError === 'object' && reason.ipcError !== null
          && 'code' in reason.ipcError && reason.ipcError.code === 'agent_run_not_found'
        const failure = missing ? FLOW_COPY.runUnavailable
          : reason instanceof Error && reason.message.length > 0 ? reason.message : AGENT_RUN_COPY.historyFailed
        if (missing && repository !== null) publishMissingRun(repository, runId)
        else useMessagesStore().add({ key: AGENT_RUN_MESSAGE_IDENTITY.historyLoad(repository, runId),
          severity: 'error', source: AGENT_RUN_COPY.history, text: failure,
          action: { label: AGENT_RUN_COPY.historyRetry, disabled: () => !currentRead(),
            run: async () => { if (currentRead()) await retry() } } })
      }
      throw reason
    }
  }

  function current(path: string, epoch: number): boolean {
    return repositoryPath.value === path && generation === epoch
  }

  function stop(): void {
    generation += 1
    ownerRequest += 1
    unsubscribe?.()
    unsubscribe = null
    repositoryPath.value = null
    phase.value = 'idle'
    message.value = null
    runs.value = {}
    owners.value = []
    lastSequence.value = 0
    pending.value = {}
    queue = Promise.resolve()
    reportedMissingRuns.clear()
  }

  function publishOperationFailure(reason: unknown, path: string, epoch: number): void {
    if (!current(path, epoch) || phase.value === 'repositoryUnavailable' || phase.value === 'authorization'
      || isNonFailureOperation(reason) || isTransientBusy(reason)) return
    const detail = reason instanceof Error ? reason.message : AGENT_RUN_COPY.failed
    message.value = detail
    if (reason instanceof AgentRunApiError && reason.ipcError.code === REPOSITORY_SESSION_ERROR_CODE) {
      phase.value = 'authorization'
    } else if (reason instanceof AgentRunApiError && isRepositoryUnavailableCode(reason.ipcError.code)) {
      phase.value = 'repositoryUnavailable'
      runs.value = {}
      owners.value = []
    } else {
      phase.value = 'error'
    }
    useMessagesStore().add({ key: `agent-runs:${path}:load`, severity: 'error',
      source: AGENT_RUN_COPY.failed, text: detail,
      action: { label: AGENT_RUN_COPY.retry, disabled: () => !current(path, epoch),
        run: () => openTracked(path) } })
  }

  async function loadRows(path: string, epoch: number, announce: boolean): Promise<void> {
    const collected: Record<string, AgentRun> = {}
    const cursors = new Set<string>()
    let cursor: string | null = null
    do {
      const page = await listAgentRuns(path, cursor, AGENT_RUN_PAGE_LIMIT)
      if (!current(path, epoch)) return
      for (const run of page.rows) {
        collected[run.runId] = run
      }
      cursor = page.nextCursor
      if (cursor !== null) {
        if (cursors.has(cursor)) throw new Error(AGENT_RUN_COPY.failed)
        cursors.add(cursor)
      }
    } while (cursor !== null)
    runs.value = collected
    for (const run of Object.values(collected)) reconcileRunFailure(run, announce)
  }

  async function loadOwners(path: string, epoch: number): Promise<void> {
    const request = ++ownerRequest
    const snapshot = await listAgentWorktreeOwners(path)
    if (!current(path, epoch) || request !== ownerRequest) return
    if (snapshot.state === 'repositoryUnavailable') {
      phase.value = 'repositoryUnavailable'
      owners.value = []
      unsubscribe?.()
      unsubscribe = null
      useMessagesStore().add({ key: `agent-runs:${path}:ownership`, severity: 'error',
        source: AGENT_RUN_COPY.title, text: AGENT_RUN_COPY.unavailable,
        action: { label: AGENT_RUN_COPY.retry, disabled: () => !current(path, epoch),
          run: () => openTracked(path) } })
      return
    }
    owners.value = snapshot.value.rows
    useMessagesStore().dismissKey(`agent-runs:${path}:ownership`)
  }

  async function refetch(path: string, epoch: number, announce: boolean): Promise<void> {
    await loadOwners(path, epoch)
    if (current(path, epoch) && phase.value !== 'repositoryUnavailable') await loadRows(path, epoch, announce)
  }

  async function recoverGap(path: string, epoch: number, nextSequence: number): Promise<void> {
    if (!current(path, epoch) || nextSequence <= lastSequence.value) return
    await refetch(path, epoch, true)
    if (current(path, epoch) && phase.value !== 'repositoryUnavailable') {
      lastSequence.value = Math.max(lastSequence.value, nextSequence)
    }
  }

  async function applyRunEvent(event: AgentRunEvent, path: string, epoch: number): Promise<void> {
    const known = runs.value[event.runId]
    if (known === undefined) {
      const run = await getAgentRun(event.runId)
      if (!current(path, epoch)) return
      if (run.runId !== event.runId) throw new Error(AGENT_RUN_COPY.failed)
      runs.value[event.runId] = run
      reconcileRunFailure(run, true)
    } else if (event.revision >= known.revision) {
      if (event.revision > known.revision || event.state !== known.state
        || event.state === 'failed' || event.state === 'recoveryBlocked' || known.failure !== null) {
        const revised = await getAgentRun(event.runId)
        if (!current(path, epoch)) return
        if (revised.runId !== event.runId || revised.revision < event.revision) throw new Error(AGENT_RUN_COPY.failed)
        const latest = runs.value[event.runId]
        if (latest === undefined || revised.revision >= latest.revision) {
          runs.value[event.runId] = revised
          reconcileRunFailure(revised, true)
        }
      }
    }
  }

  async function applyEvent(event: AgentRunEvent, path: string, epoch: number): Promise<void> {
    if (!current(path, epoch) || event.sequence <= lastSequence.value) return
    if (event.sequence !== lastSequence.value + 1) {
      await recoverGap(path, epoch, event.sequence)
      return
    }
    await applyRunEvent(event, path, epoch)
    if (!current(path, epoch)) return
    lastSequence.value = event.sequence
    await loadOwners(path, epoch)
  }

  async function replay(path: string, epoch: number): Promise<void> {
    const response = await getAgentRunReplay(path, lastSequence.value)
    if (!current(path, epoch)) return
    if (response.gapAfterSequence !== null) {
      await recoverGap(path, epoch, response.nextSequence)
      return
    }
    for (const event of response.events) {
      if (!current(path, epoch)) return
      if (event.sequence <= lastSequence.value) continue
      if (event.sequence !== lastSequence.value + 1) {
        await recoverGap(path, epoch, response.nextSequence)
        return
      }
      await applyRunEvent(event, path, epoch)
      if (!current(path, epoch)) return
      lastSequence.value = event.sequence
    }
    if (response.events.length > 0) await loadOwners(path, epoch)
  }

  function enqueue(work: () => Promise<void>, path: string, epoch: number): Promise<void> {
    const result = queue.then(work)
    queue = result.catch(reason => { publishOperationFailure(reason, path, epoch) })
    return result
  }

  async function open(path: string | null): Promise<void> {
    if (repositoryPath.value === path && (phase.value === 'ready' || phase.value === 'loading')) return
    stop()
    if (path === null) {
      phase.value = 'repositoryUnavailable'
      return
    }
    repositoryPath.value = path
    phase.value = 'loading'
    const epoch = generation
    try {
      await refetch(path, epoch, false)
      if (!current(path, epoch) || currentPhase() !== 'loading') return
      await replay(path, epoch)
      if (!current(path, epoch) || currentPhase() !== 'loading') return
      const stopSubscription = await subscribeAgentRuns(
        path, lastSequence.value,
        event => { void enqueue(() => applyEvent(event, path, epoch), path, epoch).catch(() => undefined) },
        (_afterSequence, nextSequence) => { void enqueue(() => recoverGap(path, epoch, nextSequence), path, epoch).catch(() => undefined) },
        reason => { publishOperationFailure(reason, path, epoch) },
        async () => {
          await enqueue(() => replay(path, epoch), path, epoch)
          if (current(path, epoch) && currentPhase() !== 'repositoryUnavailable' && currentPhase() !== 'authorization') {
            phase.value = 'ready'
            useMessagesStore().dismissKey(`agent-runs:${path}:load`)
          }
          return lastSequence.value
        },
      )
      if (!current(path, epoch) || currentPhase() === 'repositoryUnavailable'
        || currentPhase() === 'authorization' || currentPhase() === 'error') {
        stopSubscription()
        return
      }
      unsubscribe = stopSubscription
      phase.value = 'ready'
      useMessagesStore().dismissKey(`agent-runs:${path}:load`)
    } catch (reason) { publishOperationFailure(reason, path, epoch) }
  }

  function openTracked(path: string): Promise<void> {
    if (repositoryPath.value === path && (phase.value === 'loading' || phase.value === 'ready')) return Promise.resolve()
    return useBackgroundTasksStore().track({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE,
      kind: 'agentRuns', repoPath: path, subject: AGENT_RUN_COPY.loading }, () => open(path), {
      outcome: () => phase.value === 'error' ? taskFailed(AGENT_RUN_COPY.failed) : TASK_SETTLED,
      retry: { available: () => repositoryPath.value === path, run: () => { void openTracked(path) } },
      publishMessage: false,
    })
  }

  async function act(run: AgentRun, action: AgentRunAction): Promise<void> {
    const path = repositoryPath.value
    if (path === null || phase.value !== 'ready' || pending.value[run.runId]) return
    const selected = runs.value[run.runId]
    if (selected === undefined) return
    const epoch = generation
    pending.value[run.runId] = true
    try {
      const updated = action === 'pause' ? await pauseAgentRun(run.runId, selected.revision)
        : action === 'resume' || action === 'checkInbox' ? await resumeAgentRun(run.runId, selected.revision)
          : await cancelAgentRun(run.runId, selected.revision)
      if (!current(path, epoch)) return
      if (updated.runId !== run.runId) throw new Error(AGENT_RUN_COPY.failed)
      const currentRun = runs.value[updated.runId]
      if (currentRun === undefined || updated.revision >= currentRun.revision) {
        runs.value[updated.runId] = updated
        reconcileRunFailure(updated, true)
      }
      await loadOwners(path, epoch)
    } catch (reason) {
      if (action === 'cancel' && reason instanceof AgentRunApiError
        && reason.ipcError.code === AGENT_RUN_ALREADY_ADMITTED_CODE) {
        try {
          const updated = await getAgentRun(run.runId)
          if (updated.runId !== run.runId) throw new Error(AGENT_RUN_COPY.failed)
          const known = runs.value[run.runId]
          if (current(path, epoch) && (known === undefined || updated.revision >= known.revision)) {
            runs.value[run.runId] = updated
            reconcileRunFailure(updated, true)
          }
        } catch (refreshError) { publishOperationFailure(refreshError, path, epoch) }
      } else publishOperationFailure(reason, path, epoch)
    }
    finally { if (current(path, epoch)) delete pending.value[run.runId] }
  }

  return { repositoryPath, phase, error: message, runs, owners, lastSequence, pending, groupedRuns,
    open, openTracked, stop, act, reportArtifactDownloadFailure, loadModelPool, loadRunHistory, reconcileSelectedRun }
})
