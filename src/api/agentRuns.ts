import { Channel } from '@tauri-apps/api/core'
import { commands } from '@/types/generated/bindings'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import {
  AGENT_AUTHOR_ARTIFACT_CONTROL_PATTERN, AGENT_AUTHOR_ARTIFACT_OID_PATTERN,
  AGENT_AUTHOR_ARTIFACT_RUN_ID_PATTERN, AGENT_AUTHOR_ARTIFACT_UNAVAILABLE_REASONS,
  AGENT_RUN_COPY,
} from '@/constants/agentRuns'
import { LOCAL_PULL_REQUEST_ID_MAX_LENGTH, LOCAL_PULL_REQUEST_ID_PATTERN, LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH } from '@/constants/localPullRequests'
import type { AgentRun, AgentRunEvent, AgentRunId, AgentRunPage, AgentRunReplay, AgentRunRequest, AgentWorktreeOwnershipSnapshot, AuthorArtifact } from '@/types/generated/bindings'

export class AgentRunApiError extends IpcApiError {}
export class InvalidAuthorArtifactError extends Error {}

function artifactRecord(value: unknown): Record<string, unknown> | null {
  return typeof value === 'object' && value !== null && !Array.isArray(value)
    ? value as Record<string, unknown> : null
}

function validOid(value: unknown): boolean {
  return typeof value === 'string' && AGENT_AUTHOR_ARTIFACT_OID_PATTERN.test(value)
}

function validId(value: unknown): boolean {
  return typeof value === 'string' && value.length <= LOCAL_PULL_REQUEST_ID_MAX_LENGTH
    && LOCAL_PULL_REQUEST_ID_PATTERN.test(value)
}

function validateAuthorArtifact(value: unknown, runId: AgentRunId): AuthorArtifact {
  const artifact = artifactRecord(value)
  const data = artifactRecord(artifact?.data)
  if (!AGENT_AUTHOR_ARTIFACT_RUN_ID_PATTERN.test(runId)) {
    throw new InvalidAuthorArtifactError(AGENT_RUN_COPY.invalidArtifact)
  }
  if (artifact?.kind === 'Unavailable' && data !== null
    && AGENT_AUTHOR_ARTIFACT_UNAVAILABLE_REASONS.some(reason => reason === data.reason)) {
    return value as AuthorArtifact
  }
  if (data === null || !validId(data.id) || !validOid(data.head_oid)) {
    throw new InvalidAuthorArtifactError(AGENT_RUN_COPY.invalidArtifact)
  }
  if (artifact?.kind === 'New' && data.id === `local-${runId}`
    && typeof data.title === 'string' && data.title.trim().length > 0
    && new TextEncoder().encode(data.title).length <= LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH
    && !AGENT_AUTHOR_ARTIFACT_CONTROL_PATTERN.test(data.title)
    && validOid(data.base_oid)) {
    return value as AuthorArtifact
  }
  if (artifact?.kind === 'Revision' && validOid(data.expected_revision_oid)) {
    return value as AuthorArtifact
  }
  throw new InvalidAuthorArtifactError(AGENT_RUN_COPY.invalidArtifact)
}

export async function getAgentAuthorArtifact(runId: AgentRunId): Promise<AuthorArtifact> {
  return validateAuthorArtifact(
    unwrapIpc(await commands.getAgentAuthorArtifact(runId), AgentRunApiError), runId,
  )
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
