import { commands } from '@/types/generated/bindings'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import type {
  FlowDefinition, FlowExecution, FlowPackage, FlowRecord, FlowSimulation, FlowSummary, FlowVersion,
} from '@/types/generated/bindings'

export class FlowApiError extends IpcApiError {}

export async function listFlowExecutions(flowId: string): Promise<FlowExecution[]> {
  return unwrapIpc(await commands.listFlowExecutions(flowId), FlowApiError)
}

export async function getFlowExecution(id: string): Promise<FlowExecution> {
  return unwrapIpc(await commands.getFlowExecution(id), FlowApiError)
}

export async function getFlowExecutionForRun(runId: string): Promise<FlowExecution | null> {
  return unwrapIpc(await commands.getFlowExecutionForRun(runId), FlowApiError)
}

export async function startFlowExecution(flowId: string, version: number, packageValue: FlowPackage): Promise<FlowExecution> {
  return unwrapIpc(await commands.startFlowExecution(flowId, version, packageValue), FlowApiError)
}

export async function approveFlowExecution(id: string, expectedRevision: number): Promise<FlowExecution> {
  return unwrapIpc(await commands.approveFlowExecution(id, expectedRevision), FlowApiError)
}

export async function rejectFlowExecution(id: string, expectedRevision: number): Promise<FlowExecution> {
  return unwrapIpc(await commands.rejectFlowExecution(id, expectedRevision), FlowApiError)
}

export async function stopFlowExecution(id: string, expectedRevision: number): Promise<FlowExecution> {
  return unwrapIpc(await commands.stopFlowExecution(id, expectedRevision), FlowApiError)
}

export async function listFlows(): Promise<FlowSummary[]> {
  return unwrapIpc(await commands.listFlows(), FlowApiError)
}

export async function getFlow(id: string): Promise<FlowRecord> {
  return unwrapIpc(await commands.getFlow(id), FlowApiError)
}

export async function createFlow(definition: FlowDefinition): Promise<FlowRecord> {
  return unwrapIpc(await commands.createFlow(definition), FlowApiError)
}

export async function duplicateFlow(id: string, newId: string, name: string): Promise<FlowRecord> {
  return unwrapIpc(await commands.duplicateFlow(id, newId, name), FlowApiError)
}

export async function archiveFlow(id: string): Promise<FlowSummary> {
  return unwrapIpc(await commands.archiveFlow(id), FlowApiError)
}

export async function restoreFlow(id: string): Promise<FlowSummary> {
  return unwrapIpc(await commands.restoreFlow(id), FlowApiError)
}

export async function saveFlowDraft(definition: FlowDefinition): Promise<FlowRecord> {
  return unwrapIpc(await commands.saveFlowDraft(definition), FlowApiError)
}

export async function saveFlowVersion(id: string): Promise<FlowVersion> {
  return unwrapIpc(await commands.saveFlowVersion(id), FlowApiError)
}

export async function importFlowYaml(yaml: string): Promise<FlowRecord> {
  return unwrapIpc(await commands.importFlowYaml(yaml), FlowApiError)
}

export async function exportFlowYaml(id: string, version: number | null): Promise<string> {
  return unwrapIpc(await commands.exportFlowYaml(id, version), FlowApiError)
}

export async function validateFlow(definition: FlowDefinition): Promise<void> {
  unwrapIpc(await commands.validateFlow(definition), FlowApiError)
}

export async function parseFlowYaml(yaml: string): Promise<FlowDefinition> {
  return unwrapIpc(await commands.parseFlowYaml(yaml), FlowApiError)
}

export async function renderFlowYaml(definition: FlowDefinition): Promise<string> {
  return unwrapIpc(await commands.renderFlowYaml(definition), FlowApiError)
}

export async function simulateFlow(id: string, choices: Record<string, string>): Promise<FlowSimulation> {
  return unwrapIpc(await commands.simulateFlow(id, choices), FlowApiError)
}
