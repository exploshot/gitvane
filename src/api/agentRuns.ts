import { Channel } from '@tauri-apps/api/core'
import { commands } from '@/api/ipcCommands'
import { IpcApiError, unwrapIpc } from '@/api/ipcResult'
import { retryTransientRead } from '@/utils/ipcError'
import {
  hasAgentAuthorArtifactControl, AGENT_AUTHOR_ARTIFACT_OID_PATTERN,
  AGENT_AUTHOR_ARTIFACT_RUN_ID_PATTERN, AGENT_AUTHOR_ARTIFACT_UNAVAILABLE_REASONS,
  AGENT_RUN_COPY, AGENT_RUN_PAGE_LIMIT,
  AGENT_HISTORY_CHUNK_MAX_BYTES, AGENT_HISTORY_INVALID_ARTIFACT,
  AGENT_HISTORY_INVALID_ARTIFACT_RESPONSE, AGENT_HISTORY_INVALID_CURSOR,
  AGENT_HISTORY_INVALID_RESPONSE, AGENT_HISTORY_WORKTREE_AVAILABILITY,
  AGENT_EGRESS_DENIAL_COPY, AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX,
  AGENT_EGRESS_ALLOWED_PER_RUN_MAX, AGENT_EGRESS_ALLOWED_STATUS_MIN,
  AGENT_EGRESS_ALLOWED_STATUS_MAX, AGENT_EGRESS_HOST_MAX_BYTES,
  AGENT_EGRESS_HOST_PATTERN, AGENT_EGRESS_PORT_MAX,
  AGENT_EGRESS_INVALID_HOST, AGENT_EGRESS_DOMAIN_PATTERN,
  AGENT_EGRESS_IP_BRACKETS_PATTERN, AGENT_EGRESS_IPV4_PATTERN,
  AGENT_EGRESS_IPV6_CHARACTERS_PATTERN, AGENT_EGRESS_HOST_URL_PREFIX,
} from '@/constants/agentRuns'
import { LOCAL_PULL_REQUEST_ID_MAX_LENGTH, LOCAL_PULL_REQUEST_ID_PATTERN, LOCAL_PULL_REQUEST_TITLE_MAX_LENGTH } from '@/constants/localPullRequests'
import type { AgentArtifactChunk, AgentRun, AgentRunDetail, AgentRunEvent, AgentRunId, AgentRunPage, AgentRunReplay, AgentRunRequest, AgentWorktreeOwnershipSnapshot, AuthorArtifact, ModelPoolObservability, RepositoryAgentRunStatsOutcome } from '@/types/generated/bindings'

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
    && !hasAgentAuthorArtifactControl(data.title)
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
    unwrapIpc(await retryTransientRead(() => commands.getAgentAuthorArtifact(runId)), AgentRunApiError), runId,
  )
}

export const AGENT_RUN_SUBSCRIPTION_RENEW_MS = 25_000
const AGENT_RUN_SUBSCRIPTION_ERROR = 'Agent run subscription renewal failed'

export async function startAgentRun(request: AgentRunRequest & { runId: AgentRunId }): Promise<AgentRun> {
  return unwrapIpc(await retryTransientRead(() => commands.startAgentRun(request)), AgentRunApiError)
}

export async function getAgentRun(runId: AgentRunId): Promise<AgentRun> {
  return unwrapIpc(await retryTransientRead(() => commands.getAgentRun(runId)), AgentRunApiError)
}

function validAllowedEgressHost(value: unknown): boolean {
  if (typeof value !== 'string' || value.length > AGENT_EGRESS_HOST_MAX_BYTES) return false
  if (value === AGENT_EGRESS_INVALID_HOST || AGENT_EGRESS_DOMAIN_PATTERN.exec(value)?.[0] === value) return true
  const ip = value.replace(AGENT_EGRESS_IP_BRACKETS_PATTERN, '')
  const ipv6 = ip.includes(':')
  const pattern = ipv6 ? AGENT_EGRESS_IPV6_CHARACTERS_PATTERN : AGENT_EGRESS_IPV4_PATTERN
  if (pattern.exec(ip)?.[0] !== ip) return false
  try {
    const address = new URL(`${AGENT_EGRESS_HOST_URL_PREFIX}${ipv6 ? `[${ip}]` : ip}`)
    return ipv6 || address.hostname === ip
  } catch (error) {
    if (error instanceof TypeError) return false
    throw error
  }
}

