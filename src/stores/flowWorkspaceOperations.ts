import { defineStore } from 'pinia'

import { listRecentBusInbox } from '@/api/agentBus'
import { FlowApiError, archiveFlow, createFlow, duplicateFlow, exportFlowYaml, getFlow,
  getFlowExecution, getFlowExecutionForRun, importFlowYaml, listFlowExecutions, listFlows,
  parseFlowYaml, renderFlowYaml, restoreFlow, saveFlowDraft, saveFlowVersion,
  simulateFlow, startFlowExecution, validateFlow } from '@/api/flows'
import { AGENT_BUS_PAGE_LIMIT } from '@/constants/agentBus'
import { BACKGROUND_TASK_UNSCHEDULED_PHASE } from '@/constants/backgroundTasks'
import { FLOW_BUILTIN_ID, FLOW_COPY, FLOW_DUPLICATE_SUFFIX, FLOW_ID_PREFIX, FLOW_MAX_YAML_BYTES,
  FLOW_NOTICE_IDENTITY, FLOW_VALIDATION_COPY, FLOW_WORKSPACE_FAILURE_IDENTITY,
  FLOW_WORKSPACE_FAILURE_KEY, flowIpcErrorText } from '@/constants/flows'
import type { FlowWorkspaceFailureIdentity } from '@/constants/flows'
import { sandboxFallbackReason } from '@/constants/settings'
import { useBackgroundTasksStore } from '@/stores/backgroundTasks'
import { useFlowExecutionsStore } from '@/stores/flowExecutions'
import { useMessagesStore } from '@/stores/messages'
import { isRemoteRepository } from '@/composables/remoteRepositoryEvents'
import type { AgentRunDetail, AgentRunId, BusConversationReceipt, BusPrincipalId, FlowDefinition,
  FlowExecution, FlowExecutionEvent, FlowPackage, FlowRecord, FlowSimulation, FlowSummary } from '@/types/generated/bindings'
import { isNonFailureOperation, isTransientBusy } from '@/utils/ipcError'

function flowFailureText(reason: unknown): string {
  if (reason instanceof FlowApiError) return flowIpcErrorText(reason.ipcError)
  return FLOW_COPY.operationFailed
}

function flowExecutionFailureText(event: FlowExecutionEvent | undefined, state: 'unavailable' | 'needs_attention'): string {
  if (event?.refusal?.kind === 'agentRun' && event.refusal.reason === 'isolationUnavailable') {
    const reason = sandboxFallbackReason(event.refusal.microVmRefusal ?? null)
    return reason === null ? FLOW_COPY.isolationUnavailable : `${FLOW_COPY.isolationUnavailable} ${reason}`
  }
  return event?.outcome ?? FLOW_COPY.executionStates[state]
}

