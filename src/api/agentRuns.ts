import { Channel } from '@tauri-apps/api/core'
import { commands } from '@/types/generated/bindings'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import type { AgentRun, AgentRunEvent, AgentRunId, AgentRunPage, AgentRunReplay, AgentRunRequest, AgentWorktreeOwnershipSnapshot, AuthorArtifact } from '@/types/generated/bindings'

export class AgentRunApiError extends IpcApiError {}

export async function getAgentAuthorArtifact(runId: AgentRunId): Promise<AuthorArtifact> {
  return unwrapIpc(await commands.getAgentAuthorArtifact(runId), AgentRunApiError)
}

export const AGENT_RUN_SUBSCRIPTION_RENEW_MS = 25_000
const AGENT_RUN_SUBSCRIPTION_ERROR = 'Agent run subscription renewal failed'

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

export async function getAgentRunReplay(repositoryPath: string, sinceSequence: number): Promise<AgentRunReplay> {
  return unwrapIpc(await commands.getAgentRunReplay(repositoryPath, sinceSequence), AgentRunApiError)
}

export async function listAgentWorktreeOwners(repositoryPath: string): Promise<AgentWorktreeOwnershipSnapshot> {
  return unwrapIpc(await commands.listAgentWorktreeOwners(repositoryPath), AgentRunApiError)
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
  onGap: (afterSequence: number, nextSequence: number) => void,
  onError: (error: AgentRunApiError) => void,
  onReconnect?: () => Promise<number>,
): Promise<() => void> {
  let active = true
  let sequence = sinceSequence
  let renewal: ReturnType<typeof setTimeout> | undefined
  const open = async (): Promise<void> => {
    if (!active) return
    const channel = new Channel<AgentRunReplay>()
    channel.onmessage = (replay) => {
      if (!active || replay.nextSequence <= sequence) return
      if (replay.gapAfterSequence !== null) {
        const afterSequence = replay.gapAfterSequence
        sequence = replay.nextSequence
        onGap(afterSequence, sequence)
        return
      }
      for (const event of replay.events) {
        if (event.sequence <= sequence) continue
        if (event.sequence !== sequence + 1) {
          const afterSequence = sequence
          sequence = replay.nextSequence
          onGap(afterSequence, sequence)
          return
        }
        sequence = event.sequence
        onEvent(event)
      }
    }
    unwrapIpc(await commands.subscribeAgentRuns(repositoryPath, sequence, channel), AgentRunApiError)
  }
  await open()
  const renew = async (): Promise<void> => {
    try {
      if (onReconnect !== undefined) sequence = await onReconnect()
      await open()
    } catch (error) {
      const ipcError = error instanceof IpcApiError
        ? error.ipcError
        : { code: 'ipc' as const, message: AGENT_RUN_SUBSCRIPTION_ERROR }
      onError(new AgentRunApiError(ipcError))
    } finally {
      if (active) renewal = setTimeout(() => { void renew() }, AGENT_RUN_SUBSCRIPTION_RENEW_MS)
    }
  }
  renewal = setTimeout(() => { void renew() }, AGENT_RUN_SUBSCRIPTION_RENEW_MS)
  return () => {
    active = false
    if (renewal !== undefined) clearTimeout(renewal)
  }
}