export async function getAgentRunDetail(
  runId: AgentRunId,
  afterStepSequence: number | null = null,
  afterArtifactId: string | null = null,
  limit = AGENT_RUN_PAGE_LIMIT,
): Promise<AgentRunDetail> {
  if (!/^[0-9a-f]{32}$/.test(runId) || !Number.isSafeInteger(limit) || limit < 1 || limit > AGENT_RUN_PAGE_LIMIT ||
    (afterStepSequence !== null && (!Number.isSafeInteger(afterStepSequence) || afterStepSequence < 0)) ||
    (afterArtifactId !== null && !/^[0-9a-f]{32}$/.test(afterArtifactId))) {
    throw new RangeError(AGENT_HISTORY_INVALID_CURSOR)
  }
  const detail = unwrapIpc(await retryTransientRead(() => commands.getAgentRunDetail(runId, afterStepSequence, afterArtifactId, limit)), AgentRunApiError)
  if (detail.run.runId !== runId ||
    !AGENT_HISTORY_WORKTREE_AVAILABILITY.includes(detail.worktreeAvailability) ||
    detail.steps.length > limit || detail.artifacts.length > limit ||
    !Array.isArray(detail.egressDenials) ||
    detail.egressDenials.length > AGENT_EGRESS_DENIAL_KEYS_PER_RUN_MAX ||
    detail.egressDenials.some(denial => denial === null || typeof denial !== 'object' ||
      typeof denial.host !== 'string' || !AGENT_EGRESS_HOST_PATTERN.test(denial.host) ||
      (denial.port !== null && (!Number.isSafeInteger(denial.port) || denial.port < 1 || denial.port > AGENT_EGRESS_PORT_MAX)) ||
      typeof denial.reason !== 'string' || !Object.hasOwn(AGENT_EGRESS_DENIAL_COPY.reasons, denial.reason) ||
      !Number.isSafeInteger(denial.count) || denial.count < 1 ||
      !Number.isSafeInteger(denial.firstSeenAtMs) ||
      !Number.isSafeInteger(denial.lastSeenAtMs) || denial.firstSeenAtMs > denial.lastSeenAtMs) ||
    !Number.isSafeInteger(detail.egressDenialOverflow) || detail.egressDenialOverflow < 0 ||
    !Array.isArray(detail.egressAllowed) ||
    detail.egressAllowed.length > AGENT_EGRESS_ALLOWED_PER_RUN_MAX ||
    detail.egressAllowed.some(allowed => allowed === null || typeof allowed !== 'object' || Array.isArray(allowed) ||
      !validAllowedEgressHost(allowed.host) ||
      !Number.isSafeInteger(allowed.status) || allowed.status < AGENT_EGRESS_ALLOWED_STATUS_MIN ||
      allowed.status > AGENT_EGRESS_ALLOWED_STATUS_MAX ||
      !Number.isSafeInteger(allowed.elapsedMs) || allowed.elapsedMs < 0 ||
      !Number.isSafeInteger(allowed.observedAtMs) || allowed.observedAtMs < 0) ||
    !Number.isSafeInteger(detail.egressAllowedOverflow) || detail.egressAllowedOverflow < 0 ||
    detail.steps.some(step => step.runId !== runId || !Number.isSafeInteger(step.sequence)) ||
    detail.artifacts.some(artifact => artifact.runId !== runId || !/^[0-9a-f]{32}$/.test(artifact.id) ||
      !/^[0-9a-f]{64}$/.test(artifact.sha256Hex) || !Number.isSafeInteger(artifact.sizeBytes) || artifact.sizeBytes < 0)) {
    throw new RangeError(AGENT_HISTORY_INVALID_RESPONSE)
  }
  return detail
}

export async function getModelPoolObservability(runId: AgentRunId): Promise<ModelPoolObservability> {
  return unwrapIpc(await retryTransientRead(() => commands.getModelPoolObservability(runId)), AgentRunApiError)
}

export async function readAgentArtifactChunk(artifactId: string, offset: number, maxBytes = AGENT_HISTORY_CHUNK_MAX_BYTES): Promise<AgentArtifactChunk> {
  if (!/^[0-9a-f]{32}$/.test(artifactId) || !Number.isSafeInteger(offset) || offset < 0 ||
    !Number.isSafeInteger(maxBytes) || maxBytes < 1 || maxBytes > AGENT_HISTORY_CHUNK_MAX_BYTES) {
    throw new RangeError(AGENT_HISTORY_INVALID_ARTIFACT)
  }
  const chunk = unwrapIpc(await retryTransientRead(() => commands.readAgentArtifactChunk(artifactId, offset, maxBytes)), AgentRunApiError)
  if (chunk.artifactId !== artifactId || chunk.offset !== offset || chunk.bytes.length > maxBytes ||
    chunk.bytes.some(byte => !Number.isInteger(byte) || byte < 0 || byte > 255)) {
    throw new RangeError(AGENT_HISTORY_INVALID_ARTIFACT_RESPONSE)
  }
  return chunk
}

export async function listAgentRuns(
  repositoryPath: string,
  cursor: string | null,
  limit: number,
): Promise<AgentRunPage> {
  return unwrapIpc(await retryTransientRead(() => commands.listAgentRuns(repositoryPath, cursor, limit)), AgentRunApiError)
}

export async function getAgentRunStats(repositoryPath: string): Promise<RepositoryAgentRunStatsOutcome> {
  return unwrapIpc(await retryTransientRead(() => commands.getAgentRunStats(repositoryPath)), AgentRunApiError)
}

export async function getAgentRunReplay(repositoryPath: string, sinceSequence: number): Promise<AgentRunReplay> {
  return unwrapIpc(await retryTransientRead(() => commands.getAgentRunReplay(repositoryPath, sinceSequence)), AgentRunApiError)
}

export async function listAgentWorktreeOwners(repositoryPath: string): Promise<AgentWorktreeOwnershipSnapshot> {
  return unwrapIpc(await retryTransientRead(() => commands.listAgentWorktreeOwners(repositoryPath)), AgentRunApiError)
}

export async function cancelAgentRun(runId: AgentRunId, expectedRevision: number): Promise<AgentRun> {
  return unwrapIpc(await retryTransientRead(() => commands.cancelAgentRun(runId, expectedRevision)), AgentRunApiError)
}

export async function pauseAgentRun(runId: AgentRunId, expectedRevision: number): Promise<AgentRun> {
  return unwrapIpc(await retryTransientRead(() => commands.pauseAgentRun(runId, expectedRevision)), AgentRunApiError)
}

export async function resumeAgentRun(runId: AgentRunId, expectedRevision: number): Promise<AgentRun> {
  return unwrapIpc(await retryTransientRead(() => commands.resumeAgentRun(runId, expectedRevision)), AgentRunApiError)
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
    unwrapIpc(await retryTransientRead(() => commands.subscribeAgentRuns(repositoryPath, sequence, channel)), AgentRunApiError)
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
