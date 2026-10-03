import { Channel } from '@tauri-apps/api/core'
import { commands } from '@/types/generated/bindings'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import type { AgentRun, AgentRunEvent, AgentRunId, AgentRunPage, AgentRunRequest } from '@/types/generated/bindings'

export class AgentRunApiError extends IpcApiError {}

const AGENT_RUN_SUBSCRIPTION_RENEW_MS = 25_000

export async function startAgentRun(request: AgentRunRequest & { runId: AgentRunId }): Promise<AgentRun> {
  return unwrapIpc(await commands.startAgentRun(request), AgentRunApiError)
}

export async function getAgentRun(runId: AgentRunId): Promise<AgentRun> {
  return unwrapIpc(await commands.getAgentRun(runId), AgentRunApiError)
}

export async function listAgentRuns(
  repositoryPath: string,
  cursor: string | null,
  limit: number,
): Promise<AgentRunPage> {
  return unwrapIpc(await commands.listAgentRuns(repositoryPath, cursor, limit), AgentRunApiError)
}

export async function cancelAgentRun(runId: AgentRunId, expectedRevision: number): Promise<AgentRun> {
  return unwrapIpc(await commands.cancelAgentRun(runId, expectedRevision), AgentRunApiError)
}

export async function pauseAgentRun(runId: AgentRunId, expectedRevision: number): Promise<AgentRun> {
  return unwrapIpc(await commands.pauseAgentRun(runId, expectedRevision), AgentRunApiError)
}

export async function resumeAgentRun(runId: AgentRunId, expectedRevision: number): Promise<AgentRun> {
  return unwrapIpc(await commands.resumeAgentRun(runId, expectedRevision), AgentRunApiError)
}

export async function subscribeAgentRuns(
  repositoryPath: string,
  sinceSequence: number,
  onEvent: (event: AgentRunEvent) => void,
): Promise<() => void> {
  let active = true
  let sequence = sinceSequence
  let renewal: ReturnType<typeof setTimeout> | undefined
  const open = async (): Promise<void> => {
    if (!active) return
    const channel = new Channel<AgentRunEvent>()
    channel.onmessage = (event) => {
      if (!active || event.sequence <= sequence) return
      sequence = event.sequence
      onEvent(event)
    }
    unwrapIpc(await commands.subscribeAgentRuns(repositoryPath, sequence, channel), AgentRunApiError)
    if (active) renewal = setTimeout(() => { void open().catch(console.error) }, AGENT_RUN_SUBSCRIPTION_RENEW_MS)
  }
  await open()
  return () => {
    active = false
    if (renewal !== undefined) clearTimeout(renewal)
  }
}
