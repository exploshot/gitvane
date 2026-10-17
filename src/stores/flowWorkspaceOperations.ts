import { defineStore } from 'pinia'

import { listRecentBusInbox } from '@/api/agentBus'
import { FlowApiError, getFlowExecution, getFlowExecutionForRun, listFlowExecutions, parseFlowYaml } from '@/api/flows'
import { AGENT_BUS_PAGE_LIMIT } from '@/constants/agentBus'
import { FLOW_COPY, FLOW_MAX_YAML_BYTES, FLOW_NOTICE_IDENTITY, FLOW_VALIDATION_COPY, FLOW_WORKSPACE_FAILURE_IDENTITY, FLOW_WORKSPACE_FAILURE_KEY } from '@/constants/flows'
import type { FlowWorkspaceFailureIdentity } from '@/constants/flows'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useMessagesStore } from '@/stores/messages'
import type { AgentRunDetail, AgentRunId, BusConversationReceipt, BusPrincipalId, FlowExecution } from '@/types/generated/bindings'

function flowFailureText(reason: unknown): string {
  if (reason instanceof FlowApiError) return FLOW_VALIDATION_COPY[reason.ipcError.code] ?? FLOW_COPY.operationFailed
  return FLOW_COPY.operationFailed
}

export const useFlowWorkspaceOperationsStore = defineStore('flowWorkspaceOperations', () => {
  const backgroundTasks = useBackgroundTasksStore()
  const executionFailureVersions = new Map<string, string>()
  const receiptRefusalVersions = new Map<string, string>()

  function recordExecutionListFailure(repository: string | null): void {
    backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: repository,
      subject: FLOW_COPY.title, identityKey: FLOW_NOTICE_IDENTITY.executionList }, FLOW_COPY.executionUnavailable, null)
  }

  function recordExecutionFailures(executions: FlowExecution[]): void {
    for (const execution of executions) {
      const identity = JSON.stringify([execution.package.repositoryPath, execution.id])
      if (execution.state !== 'unavailable' && execution.state !== 'needs_attention') {
        executionFailureVersions.delete(identity)
        continue
      }
      const failed = [...execution.events].reverse().find(event => event.state === 'failed')
      const outcome = failed?.outcome
      const reason = outcome?.startsWith(FLOW_COPY.isolationRefusalPrefix)
        ? FLOW_COPY.isolationUnavailable : outcome ?? FLOW_COPY.executionStates[execution.state]
      const version = JSON.stringify([execution.state, failed?.sequence ?? null, reason])
      if (executionFailureVersions.get(identity) === version) continue
      executionFailureVersions.set(identity, version)
      const subject = failed === undefined ? FLOW_COPY.execution : `${FLOW_COPY.execution} · ${failed.nodeId}`
      backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: execution.package.repositoryPath,
        subject, identityKey: execution.id }, reason, null)
    }
  }

  async function loadExecutions(repository: string | null, flowId: string,
    current: () => boolean): Promise<FlowExecution[]> {
    try {
      const executions = await listFlowExecutions(flowId)
      if (current()) recordExecutionFailures(executions)
      return executions
    } catch (reason: unknown) {
      if (current()) recordExecutionListFailure(repository)
      throw reason
    }
  }

  async function loadLinkedExecution(repository: string | null, executionId: string | null,
    runId: AgentRunId | null, current: () => boolean): Promise<FlowExecution | null> {
    try {
      const linked = executionId === null
        ? runId === null ? null : await getFlowExecutionForRun(runId)
        : await getFlowExecution(executionId)
      if (linked !== null && current()) recordExecutionFailures([linked])
      return linked
    } catch (reason: unknown) {
      if (current()) recordExecutionListFailure(repository)
      throw reason
    }
  }

  function recordRunHistory(repository: string | null, run: AgentRunDetail | null, unavailable: boolean): void {
    if (run !== null && (run.nextStepSequence !== null || run.nextArtifactId !== null)) {
      backgroundTasks.warn({ kind: 'component-progress', repoPath: repository,
        subject: FLOW_COPY.runState, identityKey: run.run.runId }, FLOW_COPY.partialRun)
    }
    if (unavailable) backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: repository,
      subject: FLOW_COPY.title, identityKey: FLOW_NOTICE_IDENTITY.runHistory }, FLOW_COPY.runUnavailable, null)
  }

  async function loadRunReceipts(repository: string | null, principalId: BusPrincipalId,
    runId: AgentRunId, current: () => boolean): Promise<BusConversationReceipt[] | null> {
    try {
      const page = await listRecentBusInbox(principalId, AGENT_BUS_PAGE_LIMIT)
      const receipts = page.rows.flatMap(row => row.message.sender === runId
        ? row.delivery === null ? [] : [row.delivery]
        : row.receipts.filter(receipt => receipt.recipient === runId))
      if (current()) {
        for (const receipt of receipts) {
          const identity = JSON.stringify([repository, principalId, runId, receipt.id])
          if (!receipt.refusalReason) {
            receiptRefusalVersions.delete(identity)
            continue
          }
          if (receiptRefusalVersions.get(identity) === receipt.refusalReason) continue
          receiptRefusalVersions.set(identity, receipt.refusalReason)
          backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: repository,
            subject: FLOW_COPY.receipts, identityKey: receipt.id }, receipt.refusalReason, null)
        }
      }
      return receipts
    } catch {
      if (current()) backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: repository,
        subject: FLOW_COPY.receipts, identityKey: runId }, FLOW_COPY.receiptsUnavailable, null)
      return null
    }
  }

  function reject(repository: string | null, identityKey: FlowWorkspaceFailureIdentity, message: string): void {
    const subject = JSON.stringify([repository, FLOW_COPY.title, identityKey])
    useMessagesStore().add({ key: `${FLOW_WORKSPACE_FAILURE_KEY}:${subject}`,
      identity: { kind: 'component-progress', subject },
      failure: { kind: 'component-progress', repository }, severity: 'error',
      source: FLOW_COPY.title, text: message })
  }

  async function run<T>(repository: string | null, identityKey: FlowWorkspaceFailureIdentity,
    current: () => boolean, operation: () => Promise<T>, failureMessage?: string): Promise<T> {
    try {
      return await operation()
    } catch (reason: unknown) {
      if (current()) reject(repository, identityKey, failureMessage ?? flowFailureText(reason))
      throw reason
    }
  }

  async function readImportFile(repository: string | null, file: File, current: () => boolean): Promise<
    { status: 'ok'; text: string } | { status: 'error'; message: string }> {
    if (file.size > FLOW_MAX_YAML_BYTES) {
      if (current()) reject(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, FLOW_VALIDATION_COPY.flow_yaml)
      return { status: 'error', message: FLOW_VALIDATION_COPY.flow_yaml }
    }
    try {
      return { status: 'ok', text: await file.text() }
    } catch {
      if (current()) reject(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, FLOW_COPY.fileReadFailed)
      return { status: 'error', message: FLOW_COPY.fileReadFailed }
    }
  }

  function parseYamlForFlow(repository: string | null, text: string, expectedId: string,
    current: () => boolean) {
    return run(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.yaml, current, async () => {
      const parsed = await parseFlowYaml(text)
      if (parsed.id !== expectedId) throw new FlowApiError({ code: 'flow_identity', message: FLOW_VALIDATION_COPY.flow_identity })
      return parsed
    })
  }

  return { run, readImportFile, parseYamlForFlow, loadExecutions, loadLinkedExecution,
    recordRunHistory, loadRunReceipts }
})
