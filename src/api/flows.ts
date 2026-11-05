import { commands } from '@/api/ipcCommands'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { retryTransientRead } from '@/utils/ipcError'
import type {
  FlowDefinition, FlowExecution, FlowPackage, FlowRecord, FlowSimulation, FlowSummary, FlowVersion,
} from '@/types/generated/bindings'

export class FlowApiError extends IpcApiError {}

export async function listFlowExecutions(flowId: string, repoPath: string | null = null): Promise<FlowExecution[]> {
  return unwrapIpc(await retryTransientRead(() => commands.listFlowExecutions(flowId, repoPath)), FlowApiError)
}

export async function getFlowExecution(id: string, repoPath: string | null = null): Promise<FlowExecution> {
  return unwrapIpc(await retryTransientRead(() => commands.getFlowExecution(id, repoPath)), FlowApiError)
}

export async function getFlowExecutionForRun(runId: string, repoPath: string | null = null): Promise<FlowExecution | null> {
  return unwrapIpc(await retryTransientRead(() => commands.getFlowExecutionForRun(runId, repoPath)), FlowApiError)
}

export async function startFlowExecution(flowId: string, version: number, packageValue: FlowPackage): Promise<FlowExecution> {
  return unwrapIpc(await retryTransientRead(() => commands.startFlowExecution(flowId, version, packageValue)), FlowApiError)
}

export async function approveFlowExecution(id: string, expectedRevision: number, repoPath: string | null = null): Promise<FlowExecution> {
  return unwrapIpc(await retryTransientRead(() => commands.approveFlowExecution(id, expectedRevision, repoPath)), FlowApiError)
}

export async function rejectFlowExecution(id: string, expectedRevision: number, repoPath: string | null = null): Promise<FlowExecution> {
  return unwrapIpc(await retryTransientRead(() => commands.rejectFlowExecution(id, expectedRevision, repoPath)), FlowApiError)
}

export async function stopFlowExecution(id: string, expectedRevision: number, repoPath: string | null = null): Promise<FlowExecution> {
  return unwrapIpc(await retryTransientRead(() => commands.stopFlowExecution(id, expectedRevision, repoPath)), FlowApiError)
}

export async function listFlows(): Promise<FlowSummary[]> {
  return unwrapIpc(await retryTransientRead(() => commands.listFlows()), FlowApiError)
}

export async function getFlow(id: string): Promise<FlowRecord> {
  return unwrapIpc(await retryTransientRead(() => commands.getFlow(id)), FlowApiError)
}

export async function createFlow(definition: FlowDefinition): Promise<FlowRecord> {
  return unwrapIpc(await retryTransientRead(() => commands.createFlow(definition)), FlowApiError)
}

export async function duplicateFlow(id: string, newId: string, name: string): Promise<FlowRecord> {
  return unwrapIpc(await retryTransientRead(() => commands.duplicateFlow(id, newId, name)), FlowApiError)
}

export async function archiveFlow(id: string): Promise<FlowSummary> {
  return unwrapIpc(await retryTransientRead(() => commands.archiveFlow(id)), FlowApiError)
}

export async function restoreFlow(id: string): Promise<FlowSummary> {
  return unwrapIpc(await retryTransientRead(() => commands.restoreFlow(id)), FlowApiError)
}

export async function saveFlowDraft(definition: FlowDefinition): Promise<FlowRecord> {
  return unwrapIpc(await retryTransientRead(() => commands.saveFlowDraft(definition)), FlowApiError)
}

export async function saveFlowVersion(id: string): Promise<FlowVersion> {
  return unwrapIpc(await retryTransientRead(() => commands.saveFlowVersion(id)), FlowApiError)
}

export async function importFlowYaml(yaml: string): Promise<FlowRecord> {
  return unwrapIpc(await retryTransientRead(() => commands.importFlowYaml(yaml)), FlowApiError)
}

export async function exportFlowYaml(id: string, version: number | null): Promise<string> {
  return unwrapIpc(await retryTransientRead(() => commands.exportFlowYaml(id, version)), FlowApiError)
}

export async function validateFlow(definition: FlowDefinition): Promise<void> {
  unwrapIpc(await retryTransientRead(() => commands.validateFlow(definition)), FlowApiError)
}

export async function parseFlowYaml(yaml: string): Promise<FlowDefinition> {
  return unwrapIpc(await retryTransientRead(() => commands.parseFlowYaml(yaml)), FlowApiError)
}

export async function renderFlowYaml(definition: FlowDefinition): Promise<string> {
  return unwrapIpc(await retryTransientRead(() => commands.renderFlowYaml(definition)), FlowApiError)
}

export async function simulateFlow(id: string, choices: Record<string, string>): Promise<FlowSimulation> {
  return unwrapIpc(await retryTransientRead(() => commands.simulateFlow(id, choices)), FlowApiError)
}
