import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/api/ipcCommands'
import { retryTransientRead } from '@/utils/ipcError'
import type {
  AgentRunId, GitVaneTool, McpServerActivation, RunToolGrant, RunToolGrantPreview,
  ToolApprovalScope, ToolCallRecord, ToolingConfigurationStatus,
} from '@/types/generated/bindings'

export class AgentToolingApiError extends IpcApiError {}

export async function previewRunToolGrant(repositoryPath: string, runId: AgentRunId): Promise<RunToolGrantPreview> {
  return unwrapIpc(await retryTransientRead(() => commands.previewRunToolGrant(repositoryPath, runId)), AgentToolingApiError)
}

export async function approveRunToolGrant(repositoryPath: string, runId: AgentRunId, tools: GitVaneTool[]): Promise<RunToolGrant> {
  return unwrapIpc(await retryTransientRead(() => commands.approveRunToolGrant(repositoryPath, runId, tools)), AgentToolingApiError)
}

export async function listRunToolCalls(repositoryPath: string, runId: AgentRunId): Promise<ToolCallRecord[]> {
  return unwrapIpc(await retryTransientRead(() => commands.listRunToolCalls(repositoryPath, runId)), AgentToolingApiError)
}

export async function setMcpServerActivation(
  repositoryPath: string, serverId: string, definitionDigest: string, active: boolean,
): Promise<McpServerActivation> {
  return unwrapIpc(await retryTransientRead(() => commands.setMcpServerActivation(repositoryPath, serverId, definitionDigest, active)), AgentToolingApiError)
}

export async function getToolingConfigurationStatus(
  repositoryPath: string, runId: AgentRunId | null,
): Promise<ToolingConfigurationStatus> {
  return unwrapIpc(await retryTransientRead(() => commands.getToolingConfigurationStatus(repositoryPath, runId)), AgentToolingApiError)
}

export async function getToolApprovalScope(): Promise<ToolApprovalScope> {
  return unwrapIpc(await retryTransientRead(() => commands.getToolApprovalScope()), AgentToolingApiError)
}

export async function setToolApprovalScope(scope: ToolApprovalScope): Promise<ToolApprovalScope> {
  return unwrapIpc(await retryTransientRead(() => commands.setToolApprovalScope(scope)), AgentToolingApiError)
}