export const useFlowWorkspaceOperationsStore = defineStore('flowWorkspaceOperations', () => {
  const backgroundTasks = useBackgroundTasksStore()
  const executionFailureVersions = new Map<string, string>()
  const receiptRefusalVersions = new Map<string, string>()

  function recordExecutionListFailure(repository: string | null): void {
    backgroundTasks.recordFailure({ kind: 'component-progress', repoPath: repository,
      subject: FLOW_COPY.title, identityKey: FLOW_NOTICE_IDENTITY.executionList }, FLOW_COPY.executionUnavailable, null)
  }

  function recordRunHistory(repository: string | null, detail: AgentRunDetail): void {
    if (detail.nextStepSequence === null && detail.nextArtifactId === null) return
    backgroundTasks.warn({ kind: 'component-progress', repoPath: repository,
      subject: FLOW_COPY.runState, identityKey: detail.run.runId }, FLOW_COPY.partialRun)
  }

  function recordExecutionFailures(executions: FlowExecution[]): void {
    for (const execution of executions) {
      const identity = JSON.stringify([execution.package.repositoryPath, execution.id])
      if (execution.state !== 'unavailable' && execution.state !== 'needs_attention') {
        executionFailureVersions.delete(identity)
        continue
      }
      const failed = [...execution.events].reverse().find(event => event.state === 'failed')
      const reason = flowExecutionFailureText(failed, execution.state)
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
      const executions = await listFlowExecutions(flowId, repository)
      if (current()) recordExecutionFailures(executions)
      return executions
    } catch (reason: unknown) {
      if (isRemoteRepository(repository) && reason instanceof FlowApiError
        && reason.ipcError.code === 'flow_not_found') return []
      if (current()) recordExecutionListFailure(repository)
      throw reason
    }
  }

  async function loadLinkedExecution(repository: string | null, executionId: string | null,
    runId: AgentRunId | null, current: () => boolean): Promise<FlowExecution | null> {
    try {
      const linked = executionId === null
        ? runId === null ? null : await getFlowExecutionForRun(runId, repository)
        : await getFlowExecution(executionId, repository)
      if (linked !== null && current()) recordExecutionFailures([linked])
      return linked
    } catch (reason: unknown) {
      if (current()) recordExecutionListFailure(repository)
      throw reason
    }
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

  async function withFailure<T>(repository: string | null, identityKey: FlowWorkspaceFailureIdentity,
    current: () => boolean, operation: () => Promise<T>, failureMessage?: string): Promise<T> {
    try {
      const result = await operation()
      if (current()) useMessagesStore().dismissKey(`${FLOW_WORKSPACE_FAILURE_KEY}:${JSON.stringify([repository, FLOW_COPY.title, identityKey])}`)
      return result
    } catch (reason: unknown) {
      if (current() && !isNonFailureOperation(reason) && !isTransientBusy(reason)) {
        reject(repository, identityKey, failureMessage ?? flowFailureText(reason))
      }
      throw reason
    }
  }

  function listLibrary(repository: string | null, current: () => boolean): Promise<FlowSummary[]> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.list, current, () => listFlows())
  }

  function openFlowRecord(repository: string | null, id: string, current: () => boolean): Promise<FlowRecord> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current,
      () => getFlow(id), FLOW_COPY.unavailableDetail)
  }

  function createFromBuiltin(repository: string | null, summaries: FlowSummary[], name: string,
    current: () => boolean): Promise<{ created: FlowRecord; summaries: FlowSummary[] }> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current, async () => {
      const source = summaries.find(item => item.id === FLOW_BUILTIN_ID)
      if (source === undefined) throw new FlowApiError({ code: 'flow_not_found', message: FLOW_COPY.unavailable })
      const builtIn = await getFlow(source.id)
      const definition = structuredClone(builtIn.draft)
      definition.id = `${FLOW_ID_PREFIX}${crypto.randomUUID()}`
      definition.name = name
      const created = await createFlow(definition)
      return { created, summaries: await listFlows() }
    })
  }

  function importYaml(repository: string | null, text: string,
    current: () => boolean): Promise<{ created: FlowRecord; summaries: FlowSummary[] }> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current, async () => {
      const created = await importFlowYaml(text)
      return { created, summaries: await listFlows() }
    })
  }

  function duplicate(repository: string | null, id: string, name: string,
    current: () => boolean): Promise<{ created: FlowRecord; summaries: FlowSummary[] }> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current, async () => {
      const created = await duplicateFlow(id, `${FLOW_ID_PREFIX}${crypto.randomUUID()}`,
        `${name}${FLOW_DUPLICATE_SUFFIX}`)
      return { created, summaries: await listFlows() }
    })
  }

  function setArchived(repository: string | null, id: string, archived: boolean,
    current: () => boolean): Promise<FlowSummary> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current,
      () => archived ? archiveFlow(id) : restoreFlow(id))
  }

  function saveDraftAndList(repository: string | null, definition: FlowDefinition,
    current: () => boolean): Promise<{ saved: FlowRecord; summaries: FlowSummary[] }> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current, async () => {
      const saved = await saveFlowDraft(definition)
      return { saved, summaries: await listFlows() }
    })
  }

  function saveVersion(repository: string | null, definition: FlowDefinition,
    current: () => boolean): Promise<{ record: FlowRecord; summaries: FlowSummary[] }> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current, async () => {
      await validateFlow(definition)
      const saved = await saveFlowDraft(definition)
      await saveFlowVersion(saved.summary.id)
      return { record: await getFlow(saved.summary.id), summaries: await listFlows() }
    })
  }

  function startExecution(repository: string, subject: string, flowId: string, version: number,
    packageValue: FlowPackage, current: () => boolean): Promise<FlowExecution> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current,
      () => backgroundTasks.track({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'flows',
        repoPath: repository, subject }, () => startFlowExecution(flowId, version, packageValue),
      { publishMessage: false }))
  }

  function decideCheckpoint(repository: string | null, execution: FlowExecution,
    action: 'approve' | 'reject' | 'stop', revision: number, current: () => boolean): Promise<FlowExecution> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current,
      () => backgroundTasks.track({ phase: BACKGROUND_TASK_UNSCHEDULED_PHASE, kind: 'flows',
        repoPath: execution.package.repositoryPath, subject: execution.definition.name },
      () => useFlowExecutionsStore().decide(action, execution.id, revision, execution.package.repositoryPath),
      { publishMessage: false }))
  }

  function validateDraft(repository: string | null, definition: FlowDefinition,
    current: () => boolean): Promise<void> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.validation, current,
      () => validateFlow(definition))
  }

  function renderYaml(repository: string | null, definition: FlowDefinition,
    current: () => boolean): Promise<string> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.yaml, current,
      () => renderFlowYaml(definition))
  }

  function inspectYaml(text: string): Promise<FlowDefinition> {
    return parseFlowYaml(text)
  }

  function exportVersionYaml(repository: string | null, id: string, number: number,
    current: () => boolean): Promise<string> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current,
      () => exportFlowYaml(id, number))
  }

  function runSimulation(repository: string | null, definition: FlowDefinition, choices: Record<string, string>,
    current: () => boolean): Promise<{ simulation: FlowSimulation; record: FlowRecord }> {
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.operation, current, async () => {
      await validateFlow(definition)
      const saved = await saveFlowDraft(definition)
      const simulation = await simulateFlow(saved.summary.id, choices)
      return { simulation, record: await getFlow(saved.summary.id) }
    })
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
    return withFailure(repository, FLOW_WORKSPACE_FAILURE_IDENTITY.yaml, current, async () => {
      const parsed = await parseFlowYaml(text)
      if (parsed.id !== expectedId) throw new FlowApiError({ code: 'flow_identity', message: FLOW_VALIDATION_COPY.flow_identity })
      return parsed
    })
  }

  return { listLibrary, openFlowRecord, createFromBuiltin, importYaml, duplicate, setArchived,
    saveDraftAndList, saveVersion, startExecution, decideCheckpoint, validateDraft,
    renderYaml, inspectYaml, exportVersionYaml, runSimulation, readImportFile, parseYamlForFlow,
    recordRunHistory, loadExecutions, loadLinkedExecution, loadRunReceipts }
})
