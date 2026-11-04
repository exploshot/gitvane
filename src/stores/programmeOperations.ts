import { defineStore } from 'pinia'

import { approveProgrammePr, queuedProgrammeBuilds, startProgrammeBuild } from '@/api/programme'
import { PROGRAMME_COPY } from '@/constants/programme'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { errorMessage, ipcErrorCode } from '@/utils/ipcError'
import type { FlowExecution, ProgrammeApprovalReceipt, ProgrammeQueuedBuild } from '@/types/generated/bindings'

interface ProgrammeBuildRequest {
  programmeId: string
  prKey: string
  repositoryPath: string
  targetBranch: string
  flowId: string | null
}

export const useProgrammeOperationsStore = defineStore('programmeOperations', () => {
  const tasks = useBackgroundTasksStore()
  const pending = new Map<string, number>()
  const requests = new Map<string, ProgrammeBuildRequest>()
  const starting = new Map<string, Promise<FlowExecution>>()

  function taskKey(programmeId: string, prId: string): string {
    return JSON.stringify([programmeId, prId])
  }

  function queue(programmeId: string, prId: string, request?: ProgrammeBuildRequest): void {
    const key = taskKey(programmeId, prId)
    if (pending.has(key)) return
    pending.set(key, tasks.begin({ phase: 'queued', kind: 'flows',
      repoPath: request?.repositoryPath, subject: PROGRAMME_COPY.build(request?.prKey ?? prId), identityKey: key }))
  }

  function start(request: ProgrammeBuildRequest, prId: string): Promise<FlowExecution> {
    const key = taskKey(request.programmeId, prId)
    const existing = starting.get(key)
    if (existing !== undefined) return existing
    const promise = runStart(request, prId)
    starting.set(key, promise)
    void promise.finally(() => starting.delete(key)).catch(() => undefined)
    return promise
  }

  async function runStart(request: ProgrammeBuildRequest, prId: string): Promise<FlowExecution> {
    queue(request.programmeId, prId, request)
    const key = taskKey(request.programmeId, prId)
    const task = pending.get(key)
    if (task === undefined) throw new Error(PROGRAMME_COPY.failure)
    tasks.setPhase(task, 'running')
    try {
      const execution = await startProgrammeBuild(request.programmeId, request.prKey,
        request.repositoryPath, request.targetBranch, request.flowId)
      tasks.settle(task)
      return execution
    } catch (reason: unknown) {
      tasks.fail(task, errorMessage(reason, PROGRAMME_COPY.failure), null, true, ipcErrorCode(reason), true)
      throw reason
    } finally {
      pending.delete(key)
    }
  }

  async function approve(request: ProgrammeBuildRequest, revision: number,
    contentHash: string): Promise<ProgrammeApprovalReceipt> {
    const receipt = await tasks.track({ phase: 'running', kind: 'flows',
      repoPath: request.repositoryPath, subject: PROGRAMME_COPY.approve(request.prKey) },
    () => approveProgrammePr(request.programmeId, request.prKey, revision, contentHash),
    { toast: true })
    requests.set(taskKey(request.programmeId, receipt.approval.prId), request)
    queue(request.programmeId, receipt.approval.prId, request)
    return receipt
  }

  async function refresh(programmeId: string): Promise<ProgrammeQueuedBuild[]> {
    const builds = await tasks.track({ phase: 'running', kind: 'flows',
      subject: PROGRAMME_COPY.refreshAction, identityKey: programmeId },
    () => queuedProgrammeBuilds(programmeId), { toast: true })
    const active = new Set(builds.map(build => taskKey(programmeId, build.prId)))
    for (const [key, task] of pending) {
      if (key.startsWith(`[${JSON.stringify(programmeId)},`) && !active.has(key)) {
        tasks.settle(task)
        pending.delete(key)
        requests.delete(key)
      }
    }
    for (const build of builds) {
      const key = taskKey(programmeId, build.prId)
      const request = requests.get(key)
      queue(programmeId, build.prId, request)
      if (request !== undefined && build.buildState.kind === 'ready') {
        void start(request, build.prId).catch(() => undefined)
      }
    }
    return builds
  }

  function startByKey(request: ProgrammeBuildRequest): Promise<FlowExecution> {
    return start(request, request.prKey)
  }

  return { approve, start, startByKey, refresh }
})
