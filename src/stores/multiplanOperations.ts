import { defineStore } from 'pinia'
import { ref, shallowRef } from 'vue'

import { MultiplanApiError, approveMultiplanPr, multiplanApprovalStates,
  queuedMultiplanBuilds, showMultiplan, startMultiplanBuild } from '@/api/multiplan'
import { FLOW_FAILURE_STATES } from '@/constants/flows'
import { MULTIPLAN_COPY } from '@/constants/multiplan'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'
import type { BackgroundTaskId, BackgroundTaskStart } from '@/stores/backgroundTasks'
import type { FlowExecution, MultiplanApprovalReceipt, MultiplanPrApprovalState,
  MultiplanQueuedBuild, MultiplanSnapshot } from '@/types/generated/bindings'

interface MultiplanBuildRequest {
  multiplanId: string
  prId: string
  prKey: string
  repositoryPath: string
  targetBranch: string
  flowId: string | null
}

export const useMultiplanOperationsStore = defineStore('multiplanOperations', () => {
  const tasks = useBackgroundTasksStore()
  const snapshot = shallowRef<MultiplanSnapshot | null>(null)
  const approvalStates = ref<MultiplanPrApprovalState[]>([])
  const pending = new Map<string, { id: BackgroundTaskId; source: BackgroundTaskStart }>()
  const requests = new Map<string, MultiplanBuildRequest>()
  const starting = new Map<string, Promise<FlowExecution>>()
  let snapshotGeneration = 0

  async function loadSnapshot(multiplanId: string): Promise<void> {
    const generation = ++snapshotGeneration
    snapshot.value = null
    approvalStates.value = []
    const { loaded, states, builds } = await tasks.track({ phase: 'running', kind: 'flows',
      subject: MULTIPLAN_COPY.loadAction, identityKey: multiplanId },
    async () => {
      const builds = await queuedMultiplanBuilds(multiplanId)
      const [loaded, states] = await Promise.all([showMultiplan(multiplanId),
        multiplanApprovalStates(multiplanId)])
      return { loaded, states, builds }
    })
    if (generation !== snapshotGeneration) return
    snapshot.value = loaded
    approvalStates.value = states
    reconcile(multiplanId, builds)
  }

  function taskKey(multiplanId: string, prId: string): string {
    return JSON.stringify([multiplanId, prId])
  }

  function queue(multiplanId: string, prId: string, request?: MultiplanBuildRequest): void {
    const key = taskKey(multiplanId, prId)
    if (pending.has(key)) return
    const source: BackgroundTaskStart = { phase: 'queued', kind: 'flows',
      repoPath: request?.repositoryPath, subject: MULTIPLAN_COPY.build(request?.prKey ?? prId), identityKey: key }
    pending.set(key, { id: tasks.begin(source), source })
  }

  function start(request: MultiplanBuildRequest): Promise<FlowExecution> {
    const key = taskKey(request.multiplanId, request.prId)
    const existing = starting.get(key)
    if (existing !== undefined) return existing
    const promise = runStart(request)
    starting.set(key, promise)
    void promise.finally(() => starting.delete(key)).catch(() => undefined)
    return promise
  }

  async function runStart(request: MultiplanBuildRequest): Promise<FlowExecution> {
    queue(request.multiplanId, request.prId, request)
    const key = taskKey(request.multiplanId, request.prId)
    const queued = pending.get(key)
    if (queued === undefined) throw new Error(MULTIPLAN_COPY.failure)
    const task = queued.id
    tasks.setPhase(task, 'running')
    let execution: FlowExecution
    try {
      execution = await startMultiplanBuild(request.multiplanId, request.prKey,
        request.repositoryPath, request.targetBranch, request.flowId)
    } catch (reason: unknown) {
      tasks.wait(task)
      tasks.recordFailure(queued.source, errorMessage(reason, MULTIPLAN_COPY.failure),
        null, true, ipcErrorCode(reason), false)
      throw reason
    }
    try {
      if (FLOW_FAILURE_STATES.has(execution.state)) {
        const failure = [...execution.events].reverse().find(event => event.state === 'failed')
        throw new MultiplanApiError({ code: 'flow_execution_unavailable',
          message: failure?.outcome ?? MULTIPLAN_COPY.failure, refusal: failure?.refusal })
      }
      if (execution.state === 'waiting_gate_retry') {
        throw new MultiplanApiError({ code: 'flow_agent_run_failed', message: MULTIPLAN_COPY.failure })
      }
      if (execution.state === 'completed') {
        const current = await showMultiplan(request.multiplanId)
        const pr = current.prs.find(candidate => candidate.id === request.prId)
        const buildSucceeded = pr?.status === 'ready-merge' || pr?.status === 'merged'
        if (current.multiplan.id !== request.multiplanId || !buildSucceeded) {
          throw new MultiplanApiError({ code: 'flow_agent_run_failed', message: MULTIPLAN_COPY.failure })
        }
      }
      if (execution.state === 'stopped') tasks.abandon(task)
      else tasks.settle(task)
      return execution
    } catch (reason: unknown) {
      tasks.fail(task, errorMessage(reason, MULTIPLAN_COPY.failure), null, true, ipcErrorCode(reason))
      throw reason
    } finally {
      pending.delete(key)
    }
  }

  async function approve(request: MultiplanBuildRequest, revision: number,
    contentHash: string): Promise<MultiplanApprovalReceipt> {
    const receipt = await tasks.track({ phase: 'running', kind: 'flows',
      repoPath: request.repositoryPath, subject: MULTIPLAN_COPY.approve(request.prKey) },
    () => approveMultiplanPr(request.multiplanId, request.prKey, revision, contentHash))
    requests.set(taskKey(request.multiplanId, receipt.approval.prId), request)
    queue(request.multiplanId, receipt.approval.prId, request)
    return receipt
  }

  function reconcile(multiplanId: string, builds: MultiplanQueuedBuild[]): void {
    const active = new Set(builds.map(build => taskKey(multiplanId, build.prId)))
    for (const [key, task] of pending) {
      if (key.startsWith(`[${JSON.stringify(multiplanId)},`) && !active.has(key) && !starting.has(key)) {
        tasks.settle(task.id)
        pending.delete(key)
        requests.delete(key)
      }
    }
    for (const build of builds) {
      const key = taskKey(multiplanId, build.prId)
      const request = requests.get(key)
      queue(multiplanId, build.prId, request)
      if (request !== undefined && build.buildState.kind === 'ready') {
        void start(request).catch(() => undefined)
      }
    }
  }

  async function refresh(multiplanId: string): Promise<MultiplanQueuedBuild[]> {
    const builds = await tasks.track({ phase: 'running', kind: 'flows',
      subject: MULTIPLAN_COPY.refreshAction, identityKey: multiplanId },
    () => queuedMultiplanBuilds(multiplanId))
    reconcile(multiplanId, builds)
    return builds
  }

  return { snapshot, approvalStates, loadSnapshot, approve, start, refresh }
})
