import { defineStore } from 'pinia'
import { ref, shallowRef } from 'vue'

import { ProgrammeApiError, approveProgrammePr, listProgrammes, programmeApprovalStates,
  queuedProgrammeBuilds, showProgramme, startProgrammeBuild } from '@/api/programme'
import { FLOW_FAILURE_STATES } from '@/constants/flows'
import { PROGRAMME_COPY } from '@/constants/programme'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'
import type { BackgroundTaskId, BackgroundTaskStart } from '@/stores/backgroundTasks'
import type { FlowExecution, Programme, ProgrammeApprovalReceipt, ProgrammePrApprovalState,
  ProgrammeQueuedBuild, ProgrammeSnapshot } from '@/types/generated/bindings'

interface ProgrammeBuildRequest {
  programmeId: string
  prId: string
  prKey: string
  repositoryPath: string
  targetBranch: string
  flowId: string | null
}

export const useProgrammeOperationsStore = defineStore('programmeOperations', () => {
  const tasks = useBackgroundTasksStore()
  const programmes = ref<Programme[]>([])
  const snapshot = shallowRef<ProgrammeSnapshot | null>(null)
  const approvalStates = ref<ProgrammePrApprovalState[]>([])
  const pending = new Map<string, { id: BackgroundTaskId; source: BackgroundTaskStart }>()
  const requests = new Map<string, ProgrammeBuildRequest>()
  const starting = new Map<string, Promise<FlowExecution>>()
  let snapshotGeneration = 0

  async function loadProgrammes(): Promise<void> {
    programmes.value = await tasks.track({ phase: 'running', kind: 'flows',
      subject: PROGRAMME_COPY.listAction }, listProgrammes)
  }

  async function loadSnapshot(programmeId: string): Promise<void> {
    const generation = ++snapshotGeneration
    snapshot.value = null
    approvalStates.value = []
    const { loaded, states, builds } = await tasks.track({ phase: 'running', kind: 'flows',
      subject: PROGRAMME_COPY.loadAction, identityKey: programmeId },
    async () => {
      const builds = await queuedProgrammeBuilds(programmeId)
      const [loaded, states] = await Promise.all([showProgramme(programmeId),
        programmeApprovalStates(programmeId)])
      return { loaded, states, builds }
    })
    if (generation !== snapshotGeneration) return
    snapshot.value = loaded
    approvalStates.value = states
    reconcile(programmeId, builds)
  }

  function taskKey(programmeId: string, prId: string): string {
    return JSON.stringify([programmeId, prId])
  }

  function queue(programmeId: string, prId: string, request?: ProgrammeBuildRequest): void {
    const key = taskKey(programmeId, prId)
    if (pending.has(key)) return
    const source: BackgroundTaskStart = { phase: 'queued', kind: 'flows',
      repoPath: request?.repositoryPath, subject: PROGRAMME_COPY.build(request?.prKey ?? prId), identityKey: key }
    pending.set(key, { id: tasks.begin(source), source })
  }

  function start(request: ProgrammeBuildRequest): Promise<FlowExecution> {
    const key = taskKey(request.programmeId, request.prId)
    const existing = starting.get(key)
    if (existing !== undefined) return existing
    const promise = runStart(request)
    starting.set(key, promise)
    void promise.finally(() => starting.delete(key)).catch(() => undefined)
    return promise
  }

  async function runStart(request: ProgrammeBuildRequest): Promise<FlowExecution> {
    queue(request.programmeId, request.prId, request)
    const key = taskKey(request.programmeId, request.prId)
    const queued = pending.get(key)
    if (queued === undefined) throw new Error(PROGRAMME_COPY.failure)
    const task = queued.id
    tasks.setPhase(task, 'running')
    let execution: FlowExecution
    try {
      execution = await startProgrammeBuild(request.programmeId, request.prKey,
        request.repositoryPath, request.targetBranch, request.flowId)
    } catch (reason: unknown) {
      tasks.wait(task)
      tasks.recordFailure(queued.source, errorMessage(reason, PROGRAMME_COPY.failure),
        null, true, ipcErrorCode(reason), false)
      throw reason
    }
    try {
      if (FLOW_FAILURE_STATES.has(execution.state)) {
        const failure = [...execution.events].reverse().find(event => event.state === 'failed')
        throw new ProgrammeApiError({ code: 'flow_execution_unavailable',
          message: failure?.outcome ?? PROGRAMME_COPY.failure, refusal: failure?.refusal })
      }
      if (execution.state === 'waiting_gate_retry') {
        throw new ProgrammeApiError({ code: 'flow_agent_run_failed', message: PROGRAMME_COPY.failure })
      }
      if (execution.state === 'completed') {
        const current = await showProgramme(request.programmeId)
        const pr = current.prs.find(candidate => candidate.id === request.prId)
        const buildSucceeded = pr?.status === 'ready-merge' || pr?.status === 'merged'
        if (current.programme.id !== request.programmeId || !buildSucceeded) {
          throw new ProgrammeApiError({ code: 'flow_agent_run_failed', message: PROGRAMME_COPY.failure })
        }
      }
      if (execution.state === 'stopped') tasks.abandon(task)
      else tasks.settle(task)
      return execution
    } catch (reason: unknown) {
      tasks.fail(task, errorMessage(reason, PROGRAMME_COPY.failure), null, true, ipcErrorCode(reason))
      throw reason
    } finally {
      pending.delete(key)
    }
  }

  async function approve(request: ProgrammeBuildRequest, revision: number,
    contentHash: string): Promise<ProgrammeApprovalReceipt> {
    const receipt = await tasks.track({ phase: 'running', kind: 'flows',
      repoPath: request.repositoryPath, subject: PROGRAMME_COPY.approve(request.prKey) },
    () => approveProgrammePr(request.programmeId, request.prKey, revision, contentHash))
    requests.set(taskKey(request.programmeId, receipt.approval.prId), request)
    queue(request.programmeId, receipt.approval.prId, request)
    return receipt
  }

  function reconcile(programmeId: string, builds: ProgrammeQueuedBuild[]): void {
    const active = new Set(builds.map(build => taskKey(programmeId, build.prId)))
    for (const [key, task] of pending) {
      if (key.startsWith(`[${JSON.stringify(programmeId)},`) && !active.has(key) && !starting.has(key)) {
        tasks.settle(task.id)
        pending.delete(key)
        requests.delete(key)
      }
    }
    for (const build of builds) {
      const key = taskKey(programmeId, build.prId)
      const request = requests.get(key)
      queue(programmeId, build.prId, request)
      if (request !== undefined && build.buildState.kind === 'ready') {
        void start(request).catch(() => undefined)
      }
    }
  }

  async function refresh(programmeId: string): Promise<ProgrammeQueuedBuild[]> {
    const builds = await tasks.track({ phase: 'running', kind: 'flows',
      subject: PROGRAMME_COPY.refreshAction, identityKey: programmeId },
    () => queuedProgrammeBuilds(programmeId))
    reconcile(programmeId, builds)
    return builds
  }

  return { programmes, snapshot, approvalStates, loadProgrammes, loadSnapshot, approve, start, refresh }
})
