import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { commands } from '@/types/generated/bindings'
import type {
  AgentRunId, GitVaneTool, McpServerActivation, RunToolGrant, RunToolGrantPreview,
  ToolApprovalScope, ToolCallRecord, ToolingConfigurationStatus,
} from '@/types/generated/bindings'

export class AgentToolingApiError extends IpcApiError {}

export async function previewRunToolGrant(repositoryPath: string, runId: AgentRunId): Promise<RunToolGrantPreview> {
  return unwrapIpc(await commands.previewRunToolGrant(repositoryPath, runId), AgentToolingApiError)
}

export async function approveRunToolGrant(repositoryPath: string, runId: AgentRunId, tools: GitVaneTool[]): Promise<RunToolGrant> {
  return unwrapIpc(await commands.approveRunToolGrant(repositoryPath, runId, tools), AgentToolingApiError)
}

export async function listRunToolCalls(repositoryPath: string, runId: AgentRunId): Promise<ToolCallRecord[]> {
  return unwrapIpc(await commands.listRunToolCalls(repositoryPath, runId), AgentToolingApiError)
}

export async function setMcpServerActivation(
  repositoryPath: string, serverId: string, definitionDigest: string, active: boolean,
): Promise<McpServerActivation> {
  return unwrapIpc(await commands.setMcpServerActivation(repositoryPath, serverId, definitionDigest, active), AgentToolingApiError)
}

export async function getToolingConfigurationStatus(
  repositoryPath: string, runId: AgentRunId | null,
): Promise<ToolingConfigurationStatus> {
  return unwrapIpc(await commands.getToolingConfigurationStatus(repositoryPath, runId), AgentToolingApiError)
}

export async function getToolApprovalScope(): Promise<ToolApprovalScope> {
  return unwrapIpc(await commands.getToolApprovalScope(), AgentToolingApiError)
}

export async function setToolApprovalScope(scope: ToolApprovalScope): Promise<ToolApprovalScope> {
  return unwrapIpc(await commands.setToolApprovalScope(scope), AgentToolingApiError)
}
