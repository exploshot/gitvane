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

  function taskKey(programmeId: string, prKey: string): string {
    return JSON.stringify([programmeId, prKey])
  }

  function queue(request: ProgrammeBuildRequest): void {
    const key = taskKey(request.programmeId, request.prKey)
    if (pending.has(key)) return
    pending.set(key, tasks.begin({ phase: 'queued', kind: 'flows',
      repoPath: request.repositoryPath, subject: PROGRAMME_COPY.build(request.prKey), identityKey: key }))
  }

  async function start(request: ProgrammeBuildRequest): Promise<FlowExecution> {
    queue(request)
    const key = taskKey(request.programmeId, request.prKey)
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
    queue(request)
    if (receipt.buildState.kind === 'ready') await start(request)
    return receipt
  }

  async function refresh(programmeId: string): Promise<ProgrammeQueuedBuild[]> {
    return queuedProgrammeBuilds(programmeId)
  }

  return { approve, start, refresh }
})
